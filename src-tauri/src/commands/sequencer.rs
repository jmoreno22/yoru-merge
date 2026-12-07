//! Continue / skip / abort for the multi-step operations git can pause on.
//!
//! Every step runs with the editors disabled: a `--continue` must never block
//! the app waiting for a `$EDITOR` that will never open.

use std::path::Path;

use git2::Repository;
use tauri::{AppHandle, Manager};

use super::git::{stderr_or, validate_repo_path, GitCmd};
use super::repo_state::read_repo_state;
use crate::models::{RepoState, SequencerResult};
use crate::undo::{observe, StackEvents, UndoJournals};

fn run_step(path: &str, args: &[&str]) -> SequencerResult {
    let output = GitCmd::in_repo(path)
        .env("GIT_EDITOR", "true")
        .env("GIT_SEQUENCE_EDITOR", "true")
        .args(args)
        .output();

    let output = match output {
        Ok(output) => output,
        Err(message) => return SequencerResult::Error { message },
    };
    let success = output.status.success();
    let message = stderr_or(&output, "git command failed");

    let state = read_repo_state(path).ok();
    let in_progress = state
        .as_ref()
        .is_some_and(|info| info.state != RepoState::Clean);
    let files = state.map(|info| info.conflicted_files).unwrap_or_default();

    if in_progress && !files.is_empty() {
        SequencerResult::Conflicts { files }
    } else if success {
        SequencerResult::Completed
    } else {
        SequencerResult::Error { message }
    }
}

/// `continue` / `skip`: a step that completes the operation finalises its pending entry.
pub(crate) fn continue_recorded(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
    args: &[&str],
) -> SequencerResult {
    let (result, event) = journals.with(Path::new(path), |j| {
        let result = run_step(path, args);
        if result != SequencerResult::Completed {
            return (result, None);
        }
        let Ok(repo) = Repository::open(path) else {
            return (result, None);
        };
        // `run_step` also reports a rebase that stopped on the next `edit` as completed.
        if observe::stopped_operation(&repo) != RepoState::Clean {
            return (result, None);
        }
        let Some(entry) = j.undo_top_mut().filter(|e| e.pending) else {
            return (result, None);
        };
        for position in &mut entry.refs {
            position.after = observe::ref_position(&repo, &position.name);
        }
        j.finalise_pending();
        (result, Some(j.changed_event(path)))
    });
    if let Some(event) = event {
        events.stack_changed(event);
    }
    result
}

pub(crate) fn abort_recorded(
    journals: &UndoJournals,
    _events: &impl StackEvents,
    path: &str,
    args: &[&str],
) -> SequencerResult {
    journals.with(Path::new(path), |j| {
        let result = run_step(path, args);
        if result == SequencerResult::Completed {
            j.drop_pending();
        }
        result
    })
}

macro_rules! sequencer_command {
    ($(#[$doc:meta])* $name:ident, $step:ident, $($arg:literal),+) => {
        $(#[$doc])*
        #[tauri::command]
        pub async fn $name(app: AppHandle, path: String) -> Result<SequencerResult, String> {
            validate_repo_path(&path)?;
            tauri::async_runtime::spawn_blocking(move || {
                $step(&app.state::<UndoJournals>(), &app, &path, &[$($arg),+])
            })
            .await
            .map_err(|e| e.to_string())
        }
    };
}

sequencer_command!(
    /// Resume a rebase once the conflicts of the current step are staged.
    rebase_continue,
    continue_recorded,
    "rebase",
    "--continue"
);
sequencer_command!(
    /// Drop the current step and move on to the next one.
    rebase_skip,
    continue_recorded,
    "rebase",
    "--skip"
);
sequencer_command!(
    /// Restore the branch to the state it had before the rebase started.
    rebase_abort,
    abort_recorded,
    "rebase",
    "--abort"
);
sequencer_command!(
    /// Commit the resolved cherry-pick and continue with the remaining commits.
    cherry_pick_continue,
    continue_recorded,
    "cherry-pick",
    "--continue"
);
sequencer_command!(
    /// Drop the conflicting commit and continue with the remaining ones.
    cherry_pick_skip,
    continue_recorded,
    "cherry-pick",
    "--skip"
);
sequencer_command!(cherry_pick_abort, abort_recorded, "cherry-pick", "--abort");
sequencer_command!(revert_continue, continue_recorded, "revert", "--continue");
sequencer_command!(
    /// Drop the conflicting revert and continue with the remaining ones.
    revert_skip,
    continue_recorded,
    "revert",
    "--skip"
);
sequencer_command!(revert_abort, abort_recorded, "revert", "--abort");
sequencer_command!(
    /// A resolved merge is finished by committing what git already staged.
    merge_continue,
    continue_recorded,
    "commit",
    "--no-edit"
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::history::testutil::{
        commit_file, conflict_repo, git, git_ok, init_empty_repo, init_repo, write_file,
    };

    fn resolve(repo: &str, file: &str) {
        write_file(repo, file, "resolved\n");
        git_ok(repo, &["add", "--", file]);
    }

    #[test]
    fn merge_continue_commits_a_resolved_merge() {
        let (_dir, repo) = conflict_repo();
        assert!(!git(&repo, &["merge", "feature"]).status.success());
        resolve(&repo, "file.txt");

        assert_eq!(
            run_step(&repo, &["commit", "--no-edit"]),
            SequencerResult::Completed
        );
        assert_eq!(read_repo_state(&repo).unwrap().state, RepoState::Clean);
    }

    #[test]
    fn continue_with_unresolved_conflicts_reports_them() {
        let (_dir, repo) = conflict_repo();
        assert!(!git(&repo, &["rebase", "feature"]).status.success());

        assert_eq!(
            run_step(&repo, &["rebase", "--continue"]),
            SequencerResult::Conflicts {
                files: vec!["file.txt".to_string()]
            }
        );
    }

    #[test]
    fn rebase_continue_finishes_once_resolved() {
        let (_dir, repo) = conflict_repo();
        assert!(!git(&repo, &["rebase", "feature"]).status.success());
        resolve(&repo, "file.txt");

        assert_eq!(
            run_step(&repo, &["rebase", "--continue"]),
            SequencerResult::Completed
        );
        assert_eq!(read_repo_state(&repo).unwrap().state, RepoState::Clean);
    }

    #[test]
    fn rebase_abort_restores_the_original_head() {
        let (_dir, repo) = conflict_repo();
        let before = git_ok(&repo, &["rev-parse", "HEAD"]);
        assert!(!git(&repo, &["rebase", "feature"]).status.success());

        assert_eq!(
            run_step(&repo, &["rebase", "--abort"]),
            SequencerResult::Completed
        );
        let state = read_repo_state(&repo).unwrap();
        assert_eq!(state.state, RepoState::Clean);
        assert!(state.conflicted_files.is_empty());
        assert_eq!(git_ok(&repo, &["rev-parse", "HEAD"]), before);
    }

    #[test]
    fn rebase_skip_drops_the_conflicting_commit() {
        let (_dir, repo) = conflict_repo();
        assert!(!git(&repo, &["rebase", "feature"]).status.success());

        assert_eq!(
            run_step(&repo, &["rebase", "--skip"]),
            SequencerResult::Completed
        );
        assert_eq!(read_repo_state(&repo).unwrap().state, RepoState::Clean);
        assert_eq!(
            std::fs::read_to_string(std::path::Path::new(&repo).join("file.txt")).unwrap(),
            "feature side\n"
        );
    }

    #[test]
    fn cherry_pick_abort_restores_a_clean_tree() {
        let (_dir, repo) = conflict_repo();
        assert!(!git(&repo, &["cherry-pick", "feature"]).status.success());

        assert_eq!(
            run_step(&repo, &["cherry-pick", "--abort"]),
            SequencerResult::Completed
        );
        assert_eq!(read_repo_state(&repo).unwrap().state, RepoState::Clean);
    }

    #[test]
    fn cherry_pick_skip_drops_the_conflicting_commit() {
        let (_dir, repo) = conflict_repo();
        let before = git_ok(&repo, &["rev-parse", "HEAD"]);
        assert!(!git(&repo, &["cherry-pick", "feature"]).status.success());

        assert_eq!(
            run_step(&repo, &["cherry-pick", "--skip"]),
            SequencerResult::Completed
        );
        let state = read_repo_state(&repo).unwrap();
        assert_eq!(state.state, RepoState::Clean);
        assert_eq!(git_ok(&repo, &["rev-parse", "HEAD"]), before);
    }

    #[test]
    fn revert_skip_drops_the_conflicting_revert() {
        let (_dir, repo) = init_empty_repo();
        commit_file(&repo, "file.txt", "one\n", "one");
        commit_file(&repo, "file.txt", "two\n", "two");
        commit_file(&repo, "file.txt", "three\n", "three");
        let before = git_ok(&repo, &["rev-parse", "HEAD"]);
        assert!(
            !git(&repo, &["revert", "--no-edit", "HEAD~1"])
                .status
                .success(),
            "revert was expected to conflict"
        );

        assert_eq!(
            run_step(&repo, &["revert", "--skip"]),
            SequencerResult::Completed
        );
        assert_eq!(read_repo_state(&repo).unwrap().state, RepoState::Clean);
        assert_eq!(git_ok(&repo, &["rev-parse", "HEAD"]), before);
    }

    #[test]
    fn revert_abort_restores_a_clean_tree() {
        let (_dir, repo) = init_empty_repo();
        commit_file(&repo, "file.txt", "one\n", "one");
        commit_file(&repo, "file.txt", "two\n", "two");
        commit_file(&repo, "file.txt", "three\n", "three");
        // Undoing "two" no longer applies cleanly on top of "three".
        assert!(
            !git(&repo, &["revert", "--no-edit", "HEAD~1"])
                .status
                .success(),
            "revert was expected to conflict"
        );
        assert_eq!(read_repo_state(&repo).unwrap().state, RepoState::Reverting);

        assert_eq!(
            run_step(&repo, &["revert", "--abort"]),
            SequencerResult::Completed
        );
        assert_eq!(read_repo_state(&repo).unwrap().state, RepoState::Clean);
    }

    #[test]
    fn continue_without_an_operation_is_an_error() {
        let (_dir, repo) = init_repo();
        assert!(matches!(
            run_step(&repo, &["rebase", "--continue"]),
            SequencerResult::Error { .. }
        ));
    }

    // ── Recording into the undo journal (T9) ──────────────────────────────────

    use std::path::Path;

    use crate::undo::{JournalEntry, OperationKind, RecordedEvents, RefPosition};

    fn tip(repo: &str) -> String {
        git_ok(repo, &["rev-parse", "main"])
    }

    /// What the recording commands leave behind when `main` stops on conflicts.
    fn stopped(journals: &UndoJournals, repo: &str, kind: OperationKind, label: &str) {
        let before = tip(repo);
        let entry = JournalEntry::stopped(
            kind,
            label,
            vec![RefPosition {
                name: "refs/heads/main".into(),
                before: Some(before),
                after: None,
            }],
        )
        .with_head_branch("main");
        journals.with(Path::new(repo), |j| j.push(entry));
    }

    fn stack(journals: &UndoJournals, repo: &str) -> Vec<String> {
        journals.with(Path::new(repo), |j| j.labels())
    }

    fn top(journals: &UndoJournals, repo: &str) -> JournalEntry {
        journals.with(Path::new(repo), |j| {
            assert_eq!(
                j.len(),
                1,
                "expected exactly one entry, got {:?}",
                j.labels()
            );
            j.undo_top_mut()
                .cloned()
                .expect("an entry on the undo half")
        })
    }

    fn assert_finalised(
        journals: &UndoJournals,
        events: &RecordedEvents,
        repo: &str,
        before: &str,
        label: &str,
    ) {
        let entry = top(journals, repo);
        assert!(
            !entry.pending,
            "a completed operation must be undoable: {entry:?}"
        );
        assert_eq!(entry.label, label);
        assert_eq!(
            entry.refs,
            vec![RefPosition {
                name: "refs/heads/main".into(),
                before: Some(before.into()),
                after: Some(tip(repo)),
            }]
        );
        assert_eq!(entry.head_branch.as_deref(), Some("main"));
        let all = events.all();
        assert_eq!(all.len(), 1, "expected one undo-stack-changed, got {all:?}");
        assert_eq!(all[0].path, repo);
        assert_eq!(all[0].undo_label.as_deref(), Some(label));
        assert_eq!(all[0].undo_kind, Some(entry.kind));
    }

    #[test]
    fn merge_continue_to_completion_finalises_the_pending_entry_and_emits() {
        let (_dir, repo) = conflict_repo();
        let before = tip(&repo);
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        stopped(
            &journals,
            &repo,
            OperationKind::Merge,
            "Merge feature into main",
        );
        assert!(!git(&repo, &["merge", "feature"]).status.success());
        resolve(&repo, "file.txt");

        let result = continue_recorded(&journals, &events, &repo, &["commit", "--no-edit"]);

        assert_eq!(result, SequencerResult::Completed);
        assert_finalised(
            &journals,
            &events,
            &repo,
            &before,
            "Merge feature into main",
        );
    }

    #[test]
    fn rebase_continue_to_completion_finalises_the_pending_entry_and_emits() {
        let (_dir, repo) = conflict_repo();
        let before = tip(&repo);
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        stopped(&journals, &repo, OperationKind::Rebase, "Rebase main");
        assert!(!git(&repo, &["rebase", "feature"]).status.success());
        resolve(&repo, "file.txt");

        let result = continue_recorded(&journals, &events, &repo, &["rebase", "--continue"]);

        assert_eq!(result, SequencerResult::Completed);
        assert_ne!(tip(&repo), before);
        assert_finalised(&journals, &events, &repo, &before, "Rebase main");
    }

    #[test]
    fn cherry_pick_continue_to_completion_finalises_the_pending_entry_and_emits() {
        let (_dir, repo) = conflict_repo();
        let before = tip(&repo);
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        stopped(
            &journals,
            &repo,
            OperationKind::CherryPick,
            "Cherry-pick abc1234",
        );
        assert!(!git(&repo, &["cherry-pick", "feature"]).status.success());
        resolve(&repo, "file.txt");

        let result = continue_recorded(&journals, &events, &repo, &["cherry-pick", "--continue"]);

        assert_eq!(result, SequencerResult::Completed);
        assert_finalised(&journals, &events, &repo, &before, "Cherry-pick abc1234");
    }

    #[test]
    fn revert_continue_to_completion_finalises_the_pending_entry_and_emits() {
        let (_dir, repo) = init_empty_repo();
        commit_file(&repo, "file.txt", "one\n", "one");
        commit_file(&repo, "file.txt", "two\n", "two");
        commit_file(&repo, "file.txt", "three\n", "three");
        let before = tip(&repo);
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        stopped(&journals, &repo, OperationKind::Revert, "Revert abc1234");
        assert!(!git(&repo, &["revert", "--no-edit", "HEAD~1"])
            .status
            .success());
        resolve(&repo, "file.txt");

        let result = continue_recorded(&journals, &events, &repo, &["revert", "--continue"]);

        assert_eq!(result, SequencerResult::Completed);
        assert_finalised(&journals, &events, &repo, &before, "Revert abc1234");
    }

    #[test]
    fn a_skip_that_completes_the_rebase_finalises_the_pending_entry_and_emits() {
        let (_dir, repo) = conflict_repo();
        let before = tip(&repo);
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        stopped(&journals, &repo, OperationKind::Rebase, "Rebase main");
        assert!(!git(&repo, &["rebase", "feature"]).status.success());

        let result = continue_recorded(&journals, &events, &repo, &["rebase", "--skip"]);

        assert_eq!(result, SequencerResult::Completed);
        assert_eq!(tip(&repo), git_ok(&repo, &["rev-parse", "feature"]));
        assert_finalised(&journals, &events, &repo, &before, "Rebase main");
    }

    #[test]
    fn a_continue_that_stops_again_keeps_the_entry_pending_and_emits_nothing() {
        let (_dir, repo) = conflict_repo();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        stopped(&journals, &repo, OperationKind::Rebase, "Rebase main");
        assert!(!git(&repo, &["rebase", "feature"]).status.success());

        let result = continue_recorded(&journals, &events, &repo, &["rebase", "--continue"]);

        assert!(
            matches!(result, SequencerResult::Conflicts { .. }),
            "{result:?}"
        );
        assert!(top(&journals, &repo).pending);
        assert!(
            events.all().is_empty(),
            "no event while stopped: {:?}",
            events.all()
        );
    }

    #[test]
    fn a_failed_continue_records_nothing() {
        let (_dir, repo) = init_repo();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = continue_recorded(&journals, &events, &repo, &["rebase", "--continue"]);

        assert!(
            matches!(result, SequencerResult::Error { .. }),
            "{result:?}"
        );
        assert_eq!(stack(&journals, &repo), Vec::<String>::new());
        assert!(events.all().is_empty());
    }

    #[test]
    fn abort_drops_the_pending_entry_without_an_event() {
        for (kind, label, start, abort) in [
            (
                OperationKind::Rebase,
                "Rebase main",
                ["rebase", "feature"],
                ["rebase", "--abort"],
            ),
            (
                OperationKind::CherryPick,
                "Cherry-pick abc1234",
                ["cherry-pick", "feature"],
                ["cherry-pick", "--abort"],
            ),
            (
                OperationKind::Revert,
                "Revert abc1234",
                ["revert", "--no-edit"],
                ["revert", "--abort"],
            ),
        ] {
            let (_dir, repo) = conflict_repo();
            let before = tip(&repo);
            let journals = UndoJournals::default();
            let events = RecordedEvents::default();
            stopped(&journals, &repo, kind, label);
            let started = if kind == OperationKind::Revert {
                // Reverting `feature`'s commit onto main conflicts on file.txt.
                git(&repo, &[start[0], start[1], "feature"])
            } else {
                git(&repo, &start)
            };
            assert!(!started.status.success(), "{label} was expected to stop");

            let result = abort_recorded(&journals, &events, &repo, &abort);

            assert_eq!(result, SequencerResult::Completed, "{label}");
            assert_eq!(tip(&repo), before);
            assert_eq!(stack(&journals, &repo), Vec::<String>::new(), "{label}");
            assert!(
                events.all().is_empty(),
                "abort emits nothing: {:?}",
                events.all()
            );
        }
    }
}
