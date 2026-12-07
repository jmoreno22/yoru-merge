//! Stash operations.

use std::path::Path;

use git2::{ObjectType, Oid};
use tauri::{AppHandle, Manager};

use super::git::{
    blocking, validate_message, validate_pathspec, validate_ref, validate_repo_path, GitCmd,
    NO_EXT_DIFF, NO_TEXTCONV,
};
use crate::models::StashEntry;
use crate::undo::{
    recorded, FileContent, FileFingerprint, JournalEntry, OperationKind, RefPosition, StackEvents,
    UndoJournals,
};

fn stash_ref(index: u32) -> String {
    format!("stash@{{{index}}}")
}

fn stash_save_inner(
    path: &str,
    message: Option<&str>,
    include_untracked: bool,
    keep_index: bool,
    paths: &[String],
) -> Result<(), String> {
    validate_repo_path(path)?;
    paths.iter().try_for_each(|p| validate_pathspec(p))?;

    let mut cmd = GitCmd::in_repo(path).args(["stash", "push"]);
    if include_untracked {
        cmd = cmd.arg("--include-untracked");
    }
    if keep_index {
        cmd = cmd.arg("--keep-index");
    }
    if let Some(msg) = message.map(str::trim).filter(|m| !m.is_empty()) {
        validate_message(msg)?;
        cmd = cmd.arg("-m").arg(msg);
    }
    if !paths.is_empty() {
        cmd = cmd.arg("--").args(paths);
    }

    cmd.run().map(|_| ())
}

fn stash_list_inner(path: &str) -> Result<Vec<StashEntry>, String> {
    validate_repo_path(path)?;

    // NUL separators: a stash message is free text and routinely contains the
    // `|` this used to split on.
    let out = GitCmd::in_repo(path)
        .args(["stash", "list", "--format=%gd%x00%s%x00%cI"])
        .output()?;
    if !out.status.success() {
        return Ok(vec![]);
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut entries = Vec::new();
    for line in stdout.lines() {
        let fields: Vec<&str> = line.split('\u{0}').collect();
        if fields.len() < 3 {
            continue;
        }
        let selector = fields[0].trim();
        let index = selector
            .strip_prefix("stash@{")
            .and_then(|s| s.strip_suffix('}'))
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);

        entries.push(StashEntry {
            index,
            message: fields[1].to_string(),
            sha: selector.to_string(),
            date: fields[2].trim().to_string(),
        });
    }
    Ok(entries)
}

fn stash_apply_inner(path: &str, index: u32, pop: bool) -> Result<(), String> {
    validate_repo_path(path)?;
    let subcommand = if pop { "pop" } else { "apply" };
    GitCmd::in_repo(path)
        .args(["stash", subcommand, &stash_ref(index)])
        .run()
        .map(|_| ())
}

fn stash_drop_inner(path: &str, index: u32) -> Result<(), String> {
    validate_repo_path(path)?;
    GitCmd::in_repo(path)
        .args(["stash", "drop", &stash_ref(index)])
        .run()
        .map(|_| ())
}

fn stash_show_inner(path: &str, index: u32) -> Result<String, String> {
    validate_repo_path(path)?;
    GitCmd::in_repo(path)
        .args([
            "stash",
            "show",
            NO_EXT_DIFF,
            NO_TEXTCONV,
            "--patch",
            "--no-color",
            "--include-untracked",
            &stash_ref(index),
        ])
        .run()
}

fn stash_branch_inner(path: &str, index: u32, branch_name: &str) -> Result<(), String> {
    validate_repo_path(path)?;
    validate_ref(branch_name)?;
    GitCmd::in_repo(path)
        .args(["stash", "branch", branch_name, &stash_ref(index)])
        .run()
        .map(|_| ())
}

/// The stash's commit and its subject as `stash list` shows it.
fn stash_identity(path: &str, index: u32) -> Result<(String, String), String> {
    let at = stash_ref(index);
    let commit = GitCmd::in_repo(path)
        .args(["rev-parse", "--verify", &at])
        .run()?
        .trim()
        .to_owned();
    let message = GitCmd::in_repo(path)
        .args(["log", "-1", "--format=%s", &at])
        .run()?
        .trim()
        .to_owned();
    Ok((commit, message))
}

fn stash_entry(kind: OperationKind, verb: &str, commit: &str, message: &str) -> JournalEntry {
    JournalEntry::new(
        kind,
        &format!("{verb} stash \"{message}\""),
        vec![RefPosition {
            name: "refs/stash".into(),
            before: Some(commit.to_owned()),
            after: None,
        }],
    )
    .with_stash(commit, message)
}

pub(crate) fn stash_drop_recorded(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
    index: u32,
) -> Result<(), String> {
    validate_repo_path(path)?;
    recorded(journals, events, path, || {
        let dropped = stash_identity(path, index)
            .and_then(|identity| stash_drop_inner(path, index).map(|()| identity));
        match dropped {
            Ok((commit, message)) => {
                let entry = stash_entry(OperationKind::StashDrop, "Drop", &commit, &message);
                (Ok(()), Some(entry))
            }
            Err(message) => (Err(message), None),
        }
    })
}

/// Paths a stash would write, untracked ones included.
fn stash_paths(path: &str, index: u32) -> Result<Vec<String>, String> {
    let listed = GitCmd::in_repo(path)
        .args([
            "stash",
            "show",
            "--name-only",
            "-z",
            "--include-untracked",
            &stash_ref(index),
        ])
        .run()?;
    Ok(listed
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Paths staged as new files right now.
pub(crate) fn staged_additions(path: &str) -> Result<Vec<String>, String> {
    let listed = GitCmd::in_repo(path)
        .args([
            "diff",
            "--cached",
            "--name-only",
            "-z",
            "--no-renames",
            "--diff-filter=A",
        ])
        .run()?;
    Ok(listed
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Only `pop = true` is recorded; a plain apply keeps the stash and changes nothing to undo.
pub(crate) fn stash_apply_recorded(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
    index: u32,
    pop: bool,
) -> Result<(), String> {
    if !pop {
        return stash_apply_inner(path, index, false);
    }
    validate_repo_path(path)?;
    recorded(journals, events, path, || {
        match pop_and_entry(path, index) {
            Ok(entry) => (Ok(()), Some(entry)),
            Err(message) => (Err(message), None),
        }
    })
}

fn pop_and_entry(path: &str, index: u32) -> Result<JournalEntry, String> {
    let (commit, message) = stash_identity(path, index)?;
    let paths = stash_paths(path, index)?;
    let worktree = Path::new(path);
    let before: Vec<FileContent> = paths
        .iter()
        .map(|p| FileContent {
            path: p.clone(),
            content: std::fs::read(worktree.join(p)).ok(),
        })
        .collect();
    let staged_before = staged_additions(path)?;
    // A pop stopped on conflicts fails here, so it is never recorded.
    stash_apply_inner(path, index, true)?;
    // The pop already ran; failing now would leave it unrecorded.
    let index_added = staged_additions(path)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| !staged_before.contains(p))
        .collect();
    let after = paths
        .into_iter()
        .map(|p| FileFingerprint {
            oid: Oid::hash_file(ObjectType::Blob, worktree.join(&p))
                .ok()
                .map(|oid| oid.to_string()),
            path: p,
        })
        .collect();
    let mut entry =
        stash_entry(OperationKind::StashPop, "Pop", &commit, &message).with_restore_files(before);
    entry.touched_files = after;
    entry.index_added = index_added;
    Ok(entry)
}

// ── Tauri commands ────────────────────────────────────────────────────────────

/// Stash the work tree, optionally limited to `paths`.
#[tauri::command]
pub async fn stash_save(
    path: String,
    message: Option<String>,
    include_untracked: bool,
    keep_index: bool,
    paths: Vec<String>,
) -> Result<(), String> {
    blocking(move || {
        stash_save_inner(
            &path,
            message.as_deref(),
            include_untracked,
            keep_index,
            &paths,
        )
    })
    .await
}

/// Every stash entry, newest first.
#[tauri::command]
pub async fn stash_list(path: String) -> Result<Vec<StashEntry>, String> {
    blocking(move || stash_list_inner(&path)).await
}

/// Apply (or pop) the stash at `index`.
#[tauri::command]
pub async fn stash_apply(
    app: AppHandle,
    path: String,
    index: u32,
    pop: bool,
) -> Result<(), String> {
    blocking(move || stash_apply_recorded(&app.state::<UndoJournals>(), &app, &path, index, pop))
        .await
}

/// Delete the stash at `index` without applying it.
#[tauri::command]
pub async fn stash_drop(app: AppHandle, path: String, index: u32) -> Result<(), String> {
    blocking(move || stash_drop_recorded(&app.state::<UndoJournals>(), &app, &path, index)).await
}

/// Full diff of the stash at `index`.
#[tauri::command]
pub async fn stash_show(path: String, index: u32) -> Result<String, String> {
    blocking(move || stash_show_inner(&path, index)).await
}

/// Create `branch_name` from the stash at `index` and apply it there.
#[tauri::command]
pub async fn stash_branch(path: String, index: u32, branch_name: String) -> Result<(), String> {
    blocking(move || stash_branch_inner(&path, index, &branch_name)).await
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::git::test_support::{git_ok, init_repo, write_file};
    use std::path::Path;

    #[test]
    fn save_then_list_keeps_a_message_containing_a_pipe() {
        let (_dir, path) = init_repo();
        write_file(&path, "a.txt", "modified\n");

        stash_save_inner(&path, Some("wip | señal ñ"), false, false, &[]).unwrap();

        let stashes = stash_list_inner(&path).unwrap();
        assert_eq!(stashes.len(), 1);
        assert!(
            stashes[0].message.contains("wip | señal ñ"),
            "got: {}",
            stashes[0].message
        );
        assert_eq!(stashes[0].index, 0);
        assert_eq!(stashes[0].sha, "stash@{0}");
        assert!(stashes[0].date.contains('T'), "date must be ISO 8601");
    }

    #[test]
    fn apply_restores_the_changes_and_keeps_the_entry() {
        let (_dir, path) = init_repo();
        write_file(&path, "a.txt", "modified\n");
        stash_save_inner(&path, Some("apply"), false, false, &[]).unwrap();

        assert_eq!(
            std::fs::read_to_string(Path::new(&path).join("a.txt")).unwrap(),
            "v1\n"
        );

        stash_apply_inner(&path, 0, false).unwrap();

        assert_eq!(
            std::fs::read_to_string(Path::new(&path).join("a.txt")).unwrap(),
            "modified\n"
        );
        assert_eq!(stash_list_inner(&path).unwrap().len(), 1);
    }

    #[test]
    fn pop_and_drop_remove_the_entry() {
        let (_dir, path) = init_repo();

        write_file(&path, "a.txt", "one\n");
        stash_save_inner(&path, None, false, false, &[]).unwrap();
        stash_apply_inner(&path, 0, true).unwrap();
        assert!(stash_list_inner(&path).unwrap().is_empty());

        write_file(&path, "a.txt", "two\n");
        stash_save_inner(&path, None, false, false, &[]).unwrap();
        stash_drop_inner(&path, 0).unwrap();
        assert!(stash_list_inner(&path).unwrap().is_empty());
    }

    #[test]
    fn untracked_files_are_only_stashed_when_asked() {
        let (_dir, path) = init_repo();
        write_file(&path, "a.txt", "dirty\n");
        write_file(&path, "new.txt", "untracked\n");

        stash_save_inner(&path, None, false, false, &[]).unwrap();
        assert!(Path::new(&path).join("new.txt").exists());
        stash_apply_inner(&path, 0, true).unwrap();

        stash_save_inner(&path, None, true, false, &[]).unwrap();
        assert!(!Path::new(&path).join("new.txt").exists());
    }

    #[test]
    fn keep_index_leaves_the_staged_change_in_place() {
        let (_dir, path) = init_repo();
        write_file(&path, "a.txt", "staged\n");
        git_ok(&path, &["add", "a.txt"]);
        write_file(&path, "b.txt", "unstaged\n");
        git_ok(&path, &["add", "b.txt"]);
        write_file(&path, "b.txt", "unstaged edit\n");

        stash_save_inner(&path, None, false, true, &[]).unwrap();

        assert_eq!(
            std::fs::read_to_string(Path::new(&path).join("a.txt")).unwrap(),
            "staged\n"
        );
    }

    #[test]
    fn only_the_listed_paths_are_stashed() {
        let (_dir, path) = init_repo();
        write_file(&path, "señal ñ.txt", "tracked\n");
        git_ok(&path, &["add", "."]);
        git_ok(&path, &["commit", "-m", "add"]);

        write_file(&path, "a.txt", "changed a\n");
        write_file(&path, "señal ñ.txt", "changed ñ\n");

        stash_save_inner(&path, None, false, false, &["señal ñ.txt".to_string()]).unwrap();

        assert_eq!(
            std::fs::read_to_string(Path::new(&path).join("a.txt")).unwrap(),
            "changed a\n"
        );
        assert_eq!(
            std::fs::read_to_string(Path::new(&path).join("señal ñ.txt")).unwrap(),
            "tracked\n"
        );
    }

    #[test]
    fn show_returns_the_stashed_patch() {
        let (_dir, path) = init_repo();
        write_file(&path, "a.txt", "stashed change\n");
        stash_save_inner(&path, Some("show me"), false, false, &[]).unwrap();

        let diff = stash_show_inner(&path, 0).unwrap();
        assert!(diff.contains("a.txt"), "got: {diff}");
        assert!(diff.contains("+stashed change"), "got: {diff}");
    }

    #[test]
    fn branch_moves_the_stash_onto_a_new_branch() {
        let (_dir, path) = init_repo();
        write_file(&path, "a.txt", "for the branch\n");
        stash_save_inner(&path, Some("branch me"), false, false, &[]).unwrap();

        stash_branch_inner(&path, 0, "feature/desde-stash").unwrap();

        assert_eq!(
            git_ok(&path, &["branch", "--show-current"]),
            "feature/desde-stash"
        );
        assert_eq!(
            std::fs::read_to_string(Path::new(&path).join("a.txt")).unwrap(),
            "for the branch\n"
        );
        assert!(stash_list_inner(&path).unwrap().is_empty());
    }

    #[test]
    fn invalid_input_is_rejected() {
        let (_dir, path) = init_repo();
        assert!(stash_save_inner("", None, false, false, &[]).is_err());
        assert!(stash_branch_inner(&path, 0, "--exec=calc").is_err());
        assert!(stash_save_inner(&path, None, false, false, &["../escape".to_string()]).is_err());
    }
}

#[cfg(test)]
mod recording_tests {
    use std::path::Path;

    use super::*;
    use crate::commands::git::test_support::{git_ok, init_repo, write_file};
    use crate::undo::{
        FileContent, FileFingerprint, JournalEntry, OperationKind, RecordedEvents, RefPosition,
        StashRecord,
    };

    fn only_entry(journals: &UndoJournals, path: &str) -> JournalEntry {
        assert_eq!(journals.with(Path::new(path), |j| j.len()), 1);
        journals
            .with(Path::new(path), |j| j.undo_top_mut().cloned())
            .expect("the entry is on the undo half")
    }

    fn assert_nothing_recorded(journals: &UndoJournals, events: &RecordedEvents, path: &str) {
        assert_eq!(journals.with(Path::new(path), |j| j.len()), 0);
        assert!(events.all().is_empty(), "{:?}", events.all());
    }

    /// `(commit, subject)` of the stash at `index`; the subject is what the stash list shows.
    fn stash_at(path: &str, index: u32) -> (String, String) {
        let at = format!("stash@{{{index}}}");
        (
            git_ok(path, &["rev-parse", &at]),
            git_ok(path, &["log", "-1", "--format=%s", &at]),
        )
    }

    fn stashed_pair(path: &str) {
        write_file(path, "a.txt", "first\n");
        stash_save_inner(path, Some("first"), false, false, &[]).unwrap();
        write_file(path, "a.txt", "second\n");
        stash_save_inner(path, Some("second"), false, false, &[]).unwrap();
    }

    // AC-04
    #[test]
    fn dropping_a_stash_records_its_commit_and_message() {
        let (_dir, path) = init_repo();
        stashed_pair(&path);
        let (commit, message) = stash_at(&path, 0);
        let (journals, events) = (UndoJournals::default(), RecordedEvents::default());

        stash_drop_recorded(&journals, &events, &path, 0).unwrap();

        let entry = only_entry(&journals, &path);
        assert_eq!(entry.kind, OperationKind::StashDrop);
        assert_eq!(entry.label, format!("Drop stash \"{message}\""));
        assert_eq!(
            entry.refs,
            [RefPosition {
                name: "refs/stash".into(),
                before: Some(commit.clone()),
                after: None,
            }]
        );
        assert_eq!(entry.stash, Some(StashRecord { commit, message }));
        let all = events.all();
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].undo_kind, Some(OperationKind::StashDrop));
    }

    #[test]
    fn dropping_a_stash_below_the_top_records_that_stash_not_the_newest() {
        let (_dir, path) = init_repo();
        stashed_pair(&path);
        let (commit, message) = stash_at(&path, 1);
        let (journals, events) = (UndoJournals::default(), RecordedEvents::default());

        stash_drop_recorded(&journals, &events, &path, 1).unwrap();

        let entry = only_entry(&journals, &path);
        assert_eq!(entry.stash, Some(StashRecord { commit, message }));
    }

    #[test]
    fn a_failed_stash_drop_records_nothing() {
        let (_dir, path) = init_repo();
        let (journals, events) = (UndoJournals::default(), RecordedEvents::default());

        let result = stash_drop_recorded(&journals, &events, &path, 3);

        assert!(result.is_err());
        assert_nothing_recorded(&journals, &events, &path);
    }

    // AC-04
    #[test]
    fn a_clean_pop_records_the_stash_the_pre_pop_content_and_the_post_pop_fingerprints() {
        let (_dir, path) = init_repo();
        write_file(&path, "a.txt", "a stashed\n");
        write_file(&path, "new.txt", "n\n");
        git_ok(
            &path,
            &["stash", "push", "--include-untracked", "-m", "wip"],
        );
        let (commit, message) = stash_at(&path, 0);
        let (journals, events) = (UndoJournals::default(), RecordedEvents::default());

        stash_apply_recorded(&journals, &events, &path, 0, true).unwrap();

        let mut entry = only_entry(&journals, &path);
        assert_eq!(entry.kind, OperationKind::StashPop);
        assert_eq!(entry.label, format!("Pop stash \"{message}\""));
        assert_eq!(
            entry.refs,
            [RefPosition {
                name: "refs/stash".into(),
                before: Some(commit.clone()),
                after: None,
            }]
        );
        assert_eq!(entry.stash, Some(StashRecord { commit, message }));
        entry.restore_files.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(
            entry.restore_files,
            [
                FileContent {
                    path: "a.txt".into(),
                    content: Some(b"v1\n".to_vec()),
                },
                FileContent {
                    path: "new.txt".into(),
                    content: None,
                },
            ]
        );
        entry.touched_files.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(
            entry.touched_files,
            [
                FileFingerprint {
                    path: "a.txt".into(),
                    oid: Some(git_ok(&path, &["hash-object", "a.txt"])),
                },
                FileFingerprint {
                    path: "new.txt".into(),
                    oid: Some(git_ok(&path, &["hash-object", "new.txt"])),
                },
            ]
        );
        let all = events.all();
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].undo_kind, Some(OperationKind::StashPop));
    }

    #[test]
    fn a_pop_stopped_on_conflicts_records_nothing_and_keeps_the_stash() {
        let (_dir, path) = init_repo();
        write_file(&path, "a.txt", "stashed\n");
        git_ok(&path, &["stash", "push", "-m", "wip"]);
        write_file(&path, "a.txt", "committed meanwhile\n");
        git_ok(&path, &["commit", "-am", "diverge"]);
        let (journals, events) = (UndoJournals::default(), RecordedEvents::default());

        let _ = stash_apply_recorded(&journals, &events, &path, 0, true);

        assert!(
            git_ok(&path, &["diff", "--name-only", "--diff-filter=U"]).contains("a.txt"),
            "the pop must have stopped on a conflict"
        );
        assert_eq!(git_ok(&path, &["stash", "list"]).lines().count(), 1);
        assert_nothing_recorded(&journals, &events, &path);
    }

    #[test]
    fn a_failed_pop_records_nothing() {
        let (_dir, path) = init_repo();
        let (journals, events) = (UndoJournals::default(), RecordedEvents::default());

        let result = stash_apply_recorded(&journals, &events, &path, 0, true);

        assert!(result.is_err());
        assert_nothing_recorded(&journals, &events, &path);
    }

    #[test]
    fn a_plain_apply_records_nothing() {
        let (_dir, path) = init_repo();
        write_file(&path, "a.txt", "stashed\n");
        stash_save_inner(&path, Some("keep"), false, false, &[]).unwrap();
        let (journals, events) = (UndoJournals::default(), RecordedEvents::default());

        stash_apply_recorded(&journals, &events, &path, 0, false).unwrap();

        assert_eq!(git_ok(&path, &["stash", "list"]).lines().count(), 1);
        assert_nothing_recorded(&journals, &events, &path);
    }
}
