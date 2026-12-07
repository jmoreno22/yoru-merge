//! Executors that put a repository back (undo) or forward again (redo) from a
//! journal entry, one rule per operation kind (ADR-0002 rules table).
//!
//! A ref that is not checked out only moves through `update-ref` with its
//! expected old value, so a ref something else moved makes the step fail
//! instead of being overwritten.

use std::path::Path;

use git2::{ObjectType, Oid};

use super::discards::{self, RestoreOutcome};
use super::entry::{FileContent, FileFingerprint, JournalEntry, OperationKind, RefPosition};
use crate::commands::git::{
    validate_message, validate_pathspec, validate_ref, validate_remote_name, validate_repo_path,
    validate_sha, GitCmd,
};
use crate::models::undo::{DiscardOperation, DiscardTarget};

/// Reverses `entry`. On `Err` the repository is as it was before the call.
pub fn undo_entry(repo_path: &str, entry: &JournalEntry) -> Result<(), String> {
    validate_repo_path(repo_path)?;
    match entry.kind {
        OperationKind::ResetHard => undo_hard_reset(repo_path, entry),
        kind if is_history(kind) => reset_head(repo_path, entry, false),
        OperationKind::BranchCreate => delete_ref(repo_path, one_ref(entry)?, true),
        OperationKind::BranchDelete => restore_branch(repo_path, entry),
        OperationKind::BranchRename => rename_branch(repo_path, one_pair(entry)?, true),
        OperationKind::TagDelete => restore_tag(repo_path, entry),
        OperationKind::StashDrop => store_stash(repo_path, entry),
        OperationKind::StashPop => unpop_stash(repo_path, entry),
        kind => Err(unsupported(kind)),
    }
}

/// Applies `entry` again after it was undone. On `Err` the repository is as it
/// was before the call.
pub fn redo_entry(repo_path: &str, entry: &JournalEntry) -> Result<(), String> {
    validate_repo_path(repo_path)?;
    match entry.kind {
        kind if is_history(kind) => reset_head(repo_path, entry, true),
        OperationKind::BranchCreate => create_ref(repo_path, one_ref(entry)?),
        OperationKind::BranchDelete => delete_ref(repo_path, one_ref(entry)?, false),
        OperationKind::BranchRename => rename_branch(repo_path, one_pair(entry)?, false),
        OperationKind::TagDelete => delete_tag(repo_path, entry),
        OperationKind::StashDrop => drop_stash(repo_path, stash_commit(entry)?),
        OperationKind::StashPop => pop_stash(repo_path, stash_commit(entry)?),
        kind => Err(unsupported(kind)),
    }
}

/// Undoes `entry` and updates what it records about saved discards: an undone
/// discard or hard reset consumes its saved discard.
pub fn undo_step(repo_path: &str, entry: &mut JournalEntry) -> Result<(), String> {
    validate_repo_path(repo_path)?;
    if is_discard(entry.kind) {
        return undo_discard(repo_path, entry);
    }
    undo_entry(repo_path, entry)?;
    if let Some(id) = entry.saved_discard_id.take() {
        // The files are back; a folder left behind only lingers until it expires.
        let _ = discards::delete(Path::new(repo_path), &id);
    }
    Ok(())
}

/// Redoes `entry`; a discard or a hard reset keeps a new saved discard first and
/// links it to the entry.
pub fn redo_step(repo_path: &str, entry: &mut JournalEntry) -> Result<(), String> {
    validate_repo_path(repo_path)?;
    match entry.kind {
        kind if is_discard(kind) => redo_discard(repo_path, entry),
        OperationKind::ResetHard => redo_hard_reset(repo_path, entry),
        _ => redo_entry(repo_path, entry),
    }
}

fn unsupported(kind: OperationKind) -> String {
    format!("{kind:?} cannot be applied by the ref executors")
}

fn one_ref(entry: &JournalEntry) -> Result<&RefPosition, String> {
    match entry.refs.as_slice() {
        [only] => Ok(only),
        _ => Err("the journal entry must record exactly one ref".into()),
    }
}

/// `(old name, new name)` of a rename, with the commit both names point to.
fn one_pair(entry: &JournalEntry) -> Result<(&str, &str, &str), String> {
    let malformed = || "the rename entry must record the old and the new name".to_owned();
    let old = entry
        .refs
        .iter()
        .find(|r| r.before.is_some() && r.after.is_none())
        .ok_or_else(malformed)?;
    let new = entry
        .refs
        .iter()
        .find(|r| r.before.is_none() && r.after.is_some())
        .ok_or_else(malformed)?;
    let tip = old.before.as_deref().ok_or_else(malformed)?;
    Ok((&old.name, &new.name, tip))
}

fn stash_commit(entry: &JournalEntry) -> Result<&str, String> {
    entry
        .stash
        .as_ref()
        .map(|s| s.commit.as_str())
        .ok_or_else(|| "the journal entry records no stash".to_owned())
}

// --- history --------------------------------------------------------------

fn is_history(kind: OperationKind) -> bool {
    use OperationKind::*;
    matches!(
        kind,
        Commit
            | Amend
            | ResetSoft
            | ResetMixed
            | ResetHard
            | Rebase
            | InteractiveRebase
            | Merge
            | CherryPick
            | Revert
    )
}

/// `--soft` where the operation only moved the branch, `--keep` where it also
/// rewrote the working tree (ADR-0002 rules table).
fn reset_mode(kind: OperationKind) -> &'static str {
    use OperationKind::*;
    match kind {
        Commit | Amend | ResetSoft | ResetMixed => "--soft",
        _ => "--keep",
    }
}

/// Moves the checked-out branch from one recorded side to the other; redo
/// points it at the existing commits, so nothing is re-committed and no hook runs.
fn reset_head(repo: &str, entry: &JournalEntry, forward: bool) -> Result<(), String> {
    let mode = reset_mode(entry.kind);
    let Some(previous) = entry.previous_branch.as_deref() else {
        return move_head(repo, entry, forward, mode);
    };
    let branch = entry
        .head_branch
        .as_deref()
        .ok_or("the entry records no checked-out branch")?;
    if forward {
        switch(repo, branch)?;
        move_head(repo, entry, true, mode).inspect_err(|_| {
            let _ = switch(repo, previous);
        })
    } else {
        move_head(repo, entry, false, mode)?;
        switch(repo, previous).inspect_err(|_| {
            let _ = move_head(repo, entry, true, mode);
        })
    }
}

/// Fails, touching nothing, when local changes would be overwritten.
fn switch(repo: &str, branch: &str) -> Result<(), String> {
    validate_ref(branch)?;
    GitCmd::in_repo(repo)
        .args(["switch", "--quiet", "--no-guess", branch])
        .run()
        .map(drop)
}

fn move_head(repo: &str, entry: &JournalEntry, forward: bool, mode: &str) -> Result<(), String> {
    let position = one_ref(entry)?;
    let (from, to) = match (&position.before, &position.after) {
        (Some(before), Some(after)) if forward => (before, after),
        (Some(before), Some(after)) => (after, before),
        _ => return Err("the entry must record the branch before and after".into()),
    };
    validate_sha(to)?;
    let branch = short_branch(&position.name)?;
    if entry.head_branch.as_deref().is_some_and(|b| b != branch) {
        return Err("the entry records a different checked-out branch".into());
    }
    let head = GitCmd::in_repo(repo)
        .args(["symbolic-ref", "--quiet", "HEAD"])
        .run()
        .map_err(|_| "HEAD is detached".to_owned())?;
    if head.trim() != position.name {
        return Err(format!("{branch} is not the checked-out branch"));
    }
    if resolve(repo, &position.name).as_deref() != Some(from.as_str()) {
        return Err(format!("{branch} is no longer where the operation left it"));
    }
    GitCmd::in_repo(repo)
        .args(["reset", mode, to.as_str()])
        .run()
        .map(drop)
}

/// The saved discard is checked before the reset because `reset --keep` may
/// rewrite a file it holds; only changes made after the discard should refuse.
fn undo_hard_reset(repo: &str, entry: &JournalEntry) -> Result<(), String> {
    let Some(id) = entry.saved_discard_id.as_deref() else {
        return reset_head(repo, entry, false);
    };
    let worktree = Path::new(repo);
    let changed = discards::changed_since_discard(worktree, id)?;
    if !changed.is_empty() {
        return Err(format!("changed since the discard: {}", changed.join(", ")));
    }
    reset_head(repo, entry, false)?;
    discards::write_back(worktree, id)
        .map(drop)
        .map_err(|e| match reset_head(repo, entry, true) {
            Ok(()) => e,
            Err(rollback) => format!("{e}; moving the branch back failed: {rollback}"),
        })
}

/// A real hard reset, so the tree ends as after the original one; the tracked
/// changes it overwrites are kept first, as the original reset kept them.
fn redo_hard_reset(repo: &str, entry: &mut JournalEntry) -> Result<(), String> {
    let worktree = Path::new(repo);
    let dirty = GitCmd::in_repo(repo)
        .args(["diff", "--name-only", "-z", "HEAD", "--"])
        .run()?;
    let kept = if dirty.is_empty() {
        None
    } else {
        Some(keep(
            worktree,
            DiscardOperation::HardReset,
            &DiscardTarget::TrackedChanges,
        )?)
    };
    if let Err(e) = move_head(repo, entry, true, "--hard") {
        return Err(match &kept {
            Some(id) => discards::settle_failed(worktree, id, e),
            None => e,
        });
    }
    if let Some(id) = &kept {
        // A missing stamp only makes a later undo refuse, never overwrite.
        let _ = discards::record_post_fingerprints(worktree, id);
    }
    entry.saved_discard_id = kept;
    Ok(())
}

// --- discards -------------------------------------------------------------

pub(crate) fn is_discard(kind: OperationKind) -> bool {
    use OperationKind::*;
    matches!(kind, DiscardFile | DiscardHunk | DiscardLines | DiscardAll)
}

fn discard_operation(kind: OperationKind) -> Result<DiscardOperation, String> {
    match kind {
        OperationKind::DiscardFile => Ok(DiscardOperation::DiscardFile),
        OperationKind::DiscardHunk => Ok(DiscardOperation::DiscardHunk),
        OperationKind::DiscardLines => Ok(DiscardOperation::DiscardLines),
        OperationKind::DiscardAll => Ok(DiscardOperation::DiscardAll),
        kind => Err(unsupported(kind)),
    }
}

/// Writes a saved discard, all or nothing: a file that could not be kept refuses
/// the whole step, as a redo has no confirm prompt to warn about it.
fn keep(
    worktree: &Path,
    operation: DiscardOperation,
    target: &DiscardTarget,
) -> Result<String, String> {
    if let Some(lost) = discards::preview(worktree, target)?.not_recoverable.first() {
        return Err(format!("{} cannot be kept: {:?}", lost.path, lost.reason));
    }
    discards::write_saved_discard(worktree, operation, target, chrono::Utc::now())
}

fn check_relative(path: &str) -> Result<(), String> {
    validate_pathspec(path)?;
    if Path::new(path).has_root() || Path::new(path).is_absolute() {
        return Err(format!("file path must be relative: {path}"));
    }
    Ok(())
}

pub(crate) fn fingerprints(repo: &str, paths: &[String]) -> Vec<FileFingerprint> {
    paths
        .iter()
        .map(|p| FileFingerprint {
            path: p.clone(),
            oid: Oid::hash_file(ObjectType::Blob, Path::new(repo).join(p))
                .ok()
                .map(|o| o.to_string()),
        })
        .collect()
}

fn touched_paths(entry: &JournalEntry) -> Result<Vec<String>, String> {
    let paths: Vec<String> = entry.touched_files.iter().map(|f| f.path.clone()).collect();
    paths.iter().try_for_each(|p| check_relative(p))?;
    Ok(paths)
}

/// Writes the saved discard back and consumes it. What the discard left is read
/// first into `restore_files`, so a redo can leave exactly that again (a hunk or
/// lines discard cannot be redone from the file list alone); `touched_files` then
/// holds what the undo left, which a redo checks against.
fn undo_discard(repo: &str, entry: &mut JournalEntry) -> Result<(), String> {
    let id = entry
        .saved_discard_id
        .clone()
        .ok_or("the discard kept no copy to write back")?;
    let paths = touched_paths(entry)?;
    let left: Vec<FileContent> = paths
        .iter()
        .map(|p| FileContent {
            path: p.clone(),
            content: std::fs::read(Path::new(repo).join(p)).ok(),
        })
        .collect();
    let worktree = Path::new(repo);
    if let RestoreOutcome::Changed(changed) = discards::restore(worktree, &id)? {
        return Err(format!("changed since the discard: {}", changed.join(", ")));
    }
    // The files are back; a folder left behind only lingers until it expires.
    let _ = discards::delete(worktree, &id);
    entry.saved_discard_id = None;
    entry.restore_files = left;
    entry.touched_files = fingerprints(repo, &paths);
    Ok(())
}

/// Keeps the current content as a new saved discard, then leaves every file as
/// the original discard did; a failed write puts the files back from that copy.
fn redo_discard(repo: &str, entry: &mut JournalEntry) -> Result<(), String> {
    if entry.restore_files.is_empty() {
        return Err("the entry records no content to discard again".into());
    }
    let paths = touched_paths(entry)?;
    entry
        .restore_files
        .iter()
        .try_for_each(|f| check_relative(&f.path))?;
    let worktree = Path::new(repo);
    let id = keep(
        worktree,
        discard_operation(entry.kind)?,
        &DiscardTarget::Files {
            files: paths.clone(),
        },
    )?;
    if let Err(e) = entry
        .restore_files
        .iter()
        .try_for_each(|f| write_file(repo, f))
    {
        let rollback = discards::write_back(worktree, &id);
        let _ = discards::delete(worktree, &id);
        return match rollback {
            Ok(_) => Err(e),
            Err(rollback) => Err(format!("{e}; rolling back failed: {rollback}")),
        };
    }
    // A missing stamp only makes a later undo refuse, never overwrite.
    let _ = discards::record_post_fingerprints(worktree, &id);
    entry.saved_discard_id = Some(id);
    entry.restore_files.clear();
    entry.touched_files = fingerprints(repo, &paths);
    Ok(())
}

// --- refs -----------------------------------------------------------------

/// Moves `refname` to `new` only while it is at `old`; `None` means "does not
/// exist" on that side.
fn update_ref(
    repo: &str,
    refname: &str,
    new: Option<&str>,
    old: Option<&str>,
) -> Result<(), String> {
    validate_ref(refname)?;
    for oid in new.iter().chain(old.iter()) {
        validate_sha(oid)?;
    }
    let mut cmd = GitCmd::in_repo(repo).arg("update-ref");
    cmd = match (new, old) {
        (Some(new), old) => {
            let expected = old.map_or_else(|| "0".repeat(new.len()), str::to_owned);
            cmd.args([refname, new, &expected])
        }
        (None, Some(old)) => cmd.args(["-d", refname, old]),
        (None, None) => return Err("a ref cannot be deleted without its expected value".into()),
    };
    cmd.run().map(drop)
}

fn short_branch(refname: &str) -> Result<&str, String> {
    refname
        .strip_prefix("refs/heads/")
        .ok_or_else(|| format!("not a branch: {refname}"))
}

/// Brings the ref back to the `before` (undo of a delete) or `after` side.
fn create_ref(repo: &str, position: &RefPosition) -> Result<(), String> {
    let target = position
        .after
        .as_deref()
        .ok_or("the entry records no position to move the ref to")?;
    update_ref(repo, &position.name, Some(target), None)
}

/// Deletes a branch, expecting it at the position the entry left it in
/// (`after` for the undo of a create, `before` for the redo of a delete).
fn delete_ref(repo: &str, position: &RefPosition, from_after: bool) -> Result<(), String> {
    let branch = short_branch(&position.name)?;
    let expected = if from_after {
        &position.after
    } else {
        &position.before
    };
    let expected = expected
        .as_deref()
        .ok_or("the entry records no position to delete the ref from")?;
    update_ref(repo, &position.name, None, Some(expected))?;
    // `update-ref -d` leaves `branch.<name>.*` behind; a missing section is not an error.
    let _ = GitCmd::in_repo(repo)
        .args(["config", "--remove-section", &format!("branch.{branch}")])
        .output();
    Ok(())
}

fn restore_branch(repo: &str, entry: &JournalEntry) -> Result<(), String> {
    let position = one_ref(entry)?;
    let branch = short_branch(&position.name)?;
    let tip = position
        .before
        .as_deref()
        .ok_or("the entry records no commit for the branch")?;
    update_ref(repo, &position.name, Some(tip), None)?;
    let Some(upstream) = &entry.upstream else {
        return Ok(());
    };
    let set = || -> Result<(), String> {
        validate_remote_name(&upstream.remote)?;
        validate_ref(&upstream.merge)?;
        for (key, value) in [("remote", &upstream.remote), ("merge", &upstream.merge)] {
            GitCmd::in_repo(repo)
                .args(["config", &format!("branch.{branch}.{key}"), value])
                .run()?;
        }
        Ok(())
    };
    set().inspect_err(|_| {
        let _ = update_ref(repo, &position.name, None, Some(tip));
        let _ = GitCmd::in_repo(repo)
            .args(["config", "--remove-section", &format!("branch.{branch}")])
            .output();
    })
}

fn resolve(repo: &str, refname: &str) -> Option<String> {
    let out = GitCmd::in_repo(repo)
        .args(["rev-parse", "--verify", "--quiet", refname])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// `git branch -m` carries the upstream config and HEAD with the rename; the
/// source is checked first so a branch something else moved is left alone.
fn rename_branch(
    repo: &str,
    (old, new, tip): (&str, &str, &str),
    back: bool,
) -> Result<(), String> {
    let (from, to) = if back { (new, old) } else { (old, new) };
    if resolve(repo, from).as_deref() != Some(tip) {
        return Err(format!("{from} is no longer where the rename left it"));
    }
    let (from, to) = (short_branch(from)?, short_branch(to)?);
    validate_ref(from)?;
    validate_ref(to)?;
    GitCmd::in_repo(repo)
        .args(["branch", "-m", from, to])
        .run()
        .map(drop)
}

// --- tags -----------------------------------------------------------------

/// The tag's own object when annotated, else the commit a lightweight tag
/// points to.
fn tag_target(entry: &JournalEntry, position: &RefPosition) -> Result<String, String> {
    entry
        .tag_object
        .clone()
        .or_else(|| position.before.clone())
        .ok_or_else(|| "the entry records no object for the tag".to_owned())
}

fn check_tag(position: &RefPosition) -> Result<(), String> {
    if position.name.starts_with("refs/tags/") {
        Ok(())
    } else {
        Err(format!("not a tag: {}", position.name))
    }
}

fn restore_tag(repo: &str, entry: &JournalEntry) -> Result<(), String> {
    let position = one_ref(entry)?;
    check_tag(position)?;
    update_ref(
        repo,
        &position.name,
        Some(&tag_target(entry, position)?),
        None,
    )
}

fn delete_tag(repo: &str, entry: &JournalEntry) -> Result<(), String> {
    let position = one_ref(entry)?;
    check_tag(position)?;
    update_ref(
        repo,
        &position.name,
        None,
        Some(&tag_target(entry, position)?),
    )
}

// --- stashes --------------------------------------------------------------

fn store_stash(repo: &str, entry: &JournalEntry) -> Result<(), String> {
    let stash = entry
        .stash
        .as_ref()
        .ok_or("the journal entry records no stash")?;
    validate_sha(&stash.commit)?;
    validate_message(&stash.message)?;
    GitCmd::in_repo(repo)
        .args(["stash", "store", "-m", &stash.message, &stash.commit])
        .run()
        .map(drop)
}

/// The stash entry holding `commit`, wherever it sits in the list now.
fn stash_ref(repo: &str, commit: &str) -> Result<String, String> {
    validate_sha(commit)?;
    let listed = GitCmd::in_repo(repo)
        .args(["stash", "list", "--format=%H"])
        .run()?;
    listed
        .lines()
        .position(|c| c.trim() == commit)
        .map(|n| format!("stash@{{{n}}}"))
        .ok_or_else(|| format!("no stash entry holds {commit}"))
}

fn drop_stash(repo: &str, commit: &str) -> Result<(), String> {
    let at = stash_ref(repo, commit)?;
    GitCmd::in_repo(repo)
        .args(["stash", "drop", &at])
        .run()
        .map(drop)
}

fn pop_stash(repo: &str, commit: &str) -> Result<(), String> {
    let at = stash_ref(repo, commit)?;
    GitCmd::in_repo(repo)
        .args(["stash", "pop", &at])
        .run()
        .map(drop)
}

/// Git step first, file writes last: the writes are the only part git cannot
/// roll back, so a failed one is compensated from the content read beforehand.
fn unpop_stash(repo: &str, entry: &JournalEntry) -> Result<(), String> {
    let commit = stash_commit(entry)?;
    for file in &entry.restore_files {
        check_relative(&file.path)?;
    }
    let post_pop: Vec<FileContent> = entry
        .restore_files
        .iter()
        .map(|f| FileContent {
            path: f.path.clone(),
            content: std::fs::read(Path::new(repo).join(&f.path)).ok(),
        })
        .collect();
    for added in &entry.index_added {
        check_relative(added)?;
    }
    // The user may have unstaged some since, and a rollback must not stage them again.
    let staged = crate::commands::stash::staged_additions(repo)?;
    let still_staged: Vec<String> = entry
        .index_added
        .iter()
        .filter(|added| staged.contains(added))
        .cloned()
        .collect();
    store_stash(repo, entry)?;
    if let Err(e) = index_paths(
        repo,
        &["rm", "--cached", "--quiet", "-f", "--ignore-unmatch"],
        &entry.index_added,
    ) {
        return match drop_stash(repo, commit) {
            Ok(()) => Err(e),
            Err(rollback) => Err(format!("{e}; rolling back failed: {rollback}")),
        };
    }
    for (i, file) in entry.restore_files.iter().enumerate() {
        if let Err(e) = write_file(repo, file) {
            // The failing file may not have been touched, so its own rewrite is best effort.
            let _ = write_file(repo, &post_pop[i]);
            let restored = post_pop[..i].iter().try_for_each(|f| write_file(repo, f));
            let staged = index_paths(repo, &["add", "-f"], &still_staged);
            let dropped = drop_stash(repo, commit);
            return match restored.and(staged).and(dropped) {
                Ok(()) => Err(e),
                Err(rollback) => Err(format!("{e}; rolling back failed: {rollback}")),
            };
        }
    }
    Ok(())
}

/// Runs a pathspec-from-stdin index command (`git rm --cached`, `git add`) over `paths`.
fn index_paths(repo: &str, command: &[&str], paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let input: Vec<u8> = paths.iter().flat_map(|p| p.bytes().chain([0])).collect();
    GitCmd::in_repo(repo)
        .arg("--literal-pathspecs")
        .args(command)
        .args(["--pathspec-from-file=-", "--pathspec-file-nul"])
        .run_with_stdin(&input)
        .map(drop)
}

/// Writes in place (no temp file and rename) so a file the user cannot write
/// is never replaced behind their back.
fn write_file(repo: &str, file: &FileContent) -> Result<(), String> {
    let target = Path::new(repo).join(&file.path);
    let result = match &file.content {
        Some(bytes) => target
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&target, bytes)),
        None => match std::fs::remove_file(&target) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        },
    };
    result.map_err(|e| format!("cannot restore {}: {e}", file.path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::history::testutil::{
        commit_file, git, git_ok, init_remote_and_clone, init_repo, write_file,
    };
    use crate::models::undo::{DiscardOperation, DiscardTarget};
    use crate::undo::discards::{record_post_fingerprints, write_saved_discard};
    use crate::undo::entry::{FileContent, RefPosition};
    use std::path::Path;

    fn moved(name: &str, before: Option<&str>, after: Option<&str>) -> RefPosition {
        RefPosition {
            name: name.into(),
            before: before.map(str::to_owned),
            after: after.map(str::to_owned),
        }
    }

    /// The object a ref points to, without peeling; `None` when it does not exist.
    fn resolve(path: &str, refname: &str) -> Option<String> {
        let out = git(path, &["rev-parse", "--verify", "--quiet", refname]);
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }

    fn config(path: &str, key: &str) -> String {
        let out = git(path, &["config", "--get", key]);
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn read(path: &str, name: &str) -> Option<String> {
        std::fs::read_to_string(Path::new(path).join(name)).ok()
    }

    /// `(commit, reflog message)` of every stash entry, newest first.
    fn stashes(path: &str) -> Vec<(String, String)> {
        git_ok(path, &["stash", "list", "--format=%H|%gs"])
            .lines()
            .filter_map(|l| l.split_once('|'))
            .map(|(c, m)| (c.to_owned(), m.to_owned()))
            .collect()
    }

    fn stash_commits(path: &str) -> Vec<String> {
        stashes(path).into_iter().map(|(c, _)| c).collect()
    }

    fn undo_ok(path: &str, entry: &JournalEntry) {
        undo_entry(path, entry).unwrap_or_else(|e| panic!("undo failed: {e}"));
    }

    fn redo_ok(path: &str, entry: &JournalEntry) {
        redo_entry(path, entry).unwrap_or_else(|e| panic!("redo failed: {e}"));
    }

    // --- branches -------------------------------------------------------

    /// A clone with a `topic` branch tracking `origin/main`, then deleted.
    fn deleted_topic() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        String,
        String,
        JournalEntry,
    ) {
        let (remote, clone, path) = init_remote_and_clone();
        git_ok(&path, &["branch", "topic", "origin/main"]);
        let tip = git_ok(&path, &["rev-parse", "topic"]);
        git_ok(&path, &["branch", "-D", "topic"]);
        let entry = JournalEntry::new(
            OperationKind::BranchDelete,
            "Delete branch topic",
            vec![moved("refs/heads/topic", Some(&tip), None)],
        )
        .with_upstream("origin", "refs/heads/main");
        (remote, clone, path, tip, entry)
    }

    #[test]
    fn undoing_a_branch_delete_brings_it_back_on_its_commit_with_the_same_upstream() {
        let (_r, _c, path, tip, entry) = deleted_topic();

        undo_ok(&path, &entry);

        assert_eq!(resolve(&path, "refs/heads/topic"), Some(tip));
        assert_eq!(config(&path, "branch.topic.remote"), "origin");
        assert_eq!(config(&path, "branch.topic.merge"), "refs/heads/main");
    }

    #[test]
    fn redoing_a_branch_delete_removes_the_branch_again() {
        let (_r, _c, path, _tip, entry) = deleted_topic();
        undo_ok(&path, &entry);

        redo_ok(&path, &entry);

        assert_eq!(resolve(&path, "refs/heads/topic"), None);
    }

    #[test]
    fn undoing_a_branch_delete_refuses_when_the_name_was_taken_by_another_commit() {
        let (_r, _c, path, tip, entry) = deleted_topic();
        commit_file(&path, "b.txt", "b\n", "elsewhere");
        let other = git_ok(&path, &["rev-parse", "HEAD"]);
        git_ok(&path, &["branch", "topic"]);
        assert_ne!(other, tip);

        assert!(undo_entry(&path, &entry).is_err());

        assert_eq!(resolve(&path, "refs/heads/topic"), Some(other));
    }

    #[test]
    fn undoing_a_branch_rename_gives_the_branch_its_previous_name_and_upstream() {
        let (_r, _c, path) = init_remote_and_clone();
        git_ok(&path, &["branch", "topic", "origin/main"]);
        let tip = git_ok(&path, &["rev-parse", "topic"]);
        git_ok(&path, &["branch", "-m", "topic", "renamed"]);
        let entry = JournalEntry::new(
            OperationKind::BranchRename,
            "Rename branch topic to renamed",
            vec![
                moved("refs/heads/topic", Some(&tip), None),
                moved("refs/heads/renamed", None, Some(&tip)),
            ],
        );

        undo_ok(&path, &entry);

        assert_eq!(resolve(&path, "refs/heads/topic"), Some(tip));
        assert_eq!(resolve(&path, "refs/heads/renamed"), None);
        assert_eq!(config(&path, "branch.topic.remote"), "origin");
        assert_eq!(config(&path, "branch.renamed.remote"), "");
    }

    #[test]
    fn redoing_a_branch_rename_applies_the_new_name_again() {
        let (_dir, path) = init_repo();
        git_ok(&path, &["branch", "topic"]);
        let tip = git_ok(&path, &["rev-parse", "topic"]);
        git_ok(&path, &["branch", "-m", "topic", "renamed"]);
        let entry = JournalEntry::new(
            OperationKind::BranchRename,
            "Rename branch topic to renamed",
            vec![
                moved("refs/heads/topic", Some(&tip), None),
                moved("refs/heads/renamed", None, Some(&tip)),
            ],
        );
        undo_ok(&path, &entry);

        redo_ok(&path, &entry);

        assert_eq!(resolve(&path, "refs/heads/renamed"), Some(tip));
        assert_eq!(resolve(&path, "refs/heads/topic"), None);
    }

    fn created_topic() -> (tempfile::TempDir, String, String, JournalEntry) {
        let (dir, path) = init_repo();
        git_ok(&path, &["branch", "topic"]);
        let tip = git_ok(&path, &["rev-parse", "topic"]);
        let entry = JournalEntry::new(
            OperationKind::BranchCreate,
            "Create branch topic",
            vec![moved("refs/heads/topic", None, Some(&tip))],
        );
        (dir, path, tip, entry)
    }

    #[test]
    fn undoing_a_branch_create_deletes_the_branch_and_redo_recreates_it_on_the_same_commit() {
        let (_dir, path, tip, entry) = created_topic();

        undo_ok(&path, &entry);
        assert_eq!(resolve(&path, "refs/heads/topic"), None);

        redo_ok(&path, &entry);
        assert_eq!(resolve(&path, "refs/heads/topic"), Some(tip));
    }

    #[test]
    fn undoing_a_branch_create_refuses_when_the_branch_moved_and_deletes_nothing() {
        let (_dir, path, tip, entry) = created_topic();
        git_ok(&path, &["checkout", "topic"]);
        commit_file(&path, "b.txt", "b\n", "work on topic");
        let moved_tip = git_ok(&path, &["rev-parse", "topic"]);
        git_ok(&path, &["checkout", "main"]);
        assert_ne!(moved_tip, tip);

        assert!(undo_entry(&path, &entry).is_err());

        assert_eq!(resolve(&path, "refs/heads/topic"), Some(moved_tip));
    }

    // --- tags -----------------------------------------------------------

    fn deleted_annotated_tag() -> (tempfile::TempDir, String, String, JournalEntry) {
        let (dir, path) = init_repo();
        git_ok(&path, &["tag", "-a", "v1", "-m", "release one"]);
        let object = git_ok(&path, &["rev-parse", "v1"]);
        let commit = git_ok(&path, &["rev-parse", "v1^{commit}"]);
        assert_ne!(object, commit);
        git_ok(&path, &["tag", "-d", "v1"]);
        let entry = JournalEntry::new(
            OperationKind::TagDelete,
            "Delete tag v1",
            vec![moved("refs/tags/v1", Some(&commit), None)],
        )
        .with_tag_object(&object);
        (dir, path, object, entry)
    }

    #[test]
    fn undoing_a_tag_delete_restores_the_same_annotated_tag_object() {
        let (_dir, path, object, entry) = deleted_annotated_tag();

        undo_ok(&path, &entry);

        assert_eq!(resolve(&path, "refs/tags/v1"), Some(object));
        assert_eq!(git_ok(&path, &["cat-file", "-t", "v1"]), "tag");
        assert_eq!(
            git_ok(&path, &["tag", "-l", "--format=%(contents:subject)", "v1"]),
            "release one"
        );
    }

    #[test]
    fn redoing_a_tag_delete_removes_the_tag_again() {
        let (_dir, path, _object, entry) = deleted_annotated_tag();
        undo_ok(&path, &entry);

        redo_ok(&path, &entry);

        assert_eq!(resolve(&path, "refs/tags/v1"), None);
    }

    #[test]
    fn undoing_a_tag_delete_refuses_when_the_name_is_taken_and_overwrites_nothing() {
        let (_dir, path, _object, entry) = deleted_annotated_tag();
        commit_file(&path, "b.txt", "b\n", "later");
        git_ok(&path, &["tag", "v1"]);
        let taken = git_ok(&path, &["rev-parse", "v1"]);

        assert!(undo_entry(&path, &entry).is_err());

        assert_eq!(resolve(&path, "refs/tags/v1"), Some(taken));
    }

    // --- stashes --------------------------------------------------------

    fn dropped_stash() -> (tempfile::TempDir, String, String, String, JournalEntry) {
        let (dir, path) = init_repo();
        write_file(&path, "a.txt", "stashed\n");
        git_ok(&path, &["stash", "push", "-m", "first"]);
        let (commit, message) = stashes(&path).remove(0);
        git_ok(&path, &["stash", "drop"]);
        write_file(&path, "a.txt", "newer\n");
        git_ok(&path, &["stash", "push", "-m", "newer"]);
        let newer = stash_commits(&path).remove(0);
        let entry = JournalEntry::new(OperationKind::StashDrop, "Drop stash", Vec::new())
            .with_stash(&commit, &message);
        (dir, path, commit, newer, entry)
    }

    #[test]
    fn undoing_a_stash_drop_restores_the_same_stash_even_after_a_newer_one_was_saved() {
        let (_dir, path, commit, newer, entry) = dropped_stash();

        undo_ok(&path, &entry);

        let listed = stashes(&path);
        assert!(listed.iter().any(|(c, _)| *c == newer), "{listed:?}");
        let restored = listed.iter().find(|(c, _)| *c == commit);
        assert_eq!(
            restored.map(|(_, m)| m.as_str()),
            Some("On main: first"),
            "{listed:?}"
        );
    }

    #[test]
    fn redoing_a_stash_drop_drops_the_entry_holding_that_commit_wherever_it_sits() {
        let (_dir, path, commit, newer, entry) = dropped_stash();
        undo_ok(&path, &entry);
        // The restored stash is now on top, so a positional `stash drop` would hit the wrong one.
        write_file(&path, "a.txt", "later\n");
        git_ok(&path, &["stash", "push", "-m", "latest"]);
        assert!(stash_commits(&path).contains(&commit));

        redo_ok(&path, &entry);

        let left = stash_commits(&path);
        assert!(!left.contains(&commit), "{left:?}");
        assert!(left.contains(&newer), "{left:?}");
    }

    /// `a.txt` and `b.txt` edited, stashed and popped; the entry holds their
    /// pre-pop content.
    fn popped_stash() -> (tempfile::TempDir, String, String, JournalEntry) {
        let (dir, path) = init_repo();
        commit_file(&path, "b.txt", "b1\n", "add b");
        write_file(&path, "a.txt", "a stashed\n");
        write_file(&path, "b.txt", "b stashed\n");
        git_ok(&path, &["stash", "push", "-m", "wip"]);
        let (commit, message) = stashes(&path).remove(0);
        git_ok(&path, &["stash", "pop"]);
        let entry = JournalEntry::new(OperationKind::StashPop, "Pop stash", Vec::new())
            .with_stash(&commit, &message)
            .with_restore_files(vec![
                FileContent {
                    path: "a.txt".into(),
                    content: Some(b"v1\n".to_vec()),
                },
                FileContent {
                    path: "b.txt".into(),
                    content: Some(b"b1\n".to_vec()),
                },
            ]);
        (dir, path, commit, entry)
    }

    #[test]
    fn undoing_a_stash_pop_puts_the_stash_back_and_restores_the_files_to_their_pre_pop_content() {
        let (_dir, path, commit, entry) = popped_stash();
        assert!(stash_commits(&path).is_empty());

        undo_ok(&path, &entry);

        assert_eq!(stash_commits(&path), [commit]);
        assert_eq!(read(&path, "a.txt").as_deref(), Some("v1\n"));
        assert_eq!(read(&path, "b.txt").as_deref(), Some("b1\n"));
    }

    #[test]
    fn redoing_a_stash_pop_applies_the_stash_again_and_removes_its_entry() {
        let (_dir, path, _commit, entry) = popped_stash();
        undo_ok(&path, &entry);

        redo_ok(&path, &entry);

        assert!(stash_commits(&path).is_empty());
        assert_eq!(read(&path, "a.txt").as_deref(), Some("a stashed\n"));
        assert_eq!(read(&path, "b.txt").as_deref(), Some("b stashed\n"));
    }

    #[test]
    fn undoing_a_pop_removes_an_untracked_file_the_stash_brought_in() {
        let (_dir, path) = init_repo();
        write_file(&path, "new.txt", "n\n");
        git_ok(
            &path,
            &["stash", "push", "--include-untracked", "-m", "wip"],
        );
        let (commit, message) = stashes(&path).remove(0);
        git_ok(&path, &["stash", "pop"]);
        assert_eq!(read(&path, "new.txt").as_deref(), Some("n\n"));
        let entry = JournalEntry::new(OperationKind::StashPop, "Pop stash", Vec::new())
            .with_stash(&commit, &message)
            .with_restore_files(vec![FileContent {
                path: "new.txt".into(),
                content: None,
            }]);

        undo_ok(&path, &entry);

        assert_eq!(read(&path, "new.txt"), None);
        assert_eq!(stash_commits(&path), [commit]);
    }

    #[test]
    #[allow(clippy::permissions_set_readonly_false)]
    fn a_failing_file_write_during_a_pop_undo_leaves_the_repository_as_it_was() {
        let (_dir, path, _commit, entry) = popped_stash();
        let status_before = git_ok(&path, &["status", "--porcelain"]);
        // `a.txt` is rewritten first and `b.txt` then fails, so the undo has
        // something to roll back.
        let locked = Path::new(&path).join("b.txt");
        let mut perms = std::fs::metadata(&locked)
            .expect("stat b.txt")
            .permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&locked, perms.clone()).expect("lock b.txt");

        let result = undo_entry(&path, &entry);

        perms.set_readonly(false);
        std::fs::set_permissions(&locked, perms).expect("unlock b.txt");
        assert!(result.is_err(), "the locked file must fail the undo");
        assert_eq!(read(&path, "a.txt").as_deref(), Some("a stashed\n"));
        assert_eq!(read(&path, "b.txt").as_deref(), Some("b stashed\n"));
        assert!(
            stash_commits(&path).is_empty(),
            "the stored entry must be dropped"
        );
        assert_eq!(git_ok(&path, &["status", "--porcelain"]), status_before);
    }

    // --- history --------------------------------------------------------

    fn tip(path: &str, branch: &str) -> String {
        git_ok(path, &["rev-parse", &format!("refs/heads/{branch}")])
    }

    fn checked_out(path: &str) -> String {
        git_ok(path, &["symbolic-ref", "--short", "HEAD"])
    }

    fn staged(path: &str) -> Vec<String> {
        git_ok(path, &["diff", "--cached", "--name-only"])
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn unstaged(path: &str) -> Vec<String> {
        git_ok(path, &["diff", "--name-only"])
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn bytes(path: &str, name: &str) -> Option<Vec<u8>> {
        std::fs::read(Path::new(path).join(name)).ok()
    }

    /// The entry the recording keeps for an operation that moved the checked-out `branch`.
    fn history(
        kind: OperationKind,
        label: &str,
        branch: &str,
        before: &str,
        after: &str,
    ) -> JournalEntry {
        JournalEntry::new(
            kind,
            label,
            vec![moved(
                &format!("refs/heads/{branch}"),
                Some(before),
                Some(after),
            )],
        )
        .with_head_branch(branch)
    }

    /// An unstaged edit plus an untracked file, both on paths no fixture commit touches.
    fn edit_later(path: &str) {
        write_file(path, "a.txt", "later\n");
        write_file(path, "note.txt", "note\n");
    }

    fn assert_later_edits_kept(path: &str) {
        assert_eq!(read(path, "a.txt").as_deref(), Some("later\n"));
        assert_eq!(read(path, "note.txt").as_deref(), Some("note\n"));
    }

    fn head_and_new_commit(path: &str, name: &str, message: &str) -> (String, String) {
        let before = git_ok(path, &["rev-parse", "HEAD"]);
        commit_file(path, name, &format!("{name}\n"), message);
        (before, git_ok(path, &["rev-parse", "HEAD"]))
    }

    /// `main` committed `b.txt`, then `a.txt` was edited and `c.txt` staged.
    fn committed() -> (tempfile::TempDir, String, String, String, JournalEntry) {
        let (dir, path) = init_repo();
        let (before, after) = head_and_new_commit(&path, "b.txt", "add b");
        let entry = history(
            OperationKind::Commit,
            "Commit \"add b\"",
            "main",
            &before,
            &after,
        );
        write_file(&path, "a.txt", "later\n");
        write_file(&path, "c.txt", "c\n");
        git_ok(&path, &["add", "--", "c.txt"]);
        (dir, path, before, after, entry)
    }

    #[test]
    fn undoing_a_commit_moves_the_branch_back_restages_its_changes_and_keeps_later_edits() {
        let (_dir, path, before, _after, entry) = committed();

        undo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), before);
        assert_eq!(checked_out(&path), "main");
        assert_eq!(staged(&path), ["b.txt", "c.txt"]);
        assert_eq!(read(&path, "b.txt").as_deref(), Some("b.txt\n"));
        assert_eq!(read(&path, "a.txt").as_deref(), Some("later\n"));
        assert_eq!(unstaged(&path), ["a.txt"]);
    }

    #[test]
    fn redoing_a_commit_restores_the_same_commit_and_keeps_later_edits() {
        let (_dir, path, _before, after, entry) = committed();
        undo_ok(&path, &entry);

        redo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), after);
        assert_eq!(staged(&path), ["c.txt"]);
        assert_eq!(read(&path, "a.txt").as_deref(), Some("later\n"));
    }

    /// Hooks that record having run and reject the commit.
    fn install_failing_hooks(path: &str) -> std::path::PathBuf {
        let hooks = Path::new(path).join(".git").join("hooks");
        std::fs::create_dir_all(&hooks).expect("hooks dir");
        for name in ["pre-commit", "commit-msg"] {
            let hook = hooks.join(name);
            std::fs::write(&hook, "#!/bin/sh\necho ran >> .git/hook-ran\nexit 1\n")
                .expect("write hook");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))
                    .expect("chmod hook");
            }
        }
        Path::new(path).join(".git").join("hook-ran")
    }

    #[test]
    fn redoing_a_commit_runs_no_hook_so_a_rejecting_hook_does_not_block_it() {
        let (_dir, path, _before, after, entry) = committed();
        undo_ok(&path, &entry);
        let marker = install_failing_hooks(&path);
        let probe = git(&path, &["commit", "--allow-empty", "-m", "probe"]);
        assert!(
            !probe.status.success(),
            "the hooks must reject a real commit"
        );
        assert!(marker.exists(), "the hooks must be live");
        std::fs::remove_file(&marker).expect("reset hook marker");

        redo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), after);
        assert!(!marker.exists(), "redo ran a hook");
    }

    #[test]
    fn undoing_an_amend_returns_to_the_original_commit_with_the_amended_changes_staged() {
        let (_dir, path) = init_repo();
        commit_file(&path, "b.txt", "b\n", "add b");
        let before = git_ok(&path, &["rev-parse", "HEAD"]);
        write_file(&path, "c.txt", "c\n");
        git_ok(&path, &["add", "--", "c.txt"]);
        git_ok(&path, &["commit", "--amend", "-m", "add b and c"]);
        let after = git_ok(&path, &["rev-parse", "HEAD"]);
        let entry = history(OperationKind::Amend, "Amend", "main", &before, &after);
        write_file(&path, "a.txt", "later\n");

        undo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), before);
        assert_eq!(staged(&path), ["c.txt"]);
        assert_eq!(read(&path, "a.txt").as_deref(), Some("later\n"));

        redo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), after);
        assert_eq!(staged(&path), Vec::<String>::new());
        assert_eq!(read(&path, "a.txt").as_deref(), Some("later\n"));
    }

    #[test]
    fn undoing_and_redoing_a_soft_reset_moves_the_branch_and_keeps_the_index() {
        let (_dir, path) = init_repo();
        let (_, before) = head_and_new_commit(&path, "b.txt", "add b");
        git_ok(&path, &["reset", "--soft", "HEAD~1"]);
        let after = git_ok(&path, &["rev-parse", "HEAD"]);
        let entry = history(OperationKind::ResetSoft, "Reset", "main", &before, &after);
        edit_later(&path);

        undo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), before);
        assert_eq!(staged(&path), Vec::<String>::new());
        assert_later_edits_kept(&path);

        redo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), after);
        assert_eq!(staged(&path), ["b.txt"]);
        assert_later_edits_kept(&path);
    }

    #[test]
    fn undoing_and_redoing_a_mixed_reset_moves_the_branch_without_touching_files() {
        let (_dir, path) = init_repo();
        let (_, before) = head_and_new_commit(&path, "b.txt", "add b");
        git_ok(&path, &["reset", "--mixed", "HEAD~1"]);
        let after = git_ok(&path, &["rev-parse", "HEAD"]);
        let entry = history(OperationKind::ResetMixed, "Reset", "main", &before, &after);
        edit_later(&path);

        undo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), before);
        assert_eq!(read(&path, "b.txt").as_deref(), Some("b.txt\n"));
        assert_later_edits_kept(&path);

        redo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), after);
        assert_eq!(read(&path, "b.txt").as_deref(), Some("b.txt\n"));
        assert_later_edits_kept(&path);
    }

    /// `main` committed `committed`, `dirty` was written over `a.txt`, kept as a
    /// saved discard, then `reset --hard HEAD~1` ran.
    fn hard_reset(
        committed: &str,
        dirty: &[u8],
    ) -> (tempfile::TempDir, String, String, String, JournalEntry) {
        let (dir, path) = init_repo();
        commit_file(&path, committed, "second\n", "second");
        let before = git_ok(&path, &["rev-parse", "HEAD"]);
        std::fs::write(Path::new(&path).join("a.txt"), dirty).expect("dirty a.txt");
        let worktree = Path::new(&path);
        let id = write_saved_discard(
            worktree,
            DiscardOperation::HardReset,
            &DiscardTarget::TrackedChanges,
            chrono::Utc::now(),
        )
        .expect("save the discard");
        git_ok(&path, &["reset", "--hard", "HEAD~1"]);
        let after = git_ok(&path, &["rev-parse", "HEAD"]);
        record_post_fingerprints(worktree, &id).expect("post fingerprints");
        let entry = JournalEntry {
            saved_discard_id: Some(id),
            ..history(OperationKind::ResetHard, "Reset", "main", &before, &after)
        };
        (dir, path, before, after, entry)
    }

    const DIRTY: &[u8] = b"dirty\r\nno trailing newline";

    #[test]
    fn undoing_a_hard_reset_moves_the_branch_back_and_returns_the_discarded_bytes_unstaged() {
        let (_dir, path, before, _after, entry) = hard_reset("b.txt", DIRTY);
        write_file(&path, "note.txt", "note\n");

        undo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), before);
        assert_eq!(read(&path, "b.txt").as_deref(), Some("second\n"));
        assert_eq!(bytes(&path, "a.txt").as_deref(), Some(DIRTY));
        assert_eq!(staged(&path), Vec::<String>::new());
        assert_eq!(unstaged(&path), ["a.txt"]);
        assert_eq!(read(&path, "note.txt").as_deref(), Some("note\n"));
    }

    #[test]
    fn undoing_a_hard_reset_returns_the_discarded_bytes_of_a_file_the_reset_also_moved() {
        let (_dir, path, before, _after, entry) = hard_reset("a.txt", DIRTY);
        assert_eq!(read(&path, "a.txt").as_deref(), Some("v1\n"));

        undo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), before);
        assert_eq!(bytes(&path, "a.txt").as_deref(), Some(DIRTY));
        assert_eq!(staged(&path), Vec::<String>::new());
        assert_eq!(unstaged(&path), ["a.txt"]);
    }

    #[test]
    fn redoing_a_hard_reset_moves_the_branch_to_the_same_after_commit() {
        let (_dir, path, _before, after, entry) = hard_reset("b.txt", DIRTY);
        undo_ok(&path, &entry);

        redo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), after);
        assert_eq!(read(&path, "b.txt"), None);
    }

    #[test]
    #[allow(clippy::permissions_set_readonly_false)]
    fn a_hard_reset_undo_whose_restore_fails_puts_the_branch_back_and_fails() {
        let (_dir, path, _before, after, entry) = hard_reset("b.txt", DIRTY);
        let status_before = git_ok(&path, &["status", "--porcelain"]);
        let locked = Path::new(&path).join("a.txt");
        let mut perms = std::fs::metadata(&locked)
            .expect("stat a.txt")
            .permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&locked, perms.clone()).expect("lock a.txt");

        let result = undo_entry(&path, &entry);

        perms.set_readonly(false);
        std::fs::set_permissions(&locked, perms).expect("unlock a.txt");
        let err = result.expect_err("the locked file must fail the undo");
        assert!(
            err.contains("a.txt"),
            "the reason must name the file: {err}"
        );
        assert_eq!(tip(&path, "main"), after);
        assert_eq!(checked_out(&path), "main");
        assert_eq!(read(&path, "b.txt"), None);
        assert_eq!(read(&path, "a.txt").as_deref(), Some("v1\n"));
        assert_eq!(git_ok(&path, &["status", "--porcelain"]), status_before);
    }

    /// `feature` (`f.txt`) rebased onto a `main` that gained `m.txt`; `feature` is checked out.
    fn rebased(interactive: bool) -> (tempfile::TempDir, String, String, String, JournalEntry) {
        let (dir, path) = init_repo();
        git_ok(&path, &["checkout", "-b", "feature"]);
        commit_file(&path, "f.txt", "f1\n", "add f");
        if interactive {
            commit_file(&path, "f.txt", "f2\n", "fixup! add f");
        }
        let before = tip(&path, "feature");
        git_ok(&path, &["checkout", "main"]);
        commit_file(&path, "m.txt", "m\n", "add m");
        git_ok(&path, &["checkout", "feature"]);
        let kind = if interactive {
            git_ok(
                &path,
                &[
                    "-c",
                    "sequence.editor=true",
                    "rebase",
                    "-i",
                    "--autosquash",
                    "main",
                ],
            );
            OperationKind::InteractiveRebase
        } else {
            git_ok(&path, &["rebase", "main"]);
            OperationKind::Rebase
        };
        let after = tip(&path, "feature");
        let entry = history(kind, "Rebase feature onto main", "feature", &before, &after);
        (dir, path, before, after, entry)
    }

    #[test]
    fn undoing_and_redoing_a_rebase_is_one_step_that_keeps_later_edits() {
        let (_dir, path, before, after, entry) = rebased(false);
        edit_later(&path);

        undo_ok(&path, &entry);

        assert_eq!(tip(&path, "feature"), before);
        assert_eq!(checked_out(&path), "feature");
        assert_eq!(read(&path, "m.txt"), None);
        assert_later_edits_kept(&path);

        redo_ok(&path, &entry);

        assert_eq!(tip(&path, "feature"), after);
        assert_eq!(read(&path, "m.txt").as_deref(), Some("m\n"));
        assert_later_edits_kept(&path);
    }

    #[test]
    fn undoing_and_redoing_an_interactive_rebase_is_one_step_that_keeps_later_edits() {
        let (_dir, path, before, after, entry) = rebased(true);
        assert_eq!(
            git_ok(&path, &["rev-list", "--count", "main..feature"]),
            "1"
        );
        edit_later(&path);

        undo_ok(&path, &entry);

        assert_eq!(tip(&path, "feature"), before);
        assert_eq!(
            git_ok(&path, &["rev-list", "--count", "main..feature"]),
            "2"
        );
        assert_eq!(read(&path, "m.txt"), None);
        assert_later_edits_kept(&path);

        redo_ok(&path, &entry);

        assert_eq!(tip(&path, "feature"), after);
        assert_later_edits_kept(&path);
    }

    /// `main` merged `topic` (`t.txt`); with `ff` `main` had not moved since `topic` forked.
    fn merged(ff: bool) -> (tempfile::TempDir, String, String, String, JournalEntry) {
        let (dir, path) = init_repo();
        git_ok(&path, &["checkout", "-b", "topic"]);
        commit_file(&path, "t.txt", "t\n", "add t");
        git_ok(&path, &["checkout", "main"]);
        if !ff {
            commit_file(&path, "m.txt", "m\n", "add m");
        }
        let before = tip(&path, "main");
        git_ok(&path, &["merge", "--no-edit", "topic"]);
        let after = tip(&path, "main");
        let entry = history(OperationKind::Merge, "Merge topic", "main", &before, &after);
        (dir, path, before, after, entry)
    }

    #[test]
    fn undoing_and_redoing_a_merge_is_one_step_that_keeps_later_edits() {
        let (_dir, path, before, after, entry) = merged(false);
        assert_eq!(
            git_ok(&path, &["rev-list", "--count", "--merges", "-1", "main"]),
            "1"
        );
        edit_later(&path);

        undo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), before);
        assert_eq!(read(&path, "t.txt"), None);
        assert_eq!(read(&path, "m.txt").as_deref(), Some("m\n"));
        assert_later_edits_kept(&path);

        redo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), after);
        assert_eq!(read(&path, "t.txt").as_deref(), Some("t\n"));
        assert_later_edits_kept(&path);
    }

    #[test]
    fn undoing_and_redoing_a_fast_forward_merge_is_one_step_that_keeps_later_edits() {
        let (_dir, path, before, after, entry) = merged(true);
        assert_eq!(
            after,
            tip(&path, "topic"),
            "the merge must have fast-forwarded"
        );
        edit_later(&path);

        undo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), before);
        assert_eq!(tip(&path, "topic"), after);
        assert_eq!(read(&path, "t.txt"), None);
        assert_later_edits_kept(&path);

        redo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), after);
        assert_eq!(read(&path, "t.txt").as_deref(), Some("t\n"));
        assert_later_edits_kept(&path);
    }

    #[test]
    fn undoing_and_redoing_a_cherry_pick_is_one_step_that_keeps_later_edits() {
        let (_dir, path) = init_repo();
        git_ok(&path, &["checkout", "-b", "topic"]);
        commit_file(&path, "t.txt", "t\n", "add t");
        git_ok(&path, &["checkout", "main"]);
        let before = tip(&path, "main");
        git_ok(&path, &["cherry-pick", "topic"]);
        let after = tip(&path, "main");
        let entry = history(
            OperationKind::CherryPick,
            "Cherry-pick",
            "main",
            &before,
            &after,
        );
        edit_later(&path);

        undo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), before);
        assert_eq!(read(&path, "t.txt"), None);
        assert_later_edits_kept(&path);

        redo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), after);
        assert_eq!(read(&path, "t.txt").as_deref(), Some("t\n"));
        assert_later_edits_kept(&path);
    }

    #[test]
    fn undoing_and_redoing_a_revert_is_one_step_that_keeps_later_edits() {
        let (_dir, path) = init_repo();
        commit_file(&path, "b.txt", "b\n", "add b");
        let before = tip(&path, "main");
        git_ok(&path, &["revert", "--no-edit", "HEAD"]);
        let after = tip(&path, "main");
        let entry = history(OperationKind::Revert, "Revert", "main", &before, &after);
        edit_later(&path);

        undo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), before);
        assert_eq!(read(&path, "b.txt").as_deref(), Some("b\n"));
        assert_later_edits_kept(&path);

        redo_ok(&path, &entry);

        assert_eq!(tip(&path, "main"), after);
        assert_eq!(read(&path, "b.txt"), None);
        assert_later_edits_kept(&path);
    }

    /// Takes the index lock another git process would hold.
    fn lock_index(path: &str) -> std::path::PathBuf {
        let lock = Path::new(path).join(".git").join("index.lock");
        std::fs::write(&lock, b"").expect("take index.lock");
        lock
    }

    #[test]
    fn a_locked_index_fails_a_merge_undo_and_leaves_refs_and_files_unchanged() {
        let (_dir, path, _before, after, entry) = merged(false);
        edit_later(&path);
        let status_before = git_ok(&path, &["status", "--porcelain"]);
        let lock = lock_index(&path);

        let result = undo_entry(&path, &entry);

        std::fs::remove_file(&lock).expect("release index.lock");
        let err = result.expect_err("the locked index must fail the undo");
        assert!(
            err.contains("index.lock"),
            "the reason must name the lock: {err}"
        );
        assert_eq!(tip(&path, "main"), after);
        assert_eq!(read(&path, "t.txt").as_deref(), Some("t\n"));
        assert_later_edits_kept(&path);
        assert_eq!(git_ok(&path, &["status", "--porcelain"]), status_before);
    }

    #[test]
    fn a_locked_index_fails_a_hard_reset_undo_before_any_file_is_restored() {
        let (_dir, path, _before, after, entry) = hard_reset("b.txt", DIRTY);
        let lock = lock_index(&path);

        let result = undo_entry(&path, &entry);

        std::fs::remove_file(&lock).expect("release index.lock");
        let err = result.expect_err("the locked index must fail the undo");
        assert!(
            err.contains("index.lock"),
            "the reason must name the lock: {err}"
        );
        assert_eq!(tip(&path, "main"), after);
        assert_eq!(read(&path, "a.txt").as_deref(), Some("v1\n"));
        assert_eq!(read(&path, "b.txt"), None);
    }

    #[test]
    fn a_locked_index_fails_a_merge_redo_and_leaves_refs_and_files_unchanged() {
        let (_dir, path, before, _after, entry) = merged(false);
        undo_ok(&path, &entry);
        let lock = lock_index(&path);

        let result = redo_entry(&path, &entry);

        std::fs::remove_file(&lock).expect("release index.lock");
        assert!(result.is_err(), "the locked index must fail the redo");
        assert_eq!(tip(&path, "main"), before);
        assert_eq!(read(&path, "t.txt"), None);
    }
}
