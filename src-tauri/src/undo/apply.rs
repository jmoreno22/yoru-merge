//! Executors that put a repository back (undo) or forward again (redo) from a
//! journal entry, one rule per operation kind (ADR-0002 rules table).
//!
//! A ref that is not checked out only moves through `update-ref` with its
//! expected old value, so a ref something else moved makes the step fail
//! instead of being overwritten.

use std::path::Path;

use super::entry::{FileContent, JournalEntry, OperationKind, RefPosition};
use crate::commands::git::{
    validate_message, validate_pathspec, validate_ref, validate_remote_name, validate_repo_path,
    validate_sha, GitCmd,
};

/// Reverses `entry`. On `Err` the repository is as it was before the call.
pub fn undo_entry(repo_path: &str, entry: &JournalEntry) -> Result<(), String> {
    validate_repo_path(repo_path)?;
    match entry.kind {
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
        OperationKind::BranchCreate => create_ref(repo_path, one_ref(entry)?),
        OperationKind::BranchDelete => delete_ref(repo_path, one_ref(entry)?, false),
        OperationKind::BranchRename => rename_branch(repo_path, one_pair(entry)?, false),
        OperationKind::TagDelete => delete_tag(repo_path, entry),
        OperationKind::StashDrop => drop_stash(repo_path, stash_commit(entry)?),
        OperationKind::StashPop => pop_stash(repo_path, stash_commit(entry)?),
        kind => Err(unsupported(kind)),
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
        validate_pathspec(&file.path)?;
        if Path::new(&file.path).has_root() || Path::new(&file.path).is_absolute() {
            return Err(format!("file path must be relative: {}", file.path));
        }
    }
    let post_pop: Vec<FileContent> = entry
        .restore_files
        .iter()
        .map(|f| FileContent {
            path: f.path.clone(),
            content: std::fs::read(Path::new(repo).join(&f.path)).ok(),
        })
        .collect();
    store_stash(repo, entry)?;
    for (i, file) in entry.restore_files.iter().enumerate() {
        if let Err(e) = write_file(repo, file) {
            // The failing file may not have been touched, so its own rewrite is best effort.
            let _ = write_file(repo, &post_pop[i]);
            let restored = post_pop[..i].iter().try_for_each(|f| write_file(repo, f));
            let dropped = drop_stash(repo, commit);
            return match restored.and(dropped) {
                Ok(()) => Err(e),
                Err(rollback) => Err(format!("{e}; rolling back failed: {rollback}")),
            };
        }
    }
    Ok(())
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
}
