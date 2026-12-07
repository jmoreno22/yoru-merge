//! Cherry-pick, revert, rebase, reset, blame and file history.

use super::commits::{parse_log_output, LOG_FORMAT};
use super::git::{
    blocking, git_path, validate_message, validate_pathspec, validate_ref, validate_repo_path,
    validate_revision, validate_sha, GitCmd,
};
use super::merge::conflicted_files;
use crate::models::undo::{DiscardOperation, DiscardTarget};
use crate::models::{
    BlameCommit, BlameResult, BlameRow, CommitInfo, PatchApplyResult, RebaseResult,
    RebaseTodoEntry, ResetResult,
};
use crate::undo::{
    self, discards, observe, JournalEntry, OperationKind, RefPosition, StackEvents, UndoJournals,
};
use git2::Repository;
use std::collections::HashMap;
use std::path::Path;
use tauri::{AppHandle, Manager};
use tempfile::TempDir;

/// Actions the interactive-rebase editor accepts. Anything else is rejected
/// before a todo file is written, so nothing arbitrary reaches git.
const REBASE_ACTIONS: &[&str] = &["pick", "reword", "squash", "fixup", "drop", "edit"];

// ── Shared helpers ────────────────────────────────────────────────────────────

fn combined_output(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// Whether git left a rebase running (conflict, `edit` or `break`).
fn rebase_in_progress(path: &str) -> bool {
    ["rebase-merge", "rebase-apply"].iter().any(|dir| {
        GitCmd::in_repo(path)
            .args(["rev-parse", "--git-path", dir])
            .run()
            .map(|p| Path::new(path).join(p.trim()).exists())
            .unwrap_or(false)
    })
}

/// Parent SHAs of `rev`, oldest first.
fn parents(path: &str, rev: &str) -> Result<Vec<String>, String> {
    Ok(GitCmd::in_repo(path)
        .args(["show", "--no-patch", "--format=%P", rev])
        .run()?
        .split_whitespace()
        .map(|s| s.to_string())
        .collect())
}

/// Classify the outcome of a sequencer command that already ran.
///
/// A conflicted index is left exactly as git wrote it: the user resolves and
/// continues (or aborts) from the repository-state banner, which is why nothing
/// here rolls anything back.
fn patch_outcome(path: &str, output: &std::process::Output) -> Result<PatchApplyResult, String> {
    if output.status.success() {
        return Ok(PatchApplyResult::Applied);
    }
    let files = conflicted_files(path)?;
    if !files.is_empty() {
        return Ok(PatchApplyResult::Conflicts { files });
    }
    Ok(PatchApplyResult::Error {
        message: combined_output(output).trim().to_string(),
    })
}

// ── Undo journal recording ────────────────────────────────────────────────────

/// First 7 characters of a sha, as the undo labels show it.
pub(crate) fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// Where a local branch pointed before an operation, so the operation can be
/// recorded against it afterwards. Built only after the arguments are validated.
pub(crate) struct BranchTip {
    pub(crate) branch: String,
    before: String,
    previous: Option<String>,
}

impl BranchTip {
    /// The checked-out branch; `None` when HEAD is detached or unborn.
    pub(crate) fn checked_out(path: &str) -> Option<Self> {
        validate_repo_path(path).ok()?;
        let repo = Repository::open(path).ok()?;
        let branch = observe::checked_out_branch(&repo)?;
        Self::read(&repo, branch)
    }

    /// The local branch `branch`; `None` when there is none by that name.
    pub(crate) fn of(path: &str, branch: &str) -> Option<Self> {
        validate_repo_path(path).ok()?;
        validate_ref(branch).ok()?;
        let repo = Repository::open(path).ok()?;
        Self::read(&repo, branch.to_owned())
    }

    fn read(repo: &Repository, branch: String) -> Option<Self> {
        let before = observe::ref_position(repo, &format!("refs/heads/{branch}"))?;
        Some(Self {
            branch,
            before,
            previous: None,
        })
    }

    /// For an operation that checks `branch` out itself: remembers the branch
    /// checked out before it, so undo can return there.
    pub(crate) fn switched_from_checked_out(mut self, path: &str) -> Self {
        let repo = Repository::open(path).ok();
        self.previous = repo
            .and_then(|r| observe::checked_out_branch(&r))
            .filter(|b| *b != self.branch);
        self
    }

    fn refname(&self) -> String {
        format!("refs/heads/{}", self.branch)
    }

    fn after(&self, path: &str) -> Option<String> {
        observe::ref_position(&Repository::open(path).ok()?, &self.refname())
    }

    /// The completed operation, whether or not it moved the branch.
    pub(crate) fn entry(
        &self,
        path: &str,
        kind: OperationKind,
        label: &str,
    ) -> Option<JournalEntry> {
        let after = self.after(path)?;
        let refs = vec![RefPosition {
            name: self.refname(),
            before: Some(self.before.clone()),
            after: Some(after),
        }];
        Some(
            JournalEntry::new(kind, label, refs)
                .with_head_branch(&self.branch)
                .with_previous_branch(self.previous.clone()),
        )
    }

    /// The completed operation to record; `None` when it left the branch where it
    /// was, as there is nothing to undo.
    pub(crate) fn completed(
        &self,
        path: &str,
        kind: OperationKind,
        label: &str,
    ) -> Option<JournalEntry> {
        self.entry(path, kind, label)
            .filter(|e| e.refs[0].after.as_deref() != Some(self.before.as_str()))
    }

    /// A pending entry for an operation stopped on conflicts or paused; the
    /// sequencer commands finalise or drop it.
    pub(crate) fn stopped(&self, kind: OperationKind, label: &str) -> JournalEntry {
        let refs = vec![RefPosition {
            name: self.refname(),
            before: Some(self.before.clone()),
            after: None,
        }];
        JournalEntry::stopped(kind, label, refs)
            .with_head_branch(&self.branch)
            .with_previous_branch(self.previous.clone())
    }
}

fn patch_entry(
    path: &str,
    tip: Option<BranchTip>,
    result: &PatchApplyResult,
    kind: OperationKind,
    label: &str,
) -> Option<JournalEntry> {
    let tip = tip?;
    match result {
        PatchApplyResult::Applied => tip.completed(path, kind, label),
        PatchApplyResult::Conflicts { .. } => Some(tip.stopped(kind, label)),
        PatchApplyResult::Error { .. } => None,
    }
}

// ── cherry-pick / revert ──────────────────────────────────────────────────────

fn cherry_pick_inner(path: &str, sha: &str) -> Result<PatchApplyResult, String> {
    validate_repo_path(path)?;
    validate_sha(sha)?;

    let output = GitCmd::in_repo(path)
        .args(["cherry-pick", "--no-edit"])
        .env("GIT_EDITOR", "true")
        .arg(sha)
        .output()?;
    patch_outcome(path, &output)
}

fn revert_commit_inner(path: &str, sha: &str) -> Result<PatchApplyResult, String> {
    validate_repo_path(path)?;
    validate_sha(sha)?;

    let mut cmd = GitCmd::in_repo(path)
        .args(["revert", "--no-edit"])
        .env("GIT_EDITOR", "true");
    // A merge has no single "previous state" to return to, so git refuses
    // unless told which parent to treat as the mainline.
    if parents(path, sha)?.len() > 1 {
        cmd = cmd.args(["-m", "1"]);
    }

    let output = cmd.arg(sha).output()?;
    patch_outcome(path, &output)
}

pub(crate) fn cherry_pick_recorded(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
    sha: &str,
) -> Result<PatchApplyResult, String> {
    let label = format!("Cherry-pick {}", short_sha(sha));
    undo::recorded(journals, events, path, || {
        let tip = BranchTip::checked_out(path);
        match cherry_pick_inner(path, sha) {
            Ok(result) => {
                let entry = patch_entry(path, tip, &result, OperationKind::CherryPick, &label);
                (Ok(result), entry)
            }
            Err(message) => (Err(message), None),
        }
    })
}

pub(crate) fn revert_commit_recorded(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
    sha: &str,
) -> Result<PatchApplyResult, String> {
    let label = format!("Revert {}", short_sha(sha));
    undo::recorded(journals, events, path, || {
        let tip = BranchTip::checked_out(path);
        match revert_commit_inner(path, sha) {
            Ok(result) => {
                let entry = patch_entry(path, tip, &result, OperationKind::Revert, &label);
                (Ok(result), entry)
            }
            Err(message) => (Err(message), None),
        }
    })
}

/// Apply `sha` on top of the current branch.
#[tauri::command]
pub async fn cherry_pick(
    app: AppHandle,
    path: String,
    sha: String,
) -> Result<PatchApplyResult, String> {
    blocking(move || cherry_pick_recorded(&app.state::<UndoJournals>(), &app, &path, &sha)).await
}

/// Create a commit that undoes `sha`.
#[tauri::command]
pub async fn revert_commit(
    app: AppHandle,
    path: String,
    sha: String,
) -> Result<PatchApplyResult, String> {
    blocking(move || revert_commit_recorded(&app.state::<UndoJournals>(), &app, &path, &sha)).await
}

// ── rebase / reset ────────────────────────────────────────────────────────────

fn rebase_branch_inner(path: &str, branch: &str, onto: &str) -> RebaseResult {
    let prepared = (|| {
        validate_repo_path(path)?;
        validate_revision(branch)?;
        validate_revision(onto)
    })();
    if let Err(message) = prepared {
        return RebaseResult::Error { message };
    }

    let output = match GitCmd::in_repo(path)
        .arg("rebase")
        .env("GIT_EDITOR", "true")
        .arg(onto)
        .arg(branch)
        .output()
    {
        Ok(output) => output,
        Err(message) => return RebaseResult::Error { message },
    };
    let combined = combined_output(&output);

    if let Ok(files) = conflicted_files(path) {
        if !files.is_empty() {
            return RebaseResult::Conflicts { files };
        }
    }

    if !output.status.success() {
        let message = combined.trim().to_string();
        if message.contains("cannot rebase")
            || message.contains("Please commit or stash")
            || message.contains("already a rebase")
            || message.contains("invalid upstream")
            || message.contains("no such branch")
        {
            return RebaseResult::NotPossible;
        }
        return RebaseResult::Error { message };
    }

    let lower = combined.to_ascii_lowercase();
    if lower.contains("up to date") || lower.contains("up-to-date") {
        return RebaseResult::UpToDate;
    }
    RebaseResult::Rebased
}

fn validate_reset(path: &str, sha: &str, mode: &str) -> Result<(), String> {
    validate_repo_path(path)?;
    validate_sha(sha)?;
    match mode {
        "soft" | "mixed" | "hard" => Ok(()),
        _ => Err("mode must be \"soft\", \"mixed\" or \"hard\"".to_string()),
    }
}

fn reset_to_commit_inner(path: &str, sha: &str, mode: &str) -> ResetResult {
    if let Err(message) = validate_reset(path, sha, mode) {
        return ResetResult::Error { message };
    }

    match GitCmd::in_repo(path)
        .args(["reset", &format!("--{mode}"), sha])
        .run()
    {
        Ok(_) => ResetResult::Reset {
            mode: mode.to_string(),
        },
        Err(message) => ResetResult::Error { message },
    }
}

pub(crate) fn rebase_branch_recorded(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
    branch: &str,
    onto: &str,
) -> RebaseResult {
    undo::recorded(journals, events, path, || {
        let tip = BranchTip::of(path, branch).map(|t| t.switched_from_checked_out(path));
        let result = rebase_branch_inner(path, branch, onto);
        let entry = tip.and_then(|tip| {
            let label = format!("Rebase {}", tip.branch);
            match result {
                RebaseResult::Rebased => tip.completed(path, OperationKind::Rebase, &label),
                RebaseResult::Conflicts { .. } | RebaseResult::Paused { .. } => {
                    Some(tip.stopped(OperationKind::Rebase, &label))
                }
                _ => None,
            }
        });
        (result, entry)
    })
}

pub(crate) fn reset_to_commit_recorded(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
    sha: &str,
    mode: &str,
) -> ResetResult {
    if let Err(message) = validate_reset(path, sha, mode) {
        return ResetResult::Error { message };
    }
    undo::recorded(journals, events, path, || reset_and_entry(path, sha, mode))
}

fn reset_and_entry(path: &str, sha: &str, mode: &str) -> (ResetResult, Option<JournalEntry>) {
    let tip = BranchTip::checked_out(path);
    let kept = if mode == "hard" {
        match keep_tracked_changes(path, DiscardOperation::HardReset) {
            Ok(kept) => kept,
            Err(message) => return (ResetResult::Error { message }, None),
        }
    } else {
        None
    };

    let result = reset_to_commit_inner(path, sha, mode);
    let worktree = Path::new(path);
    if let ResetResult::Error { message } = result {
        let message = match &kept {
            Some(id) => discards::settle_failed(worktree, id, message),
            None => message,
        };
        return (ResetResult::Error { message }, None);
    }
    if let Some(id) = &kept {
        // A missing stamp only makes a later undo refuse, never overwrite.
        let _ = discards::record_post_fingerprints(worktree, id);
    }

    let Some(tip) = tip else {
        return (result, None);
    };
    let kind = match mode {
        "soft" => OperationKind::ResetSoft,
        "mixed" => OperationKind::ResetMixed,
        _ => OperationKind::ResetHard,
    };
    let label = format!("Reset {} to {}", tip.branch, short_sha(sha));
    let entry = match kept {
        // The discarded changes alone are worth an undo even when the branch stayed put.
        Some(id) => tip.entry(path, kind, &label).map(|entry| JournalEntry {
            saved_discard_id: Some(id),
            ..entry
        }),
        None => tip.completed(path, kind, &label),
    };
    (result, entry)
}

/// Keeps every tracked change a hard reset or forced checkout is about to
/// overwrite; `None` when the tree is clean. On `Err` nothing was kept and the
/// message names the file.
pub(crate) fn keep_tracked_changes(
    path: &str,
    operation: DiscardOperation,
) -> Result<Option<String>, String> {
    validate_repo_path(path)?;
    let dirty = GitCmd::in_repo(path)
        .args(["diff", "--name-only", "-z", "HEAD", "--"])
        .run()?;
    if dirty.is_empty() {
        return Ok(None);
    }
    discards::write_saved_discard(
        Path::new(path),
        operation,
        &DiscardTarget::TrackedChanges,
        chrono::Utc::now(),
    )
    .map(Some)
}

/// Rebase `branch` onto `onto`.
#[tauri::command]
pub async fn rebase_branch(
    app: AppHandle,
    path: String,
    branch: String,
    onto: String,
) -> RebaseResult {
    blocking(move || {
        Ok(rebase_branch_recorded(
            &app.state::<UndoJournals>(),
            &app,
            &path,
            &branch,
            &onto,
        ))
    })
    .await
    .unwrap_or_else(|message| RebaseResult::Error { message })
}

/// Move HEAD to `sha` with the given reset mode.
#[tauri::command]
pub async fn reset_to_commit(
    app: AppHandle,
    path: String,
    sha: String,
    mode: String,
) -> ResetResult {
    blocking(move || {
        Ok(reset_to_commit_recorded(
            &app.state::<UndoJournals>(),
            &app,
            &path,
            &sha,
            &mode,
        ))
    })
    .await
    .unwrap_or_else(|message| ResetResult::Error { message })
}

// ── Interactive rebase ────────────────────────────────────────────────────────

fn get_rebase_todo_inner(path: &str, base: &str) -> Result<Vec<RebaseTodoEntry>, String> {
    validate_repo_path(path)?;
    validate_revision(base)?;

    let output = GitCmd::in_repo(path)
        .args(["log", "--format=%H%x00%s", &format!("{base}..HEAD")])
        .output()?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("unknown revision") || stderr.contains("bad revision") {
            return Ok(vec![]);
        }
        return Err(stderr.trim().to_string());
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut entries: Vec<RebaseTodoEntry> = stdout
        .lines()
        .filter_map(|line| line.split_once('\u{0}'))
        .map(|(sha, message)| RebaseTodoEntry {
            action: "pick".to_string(),
            sha: sha.trim().to_string(),
            message: message.to_string(),
        })
        .collect();

    // `git log` is newest-first; a rebase todo is oldest-first.
    entries.reverse();
    Ok(entries)
}

/// A temp directory that removes itself, so a failed rebase leaves no litter.
/// It must outlive the `git rebase` call that reads the files it holds.
struct Scratch(TempDir);

impl Scratch {
    fn new(prefix: &str) -> Result<Self, String> {
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir()
            .map(Self)
            .map_err(|e| format!("cannot create temporary directory: {e}"))
    }

    fn write(&self, name: &str, contents: &str) -> Result<String, String> {
        let file = self.0.path().join(name);
        std::fs::write(&file, contents).map_err(|e| format!("cannot write {name}: {e}"))?;
        Ok(git_path(&file))
    }
}

/// Quote a path for the single-quoted argument of a `sh -c` command line.
fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Build the rebase todo plus the message files it references.
///
/// `reword` and `squash` need a commit message that no todo line can carry, so
/// each becomes an `exec git commit --amend -F <file>`: the message lives in a
/// file, which means it may span multiple lines and contain any character git
/// accepts, and no editor is ever launched.
fn build_todo(scratch: &Scratch, entries: &[RebaseTodoEntry]) -> Result<String, String> {
    let mut todo = String::new();
    for (index, entry) in entries.iter().enumerate() {
        if !REBASE_ACTIONS.contains(&entry.action.as_str()) {
            return Err(format!("unsupported rebase action: {}", entry.action));
        }
        validate_sha(&entry.sha)?;
        validate_message(&entry.message)?;

        let line_action = match entry.action.as_str() {
            "reword" => "pick",
            "squash" => "fixup",
            other => other,
        };
        // The message is deliberately left off the todo line: git ignores it,
        // and keeping it out removes any way for it to inject a second line.
        todo.push_str(line_action);
        todo.push(' ');
        todo.push_str(&entry.sha);
        todo.push('\n');

        if matches!(entry.action.as_str(), "reword" | "squash") {
            let file = scratch.write(&format!("msg-{index:04}.txt"), &entry.message)?;
            todo.push_str(&format!(
                "exec git commit --amend --no-edit -F {}\n",
                sh_quote(&file)
            ));
        }
    }
    Ok(todo)
}

fn apply_rebase_inner(
    path: &str,
    base: &str,
    entries: &[RebaseTodoEntry],
) -> Result<RebaseResult, String> {
    validate_repo_path(path)?;
    validate_revision(base)?;
    if entries.is_empty() {
        return Err("the rebase todo is empty".to_string());
    }

    let scratch = Scratch::new("yorumerge-rebase")?;
    let todo = build_todo(&scratch, entries)?;
    let todo_file = scratch.write("todo.txt", &todo)?;

    let output = GitCmd::in_repo(path)
        .args(["rebase", "-i", base])
        // git runs both editors through a shell, so a forward-slashed, quoted
        // path works identically on Windows and Linux.
        .env(
            "GIT_SEQUENCE_EDITOR",
            format!("cp {}", sh_quote(&todo_file)),
        )
        .env("GIT_EDITOR", "true")
        .output()?;

    let combined = combined_output(&output);

    let files = conflicted_files(path)?;
    if !files.is_empty() {
        return Ok(RebaseResult::Conflicts { files });
    }
    // `edit` and `break` stop a rebase without failing; the sequencer commands
    // take over from here.
    if rebase_in_progress(path) {
        return Ok(RebaseResult::Paused {
            message: combined.trim().to_string(),
        });
    }
    if !output.status.success() {
        return Ok(RebaseResult::Error {
            message: combined.trim().to_string(),
        });
    }
    Ok(RebaseResult::Rebased)
}

pub(crate) fn apply_rebase_recorded(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
    base: &str,
    entries: &[RebaseTodoEntry],
) -> Result<RebaseResult, String> {
    undo::recorded(journals, events, path, || {
        let tip = BranchTip::checked_out(path);
        let result = match apply_rebase_inner(path, base, entries) {
            Ok(result) => result,
            Err(message) => return (Err(message), None),
        };
        let entry = tip.and_then(|tip| {
            let kind = OperationKind::InteractiveRebase;
            let label = format!("Interactive rebase {}", tip.branch);
            match result {
                RebaseResult::Rebased => tip.completed(path, kind, &label),
                RebaseResult::Conflicts { .. } | RebaseResult::Paused { .. } => {
                    Some(tip.stopped(kind, &label))
                }
                _ => None,
            }
        });
        (Ok(result), entry)
    })
}

/// Commits between `base` and `HEAD`, oldest first, all set to `pick`.
#[tauri::command]
pub async fn get_rebase_todo(path: String, base: String) -> Result<Vec<RebaseTodoEntry>, String> {
    blocking(move || get_rebase_todo_inner(&path, &base)).await
}

/// Run an interactive rebase from `base` with the supplied todo.
#[tauri::command]
pub async fn apply_rebase(
    app: AppHandle,
    path: String,
    base: String,
    entries: Vec<RebaseTodoEntry>,
) -> Result<RebaseResult, String> {
    blocking(move || {
        apply_rebase_recorded(&app.state::<UndoJournals>(), &app, &path, &base, &entries)
    })
    .await
}

// ── blame ─────────────────────────────────────────────────────────────────────

/// Parse `git blame --porcelain` into per-line annotations.
///
/// Porcelain output gives a commit's metadata only the first time the commit
/// appears, and the result keeps it that way: every line points at one shared
/// entry instead of repeating sha, author and summary.
fn parse_blame_porcelain(output: &str) -> BlameResult {
    let mut commits: Vec<BlameCommit> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut result = Vec::new();
    let mut lines = output.lines();

    while let Some(header) = lines.next() {
        let parts: Vec<&str> = header.split_whitespace().collect();
        if parts.len() < 3 {
            continue;
        }
        let sha = parts[0];
        if sha.len() != 40 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let line_no: usize = parts[2].parse().unwrap_or(0);
        let commit = *index.entry(sha.to_string()).or_insert_with(|| {
            commits.push(BlameCommit {
                sha: sha.to_string(),
                author: String::new(),
                time: 0,
                message: String::new(),
            });
            commits.len() - 1
        });

        let mut content = None;
        for meta in &mut lines {
            let entry = &mut commits[commit];
            if let Some(rest) = meta.strip_prefix('\t') {
                content = Some(rest.to_string());
                break;
            } else if let Some(value) = meta.strip_prefix("author ") {
                entry.author = value.to_string();
            } else if let Some(value) = meta.strip_prefix("author-time ") {
                entry.time = value.parse().unwrap_or(0);
            } else if let Some(value) = meta.strip_prefix("summary ") {
                entry.message = value.to_string();
            }
        }
        let Some(content) = content else {
            break;
        };

        result.push(BlameRow {
            commit,
            line_no,
            content,
        });
    }

    BlameResult {
        commits,
        lines: result,
    }
}

fn blame_file_inner(path: &str, file: &str, rev: Option<&str>) -> Result<BlameResult, String> {
    validate_repo_path(path)?;
    validate_pathspec(file)?;
    if let Some(rev) = rev {
        validate_revision(rev)?;
    }

    let mut cmd = GitCmd::in_repo(path).args(["blame", "--porcelain"]);
    if let Some(rev) = rev {
        cmd = cmd.arg(rev);
    }
    let output = cmd.arg("--").arg(file).run()?;
    let mut blame = parse_blame_porcelain(&output);
    blame.lines.sort_by_key(|l| l.line_no);
    Ok(blame)
}

/// Per-line blame annotations for `file`, in the work tree or at `rev`.
#[tauri::command]
pub async fn blame_file(
    path: String,
    file: String,
    rev: Option<String>,
) -> Result<BlameResult, String> {
    blocking(move || blame_file_inner(&path, &file, rev.as_deref())).await
}

// ── file history ──────────────────────────────────────────────────────────────

fn file_history_inner(path: &str, file: &str, limit: usize) -> Result<Vec<CommitInfo>, String> {
    validate_repo_path(path)?;
    validate_pathspec(file)?;

    let stdout = GitCmd::in_repo(path)
        .args(["log", "--follow", "--decorate=full", LOG_FORMAT])
        .arg(format!("--max-count={}", limit.max(1)))
        .arg("--")
        .arg(file)
        .run()?;
    Ok(parse_log_output(&stdout))
}

/// The newest `limit` commits touching `file`, following renames.
#[tauri::command]
pub async fn file_history(
    path: String,
    file: String,
    limit: usize,
) -> Result<Vec<CommitInfo>, String> {
    blocking(move || file_history_inner(&path, &file, limit)).await
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::git::test_support::{git_ok, init_repo, write_file};

    fn commit_file(path: &str, file: &str, content: &str, message: &str) {
        write_file(path, file, content);
        git_ok(path, &["add", "."]);
        git_ok(path, &["commit", "-m", message]);
    }

    fn head(path: &str) -> String {
        git_ok(path, &["rev-parse", "HEAD"])
    }

    fn subjects(path: &str) -> Vec<String> {
        git_ok(path, &["log", "--format=%s"])
            .lines()
            .map(|s| s.to_string())
            .collect()
    }

    // ── cherry-pick / revert ─────────────────────────────────────────────────

    #[test]
    fn cherry_pick_applies_a_commit_from_another_branch() {
        let (_dir, path) = init_repo();
        git_ok(&path, &["checkout", "-b", "feature"]);
        commit_file(&path, "b.txt", "feature content\n", "add b");
        let sha = head(&path);
        git_ok(&path, &["checkout", "main"]);

        assert_eq!(
            cherry_pick_inner(&path, &sha).unwrap(),
            PatchApplyResult::Applied
        );
        assert!(Path::new(&path).join("b.txt").exists());
    }

    #[test]
    fn a_cherry_pick_conflict_is_left_for_the_user_to_resolve() {
        let (_dir, path) = init_repo();
        git_ok(&path, &["checkout", "-b", "feature"]);
        commit_file(&path, "a.txt", "feature\n", "feature edits a");
        let sha = head(&path);
        git_ok(&path, &["checkout", "main"]);
        commit_file(&path, "a.txt", "main\n", "main edits a");

        let result = cherry_pick_inner(&path, &sha).unwrap();

        assert_eq!(
            result,
            PatchApplyResult::Conflicts {
                files: vec!["a.txt".to_string()]
            }
        );
        // The sequencer must still be running: nothing was aborted behind the
        // user's back.
        assert!(Path::new(&path)
            .join(".git")
            .join("CHERRY_PICK_HEAD")
            .exists());
    }

    #[test]
    fn revert_creates_an_inverse_commit() {
        let (_dir, path) = init_repo();
        commit_file(&path, "b.txt", "to be reverted\n", "add b");
        let sha = head(&path);
        let before = subjects(&path).len();

        assert_eq!(
            revert_commit_inner(&path, &sha).unwrap(),
            PatchApplyResult::Applied
        );
        assert_eq!(subjects(&path).len(), before + 1);
        assert!(!Path::new(&path).join("b.txt").exists());
    }

    #[test]
    fn reverting_a_merge_picks_the_first_parent() {
        let (_dir, path) = init_repo();
        git_ok(&path, &["checkout", "-b", "feature"]);
        commit_file(&path, "b.txt", "feature\n", "feature");
        git_ok(&path, &["checkout", "main"]);
        commit_file(&path, "c.txt", "main\n", "main");
        git_ok(&path, &["merge", "--no-ff", "--no-edit", "feature"]);

        let merge_sha = head(&path);
        assert_eq!(parents(&path, &merge_sha).unwrap().len(), 2);

        assert_eq!(
            revert_commit_inner(&path, &merge_sha).unwrap(),
            PatchApplyResult::Applied
        );
        // The feature side is undone; the mainline commit stays.
        assert!(!Path::new(&path).join("b.txt").exists());
        assert!(Path::new(&path).join("c.txt").exists());
    }

    // ── rebase / reset ───────────────────────────────────────────────────────

    #[test]
    fn rebase_moves_a_branch_onto_another() {
        let (_dir, path) = init_repo();
        git_ok(&path, &["checkout", "-b", "feature"]);
        commit_file(&path, "feature.txt", "feature\n", "feature work");
        git_ok(&path, &["checkout", "main"]);
        commit_file(&path, "main.txt", "main\n", "main work");

        assert_eq!(
            rebase_branch_inner(&path, "feature", "main"),
            RebaseResult::Rebased
        );
        assert_eq!(git_ok(&path, &["branch", "--show-current"]), "feature");
        assert!(Path::new(&path).join("main.txt").exists());
    }

    #[test]
    fn rebase_reports_up_to_date_and_conflicts() {
        let (_dir, path) = init_repo();
        assert_eq!(
            rebase_branch_inner(&path, "main", "main"),
            RebaseResult::UpToDate
        );

        git_ok(&path, &["checkout", "-b", "feature"]);
        commit_file(&path, "a.txt", "feature\n", "feature edits a");
        git_ok(&path, &["checkout", "main"]);
        commit_file(&path, "a.txt", "main\n", "main edits a");

        assert_eq!(
            rebase_branch_inner(&path, "feature", "main"),
            RebaseResult::Conflicts {
                files: vec!["a.txt".to_string()]
            }
        );
    }

    #[test]
    fn rebase_reports_validation_errors() {
        let (_dir, path) = init_repo();
        assert!(matches!(
            rebase_branch_inner(&path, "-bad", "main"),
            RebaseResult::Error { .. }
        ));
    }

    #[test]
    fn reset_accepts_every_mode_and_rejects_the_rest() {
        for mode in ["soft", "mixed", "hard"] {
            let (_dir, path) = init_repo();
            let base = head(&path);
            commit_file(&path, "b.txt", mode, "mode commit");

            assert_eq!(
                reset_to_commit_inner(&path, &base, mode),
                ResetResult::Reset {
                    mode: mode.to_string()
                }
            );
            assert_eq!(head(&path), base);
        }

        let (_dir, path) = init_repo();
        assert!(matches!(
            reset_to_commit_inner(&path, &head(&path), "merge"),
            ResetResult::Error { .. }
        ));
        assert!(matches!(
            reset_to_commit_inner(&path, "not-a-sha", "hard"),
            ResetResult::Error { .. }
        ));
    }

    // ── interactive rebase ───────────────────────────────────────────────────

    fn three_commit_repo() -> (tempfile::TempDir, String) {
        let (dir, path) = init_repo();
        commit_file(&path, "b.txt", "b\n", "commit two");
        commit_file(&path, "c.txt", "c\n", "commit three");
        (dir, path)
    }

    #[test]
    fn the_todo_starts_as_all_picks_oldest_first() {
        let (_dir, path) = three_commit_repo();

        let todo = get_rebase_todo_inner(&path, "HEAD~2").unwrap();

        assert_eq!(todo.len(), 2);
        assert!(todo.iter().all(|e| e.action == "pick"));
        assert_eq!(todo[0].message, "commit two");
        assert_eq!(todo[1].message, "commit three");
        assert_eq!(todo[0].sha.len(), 40);
    }

    #[test]
    fn applying_an_unchanged_todo_keeps_every_commit() {
        let (_dir, path) = three_commit_repo();
        let todo = get_rebase_todo_inner(&path, "HEAD~2").unwrap();

        assert_eq!(
            apply_rebase_inner(&path, "HEAD~2", &todo).unwrap(),
            RebaseResult::Rebased
        );
        assert_eq!(subjects(&path), ["commit three", "commit two", "init"]);
    }

    #[test]
    fn dropping_an_entry_removes_that_commit() {
        let (_dir, path) = three_commit_repo();
        let mut todo = get_rebase_todo_inner(&path, "HEAD~2").unwrap();
        todo[0].action = "drop".to_string();

        assert_eq!(
            apply_rebase_inner(&path, "HEAD~2", &todo).unwrap(),
            RebaseResult::Rebased
        );
        assert_eq!(subjects(&path), ["commit three", "init"]);
        assert!(!Path::new(&path).join("b.txt").exists());
    }

    #[test]
    fn rewording_replaces_the_message_including_a_body() {
        let (_dir, path) = three_commit_repo();
        let mut todo = get_rebase_todo_inner(&path, "HEAD~2").unwrap();
        todo[0].action = "reword".to_string();
        todo[0].message = "feat: mensaje reescrito\n\nCon cuerpo en español.\n".to_string();

        assert_eq!(
            apply_rebase_inner(&path, "HEAD~2", &todo).unwrap(),
            RebaseResult::Rebased
        );

        let message = git_ok(&path, &["log", "--format=%B", "-1", "HEAD~1"]);
        assert!(
            message.starts_with("feat: mensaje reescrito"),
            "got: {message}"
        );
        assert!(message.contains("Con cuerpo en español."), "got: {message}");
        assert_eq!(subjects(&path).len(), 3);
    }

    #[test]
    fn squashing_merges_the_commit_into_its_parent() {
        let (_dir, path) = three_commit_repo();
        let mut todo = get_rebase_todo_inner(&path, "HEAD~2").unwrap();
        todo[1].action = "squash".to_string();
        todo[1].message = "commit two and three".to_string();

        assert_eq!(
            apply_rebase_inner(&path, "HEAD~2", &todo).unwrap(),
            RebaseResult::Rebased
        );
        assert_eq!(subjects(&path), ["commit two and three", "init"]);
        assert!(Path::new(&path).join("b.txt").exists());
        assert!(Path::new(&path).join("c.txt").exists());
    }

    #[test]
    fn an_edit_entry_pauses_the_rebase_instead_of_failing() {
        let (_dir, path) = three_commit_repo();
        let mut todo = get_rebase_todo_inner(&path, "HEAD~2").unwrap();
        todo[0].action = "edit".to_string();

        let result = apply_rebase_inner(&path, "HEAD~2", &todo).unwrap();

        assert!(
            matches!(result, RebaseResult::Paused { .. }),
            "expected Paused, got {result:?}"
        );
        assert!(rebase_in_progress(&path));
        git_ok(&path, &["rebase", "--abort"]);
    }

    #[test]
    fn an_interactive_rebase_conflict_is_reported_without_aborting() {
        let (_dir, path) = init_repo();
        commit_file(&path, "a.txt", "second\n", "second");
        git_ok(&path, &["checkout", "-b", "feature"]);
        commit_file(&path, "a.txt", "feature\n", "feature");

        // Rewrite the commit the feature branch is based on so replaying it
        // conflicts.
        git_ok(&path, &["checkout", "main"]);
        commit_file(&path, "a.txt", "diverged\n", "diverged");
        git_ok(&path, &["checkout", "feature"]);

        let entries = vec![RebaseTodoEntry {
            action: "pick".to_string(),
            sha: head(&path),
            message: "feature".to_string(),
        }];
        let result = apply_rebase_inner(&path, "main", &entries).unwrap();

        assert!(
            matches!(result, RebaseResult::Conflicts { .. }),
            "expected Conflicts, got {result:?}"
        );
        assert!(rebase_in_progress(&path));
        git_ok(&path, &["rebase", "--abort"]);
    }

    #[test]
    fn unknown_actions_and_bad_shas_never_reach_git() {
        let (_dir, path) = three_commit_repo();
        let mut todo = get_rebase_todo_inner(&path, "HEAD~2").unwrap();

        let mut evil = todo.clone();
        evil[0].action = "exec rm -rf /".to_string();
        let err = apply_rebase_inner(&path, "HEAD~2", &evil).unwrap_err();
        assert!(err.contains("unsupported rebase action"), "got: {err}");

        todo[0].sha = "not-a-sha".to_string();
        assert!(apply_rebase_inner(&path, "HEAD~2", &todo).is_err());

        assert!(apply_rebase_inner(&path, "HEAD~2", &[]).is_err());
    }

    #[test]
    fn a_message_cannot_inject_a_second_todo_line() {
        let scratch = Scratch::new("yorumerge-test").unwrap();
        let entries = vec![RebaseTodoEntry {
            action: "pick".to_string(),
            sha: "a".repeat(40),
            message: "innocent\nexec touch pwned".to_string(),
        }];

        let todo = build_todo(&scratch, &entries).unwrap();

        assert_eq!(todo, format!("pick {}\n", "a".repeat(40)));
        assert!(!todo.contains("pwned"));
    }

    #[test]
    fn sh_quoting_survives_an_apostrophe() {
        assert_eq!(sh_quote("/tmp/it's here"), "'/tmp/it'\\''s here'");
    }

    #[test]
    fn the_scratch_directory_is_removed_afterwards() {
        let dir = {
            let scratch = Scratch::new("yorumerge-test").unwrap();
            scratch.write("todo.txt", "pick abc\n").unwrap();
            scratch.0.path().to_path_buf()
        };
        assert!(!dir.exists());
    }

    // ── blame / history ──────────────────────────────────────────────────────

    #[test]
    fn blame_annotates_every_line() {
        let (_dir, path) = init_repo();
        let blame = blame_file_inner(&path, "a.txt", None).unwrap();

        assert_eq!(blame.lines.len(), 1);
        assert_eq!(blame.lines[0].line_no, 1);
        assert_eq!(blame.lines[0].content, "v1");
        let commit = &blame.commits[blame.lines[0].commit];
        assert_eq!(commit.author, "Test User");
        assert_eq!(commit.message, "init");
        assert_eq!(commit.sha.len(), 40);
    }

    #[test]
    fn blame_sends_each_commit_once() {
        let (_dir, path) = init_repo();
        commit_file(&path, "a.txt", "v1\nv2\nv3\n", "second");
        commit_file(&path, "a.txt", "v1\nv2\nv3\nv4\n", "third");

        let blame = blame_file_inner(&path, "a.txt", None).unwrap();

        assert_eq!(blame.commits.len(), 3);
        let messages: Vec<&str> = blame
            .lines
            .iter()
            .map(|line| blame.commits[line.commit].message.as_str())
            .collect();
        assert_eq!(messages, ["init", "second", "second", "third"]);
        assert!(blame
            .commits
            .iter()
            .all(|c| c.author == "Test User" && c.time > 0));
    }

    #[test]
    fn blame_at_a_revision_reads_that_revision() {
        let (_dir, path) = init_repo();
        let first = head(&path);
        commit_file(&path, "a.txt", "v1\nv2\n", "second");

        let old = blame_file_inner(&path, "a.txt", Some(&first)).unwrap();
        assert_eq!(old.lines.len(), 1);
        assert_eq!(old.lines[0].content, "v1");

        let current = blame_file_inner(&path, "a.txt", None).unwrap();
        assert_eq!(current.lines.len(), 2);
        assert_eq!(current.lines[1].content, "v2");

        assert!(blame_file_inner(&path, "a.txt", Some("--exec=calc")).is_err());
    }

    #[test]
    fn file_history_follows_a_rename() {
        let (_dir, path) = init_repo();
        commit_file(
            &path,
            "a.txt",
            "v2 with enough content to match\n",
            "update a",
        );
        git_ok(&path, &["mv", "a.txt", "señal ñ.txt"]);
        git_ok(&path, &["commit", "-m", "rename a"]);

        let history = file_history_inner(&path, "señal ñ.txt", 1000).unwrap();

        assert!(history.len() >= 3, "got {} entries", history.len());
        assert_eq!(history[0].message, "rename a");
        assert!(history.iter().any(|c| c.message == "init"));

        let newest = file_history_inner(&path, "señal ñ.txt", 2).unwrap();
        assert_eq!(newest.len(), 2);
        assert_eq!(newest[0].message, "rename a");
    }

    #[test]
    fn history_and_blame_reject_traversal() {
        let (_dir, path) = init_repo();
        assert!(file_history_inner(&path, "../escape", 10).is_err());
        assert!(blame_file_inner(&path, "../escape", None).is_err());
    }

    // ── Recording into the undo journal (T9) ──────────────────────────────────

    use crate::commands::history::testutil::conflict_repo;
    use crate::undo::{JournalEntry, OperationKind, RecordedEvents, RefPosition};

    const DIRTY: &[u8] = b"dirty\r\nno trailing newline";

    fn branch_moved(branch: &str, before: &str, after: &str) -> Vec<RefPosition> {
        vec![RefPosition {
            name: format!("refs/heads/{branch}"),
            before: Some(before.into()),
            after: Some(after.into()),
        }]
    }

    fn tip(path: &str, branch: &str) -> String {
        git_ok(path, &["rev-parse", branch])
    }

    fn short(sha: &str) -> &str {
        &sha[..7]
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
            j.undo_top_mut()
                .cloned()
                .expect("an entry on the undo half")
        })
    }

    fn assert_one_event_for(events: &RecordedEvents, path: &str, entry: &JournalEntry) {
        let all = events.all();
        assert_eq!(all.len(), 1, "expected one undo-stack-changed, got {all:?}");
        assert_eq!(all[0].path, path);
        assert_eq!(all[0].undo_label.as_deref(), Some(entry.label.as_str()));
        assert_eq!(all[0].undo_kind, Some(entry.kind));
    }

    fn assert_nothing_recorded(journals: &UndoJournals, events: &RecordedEvents, path: &str) {
        assert_eq!(stack(journals, path), Vec::<String>::new());
        assert!(
            events.all().is_empty(),
            "no event expected: {:?}",
            events.all()
        );
    }

    /// A stopped operation is on the stack, not undoable yet, and nobody was told.
    fn assert_pending(
        journals: &UndoJournals,
        events: &RecordedEvents,
        path: &str,
        kind: OperationKind,
        label: &str,
        branch: &str,
        before: &str,
    ) {
        let entry = only_entry(journals, path);
        assert!(
            entry.pending,
            "a stopped operation must be pending: {entry:?}"
        );
        assert_eq!(entry.kind, kind);
        assert_eq!(entry.label, label);
        assert_eq!(entry.refs.len(), 1, "{:?}", entry.refs);
        assert_eq!(entry.refs[0].name, format!("refs/heads/{branch}"));
        assert_eq!(entry.refs[0].before.as_deref(), Some(before));
        assert!(
            events.all().is_empty(),
            "no event while stopped: {:?}",
            events.all()
        );
    }

    fn saved_discards(path: &str) -> Vec<String> {
        let store = Path::new(path).join(".git/yoru-merge/discards");
        std::fs::read_dir(store)
            .map(|dir| {
                dir.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Keeps `path` unreadable for as long as the returned guard lives.
    #[cfg(windows)]
    fn lock_against_reading(path: &Path) -> impl Sized {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .expect("lock file")
    }

    #[cfg(unix)]
    fn lock_against_reading(path: &Path) -> impl Sized {
        use std::os::unix::fs::PermissionsExt;

        struct Unlock(std::path::PathBuf);
        impl Drop for Unlock {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o644));
            }
        }

        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        Unlock(path.to_path_buf())
    }

    /// `main` one commit past `init`; returns (`init` sha, `main` tip).
    fn two_commits(path: &str) -> (String, String) {
        let target = head(path);
        commit_file(path, "b.txt", "second\n", "second");
        (target, head(path))
    }

    // reset

    #[test]
    fn a_soft_or_mixed_reset_is_recorded_with_the_branch_before_and_after_it() {
        for (mode, kind) in [
            ("soft", OperationKind::ResetSoft),
            ("mixed", OperationKind::ResetMixed),
        ] {
            let (_dir, path) = init_repo();
            let (target, before) = two_commits(&path);
            let journals = UndoJournals::default();
            let events = RecordedEvents::default();

            let result = reset_to_commit_recorded(&journals, &events, &path, &target, mode);

            assert_eq!(result, ResetResult::Reset { mode: mode.into() });
            let entry = only_entry(&journals, &path);
            assert_eq!(entry.kind, kind, "mode {mode}");
            assert_eq!(entry.label, format!("Reset main to {}", short(&target)));
            assert_eq!(entry.refs, branch_moved("main", &before, &target));
            assert_eq!(entry.head_branch.as_deref(), Some("main"));
            assert_eq!(entry.saved_discard_id, None);
            assert!(!entry.pending);
            assert_one_event_for(&events, &path, &entry);
        }
    }

    #[test]
    fn a_hard_reset_on_a_clean_tree_keeps_no_saved_discard() {
        let (_dir, path) = init_repo();
        let (target, before) = two_commits(&path);
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = reset_to_commit_recorded(&journals, &events, &path, &target, "hard");

        assert_eq!(
            result,
            ResetResult::Reset {
                mode: "hard".into()
            }
        );
        let entry = only_entry(&journals, &path);
        assert_eq!(entry.kind, OperationKind::ResetHard);
        assert_eq!(entry.label, format!("Reset main to {}", short(&target)));
        assert_eq!(entry.refs, branch_moved("main", &before, &target));
        assert_eq!(entry.head_branch.as_deref(), Some("main"));
        assert_eq!(entry.saved_discard_id, None);
        assert_eq!(saved_discards(&path), Vec::<String>::new());
        assert_one_event_for(&events, &path, &entry);
    }

    #[test]
    fn a_hard_reset_over_changes_keeps_them_as_a_saved_discard_first() {
        let (_dir, path) = init_repo();
        let (target, before) = two_commits(&path);
        std::fs::write(Path::new(&path).join("a.txt"), DIRTY).unwrap();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = reset_to_commit_recorded(&journals, &events, &path, &target, "hard");

        assert_eq!(
            result,
            ResetResult::Reset {
                mode: "hard".into()
            }
        );
        assert_eq!(head(&path), target);
        assert_eq!(
            std::fs::read_to_string(Path::new(&path).join("a.txt")).unwrap(),
            "v1\n"
        );
        let entry = only_entry(&journals, &path);
        assert_eq!(entry.kind, OperationKind::ResetHard);
        assert_eq!(entry.refs, branch_moved("main", &before, &target));
        let id = entry.saved_discard_id.clone().expect("a saved discard id");
        assert_eq!(saved_discards(&path), std::slice::from_ref(&id));
        // The copy holds bytes the reset destroyed, so it was taken before git ran.
        let copy = Path::new(&path)
            .join(".git/yoru-merge/discards")
            .join(&id)
            .join("files/a.txt");
        assert_eq!(std::fs::read(copy).unwrap(), DIRTY);
        assert_one_event_for(&events, &path, &entry);
    }

    #[test]
    fn a_hard_reset_whose_changes_cannot_be_kept_resets_nothing_and_names_the_file() {
        let (_dir, path) = init_repo();
        let (target, before) = two_commits(&path);
        let file = Path::new(&path).join("a.txt");
        std::fs::write(&file, DIRTY).unwrap();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = {
            let _lock = lock_against_reading(&file);
            reset_to_commit_recorded(&journals, &events, &path, &target, "hard")
        };

        match &result {
            ResetResult::Error { message } => {
                assert!(
                    message.contains("a.txt"),
                    "message must name the file: {message}"
                )
            }
            other => panic!("expected ResetResult::Error, got {other:?}"),
        }
        assert_eq!(head(&path), before);
        assert!(Path::new(&path).join("b.txt").exists());
        assert_eq!(std::fs::read(&file).unwrap(), DIRTY);
        assert_eq!(saved_discards(&path), Vec::<String>::new());
        assert_nothing_recorded(&journals, &events, &path);
    }

    #[test]
    fn a_hard_reset_git_refuses_before_touching_the_tree_leaves_no_saved_discard() {
        let (_dir, path) = init_repo();
        let (_, before) = two_commits(&path);
        let file = Path::new(&path).join("a.txt");
        std::fs::write(&file, DIRTY).unwrap();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = reset_to_commit_recorded(
            &journals,
            &events,
            &path,
            "0123456789abcdef0123456789abcdef01234567",
            "hard",
        );

        let ResetResult::Error { message } = result else {
            panic!("expected ResetResult::Error, got {result:?}");
        };
        assert!(!message.contains("Recent discards"), "{message}");
        assert_eq!(head(&path), before);
        assert_eq!(std::fs::read(&file).unwrap(), DIRTY);
        assert_eq!(saved_discards(&path), Vec::<String>::new());
        assert_nothing_recorded(&journals, &events, &path);
    }

    #[test]
    fn a_failed_reset_records_nothing() {
        let (_dir, path) = init_repo();
        let (target, _) = two_commits(&path);
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let bad_mode = reset_to_commit_recorded(&journals, &events, &path, &target, "keep");
        let unknown = reset_to_commit_recorded(
            &journals,
            &events,
            &path,
            "0123456789abcdef0123456789abcdef01234567",
            "soft",
        );

        assert!(
            matches!(bad_mode, ResetResult::Error { .. }),
            "{bad_mode:?}"
        );
        assert!(matches!(unknown, ResetResult::Error { .. }), "{unknown:?}");
        assert_nothing_recorded(&journals, &events, &path);
    }

    // rebase

    #[test]
    fn a_rebase_is_recorded_against_the_rebased_branch() {
        let (_dir, path) = init_repo();
        git_ok(&path, &["checkout", "-b", "feature"]);
        commit_file(&path, "c.txt", "feature\n", "feature work");
        let before = tip(&path, "feature");
        git_ok(&path, &["checkout", "main"]);
        commit_file(&path, "b.txt", "main\n", "main work");
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = rebase_branch_recorded(&journals, &events, &path, "feature", "main");

        assert_eq!(result, RebaseResult::Rebased);
        let after = tip(&path, "feature");
        assert_ne!(after, before);
        let entry = only_entry(&journals, &path);
        assert_eq!(entry.kind, OperationKind::Rebase);
        assert_eq!(entry.label, "Rebase feature");
        assert_eq!(entry.refs, branch_moved("feature", &before, &after));
        assert_eq!(entry.head_branch.as_deref(), Some("feature"));
        assert!(!entry.pending);
        assert_one_event_for(&events, &path, &entry);
    }

    #[test]
    fn a_failed_rebase_records_nothing() {
        let (_dir, path) = init_repo();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = rebase_branch_recorded(&journals, &events, &path, "main", "no-such-branch");

        assert!(
            matches!(
                result,
                RebaseResult::NotPossible | RebaseResult::Error { .. }
            ),
            "{result:?}"
        );
        assert_nothing_recorded(&journals, &events, &path);
    }

    #[test]
    fn a_rebase_stopped_on_conflicts_leaves_a_pending_entry_and_emits_nothing() {
        let (_dir, path) = conflict_repo();
        let before = tip(&path, "main");
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = rebase_branch_recorded(&journals, &events, &path, "main", "feature");

        assert!(
            matches!(result, RebaseResult::Conflicts { .. }),
            "{result:?}"
        );
        assert_pending(
            &journals,
            &events,
            &path,
            OperationKind::Rebase,
            "Rebase main",
            "main",
            &before,
        );
    }

    // interactive rebase

    fn todo_dropping_the_last(path: &str, base: &str) -> Vec<RebaseTodoEntry> {
        let mut entries = get_rebase_todo_inner(path, base).unwrap();
        entries.last_mut().unwrap().action = "drop".into();
        entries
    }

    #[test]
    fn an_interactive_rebase_is_recorded_against_the_checked_out_branch() {
        let (_dir, path) = init_repo();
        let base = head(&path);
        commit_file(&path, "b.txt", "b\n", "add b");
        commit_file(&path, "c.txt", "c\n", "add c");
        let before = head(&path);
        let entries = todo_dropping_the_last(&path, &base);
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = apply_rebase_recorded(&journals, &events, &path, &base, &entries).unwrap();

        assert_eq!(result, RebaseResult::Rebased);
        let after = head(&path);
        let entry = only_entry(&journals, &path);
        assert_eq!(entry.kind, OperationKind::InteractiveRebase);
        assert_eq!(entry.label, "Interactive rebase main");
        assert_eq!(entry.refs, branch_moved("main", &before, &after));
        assert_eq!(entry.head_branch.as_deref(), Some("main"));
        assert!(!entry.pending);
        assert_one_event_for(&events, &path, &entry);
    }

    #[test]
    fn a_failed_interactive_rebase_records_nothing() {
        let (_dir, path) = init_repo();
        let base = head(&path);
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        assert!(apply_rebase_recorded(&journals, &events, &path, &base, &[]).is_err());
        assert_nothing_recorded(&journals, &events, &path);
    }

    #[test]
    fn an_interactive_rebase_paused_on_edit_leaves_a_pending_entry_and_emits_nothing() {
        let (_dir, path) = init_repo();
        let base = head(&path);
        commit_file(&path, "b.txt", "b\n", "add b");
        commit_file(&path, "c.txt", "c\n", "add c");
        let before = head(&path);
        let mut entries = get_rebase_todo_inner(&path, &base).unwrap();
        entries[0].action = "edit".into();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = apply_rebase_recorded(&journals, &events, &path, &base, &entries).unwrap();

        assert!(matches!(result, RebaseResult::Paused { .. }), "{result:?}");
        assert_pending(
            &journals,
            &events,
            &path,
            OperationKind::InteractiveRebase,
            "Interactive rebase main",
            "main",
            &before,
        );
    }

    // cherry-pick / revert

    #[test]
    fn a_cherry_pick_is_recorded_by_the_picked_commit() {
        let (_dir, path) = init_repo();
        git_ok(&path, &["checkout", "-b", "feature"]);
        commit_file(&path, "b.txt", "feature content\n", "add b");
        let picked = head(&path);
        git_ok(&path, &["checkout", "main"]);
        let before = head(&path);
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = cherry_pick_recorded(&journals, &events, &path, &picked).unwrap();

        assert_eq!(result, PatchApplyResult::Applied);
        let entry = only_entry(&journals, &path);
        assert_eq!(entry.kind, OperationKind::CherryPick);
        assert_eq!(entry.label, format!("Cherry-pick {}", short(&picked)));
        assert_eq!(entry.refs, branch_moved("main", &before, &head(&path)));
        assert_eq!(entry.head_branch.as_deref(), Some("main"));
        assert_one_event_for(&events, &path, &entry);
    }

    #[test]
    fn a_failed_cherry_pick_records_nothing() {
        let (_dir, path) = init_repo();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = cherry_pick_recorded(
            &journals,
            &events,
            &path,
            "0123456789abcdef0123456789abcdef01234567",
        );

        assert!(
            matches!(result, Err(_) | Ok(PatchApplyResult::Error { .. })),
            "{result:?}"
        );
        assert_nothing_recorded(&journals, &events, &path);
    }

    #[test]
    fn a_cherry_pick_stopped_on_conflicts_leaves_a_pending_entry_and_emits_nothing() {
        let (_dir, path) = conflict_repo();
        let picked = tip(&path, "feature");
        let before = tip(&path, "main");
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = cherry_pick_recorded(&journals, &events, &path, &picked).unwrap();

        assert!(
            matches!(result, PatchApplyResult::Conflicts { .. }),
            "{result:?}"
        );
        assert_pending(
            &journals,
            &events,
            &path,
            OperationKind::CherryPick,
            &format!("Cherry-pick {}", short(&picked)),
            "main",
            &before,
        );
    }

    #[test]
    fn a_revert_is_recorded_by_the_reverted_commit() {
        let (_dir, path) = init_repo();
        commit_file(&path, "b.txt", "to be reverted\n", "add b");
        let reverted = head(&path);
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = revert_commit_recorded(&journals, &events, &path, &reverted).unwrap();

        assert_eq!(result, PatchApplyResult::Applied);
        let entry = only_entry(&journals, &path);
        assert_eq!(entry.kind, OperationKind::Revert);
        assert_eq!(entry.label, format!("Revert {}", short(&reverted)));
        assert_eq!(entry.refs, branch_moved("main", &reverted, &head(&path)));
        assert_eq!(entry.head_branch.as_deref(), Some("main"));
        assert_one_event_for(&events, &path, &entry);
    }

    #[test]
    fn a_failed_revert_records_nothing() {
        let (_dir, path) = init_repo();
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = revert_commit_recorded(
            &journals,
            &events,
            &path,
            "0123456789abcdef0123456789abcdef01234567",
        );

        assert!(
            matches!(result, Err(_) | Ok(PatchApplyResult::Error { .. })),
            "{result:?}"
        );
        assert_nothing_recorded(&journals, &events, &path);
    }

    #[test]
    fn a_revert_stopped_on_conflicts_leaves_a_pending_entry_and_emits_nothing() {
        let (_dir, path) = init_repo();
        commit_file(&path, "a.txt", "two\n", "two");
        let reverted = head(&path);
        commit_file(&path, "a.txt", "three\n", "three");
        let before = head(&path);
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        let result = revert_commit_recorded(&journals, &events, &path, &reverted).unwrap();

        assert!(
            matches!(result, PatchApplyResult::Conflicts { .. }),
            "{result:?}"
        );
        assert_pending(
            &journals,
            &events,
            &path,
            OperationKind::Revert,
            &format!("Revert {}", short(&reverted)),
            "main",
            &before,
        );
    }
}
