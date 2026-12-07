//! Staging, committing, discarding and per-file work-tree flags.

use super::advanced::BranchTip;
use super::git::{blocking, validate_message, validate_pathspec, validate_repo_path, GitCmd};
use crate::models::undo::{DiscardOperation, DiscardTarget};
use crate::undo::{self, discards, JournalEntry, OperationKind, StackEvents, UndoJournals};
use std::collections::HashSet;
use std::path::Path;
use tauri::{AppHandle, Manager};

/// Windows caps a command line at ~32 000 characters, so long file lists are
/// either fed through stdin or split into batches well under that.
const MAX_ARG_BYTES: usize = 16 * 1024;

fn validate_files(files: &[String]) -> Result<(), String> {
    files.iter().try_for_each(|f| validate_pathspec(f))
}

/// `true` when HEAD does not resolve yet (a repository with no commits).
fn is_unborn(path: &str) -> bool {
    git2::Repository::open(path)
        .and_then(|repo| repo.revparse_single("HEAD").map(|_| ()))
        .is_err()
}

/// NUL-separated pathspec list for `--pathspec-from-file=-`.
fn pathspec_stdin(files: &[String]) -> Vec<u8> {
    let mut buf = Vec::new();
    for file in files {
        buf.extend_from_slice(file.as_bytes());
        buf.push(0);
    }
    buf
}

/// Split `files` into batches whose joined length stays under [`MAX_ARG_BYTES`].
pub(crate) fn arg_batches(files: &[String]) -> Vec<Vec<&str>> {
    let mut batches: Vec<Vec<&str>> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut size = 0usize;

    for file in files {
        if !current.is_empty() && size + file.len() + 1 > MAX_ARG_BYTES {
            batches.push(std::mem::take(&mut current));
            size = 0;
        }
        size += file.len() + 1;
        current.push(file.as_str());
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

fn stage_files_inner(path: &str, files: &[String]) -> Result<(), String> {
    validate_repo_path(path)?;
    validate_files(files)?;
    if files.is_empty() {
        return Ok(());
    }
    GitCmd::in_repo(path)
        .args(["add", "--pathspec-from-file=-", "--pathspec-file-nul"])
        .run_with_stdin(&pathspec_stdin(files))
        .map(|_| ())
}

fn unstage_files_inner(path: &str, files: &[String]) -> Result<(), String> {
    validate_repo_path(path)?;
    validate_files(files)?;
    if files.is_empty() {
        return Ok(());
    }

    // `restore --staged` needs a HEAD to restore from; before the first commit
    // the only way to unstage is to drop the entry from the index.
    let args: &[&str] = if is_unborn(path) {
        &[
            "rm",
            "--cached",
            "-r",
            "-f",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ]
    } else {
        &[
            "restore",
            "--staged",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ]
    };

    GitCmd::in_repo(path)
        .args(args)
        .run_with_stdin(&pathspec_stdin(files))
        .map(|_| ())
}

fn head_message(path: &str) -> Result<String, String> {
    Ok(GitCmd::in_repo(path)
        .args(["log", "-1", "--format=%B"])
        .run()?
        .trim_end_matches(['\r', '\n'])
        .to_string())
}

fn create_commit_inner(
    path: &str,
    message: &str,
    amend: bool,
    signoff: bool,
    no_verify: bool,
) -> Result<String, String> {
    validate_repo_path(path)?;
    validate_message(message)?;

    let trimmed = message.trim();
    let mut cmd = GitCmd::in_repo(path)
        .arg("commit")
        .env("GIT_EDITOR", "true");
    if amend {
        cmd = cmd.arg("--amend");
    }
    if signoff {
        cmd = cmd.arg("--signoff");
    }
    if no_verify {
        cmd = cmd.arg("--no-verify");
    }

    if trimmed.is_empty() {
        if !amend {
            return Err("commit message empty".to_string());
        }
        // Amending without a message keeps the one HEAD already has.
        cmd = cmd.arg("--no-edit");
    } else {
        cmd = cmd.arg("-m").arg(trimmed);
    }

    cmd.run()?;
    GitCmd::in_repo(path)
        .args(["rev-parse", "HEAD"])
        .run()
        .map(|sha| sha.trim().to_string())
}

pub(crate) fn create_commit_recorded(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
    message: &str,
    amend: bool,
    signoff: bool,
    no_verify: bool,
) -> Result<String, String> {
    undo::recorded(journals, events, path, || {
        let tip = BranchTip::checked_out(path);
        let sha = match create_commit_inner(path, message, amend, signoff, no_verify) {
            Ok(sha) => sha,
            Err(message) => return (Err(message), None),
        };
        let entry = tip.and_then(|tip| {
            // Read back from the commit: an amend without a message keeps HEAD's.
            let summary = GitCmd::in_repo(path)
                .args(["show", "-s", "--format=%s", &sha])
                .run()
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            let (kind, verb) = if amend {
                (OperationKind::Amend, "Amend")
            } else {
                (OperationKind::Commit, "Commit")
            };
            tip.completed(path, kind, &format!("{verb} \"{summary}\""))
        });
        (Ok(sha), entry)
    })
}

/// Every path git currently reports as dirty (tracked changes and untracked).
fn dirty_paths(path: &str) -> Result<Vec<String>, String> {
    let out = GitCmd::in_repo(path)
        .args(["status", "--porcelain=v2", "-z", "--untracked-files=all"])
        .output()?;
    if !out.status.success() {
        return Ok(vec![]);
    }
    let changes = super::changes::parse_porcelain_v2(&out.stdout);
    let mut paths: Vec<String> = changes
        .staged
        .into_iter()
        .chain(changes.unstaged)
        .map(|c| c.path)
        .chain(changes.untracked)
        .chain(changes.conflicted)
        .collect();
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// The subset of `files` that git has in its index.
///
/// `git ls-files` has no `--pathspec-from-file`, so the pathspecs are passed as
/// arguments in batches that stay under the command-line limit.
fn tracked_subset(path: &str, files: &[String]) -> Result<HashSet<String>, String> {
    let mut tracked = HashSet::new();
    for batch in arg_batches(files) {
        let listed = GitCmd::in_repo(path)
            .args(["ls-files", "-z", "--"])
            .args(batch)
            .run()?;
        tracked.extend(
            listed
                .split('\u{0}')
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string()),
        );
    }
    Ok(tracked)
}

fn discard_changes_inner(path: &str, files: &[String]) -> Result<Vec<String>, String> {
    validate_repo_path(path)?;
    validate_files(files)?;

    if files.is_empty() {
        let discarded = dirty_paths(path)?;
        GitCmd::in_repo(path).args(["checkout", "--", ":/"]).run()?;
        GitCmd::in_repo(path).args(["clean", "-fd"]).run()?;
        return Ok(discarded);
    }

    let tracked = tracked_subset(path, files)?;
    let (restore, untracked): (Vec<String>, Vec<String>) =
        files.iter().cloned().partition(|f| tracked.contains(f));

    // One `checkout` for all tracked paths: a per-file loop would turn a
    // 300-file discard into 300 process spawns.
    if !restore.is_empty() {
        GitCmd::in_repo(path)
            .args([
                "checkout",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
                "--",
            ])
            .run_with_stdin(&pathspec_stdin(&restore))?;
    }
    // `git clean` has no `--pathspec-from-file`, so batch the arguments instead.
    for batch in arg_batches(&untracked) {
        GitCmd::in_repo(path)
            .args(["clean", "-fd", "--"])
            .args(batch)
            .run()?;
    }

    Ok(files.to_vec())
}

fn ignore_path_inner(path: &str, pattern: &str) -> Result<(), String> {
    validate_repo_path(path)?;
    if pattern.trim().is_empty() {
        return Err("ignore pattern is empty".to_string());
    }
    if pattern.contains('\n') || pattern.contains('\0') {
        return Err("ignore pattern must be a single line".to_string());
    }

    let gitignore = Path::new(path).join(".gitignore");
    let existing = std::fs::read_to_string(&gitignore).unwrap_or_default();
    if existing.lines().any(|line| line.trim() == pattern.trim()) {
        return Ok(());
    }

    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(pattern.trim());
    updated.push('\n');
    std::fs::write(&gitignore, updated).map_err(|e| format!("cannot write .gitignore: {e}"))?;

    // A tracked file keeps being tracked no matter what .gitignore says, so it
    // has to leave the index for the rule to take effect.
    let tracked = GitCmd::in_repo(path)
        .args(["ls-files", "--error-unmatch", "--"])
        .arg(pattern)
        .succeeds();
    if tracked {
        GitCmd::in_repo(path)
            .args(["rm", "--cached", "-r", "--"])
            .arg(pattern)
            .run()?;
    }
    Ok(())
}

fn set_assume_unchanged_inner(path: &str, file: &str, flag: bool) -> Result<(), String> {
    validate_repo_path(path)?;
    validate_pathspec(file)?;

    let switch = if flag {
        "--assume-unchanged"
    } else {
        "--no-assume-unchanged"
    };
    GitCmd::in_repo(path)
        .args(["update-index", switch, "--"])
        .arg(file)
        .run()
        .map(|_| ())
}

// ── Tauri commands ────────────────────────────────────────────────────────────

/// Stage `files`.
#[tauri::command]
pub async fn stage_files(path: String, files: Vec<String>) -> Result<(), String> {
    blocking(move || stage_files_inner(&path, &files)).await
}

/// Unstage `files`, including before the first commit.
#[tauri::command]
pub async fn unstage_files(path: String, files: Vec<String>) -> Result<(), String> {
    blocking(move || unstage_files_inner(&path, &files)).await
}

/// Commit the index. An empty `message` is only valid together with `amend`,
/// where it keeps HEAD's current message.
#[tauri::command]
pub async fn create_commit(
    app: AppHandle,
    path: String,
    message: String,
    amend: bool,
    signoff: bool,
    no_verify: bool,
) -> Result<String, String> {
    blocking(move || {
        create_commit_recorded(
            &app.state::<UndoJournals>(),
            &app,
            &path,
            &message,
            amend,
            signoff,
            no_verify,
        )
    })
    .await
}

/// HEAD's full commit message, for prefilling the composer on amend.
#[tauri::command]
pub async fn get_head_commit_message(path: String) -> Result<String, String> {
    blocking(move || {
        validate_repo_path(&path)?;
        head_message(&path)
    })
    .await
}

/// Discard work-tree changes; an empty `files` means everything.
#[tauri::command]
pub async fn discard_changes(
    app: AppHandle,
    path: String,
    files: Vec<String>,
) -> Result<Vec<String>, String> {
    blocking(move || discard_changes_recorded(&app.state::<UndoJournals>(), &app, &path, &files))
        .await
}

/// Saved discard first, then the discard, then one journal entry (AC-07, AC-08).
pub(crate) fn discard_changes_recorded(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
    files: &[String],
) -> Result<Vec<String>, String> {
    validate_repo_path(path)?;
    validate_files(files)?;
    undo::recorded(journals, events, path, || {
        match discard_and_entry(path, files) {
            Ok((discarded, entry)) => (Ok(discarded), entry),
            Err(message) => (Err(message), None),
        }
    })
}

fn discard_and_entry(
    path: &str,
    files: &[String],
) -> Result<(Vec<String>, Option<JournalEntry>), String> {
    let (kept, operation, kind, label) = match files {
        [] => (
            dirty_paths(path)?,
            DiscardOperation::DiscardAll,
            OperationKind::DiscardAll,
            "Discard all changes".to_string(),
        ),
        [one] => (
            files.to_vec(),
            DiscardOperation::DiscardFile,
            OperationKind::DiscardFile,
            format!("Discard {one}"),
        ),
        _ => (
            files.to_vec(),
            DiscardOperation::DiscardFile,
            OperationKind::DiscardFile,
            format!("Discard {} files", files.len()),
        ),
    };
    if kept.is_empty() {
        return Ok((discard_changes_inner(path, files)?, None));
    }

    let worktree = Path::new(path);
    let id = discards::write_saved_discard(
        worktree,
        operation,
        &DiscardTarget::Files {
            files: kept.clone(),
        },
        chrono::Utc::now(),
    )?;
    let discarded = discard_changes_inner(path, files)
        .map_err(|message| discards::settle_failed(worktree, &id, message))?;
    // A missing stamp only makes a later undo refuse, never overwrite.
    let _ = discards::record_post_fingerprints(worktree, &id);
    let entry = JournalEntry {
        saved_discard_id: Some(id),
        touched_files: undo::apply::fingerprints(path, &kept),
        ..JournalEntry::new(kind, &label, Vec::new())
    };
    Ok((discarded, Some(entry)))
}

#[cfg(test)]
mod discard_recording_tests {
    use super::*;
    use crate::commands::git::test_support::{git_ok, init_repo, write_file};
    use crate::models::undo::{DiscardOperation, UndoOutcome};
    use crate::undo::discards::list;
    use crate::undo::{JournalEntry, OperationKind, RecordedEvents, UndoJournals};
    use std::fs;

    /// Forward slashes, as the UI hands every path over.
    fn repo() -> (tempfile::TempDir, String) {
        let (dir, path) = init_repo();
        write_file(&path, "b.txt", "b1\n");
        git_ok(&path, &["add", "."]);
        git_ok(&path, &["commit", "-m", "add b"]);
        let path = crate::commands::git::git_path(Path::new(&path));
        (dir, path)
    }

    fn names(files: &[&str]) -> Vec<String> {
        files.iter().map(|f| f.to_string()).collect()
    }

    fn saved_ids(path: &str) -> Vec<String> {
        list(Path::new(path))
            .expect("list saved discards")
            .into_iter()
            .map(|d| d.id)
            .collect()
    }

    /// Bytes of `rel` inside the saved discard `id`.
    fn copy_of(path: &str, id: &str, rel: &str) -> Option<Vec<u8>> {
        let git_dir = git_ok(path, &["rev-parse", "--absolute-git-dir"]);
        let file = Path::new(&git_dir)
            .join("yoru-merge/discards")
            .join(id)
            .join("files")
            .join(rel);
        fs::read(file).ok()
    }

    fn entries(journals: &UndoJournals, path: &str) -> Vec<JournalEntry> {
        journals.with(Path::new(path), |j| {
            let mut all = Vec::new();
            while let Some(top) = j.undo_top_mut().map(|e| e.clone()) {
                j.step_back();
                all.push(top);
            }
            all
        })
    }

    #[cfg(windows)]
    fn lock_against_reading(path: &Path) -> impl Sized {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .expect("lock file")
    }

    #[cfg(unix)]
    fn lock_against_reading(path: &Path) -> impl Sized {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).expect("chmod");
    }

    #[test]
    fn discarding_one_file_keeps_its_bytes_and_records_one_entry_and_one_event() {
        let (_dir, path) = repo();
        fs::write(Path::new(&path).join("a.txt"), b"edited\r\nno newline").unwrap();
        let refs_before = git_ok(&path, &["for-each-ref"]);
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let discarded =
            discard_changes_recorded(&journals, &events, &path, &names(&["a.txt"])).unwrap();

        assert_eq!(discarded, names(&["a.txt"]));
        assert_eq!(fs::read(Path::new(&path).join("a.txt")).unwrap(), b"v1\n");
        let ids = saved_ids(&path);
        assert_eq!(ids.len(), 1, "one saved discard: {ids:?}");
        assert_eq!(
            copy_of(&path, &ids[0], "a.txt").as_deref(),
            Some(&b"edited\r\nno newline"[..])
        );
        let recorded = entries(&journals, &path);
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].kind, OperationKind::DiscardFile);
        assert_eq!(recorded[0].label, "Discard a.txt");
        assert_eq!(
            recorded[0].saved_discard_id.as_deref(),
            Some(ids[0].as_str())
        );
        assert_eq!(events.all().len(), 1);
        assert_eq!(git_ok(&path, &["for-each-ref"]), refs_before);
    }

    #[test]
    fn discarding_several_files_keeps_them_all_under_one_entry_labelled_by_count() {
        let (_dir, path) = repo();
        fs::write(Path::new(&path).join("a.txt"), "edited a\n").unwrap();
        fs::write(Path::new(&path).join("b.txt"), "edited b\n").unwrap();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        discard_changes_recorded(&journals, &events, &path, &names(&["a.txt", "b.txt"])).unwrap();

        let ids = saved_ids(&path);
        assert_eq!(ids.len(), 1);
        assert_eq!(
            copy_of(&path, &ids[0], "a.txt").as_deref(),
            Some(&b"edited a\n"[..])
        );
        assert_eq!(
            copy_of(&path, &ids[0], "b.txt").as_deref(),
            Some(&b"edited b\n"[..])
        );
        let recorded = entries(&journals, &path);
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].kind, OperationKind::DiscardFile);
        assert_eq!(recorded[0].label, "Discard 2 files");
        assert_eq!(events.all().len(), 1);
    }

    #[test]
    fn discarding_everything_keeps_tracked_and_untracked_files_and_leaves_staged_content() {
        let (_dir, path) = repo();
        fs::write(Path::new(&path).join("b.txt"), "staged b\n").unwrap();
        git_ok(&path, &["add", "b.txt"]);
        let staged_before = git_ok(&path, &["diff", "--cached"]);
        fs::write(Path::new(&path).join("a.txt"), "edited a\n").unwrap();
        fs::write(Path::new(&path).join("new.txt"), "untracked\n").unwrap();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        discard_changes_recorded(&journals, &events, &path, &[]).unwrap();

        assert_eq!(fs::read(Path::new(&path).join("a.txt")).unwrap(), b"v1\n");
        assert!(!Path::new(&path).join("new.txt").exists());
        assert_eq!(git_ok(&path, &["diff", "--cached"]), staged_before);
        let ids = saved_ids(&path);
        assert_eq!(ids.len(), 1);
        assert_eq!(
            copy_of(&path, &ids[0], "a.txt").as_deref(),
            Some(&b"edited a\n"[..])
        );
        assert_eq!(
            copy_of(&path, &ids[0], "new.txt").as_deref(),
            Some(&b"untracked\n"[..]),
            "an untracked file removed by discard all is kept"
        );
        let recorded = entries(&journals, &path);
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].kind, OperationKind::DiscardAll);
        assert_eq!(recorded[0].label, "Discard all changes");
        assert_eq!(events.all().len(), 1);
    }

    #[test]
    fn discarding_an_untracked_file_by_name_keeps_it() {
        let (_dir, path) = repo();
        fs::write(Path::new(&path).join("new.txt"), "untracked\n").unwrap();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        discard_changes_recorded(&journals, &events, &path, &names(&["new.txt"])).unwrap();

        assert!(!Path::new(&path).join("new.txt").exists());
        let ids = saved_ids(&path);
        assert_eq!(ids.len(), 1);
        assert_eq!(
            copy_of(&path, &ids[0], "new.txt").as_deref(),
            Some(&b"untracked\n"[..])
        );
    }

    #[test]
    fn a_copy_failure_names_the_file_and_discards_nothing() {
        let (_dir, path) = repo();
        fs::write(Path::new(&path).join("a.txt"), "edited a\n").unwrap();
        fs::write(Path::new(&path).join("b.txt"), "edited b\n").unwrap();
        let _guard = lock_against_reading(&Path::new(&path).join("b.txt"));
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let err = discard_changes_recorded(&journals, &events, &path, &names(&["a.txt", "b.txt"]))
            .expect_err("a file that cannot be kept must stop the discard");

        assert!(err.contains("b.txt"), "the error names the file: {err}");
        assert_eq!(
            fs::read(Path::new(&path).join("a.txt")).unwrap(),
            b"edited a\n"
        );
        assert!(saved_ids(&path).is_empty(), "no folder is left behind");
        assert!(entries(&journals, &path).is_empty());
        assert!(events.all().is_empty());
    }

    /// Readable, so the discard can keep it, but not deletable, so `git clean` fails on it.
    #[cfg(windows)]
    fn lock_against_deleting(file: &Path) -> impl Sized {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(file)
            .expect("lock file")
    }

    #[cfg(unix)]
    fn lock_against_deleting(file: &Path) -> impl Sized {
        use std::os::unix::fs::PermissionsExt;
        struct ReadOnlyDir(std::path::PathBuf);
        impl Drop for ReadOnlyDir {
            fn drop(&mut self) {
                let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
            }
        }
        let dir = file.parent().expect("parent").to_path_buf();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).expect("chmod");
        ReadOnlyDir(dir)
    }

    #[test]
    fn a_git_failure_after_part_of_the_discard_keeps_the_saved_discard_and_points_to_it() {
        let (_dir, path) = repo();
        fs::write(Path::new(&path).join("a.txt"), "edited a\n").unwrap();
        write_file(&path, "build/u.txt", "untracked\n");
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let err = {
            let _lock = lock_against_deleting(&Path::new(&path).join("build/u.txt"));
            discard_changes_recorded(&journals, &events, &path, &[])
                .expect_err("clean cannot remove the locked file")
        };

        assert_eq!(
            fs::read(Path::new(&path).join("a.txt")).unwrap(),
            b"v1\n",
            "checkout already discarded a.txt before clean failed"
        );
        assert!(err.contains("Recent discards"), "{err}");
        let ids = saved_ids(&path);
        assert_eq!(ids.len(), 1, "the only copy of a.txt is kept");
        assert!(entries(&journals, &path).is_empty());
        assert_eq!(
            crate::commands::undo::restore_saved_discard_inner(&journals, &events, &path, &ids[0]),
            UndoOutcome::Done {
                label: "Discard all changes".into()
            }
        );
        assert_eq!(
            fs::read(Path::new(&path).join("a.txt")).unwrap(),
            b"edited a\n"
        );
    }

    #[test]
    fn a_recorded_file_discard_is_undone_through_the_undo_command() {
        let (_dir, path) = repo();
        fs::write(Path::new(&path).join("a.txt"), b"edited\r\nno newline").unwrap();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        discard_changes_recorded(&journals, &events, &path, &names(&["a.txt"])).unwrap();

        let outcome = crate::commands::undo::undo_inner(&journals, &events, &path);

        assert_eq!(
            outcome,
            UndoOutcome::Done {
                label: "Discard a.txt".into()
            }
        );
        assert_eq!(
            fs::read(Path::new(&path).join("a.txt")).unwrap(),
            b"edited\r\nno newline"
        );
    }

    #[test]
    fn the_saved_discard_is_tagged_with_the_operation_that_made_it() {
        let (_dir, path) = repo();
        fs::write(Path::new(&path).join("a.txt"), "edited\n").unwrap();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        discard_changes_recorded(&journals, &events, &path, &[]).unwrap();

        let saved = list(Path::new(&path)).unwrap();

        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].operation, DiscardOperation::DiscardAll);
    }
}

/// Append `pattern` to `.gitignore` and untrack it when needed.
#[tauri::command]
pub async fn ignore_path(path: String, pattern: String) -> Result<(), String> {
    blocking(move || ignore_path_inner(&path, &pattern)).await
}

/// Set or clear the assume-unchanged bit on `file`.
#[tauri::command]
pub async fn set_assume_unchanged(path: String, file: String, flag: bool) -> Result<(), String> {
    blocking(move || set_assume_unchanged_inner(&path, &file, flag)).await
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::git::test_support::{git_ok, init_empty_repo, init_repo, write_file};

    #[test]
    fn invalid_paths_are_rejected() {
        assert!(stage_files_inner("", &[]).is_err());
        assert!(unstage_files_inner("", &[]).is_err());
        assert!(create_commit_inner("", "msg", false, false, false).is_err());
        assert!(discard_changes_inner("", &[]).is_err());
    }

    #[test]
    fn traversal_in_a_file_argument_is_rejected() {
        let (_dir, path) = init_repo();
        let bad = vec!["../escape".to_string()];
        assert!(stage_files_inner(&path, &bad).is_err());
        assert!(unstage_files_inner(&path, &bad).is_err());
        assert!(discard_changes_inner(&path, &bad).is_err());
    }

    #[test]
    fn files_starting_with_a_dash_are_still_stageable() {
        // `--pathspec-from-file` removes the option-injection hazard entirely.
        let (_dir, path) = init_repo();
        write_file(&path, "-weird-name.txt", "x\n");

        stage_files_inner(&path, &["-weird-name.txt".to_string()]).unwrap();
        let staged = git_ok(&path, &["diff", "--cached", "--name-only"]);
        assert!(staged.contains("-weird-name.txt"), "got: {staged}");
    }

    #[test]
    fn stage_and_unstage_round_trip() {
        let (_dir, path) = init_repo();
        write_file(&path, "señal ñ.txt", "v2\n");

        stage_files_inner(&path, &["señal ñ.txt".to_string()]).unwrap();
        assert!(git_ok(&path, &["diff", "--cached", "--name-only"]).contains("señal ñ.txt"));

        unstage_files_inner(&path, &["señal ñ.txt".to_string()]).unwrap();
        assert!(git_ok(&path, &["diff", "--cached", "--name-only"]).is_empty());
    }

    #[test]
    fn unstaging_works_before_the_first_commit() {
        let (_dir, path) = init_empty_repo();
        write_file(&path, "a.txt", "first\n");
        stage_files_inner(&path, &["a.txt".to_string()]).unwrap();
        assert!(is_unborn(&path));

        unstage_files_inner(&path, &["a.txt".to_string()]).unwrap();

        assert!(git_ok(&path, &["ls-files"]).is_empty());
        assert!(Path::new(&path).join("a.txt").exists(), "file must survive");
    }

    #[test]
    fn commit_amend_signoff_and_no_verify() {
        let (_dir, path) = init_repo();
        write_file(&path, "a.txt", "v2\n");
        stage_files_inner(&path, &["a.txt".to_string()]).unwrap();

        let sha = create_commit_inner(&path, "feat: x", false, true, true).unwrap();
        assert_eq!(sha.len(), 40);
        assert!(head_message(&path).unwrap().contains("Signed-off-by:"));

        let before = git_ok(&path, &["rev-list", "--count", "HEAD"]);
        write_file(&path, "b.txt", "extra\n");
        stage_files_inner(&path, &["b.txt".to_string()]).unwrap();
        create_commit_inner(&path, "feat: x v2", true, false, false).unwrap();

        assert_eq!(git_ok(&path, &["rev-list", "--count", "HEAD"]), before);
        assert!(head_message(&path).unwrap().starts_with("feat: x v2"));
    }

    #[test]
    fn amending_with_an_empty_message_keeps_the_previous_one() {
        let (_dir, path) = init_repo();
        write_file(&path, "b.txt", "x\n");
        stage_files_inner(&path, &["b.txt".to_string()]).unwrap();

        create_commit_inner(&path, "   ", true, false, false).unwrap();

        assert_eq!(head_message(&path).unwrap(), "init");
    }

    #[test]
    fn an_empty_message_is_refused_for_a_new_commit() {
        let (_dir, path) = init_repo();
        let err = create_commit_inner(&path, "  ", false, false, false).unwrap_err();
        assert!(err.contains("empty"), "got: {err}");
    }

    #[test]
    fn multiline_messages_survive() {
        let (_dir, path) = init_repo();
        write_file(&path, "b.txt", "x\n");
        stage_files_inner(&path, &["b.txt".to_string()]).unwrap();

        create_commit_inner(
            &path,
            "subject line\n\nbody paragraph\n",
            false,
            false,
            false,
        )
        .unwrap();

        let message = head_message(&path).unwrap();
        assert!(message.starts_with("subject line"));
        assert!(message.contains("body paragraph"));
    }

    #[test]
    fn discarding_one_file_leaves_the_others_alone() {
        let (_dir, path) = init_repo();
        write_file(&path, "a.txt", "v2\n");
        write_file(&path, "b.txt", "untracked\n");

        let discarded = discard_changes_inner(&path, &["a.txt".to_string()]).unwrap();

        assert_eq!(discarded, vec!["a.txt".to_string()]);
        assert_eq!(
            std::fs::read_to_string(Path::new(&path).join("a.txt")).unwrap(),
            "v1\n"
        );
        assert!(Path::new(&path).join("b.txt").exists());
    }

    #[test]
    fn discarding_everything_restores_and_cleans() {
        let (_dir, path) = init_repo();
        write_file(&path, "a.txt", "v2\n");
        write_file(&path, "señal ñ.txt", "untracked\n");

        let mut discarded = discard_changes_inner(&path, &[]).unwrap();
        discarded.sort();

        assert_eq!(discarded, vec!["a.txt", "señal ñ.txt"]);
        assert_eq!(
            std::fs::read_to_string(Path::new(&path).join("a.txt")).unwrap(),
            "v1\n"
        );
        assert!(!Path::new(&path).join("señal ñ.txt").exists());
    }

    #[test]
    fn discarding_three_hundred_files_is_one_batch_of_work() {
        let (_dir, path) = init_repo();
        let tracked: Vec<String> = (0..300)
            .map(|i| format!("dir{i}/tracked {i}.txt"))
            .collect();
        for file in &tracked {
            write_file(&path, file, "committed\n");
        }
        git_ok(&path, &["add", "."]);
        git_ok(&path, &["commit", "-m", "bulk"]);
        for file in &tracked {
            write_file(&path, file, "dirty\n");
        }
        let untracked: Vec<String> = (0..300).map(|i| format!("dir{i}/new {i}.txt")).collect();
        for file in &untracked {
            write_file(&path, file, "new\n");
        }

        let all: Vec<String> = tracked.iter().chain(untracked.iter()).cloned().collect();
        let discarded = discard_changes_inner(&path, &all).unwrap();

        assert_eq!(discarded.len(), 600);
        assert_eq!(
            std::fs::read_to_string(Path::new(&path).join(&tracked[299])).unwrap(),
            "committed\n"
        );
        assert!(!Path::new(&path).join(&untracked[299]).exists());
        assert!(git_ok(&path, &["status", "--porcelain"]).is_empty());
    }

    #[test]
    fn arg_batches_stay_under_the_command_line_limit() {
        let files: Vec<String> = (0..2000)
            .map(|i| format!("some/long/path/file{i}.txt"))
            .collect();
        let batches = arg_batches(&files);
        assert!(batches.len() > 1);
        assert_eq!(batches.iter().map(|b| b.len()).sum::<usize>(), 2000);
        for batch in &batches {
            let size: usize = batch.iter().map(|f| f.len() + 1).sum();
            assert!(size <= MAX_ARG_BYTES, "batch of {size} bytes is too large");
        }
    }

    #[test]
    fn ignoring_a_path_creates_the_rule_and_untracks_it() {
        let (_dir, path) = init_repo();
        write_file(&path, "secret.env", "token\n");
        git_ok(&path, &["add", "secret.env"]);
        git_ok(&path, &["commit", "-m", "oops"]);

        ignore_path_inner(&path, "secret.env").unwrap();

        let gitignore = std::fs::read_to_string(Path::new(&path).join(".gitignore")).unwrap();
        assert!(gitignore.contains("secret.env"));
        assert!(!git_ok(&path, &["ls-files"]).contains("secret.env"));
        assert!(Path::new(&path).join("secret.env").exists());
    }

    #[test]
    fn ignoring_the_same_pattern_twice_does_not_duplicate_it() {
        let (_dir, path) = init_repo();
        ignore_path_inner(&path, "*.log").unwrap();
        ignore_path_inner(&path, "*.log").unwrap();

        let gitignore = std::fs::read_to_string(Path::new(&path).join(".gitignore")).unwrap();
        assert_eq!(gitignore.matches("*.log").count(), 1);
    }

    #[test]
    fn assume_unchanged_hides_and_restores_a_file() {
        let (_dir, path) = init_repo();

        set_assume_unchanged_inner(&path, "a.txt", true).unwrap();
        write_file(&path, "a.txt", "invisible\n");
        assert!(git_ok(&path, &["status", "--porcelain"]).is_empty());

        set_assume_unchanged_inner(&path, "a.txt", false).unwrap();
        assert!(git_ok(&path, &["status", "--porcelain"]).contains("a.txt"));
    }

    // ── Recording into the undo journal (T9) ──────────────────────────────────

    use crate::commands::git::git_path;
    use crate::models::undo::UndoOutcome;
    use crate::undo::{JournalEntry, OperationKind, RecordedEvents, RefPosition};

    fn main_moved(before: &str, after: &str) -> Vec<RefPosition> {
        vec![RefPosition {
            name: "refs/heads/main".into(),
            before: Some(before.into()),
            after: Some(after.into()),
        }]
    }

    fn stack(journals: &UndoJournals, path: &str) -> Vec<String> {
        journals.with(Path::new(path), |j| j.labels())
    }

    fn only_entry(journals: &UndoJournals, path: &str) -> JournalEntry {
        journals.with(Path::new(path), |j| {
            assert_eq!(
                j.len(),
                1,
                "expected exactly one entry, got {:?}",
                j.labels()
            );
            j.undo_top_mut().cloned().expect("an undoable entry")
        })
    }

    fn assert_one_event_for(events: &RecordedEvents, path: &str, entry: &JournalEntry) {
        let all = events.all();
        assert_eq!(all.len(), 1, "expected one undo-stack-changed, got {all:?}");
        assert_eq!(all[0].path, path);
        assert_eq!(all[0].undo_label.as_deref(), Some(entry.label.as_str()));
        assert_eq!(all[0].undo_kind, Some(entry.kind));
        assert_eq!(all[0].redo_label, None);
    }

    #[test]
    fn a_commit_is_recorded_as_one_entry_named_by_its_summary() {
        let (_dir, path) = init_repo();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        let before = git_ok(&path, &["rev-parse", "HEAD"]);
        write_file(&path, "a.txt", "v2\n");
        stage_files_inner(&path, &["a.txt".to_string()]).unwrap();

        let sha = create_commit_recorded(
            &journals,
            &events,
            &path,
            "Fix the parser\n\nLonger body.",
            false,
            false,
            false,
        )
        .unwrap();

        let entry = only_entry(&journals, &path);
        assert_eq!(entry.kind, OperationKind::Commit);
        assert_eq!(entry.label, "Commit \"Fix the parser\"");
        assert_eq!(entry.refs, main_moved(&before, &sha));
        assert_eq!(entry.head_branch.as_deref(), Some("main"));
        assert!(!entry.pending);
        assert_eq!(entry.saved_discard_id, None);
        assert_one_event_for(&events, &path, &entry);
    }

    #[test]
    fn an_amend_is_recorded_with_the_branch_before_and_after_it() {
        let (_dir, path) = init_repo();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        let before = git_ok(&path, &["rev-parse", "HEAD"]);
        write_file(&path, "b.txt", "extra\n");
        stage_files_inner(&path, &["b.txt".to_string()]).unwrap();

        let sha = create_commit_recorded(&journals, &events, &path, "init v2", true, false, false)
            .unwrap();

        let entry = only_entry(&journals, &path);
        assert_eq!(entry.kind, OperationKind::Amend);
        assert_eq!(entry.label, "Amend \"init v2\"");
        assert_eq!(entry.refs, main_moved(&before, &sha));
        assert_eq!(entry.head_branch.as_deref(), Some("main"));
        assert_one_event_for(&events, &path, &entry);
    }

    #[test]
    fn a_failed_commit_records_nothing() {
        let (_dir, path) = init_repo();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        assert!(
            create_commit_recorded(&journals, &events, &path, "", false, false, false).is_err()
        );
        // Nothing staged: git itself refuses.
        assert!(
            create_commit_recorded(&journals, &events, &path, "empty", false, false, false)
                .is_err()
        );

        assert!(stack(&journals, &path).is_empty());
        assert!(events.all().is_empty());
    }

    #[test]
    fn a_recorded_commit_is_undone_end_to_end() {
        let (_dir, raw) = init_repo();
        let path = git_path(Path::new(&raw));
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        let before = git_ok(&path, &["rev-parse", "HEAD"]);
        write_file(&path, "a.txt", "v2\n");
        stage_files_inner(&path, &["a.txt".to_string()]).unwrap();
        create_commit_recorded(
            &journals,
            &events,
            &path,
            "Fix the parser",
            false,
            false,
            false,
        )
        .unwrap();

        let outcome = crate::commands::undo::undo_inner(&journals, &events, &path);

        assert_eq!(
            outcome,
            UndoOutcome::Done {
                label: "Commit \"Fix the parser\"".into()
            }
        );
        assert_eq!(git_ok(&path, &["rev-parse", "HEAD"]), before);
        assert_eq!(git_ok(&path, &["diff", "--cached", "--name-only"]), "a.txt");
        assert_eq!(
            journals.with(Path::new(&path), |j| j.redo_label().map(str::to_owned)),
            Some("Commit \"Fix the parser\"".into())
        );
    }
}
