//! Undo, redo and saved discard commands over the per-working-tree journal.

use std::collections::HashSet;
use std::path::Path;

use git2::{Oid, Repository, Sort};
use tauri::{AppHandle, Emitter, Manager};

use super::git::{blocking, validate_discard_id, validate_repo_path};
use crate::models::undo::{
    DiscardOperation, DiscardPreview, DiscardTarget, Refusal, SavedDiscardInfo, StoppedKind,
    UndoOutcome, UndoStackChanged, UndoSummary,
};
use crate::models::RepoState;
use crate::undo::checks::{self, AddedCommit, Direction, Observation, StoppedOperation, Verdict};
use crate::undo::discards::{self, RestoreOutcome};
use crate::undo::{
    apply, observe, settle, JournalEntry, OperationKind, StackEvents, UndoJournal, UndoJournals,
};

const STASH_REF: &str = "refs/stash";

impl StackEvents for AppHandle {
    fn stack_changed(&self, event: UndoStackChanged) {
        let _ = self.emit("undo-stack-changed", event);
    }
}

fn failed(message: String) -> UndoOutcome {
    UndoOutcome::Failed { message }
}

fn open(path: &str) -> Result<Repository, String> {
    validate_repo_path(path)?;
    Repository::open(path).map_err(|e| e.message().to_owned())
}

pub(crate) fn undo_inner(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
) -> UndoOutcome {
    step(journals, events, path, Direction::Undo)
}

pub(crate) fn redo_inner(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
) -> UndoOutcome {
    step(journals, events, path, Direction::Redo)
}

/// Observation, chain and executor all run under the journal lock, so no other
/// undoable operation on this working tree can slip in between (SAD §8).
fn step(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
    direction: Direction,
) -> UndoOutcome {
    if let Err(message) = validate_repo_path(path) {
        return failed(message);
    }
    let (outcome, event) = journals.with(Path::new(path), |journal| {
        let settled = settle(journal, path);
        let (outcome, event) = step_locked(journal, path, direction);
        let event = event.or_else(|| settled.then(|| journal.changed_event(path)));
        (outcome, event)
    });
    if let Some(event) = event {
        events.stack_changed(event);
    }
    outcome
}

fn step_locked(
    journal: &mut UndoJournal,
    path: &str,
    direction: Direction,
) -> (UndoOutcome, Option<UndoStackChanged>) {
    let entry = match direction {
        Direction::Undo => journal.undo_top_mut(),
        Direction::Redo => journal.redo_next_mut(),
    };
    let Some(entry) = entry else {
        let reason = match direction {
            Direction::Undo => Refusal::NothingToUndo,
            Direction::Redo => Refusal::NothingToRedo,
        };
        return (UndoOutcome::Refused { reason }, None);
    };
    let observation = match open(path).and_then(|repo| observe(&repo, path, entry, direction)) {
        Ok(observation) => observation,
        Err(message) => return (failed(message), None),
    };
    if let Verdict::Refused(reason) = checks::check(entry, &observation, direction) {
        return (UndoOutcome::Refused { reason }, None);
    }
    let applied = match direction {
        Direction::Undo => apply::undo_step(path, entry),
        Direction::Redo => apply::redo_step(path, entry),
    };
    if let Err(message) = applied {
        return (failed(message), None);
    }
    let label = entry.label.clone();
    match direction {
        Direction::Undo => journal.step_back(),
        Direction::Redo => journal.step_forward(),
    };
    (
        UndoOutcome::Done { label },
        Some(journal.changed_event(path)),
    )
}

fn stopped_kind(state: RepoState) -> Option<StoppedKind> {
    match state {
        RepoState::Merging => Some(StoppedKind::Merge),
        RepoState::Rebasing => Some(StoppedKind::Rebase),
        RepoState::CherryPicking => Some(StoppedKind::CherryPick),
        RepoState::Reverting => Some(StoppedKind::Revert),
        RepoState::Clean | RepoState::Bisecting => None,
    }
}

fn stopped(repo: &Repository) -> Option<StoppedOperation> {
    let kind = stopped_kind(observe::stopped_operation(repo))?;
    let conflicted = repo.index().is_ok_and(|i| i.has_conflicts());
    Some(StoppedOperation {
        kind,
        paused: kind == StoppedKind::Rebase && !conflicted,
    })
}

/// Reads everything the safety chain needs for `entry`; the chain itself reads nothing.
fn observe(
    repo: &Repository,
    path: &str,
    entry: &JournalEntry,
    direction: Direction,
) -> Result<Observation, String> {
    let undo = direction == Direction::Undo;
    let ref_positions = entry
        .refs
        .iter()
        .filter(|r| r.name != STASH_REF)
        .filter_map(|r| Some((r.name.clone(), observe::ref_position(repo, &r.name)?)))
        .collect();
    let head = entry.head_branch.as_deref().and_then(|b| {
        entry
            .refs
            .iter()
            .find(|r| r.name == format!("refs/heads/{b}"))
    });
    let added_commits = match (undo, head) {
        (true, Some(r)) => match (&r.before, &r.after) {
            (Some(before), Some(after)) => added_commits(repo, short(&r.name), before, after),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    let keep_overlap = match (undo, head) {
        (true, Some(r)) => match (&r.before, &r.after) {
            (Some(before), Some(after)) => observe::uncommitted_overlap(repo, before, after),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    Ok(Observation {
        stopped: stopped(repo),
        ref_positions,
        stashes: observe::stash_commits(repo).into_iter().collect(),
        checked_out: observe::checked_out_branch(repo),
        added_commits,
        reachable_elsewhere: reachable_elsewhere(repo, entry, direction),
        name_taken: name_taken(repo, entry, direction),
        touched_files_changed: touched_files_changed(repo, path, entry, direction)?,
        keep_overlap,
        missing_objects: if undo {
            Vec::new()
        } else {
            missing_objects(repo, entry)
        },
    })
}

fn short(refname: &str) -> &str {
    refname.strip_prefix("refs/heads/").unwrap_or(refname)
}

/// Commits reachable from `after` but not from `before`, newest first.
fn added_commits(repo: &Repository, branch: &str, before: &str, after: &str) -> Vec<AddedCommit> {
    let walk = || -> Result<Vec<String>, git2::Error> {
        let mut walk = repo.revwalk()?;
        walk.set_sorting(Sort::TOPOLOGICAL)?;
        walk.push(Oid::from_str(after)?)?;
        walk.hide(Oid::from_str(before)?)?;
        walk.map(|oid| oid.map(|o| o.to_string())).collect()
    };
    let commits = walk().unwrap_or_default();
    let published: HashSet<String> =
        observe::commits_reachable_from_upstream(repo, branch, &commits)
            .into_iter()
            .collect();
    commits
        .into_iter()
        .map(|sha| AddedCommit {
            published: published.contains(&sha),
            sha,
        })
        .collect()
}

/// Branches the step would delete whose commits stay reachable without them.
fn reachable_elsewhere(
    repo: &Repository,
    entry: &JournalEntry,
    direction: Direction,
) -> HashSet<String> {
    entry
        .refs
        .iter()
        .filter(|r| r.name.starts_with("refs/heads/"))
        .filter(|r| {
            let (now, gone) = match direction {
                Direction::Undo => (&r.after, &r.before),
                Direction::Redo => (&r.before, &r.after),
            };
            let Some(tip) = now.as_deref().filter(|_| gone.is_none()) else {
                return false;
            };
            // Undoing a rename gives the commits their old name back.
            entry.kind == OperationKind::BranchRename
                || observe::reachable_from_other_refs(repo, short(&r.name), tip)
        })
        .map(|r| r.name.clone())
        .collect()
}

/// Refs the step would create that clash with an existing ref as a directory or a
/// file (`a` against `a/b`); an existing ref of the same name is a moved ref instead.
fn name_taken(repo: &Repository, entry: &JournalEntry, direction: Direction) -> Vec<String> {
    let own: HashSet<&str> = entry.refs.iter().map(|r| r.name.as_str()).collect();
    let existing: Vec<String> = repo
        .references()
        .map(|refs| {
            refs.flatten()
                .filter_map(|r| r.name().ok().map(str::to_owned))
                .filter(|n| !own.contains(n.as_str()))
                .collect()
        })
        .unwrap_or_default();
    entry
        .refs
        .iter()
        .filter(|r| r.name != STASH_REF)
        .filter(|r| match direction {
            Direction::Undo => r.before.is_some() && r.after.is_none(),
            Direction::Redo => r.before.is_none() && r.after.is_some(),
        })
        .filter(|r| {
            existing.iter().any(|n| {
                n.starts_with(&format!("{}/", r.name)) || r.name.starts_with(&format!("{n}/"))
            })
        })
        .map(|r| r.name.clone())
        .collect()
}

/// An undone discard or hard reset compares against its saved discard; a redone
/// stash pop against the pre-pop content it would overwrite; anything else
/// against the fingerprints the entry recorded.
fn touched_files_changed(
    repo: &Repository,
    path: &str,
    entry: &JournalEntry,
    direction: Direction,
) -> Result<Vec<String>, String> {
    let undo = direction == Direction::Undo;
    if let Some(id) = entry.saved_discard_id.as_deref().filter(|_| undo) {
        if apply::is_discard(entry.kind) || entry.kind == OperationKind::ResetHard {
            return discards::changed_since_discard(Path::new(path), id);
        }
    }
    if !undo && entry.kind == OperationKind::StashPop {
        return Ok(entry
            .restore_files
            .iter()
            .filter(|f| std::fs::read(Path::new(path).join(&f.path)).ok() != f.content)
            .map(|f| f.path.clone())
            .collect());
    }
    Ok(entry
        .touched_files
        .iter()
        .filter(|f| observe::file_fingerprint(repo, &f.path) != f.oid)
        .map(|f| f.path.clone())
        .collect())
}

/// Objects a redo points refs at that the repository no longer has.
fn missing_objects(repo: &Repository, entry: &JournalEntry) -> Vec<String> {
    entry
        .refs
        .iter()
        .filter_map(|r| r.after.clone())
        .chain(entry.tag_object.clone())
        .chain(entry.stash.as_ref().map(|s| s.commit.clone()))
        .filter(|sha| {
            Oid::from_str(sha)
                .and_then(|oid| repo.find_object(oid, None))
                .is_err()
        })
        .collect()
}

pub(crate) fn undo_summary_inner(
    journals: &UndoJournals,
    path: &str,
) -> Result<UndoSummary, String> {
    validate_repo_path(path)?;
    Ok(journals.with(Path::new(path), |j| j.summary()))
}

pub(crate) fn preview_discard_inner(
    path: &str,
    target: &DiscardTarget,
) -> Result<DiscardPreview, String> {
    validate_repo_path(path)?;
    discards::preview(Path::new(path), target)
}

pub(crate) fn list_saved_discards_inner(path: &str) -> Result<Vec<SavedDiscardInfo>, String> {
    validate_repo_path(path)?;
    discards::list(Path::new(path))
}

pub(crate) fn saved_discard_diff_inner(path: &str, id: &str) -> Result<String, String> {
    validate_repo_path(path)?;
    validate_discard_id(id)?;
    discards::diff(Path::new(path), id)
}

/// Label for a saved discard whose entry is no longer on the stack, e.g. after a restart.
fn discard_label(path: &str, id: &str) -> String {
    let operation = discards::list(Path::new(path))
        .ok()
        .and_then(|all| all.into_iter().find(|d| d.id == id))
        .map(|d| d.operation);
    match operation {
        Some(DiscardOperation::DiscardAll) => "Discard all changes".into(),
        Some(DiscardOperation::DiscardHunk) => "Discard hunk".into(),
        Some(DiscardOperation::DiscardLines) => "Discard lines".into(),
        Some(DiscardOperation::HardReset) => "Hard reset".into(),
        Some(DiscardOperation::ForcedCheckout) => "Forced checkout".into(),
        Some(DiscardOperation::DiscardFile) | None => "Discard".into(),
    }
}

pub(crate) fn restore_saved_discard_inner(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
    id: &str,
) -> UndoOutcome {
    if let Err(message) = validate_repo_path(path).and_then(|()| validate_discard_id(id)) {
        return failed(message);
    }
    let (outcome, event) = journals.with(Path::new(path), |journal| {
        let repo = match open(path) {
            Ok(repo) => repo,
            Err(message) => return (failed(message), None),
        };
        if let Some(stopped) = stopped(&repo) {
            let reason = Refusal::StoppedOperation {
                operation: stopped.kind,
            };
            return (UndoOutcome::Refused { reason }, None);
        }
        let label = journal
            .label_of_discard(id)
            .unwrap_or_else(|| discard_label(path, id));
        match discards::restore(Path::new(path), id) {
            Err(message) => (failed(message), None),
            Ok(RestoreOutcome::Changed(paths)) => (
                UndoOutcome::Refused {
                    reason: Refusal::FilesChanged { paths },
                },
                None,
            ),
            Ok(RestoreOutcome::Restored(_)) => {
                // The files are back; a folder left behind only lingers until it expires.
                let _ = discards::delete(Path::new(path), id);
                let event = journal
                    .remove_by_discard_id(id)
                    .then(|| journal.changed_event(path));
                (UndoOutcome::Done { label }, event)
            }
        }
    });
    if let Some(event) = event {
        events.stack_changed(event);
    }
    outcome
}

pub(crate) fn delete_saved_discard_inner(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
    id: &str,
) -> Result<(), String> {
    validate_repo_path(path)?;
    validate_discard_id(id)?;
    let event = journals.with(Path::new(path), |journal| {
        discards::delete(Path::new(path), id)?;
        Ok::<_, String>(
            journal
                .remove_by_discard_id(id)
                .then(|| journal.changed_event(path)),
        )
    })?;
    if let Some(event) = event {
        events.stack_changed(event);
    }
    Ok(())
}

// --- Tauri commands -------------------------------------------------------

/// `undo` and `redo` report every failure as `Failed`, never as `Err` (ADR-0004).
async fn outcome(work: impl FnOnce() -> UndoOutcome + Send + 'static) -> UndoOutcome {
    blocking(move || Ok(work())).await.unwrap_or_else(failed)
}

#[tauri::command]
pub async fn undo(app: AppHandle, path: String) -> UndoOutcome {
    outcome(move || undo_inner(&app.state::<UndoJournals>(), &app, &path)).await
}

#[tauri::command]
pub async fn redo(app: AppHandle, path: String) -> UndoOutcome {
    outcome(move || redo_inner(&app.state::<UndoJournals>(), &app, &path)).await
}

#[tauri::command]
pub async fn undo_summary(app: AppHandle, path: String) -> Result<UndoSummary, String> {
    blocking(move || undo_summary_inner(&app.state::<UndoJournals>(), &path)).await
}

#[tauri::command]
pub async fn preview_discard(
    path: String,
    target: DiscardTarget,
) -> Result<DiscardPreview, String> {
    blocking(move || preview_discard_inner(&path, &target)).await
}

#[tauri::command]
pub async fn list_saved_discards(path: String) -> Result<Vec<SavedDiscardInfo>, String> {
    blocking(move || list_saved_discards_inner(&path)).await
}

#[tauri::command]
pub async fn saved_discard_diff(path: String, id: String) -> Result<String, String> {
    blocking(move || saved_discard_diff_inner(&path, &id)).await
}

#[tauri::command]
pub async fn restore_saved_discard(app: AppHandle, path: String, id: String) -> UndoOutcome {
    outcome(move || restore_saved_discard_inner(&app.state::<UndoJournals>(), &app, &path, &id))
        .await
}

#[tauri::command]
pub async fn delete_saved_discard(app: AppHandle, path: String, id: String) -> Result<(), String> {
    blocking(move || delete_saved_discard_inner(&app.state::<UndoJournals>(), &app, &path, &id))
        .await
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::time::Duration;

    use tempfile::TempDir;

    use super::*;
    use crate::commands::git::git_path;
    use crate::commands::history::testutil::{commit_file, conflict_repo, git, git_ok, init_repo};
    use crate::models::undo::{DiscardOperation, Refusal, StoppedKind, UndoStackChanged};
    use crate::undo::discards::{record_post_fingerprints, write_saved_discard};
    use crate::undo::{FileFingerprint, JournalEntry, OperationKind, RecordedEvents, RefPosition};

    const MAIN: &str = "refs/heads/main";
    const DIRTY: &[u8] = b"dirty\r\nno trailing newline";
    const DISCARD_ALL: &str = "Discard all changes";

    /// Forward slashes, as the UI hands every path over.
    fn repo() -> (TempDir, String) {
        let (dir, path) = init_repo();
        let path = git_path(Path::new(&path));
        (dir, path)
    }

    fn moved(name: &str, before: Option<&str>, after: Option<&str>) -> RefPosition {
        RefPosition {
            name: name.into(),
            before: before.map(str::to_owned),
            after: after.map(str::to_owned),
        }
    }

    fn tip(path: &str, branch: &str) -> String {
        git_ok(path, &["rev-parse", branch])
    }

    fn resolve(path: &str, refname: &str) -> Option<String> {
        let out = git(path, &["rev-parse", "--verify", "--quiet", refname]);
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }

    fn read(path: &str, name: &str) -> Option<String> {
        std::fs::read_to_string(Path::new(path).join(name)).ok()
    }

    fn bytes(path: &str, name: &str) -> Option<Vec<u8>> {
        std::fs::read(Path::new(path).join(name)).ok()
    }

    fn saved_folder(path: &str, id: &str) -> PathBuf {
        Path::new(path)
            .join(".git")
            .join("yoru-merge")
            .join("discards")
            .join(id)
    }

    fn saved_ids(path: &str) -> Vec<String> {
        list_saved_discards_inner(path)
            .expect("list saved discards")
            .into_iter()
            .map(|d| d.id)
            .collect()
    }

    fn seed(journals: &UndoJournals, path: &str, entry: JournalEntry) {
        journals.with(Path::new(path), |j| j.push(entry));
    }

    fn labels(journals: &UndoJournals, path: &str) -> (Option<String>, Option<String>) {
        journals.with(Path::new(path), |j| {
            (
                j.undo_label().map(str::to_owned),
                j.redo_label().map(str::to_owned),
            )
        })
    }

    fn changed(
        path: &str,
        undo: Option<(&str, OperationKind)>,
        redo: Option<(&str, OperationKind)>,
    ) -> UndoStackChanged {
        UndoStackChanged {
            path: path.into(),
            undo_label: undo.map(|(l, _)| l.to_owned()),
            redo_label: redo.map(|(l, _)| l.to_owned()),
            undo_kind: undo.map(|(_, k)| k),
            redo_kind: redo.map(|(_, k)| k),
        }
    }

    fn done(label: &str) -> UndoOutcome {
        UndoOutcome::Done {
            label: label.into(),
        }
    }

    fn refused(reason: Refusal) -> UndoOutcome {
        UndoOutcome::Refused { reason }
    }

    fn lock_index(path: &str) -> PathBuf {
        let lock = Path::new(path).join(".git").join("index.lock");
        std::fs::write(&lock, b"").expect("take index.lock");
        lock
    }

    /// `main` gained `Add b` on top of `init`.
    fn committed() -> (TempDir, String, String, String, JournalEntry) {
        let (dir, path) = repo();
        let before = tip(&path, "main");
        commit_file(&path, "b.txt", "b\n", "Add b");
        let after = tip(&path, "main");
        let entry = JournalEntry::new(
            OperationKind::Commit,
            "Commit \"Add b\"",
            vec![moved(MAIN, Some(&before), Some(&after))],
        )
        .with_head_branch("main");
        (dir, path, before, after, entry)
    }

    /// `a.txt` edited and `new.txt` created, then both discarded behind a saved discard.
    fn discarded() -> (TempDir, String, String, JournalEntry) {
        let (dir, path) = repo();
        std::fs::write(Path::new(&path).join("a.txt"), "edited\n").expect("edit a.txt");
        std::fs::write(Path::new(&path).join("new.txt"), "new\n").expect("write new.txt");
        let worktree = Path::new(&path);
        let id = write_saved_discard(
            worktree,
            DiscardOperation::DiscardAll,
            &DiscardTarget::Files {
                files: vec!["a.txt".into(), "new.txt".into()],
            },
            chrono::Utc::now(),
        )
        .expect("save the discard");
        git_ok(&path, &["checkout", "--", "a.txt"]);
        std::fs::remove_file(worktree.join("new.txt")).expect("discard new.txt");
        record_post_fingerprints(worktree, &id).expect("post fingerprints");
        let entry = JournalEntry {
            saved_discard_id: Some(id.clone()),
            touched_files: vec![
                FileFingerprint {
                    path: "a.txt".into(),
                    oid: Some(git_ok(&path, &["hash-object", "a.txt"])),
                },
                FileFingerprint {
                    path: "new.txt".into(),
                    oid: None,
                },
            ],
            ..JournalEntry::new(OperationKind::DiscardAll, DISCARD_ALL, Vec::new())
        };
        (dir, path, id, entry)
    }

    /// `main` committed `b.txt`, `DIRTY` was written over `a.txt`, kept as a saved
    /// discard, then `reset --hard HEAD~1` ran.
    fn hard_reset() -> (TempDir, String, String, String, String, JournalEntry) {
        let (dir, path) = repo();
        commit_file(&path, "b.txt", "second\n", "second");
        let before = tip(&path, "main");
        std::fs::write(Path::new(&path).join("a.txt"), DIRTY).expect("dirty a.txt");
        let worktree = Path::new(&path);
        let id = write_saved_discard(
            worktree,
            DiscardOperation::HardReset,
            &DiscardTarget::TrackedChanges,
            chrono::Utc::now(),
        )
        .expect("save the discard");
        git_ok(&path, &["reset", "--hard", "HEAD~1"]);
        let after = tip(&path, "main");
        record_post_fingerprints(worktree, &id).expect("post fingerprints");
        let entry = JournalEntry {
            saved_discard_id: Some(id.clone()),
            ..JournalEntry::new(
                OperationKind::ResetHard,
                "Reset main to abc1234",
                vec![moved(MAIN, Some(&before), Some(&after))],
            )
            .with_head_branch("main")
        };
        (dir, path, before, after, id, entry)
    }

    // --- undo / redo ----------------------------------------------------

    #[test]
    fn undoing_a_commit_moves_main_back_moves_the_entry_to_redo_and_emits_the_labels() {
        let (_dir, path, before, _after, entry) = committed();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(&journals, &path, entry);

        let outcome = undo_inner(&journals, &events, &path);

        assert_eq!(outcome, done("Commit \"Add b\""));
        assert_eq!(tip(&path, "main"), before);
        assert_eq!(read(&path, "b.txt").as_deref(), Some("b\n"));
        assert_eq!(
            labels(&journals, &path),
            (None, Some("Commit \"Add b\"".into()))
        );
        assert_eq!(
            events.all(),
            [changed(
                &path,
                None,
                Some(("Commit \"Add b\"", OperationKind::Commit))
            )]
        );
    }

    #[test]
    fn redoing_the_undone_commit_moves_main_forward_and_emits_the_labels() {
        let (_dir, path, _before, after, entry) = committed();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(&journals, &path, entry);
        assert_eq!(
            undo_inner(&journals, &events, &path),
            done("Commit \"Add b\"")
        );
        events.clear();

        let outcome = redo_inner(&journals, &events, &path);

        assert_eq!(outcome, done("Commit \"Add b\""));
        assert_eq!(tip(&path, "main"), after);
        assert_eq!(
            labels(&journals, &path),
            (Some("Commit \"Add b\"".into()), None)
        );
        assert_eq!(
            events.all(),
            [changed(
                &path,
                Some(("Commit \"Add b\"", OperationKind::Commit)),
                None
            )]
        );
    }

    #[test]
    fn an_empty_undo_side_is_refused_as_nothing_to_undo_without_an_event() {
        let (_dir, path) = repo();
        let head = tip(&path, "main");
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let outcome = undo_inner(&journals, &events, &path);

        assert_eq!(outcome, refused(Refusal::NothingToUndo));
        assert_eq!(tip(&path, "main"), head);
        assert!(events.all().is_empty());
    }

    #[test]
    fn an_empty_redo_side_is_refused_as_nothing_to_redo_without_an_event() {
        let (_dir, path, _before, after, entry) = committed();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(&journals, &path, entry);

        let outcome = redo_inner(&journals, &events, &path);

        assert_eq!(outcome, refused(Refusal::NothingToRedo));
        assert_eq!(tip(&path, "main"), after);
        assert_eq!(
            labels(&journals, &path),
            (Some("Commit \"Add b\"".into()), None)
        );
        assert!(events.all().is_empty());
    }

    #[test]
    fn an_invalid_path_fails_undo_and_redo_instead_of_erroring() {
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        for path in ["", "-C/tmp", "C:/definitely/not/a/repo/here"] {
            assert!(
                matches!(
                    undo_inner(&journals, &events, path),
                    UndoOutcome::Failed { .. }
                ),
                "undo on {path:?}"
            );
            assert!(
                matches!(
                    redo_inner(&journals, &events, path),
                    UndoOutcome::Failed { .. }
                ),
                "redo on {path:?}"
            );
        }
        assert!(events.all().is_empty());
    }

    // AC-06
    #[test]
    fn an_operation_recorded_on_another_repository_is_never_undone_here() {
        let (_dir_a, a, _before, after, entry) = committed();
        let (_dir_b, b) = repo();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(&journals, &a, entry);

        let outcome = undo_inner(&journals, &events, &b);

        assert_eq!(outcome, refused(Refusal::NothingToUndo));
        assert_eq!(tip(&a, "main"), after);
        assert_eq!(
            labels(&journals, &a),
            (Some("Commit \"Add b\"".into()), None)
        );
        assert!(events.all().is_empty());
    }

    // AC-15, AC-17
    #[test]
    fn a_moved_branch_refuses_the_undo_keeps_the_entry_and_leaves_the_repository_untouched() {
        let (_dir, path, _before, _after, entry) = committed();
        commit_file(&path, "c.txt", "c\n", "made in a terminal");
        let moved_tip = tip(&path, "main");
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(&journals, &path, entry);

        let outcome = undo_inner(&journals, &events, &path);

        assert_eq!(
            outcome,
            refused(Refusal::RefMoved {
                refs: vec![MAIN.into()]
            })
        );
        assert_eq!(tip(&path, "main"), moved_tip);
        assert_eq!(
            labels(&journals, &path),
            (Some("Commit \"Add b\"".into()), None)
        );
        assert!(events.all().is_empty());
    }

    // SAD §8 Concurrency: observation happens under the journal lock.
    #[test]
    fn undo_observes_the_repository_only_after_taking_the_journal_lock() {
        let (_dir, path, _before, _after, entry) = committed();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(&journals, &path, entry);
        let (held, wait_held) = mpsc::channel();

        let outcome = std::thread::scope(|s| {
            s.spawn(|| {
                journals.with(Path::new(&path), |_| {
                    held.send(()).expect("signal the lock is held");
                    std::thread::sleep(Duration::from_millis(500));
                    commit_file(&path, "c.txt", "c\n", "recorded meanwhile");
                })
            });
            wait_held.recv().expect("lock taken");
            undo_inner(&journals, &events, &path)
        });

        assert_eq!(
            outcome,
            refused(Refusal::RefMoved {
                refs: vec![MAIN.into()]
            })
        );
    }

    // AC-17
    #[test]
    fn a_failing_executor_returns_failed_and_keeps_the_entry_and_its_saved_discard() {
        let (_dir, path, _before, after, id, entry) = hard_reset();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(&journals, &path, entry);
        let lock = lock_index(&path);

        let outcome = undo_inner(&journals, &events, &path);

        std::fs::remove_file(&lock).expect("release index.lock");
        match outcome {
            UndoOutcome::Failed { message } => assert!(
                message.contains("index.lock"),
                "the reason must name the lock: {message}"
            ),
            other => panic!("expected Failed, got {other:?}"),
        }
        assert_eq!(tip(&path, "main"), after);
        assert_eq!(read(&path, "a.txt").as_deref(), Some("v1\n"));
        assert!(saved_folder(&path, &id).is_dir());
        assert_eq!(
            labels(&journals, &path),
            (Some("Reset main to abc1234".into()), None)
        );
        assert!(events.all().is_empty());
    }

    // AC-07
    #[test]
    fn undoing_a_discard_writes_every_file_back_and_consumes_its_saved_discard() {
        let (_dir, path, id, entry) = discarded();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(&journals, &path, entry);

        let outcome = undo_inner(&journals, &events, &path);

        assert_eq!(outcome, done(DISCARD_ALL));
        assert_eq!(read(&path, "a.txt").as_deref(), Some("edited\n"));
        assert_eq!(read(&path, "new.txt").as_deref(), Some("new\n"));
        assert!(!saved_folder(&path, &id).exists());
        assert!(saved_ids(&path).is_empty());
        assert_eq!(
            events.all(),
            [changed(
                &path,
                None,
                Some((DISCARD_ALL, OperationKind::DiscardAll))
            )]
        );
    }

    // AC-10 through undo
    #[test]
    fn a_discarded_file_changed_since_refuses_the_undo_and_keeps_the_saved_discard() {
        let (_dir, path, id, entry) = discarded();
        std::fs::write(Path::new(&path).join("a.txt"), "later\n").expect("edit again");
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(&journals, &path, entry);

        let outcome = undo_inner(&journals, &events, &path);

        assert_eq!(
            outcome,
            refused(Refusal::FilesChanged {
                paths: vec!["a.txt".into()]
            })
        );
        assert_eq!(read(&path, "a.txt").as_deref(), Some("later\n"));
        assert_eq!(read(&path, "new.txt"), None);
        assert_eq!(saved_ids(&path), [id]);
        assert_eq!(labels(&journals, &path), (Some(DISCARD_ALL.into()), None));
        assert!(events.all().is_empty());
    }

    // AC-05
    #[test]
    fn redoing_a_discard_keeps_a_new_saved_discard_and_links_it_to_the_entry() {
        let (_dir, path, old_id, entry) = discarded();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(&journals, &path, entry);
        assert_eq!(undo_inner(&journals, &events, &path), done(DISCARD_ALL));
        assert!(saved_ids(&path).is_empty(), "the undo consumed {old_id}");
        events.clear();

        let outcome = redo_inner(&journals, &events, &path);

        assert_eq!(outcome, done(DISCARD_ALL));
        assert_eq!(read(&path, "a.txt").as_deref(), Some("v1\n"));
        assert_eq!(read(&path, "new.txt"), None);
        let ids = saved_ids(&path);
        assert_eq!(ids.len(), 1, "one new saved discard: {ids:?}");
        assert_eq!(
            events.all(),
            [changed(
                &path,
                Some((DISCARD_ALL, OperationKind::DiscardAll)),
                None
            )]
        );

        // Undoing again must use the new saved discard.
        assert_eq!(undo_inner(&journals, &events, &path), done(DISCARD_ALL));
        assert_eq!(read(&path, "a.txt").as_deref(), Some("edited\n"));
        assert_eq!(read(&path, "new.txt").as_deref(), Some("new\n"));
        assert!(saved_ids(&path).is_empty());
    }

    // AC-05b
    #[test]
    fn a_file_changed_since_the_undo_refuses_the_discard_redo_and_writes_nothing() {
        let (_dir, path, _id, entry) = discarded();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(&journals, &path, entry);
        assert_eq!(undo_inner(&journals, &events, &path), done(DISCARD_ALL));
        std::fs::write(Path::new(&path).join("a.txt"), "later\n").expect("edit after undo");
        events.clear();

        let outcome = redo_inner(&journals, &events, &path);

        assert_eq!(
            outcome,
            refused(Refusal::FilesChanged {
                paths: vec!["a.txt".into()]
            })
        );
        assert_eq!(read(&path, "a.txt").as_deref(), Some("later\n"));
        assert_eq!(read(&path, "new.txt").as_deref(), Some("new\n"));
        assert!(saved_ids(&path).is_empty());
        assert_eq!(labels(&journals, &path), (None, Some(DISCARD_ALL.into())));
        assert!(events.all().is_empty());
    }

    // AC-02b, AC-07
    #[test]
    fn undoing_a_hard_reset_returns_the_bytes_and_consumes_its_saved_discard() {
        let (_dir, path, before, _after, id, entry) = hard_reset();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(&journals, &path, entry);

        let outcome = undo_inner(&journals, &events, &path);

        assert_eq!(outcome, done("Reset main to abc1234"));
        assert_eq!(tip(&path, "main"), before);
        assert_eq!(bytes(&path, "a.txt").as_deref(), Some(DIRTY));
        assert!(!saved_folder(&path, &id).exists());
        assert!(saved_ids(&path).is_empty());
    }

    // AC-05
    #[test]
    fn redoing_a_hard_reset_keeps_a_new_saved_discard_before_resetting() {
        let (_dir, path, _before, after, old_id, entry) = hard_reset();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(&journals, &path, entry);
        assert_eq!(
            undo_inner(&journals, &events, &path),
            done("Reset main to abc1234")
        );
        assert!(saved_ids(&path).is_empty(), "the undo consumed {old_id}");

        let outcome = redo_inner(&journals, &events, &path);

        assert_eq!(outcome, done("Reset main to abc1234"));
        assert_eq!(tip(&path, "main"), after);
        assert_eq!(read(&path, "a.txt").as_deref(), Some("v1\n"));
        assert_eq!(read(&path, "b.txt"), None);
        let ids = saved_ids(&path);
        assert_eq!(ids.len(), 1, "one new saved discard: {ids:?}");

        assert_eq!(
            undo_inner(&journals, &events, &path),
            done("Reset main to abc1234")
        );
        assert_eq!(bytes(&path, "a.txt").as_deref(), Some(DIRTY));
    }

    // AC-03, AC-03b: a renamed branch's commits stay reachable under the old name.
    #[test]
    fn undoing_a_branch_rename_is_not_refused_as_unique_commits() {
        let (_dir, path) = repo();
        git_ok(&path, &["checkout", "-b", "topic"]);
        commit_file(&path, "t.txt", "t\n", "only on topic");
        git_ok(&path, &["checkout", "main"]);
        let topic_tip = tip(&path, "topic");
        git_ok(&path, &["branch", "-m", "topic", "renamed"]);
        let label = "Rename branch topic to renamed";
        let entry = JournalEntry::new(
            OperationKind::BranchRename,
            label,
            vec![
                moved("refs/heads/topic", Some(&topic_tip), None),
                moved("refs/heads/renamed", None, Some(&topic_tip)),
            ],
        );
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(&journals, &path, entry);

        let outcome = undo_inner(&journals, &events, &path);

        assert_eq!(outcome, done(label));
        assert_eq!(resolve(&path, "refs/heads/topic"), Some(topic_tip));
        assert_eq!(resolve(&path, "refs/heads/renamed"), None);
    }

    // --- summary --------------------------------------------------------

    #[test]
    fn undo_summary_returns_both_labels_and_kinds() {
        let (_dir, path) = repo();
        let journals = UndoJournals::default();
        journals.with(Path::new(&path), |j| {
            j.push(JournalEntry::new(
                OperationKind::Commit,
                "Commit \"init\"",
                Vec::new(),
            ));
            j.push(JournalEntry::new(
                OperationKind::BranchCreate,
                "Create branch x",
                Vec::new(),
            ));
            j.step_back();
        });

        let summary = undo_summary_inner(&journals, &path).expect("summary");

        assert_eq!(
            summary,
            UndoSummary {
                undo_label: Some("Commit \"init\"".into()),
                redo_label: Some("Create branch x".into()),
                undo_kind: Some(OperationKind::Commit),
                redo_kind: Some(OperationKind::BranchCreate),
            }
        );
    }

    #[test]
    fn undo_summary_of_an_empty_stack_is_all_null() {
        let (_dir, path) = repo();

        let summary = undo_summary_inner(&UndoJournals::default(), &path).expect("summary");

        assert_eq!(
            summary,
            UndoSummary {
                undo_label: None,
                redo_label: None,
                undo_kind: None,
                redo_kind: None,
            }
        );
    }

    #[test]
    fn undo_summary_rejects_an_invalid_path() {
        assert!(undo_summary_inner(&UndoJournals::default(), "-C/tmp").is_err());
    }

    // --- restore --------------------------------------------------------

    // AC-11
    #[test]
    fn restoring_a_saved_discard_writes_it_back_removes_it_and_drops_its_entry() {
        let (_dir, path, id, entry) = discarded();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(
            &journals,
            &path,
            JournalEntry::new(OperationKind::Commit, "Commit \"earlier\"", Vec::new()),
        );
        seed(&journals, &path, entry);

        let outcome = restore_saved_discard_inner(&journals, &events, &path, &id);

        assert_eq!(outcome, done(DISCARD_ALL));
        assert_eq!(read(&path, "a.txt").as_deref(), Some("edited\n"));
        assert_eq!(read(&path, "new.txt").as_deref(), Some("new\n"));
        assert!(!saved_folder(&path, &id).exists());
        assert_eq!(
            labels(&journals, &path),
            (Some("Commit \"earlier\"".into()), None)
        );
        assert_eq!(
            events.all(),
            [changed(
                &path,
                Some(("Commit \"earlier\"", OperationKind::Commit)),
                None
            )]
        );
    }

    // AC-10
    #[test]
    fn restoring_over_a_changed_file_is_refused_and_keeps_the_folder_and_the_entry() {
        let (_dir, path, id, entry) = discarded();
        std::fs::write(Path::new(&path).join("a.txt"), "later\n").expect("edit again");
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(&journals, &path, entry);

        let outcome = restore_saved_discard_inner(&journals, &events, &path, &id);

        assert_eq!(
            outcome,
            refused(Refusal::FilesChanged {
                paths: vec!["a.txt".into()]
            })
        );
        assert_eq!(read(&path, "a.txt").as_deref(), Some("later\n"));
        assert_eq!(read(&path, "new.txt"), None);
        assert!(saved_folder(&path, &id).is_dir());
        assert_eq!(labels(&journals, &path), (Some(DISCARD_ALL.into()), None));
        assert!(events.all().is_empty());
    }

    // AC-16
    #[test]
    fn restoring_during_a_stopped_merge_is_refused_and_restores_nothing() {
        let (_dir, path) = conflict_repo();
        let path = git_path(Path::new(&path));
        std::fs::write(Path::new(&path).join("note.txt"), "note\n").expect("write note");
        let worktree = Path::new(&path);
        let id = write_saved_discard(
            worktree,
            DiscardOperation::DiscardFile,
            &DiscardTarget::Files {
                files: vec!["note.txt".into()],
            },
            chrono::Utc::now(),
        )
        .expect("save the discard");
        std::fs::remove_file(worktree.join("note.txt")).expect("discard note");
        record_post_fingerprints(worktree, &id).expect("post fingerprints");
        assert!(!git(&path, &["merge", "feature"]).status.success());
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let outcome = restore_saved_discard_inner(&journals, &events, &path, &id);

        assert_eq!(
            outcome,
            refused(Refusal::StoppedOperation {
                operation: StoppedKind::Merge
            })
        );
        assert_eq!(read(&path, "note.txt"), None);
        assert!(saved_folder(&path, &id).is_dir());
        assert!(events.all().is_empty());
    }

    #[test]
    fn restoring_an_unknown_or_malformed_id_fails() {
        let (_dir, path) = repo();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        for id in ["20261204T101530Z-01", "../../escape", "-rf"] {
            assert!(
                matches!(
                    restore_saved_discard_inner(&journals, &events, &path, id),
                    UndoOutcome::Failed { .. }
                ),
                "restore of {id:?}"
            );
        }
        assert!(events.all().is_empty());
    }

    // --- delete ---------------------------------------------------------

    // AC-13
    #[test]
    fn deleting_a_saved_discard_removes_its_folder_and_drops_its_entry() {
        let (_dir, path, id, entry) = discarded();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        seed(
            &journals,
            &path,
            JournalEntry::new(OperationKind::Commit, "Commit \"earlier\"", Vec::new()),
        );
        seed(&journals, &path, entry);

        delete_saved_discard_inner(&journals, &events, &path, &id).expect("delete");

        assert!(!saved_folder(&path, &id).exists());
        assert!(saved_ids(&path).is_empty());
        assert_eq!(read(&path, "a.txt").as_deref(), Some("v1\n"));
        assert_eq!(
            labels(&journals, &path),
            (Some("Commit \"earlier\"".into()), None)
        );
        assert_eq!(
            events.all(),
            [changed(
                &path,
                Some(("Commit \"earlier\"", OperationKind::Commit)),
                None
            )]
        );
    }

    #[test]
    fn deleting_a_saved_discard_with_no_entry_on_the_stack_emits_nothing() {
        let (_dir, path, id, _entry) = discarded();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        delete_saved_discard_inner(&journals, &events, &path, &id).expect("delete");

        assert!(!saved_folder(&path, &id).exists());
        assert!(events.all().is_empty());
    }

    #[test]
    fn deleting_an_unknown_or_malformed_id_is_an_error() {
        let (_dir, path) = repo();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        for id in ["20261204T101530Z-01", "../../escape"] {
            assert!(
                delete_saved_discard_inner(&journals, &events, &path, id).is_err(),
                "delete of {id:?}"
            );
        }
        assert!(events.all().is_empty());
    }

    // --- pass-through ---------------------------------------------------

    #[test]
    fn preview_list_and_diff_pass_the_store_through() {
        let (_dir, path, id, _entry) = discarded();
        std::fs::write(Path::new(&path).join("a.txt"), "edited\n").expect("edit a.txt");

        let preview = preview_discard_inner(
            &path,
            &DiscardTarget::Files {
                files: vec!["a.txt".into()],
            },
        )
        .expect("preview");
        let list = list_saved_discards_inner(&path).expect("list");
        let diff = saved_discard_diff_inner(&path, &id).expect("diff");

        assert!(preview.not_recoverable.is_empty());
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, id);
        assert_eq!(list[0].operation, DiscardOperation::DiscardAll);
        assert_eq!(list[0].file_count, 2);
        assert!(diff.contains("new.txt"), "diff names new.txt: {diff}");
    }

    #[test]
    fn pass_through_commands_validate_their_arguments() {
        let (_dir, path) = repo();
        let files = DiscardTarget::Files {
            files: vec!["a.txt".into()],
        };

        assert!(preview_discard_inner("-C/tmp", &files).is_err());
        assert!(list_saved_discards_inner("-C/tmp").is_err());
        assert!(saved_discard_diff_inner("-C/tmp", "20261204T101530Z-01").is_err());
        assert!(saved_discard_diff_inner(&path, "../manifest").is_err());
    }
}
