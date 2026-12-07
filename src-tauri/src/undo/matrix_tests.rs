//! End-to-end restore-fidelity and refusal matrix (spec §6, SAD QG-1 / QG-2): every
//! operation runs through its recording command and is reversed through the undo
//! commands, against a temporary repository and the real git CLI.

use std::collections::BTreeMap;
use std::path::Path;

use tempfile::TempDir;

use crate::commands::advanced::{
    apply_rebase_recorded, cherry_pick_recorded, rebase_branch_recorded, reset_to_commit_recorded,
    revert_commit_recorded, short_sha,
};
use crate::commands::branch_ops::{
    create_branch_recorded, delete_branch_recorded, rename_branch_recorded,
};
use crate::commands::git::git_path;
use crate::commands::git::test_support::{
    git, git_ok, init_remote_and_clone, init_repo, write_file,
};
use crate::commands::history::testutil::{commit_file, conflict_repo};
use crate::commands::hunks::apply_patch_recorded;
use crate::commands::merge::merge_branch_recorded;
use crate::commands::staging::{create_commit_recorded, discard_changes_recorded};
use crate::commands::stash::{stash_apply_recorded, stash_drop_recorded};
use crate::commands::tags::delete_tag_recorded;
use crate::commands::undo::{
    delete_saved_discard_inner, list_saved_discards_inner, redo_inner, restore_saved_discard_inner,
    undo_inner,
};
use crate::models::undo::{Refusal, StoppedKind, UndoOutcome};
use crate::models::{MergeResult, PatchApplyResult, RebaseResult, RebaseTodoEntry, ResetResult};
use crate::undo::{RecordedEvents, UndoJournals};

type Op = Box<dyn FnOnce(&UndoJournals, &RecordedEvents, &str)>;

/// `main` holds `init` (a.txt) and `Add b` (b.txt); forward slashes, as the UI sends.
fn repo() -> (TempDir, String) {
    let (dir, path) = init_repo();
    let path = git_path(Path::new(&path));
    commit_file(&path, "b.txt", "b\n", "Add b");
    (dir, path)
}

fn sha(path: &str, rev: &str) -> String {
    git_ok(path, &["rev-parse", rev])
}

fn names(files: &[&str]) -> Vec<String> {
    files.iter().map(|f| f.to_string()).collect()
}

fn done(label: &str) -> UndoOutcome {
    UndoOutcome::Done {
        label: label.into(),
    }
}

fn labels(journals: &UndoJournals, path: &str) -> (Option<String>, Option<String>) {
    journals.with(Path::new(path), |j| {
        (
            j.undo_label().map(str::to_owned),
            j.redo_label().map(str::to_owned),
        )
    })
}

fn saved_ids(path: &str) -> Vec<String> {
    list_saved_discards_inner(path)
        .expect("list saved discards")
        .into_iter()
        .map(|d| d.id)
        .collect()
}

#[cfg(unix)]
fn set_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) {}

/// Hooks that reject every commit: a redo must reuse the recorded commits, not commit again.
fn fail_every_commit_hook(path: &str) {
    for hook in ["pre-commit", "commit-msg"] {
        let file = Path::new(path).join(".git").join("hooks").join(hook);
        std::fs::write(&file, "#!/bin/sh\nexit 1\n").expect("write hook");
        set_executable(&file);
    }
}

// --- repository snapshot --------------------------------------------------

/// Everything an undo must give back: refs, HEAD, stashes, upstream config, the
/// index, git's own view of the changes and every working-tree byte (plus the
/// executable bit where the platform has one).
#[derive(Debug, Clone, PartialEq, Eq)]
struct State {
    head: String,
    refs: String,
    stashes: Vec<String>,
    branch_config: String,
    index: String,
    status: String,
    files: BTreeMap<String, (String, bool)>,
}

fn raw(path: &str, args: &[&str]) -> String {
    let out = git(path, args);
    String::from_utf8_lossy(&out.stdout).replace('\0', "\u{2400}")
}

impl State {
    fn of(path: &str) -> Self {
        let mut stashes: Vec<String> = raw(path, &["stash", "list", "--format=%H"])
            .lines()
            .map(str::to_owned)
            .collect();
        stashes.sort();
        let mut files = BTreeMap::new();
        walk(Path::new(path), Path::new(path), &mut files);
        Self {
            head: raw(path, &["symbolic-ref", "-q", "HEAD"]) + &raw(path, &["rev-parse", "HEAD"]),
            refs: raw(path, &["for-each-ref", "--format=%(refname) %(objectname)"]),
            stashes,
            branch_config: raw(path, &["config", "--local", "--get-regexp", "^branch\\."]),
            index: raw(path, &["ls-files", "--stage", "-z"]),
            status: raw(
                path,
                &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
            ),
            files,
        }
    }

    /// The parts a soft-mode undo is specified to give back (ADR-0002 rules table).
    fn without_index(&self) -> Self {
        Self {
            index: String::new(),
            status: String::new(),
            ..self.clone()
        }
    }
}

fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, (String, bool)>) {
    for entry in std::fs::read_dir(dir).expect("read dir").flatten() {
        let full = entry.path();
        if dir == root && entry.file_name() == ".git" {
            continue;
        }
        let meta = std::fs::symlink_metadata(&full).expect("stat");
        if meta.is_dir() {
            walk(root, &full, out);
            continue;
        }
        let rel = git_path(full.strip_prefix(root).expect("inside the work tree"));
        let bytes = std::fs::read(&full).expect("read file");
        out.insert(rel, (bytes.escape_ascii().to_string(), executable(&meta)));
    }
}

#[cfg(unix)]
fn executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_meta: &std::fs::Metadata) -> bool {
    false
}

// --- fidelity -------------------------------------------------------------

struct Trip {
    _dir: TempDir,
    saved_after_undo: usize,
    saved_after_redo: usize,
}

/// Runs the operation `setup` prepares through its recording command, then undo and
/// redo: the state before the operation must come back after the undo, and the state
/// after it after the redo. `setup` returns the label, which may name a fresh sha.
fn round_trip(index_restored: bool, setup: impl FnOnce(&str) -> (String, Op)) -> Trip {
    let (dir, path) = repo();
    let (label, op) = setup(&path);
    write_file(&path, "notes.txt", "uncommitted notes\n");
    let before = State::of(&path);
    let journals = UndoJournals::default();
    let events = RecordedEvents::default();

    op(&journals, &events, &path);
    let after = State::of(&path);
    assert_ne!(before, after, "{label}: the operation changed nothing");
    assert_eq!(labels(&journals, &path), (Some(label.clone()), None));

    assert_eq!(undo_inner(&journals, &events, &path), done(&label), "undo");
    let undone = State::of(&path);
    if index_restored {
        assert_eq!(undone, before, "undo of {label} is not byte-identical");
    } else {
        assert_eq!(
            undone.without_index(),
            before.without_index(),
            "undo of {label}"
        );
        assert_eq!(undone.index, after.index, "undo of {label} keeps the index");
    }
    let saved_after_undo = saved_ids(&path).len();

    assert_eq!(redo_inner(&journals, &events, &path), done(&label), "redo");
    assert_eq!(
        State::of(&path),
        after,
        "redo of {label} is not byte-identical"
    );
    Trip {
        _dir: dir,
        saved_after_undo,
        saved_after_redo: saved_ids(&path).len(),
    }
}

#[test]
fn a_commit_round_trips_and_its_redo_runs_no_hook() {
    round_trip(true, |path| {
        write_file(path, "c.txt", "c\n");
        git_ok(path, &["add", "c.txt"]);
        let op: Op = Box::new(|j, e, p| {
            create_commit_recorded(j, e, p, "Add c", false, false, false).expect("commit");
            fail_every_commit_hook(p);
        });
        ("Commit \"Add c\"".into(), op)
    });
}

#[test]
fn an_amend_round_trips() {
    round_trip(true, |path| {
        write_file(path, "b.txt", "b amended\n");
        git_ok(path, &["add", "b.txt"]);
        let op: Op = Box::new(|j, e, p| {
            create_commit_recorded(j, e, p, "Add b again", true, false, false).expect("amend");
        });
        ("Amend \"Add b again\"".into(), op)
    });
}

fn reset(mode: &'static str, dirty: bool) -> impl FnOnce(&str) -> (String, Op) {
    move |path| {
        if dirty {
            write_file(path, "b.txt", "dirty\r\nno newline");
        }
        let target = sha(path, "HEAD~1");
        let label = format!("Reset main to {}", short_sha(&target));
        let op: Op = Box::new(move |j, e, p| {
            let result = reset_to_commit_recorded(j, e, p, &target, mode);
            assert_eq!(result, ResetResult::Reset { mode: mode.into() });
        });
        (label, op)
    }
}

#[test]
fn a_soft_reset_round_trips() {
    round_trip(true, reset("soft", false));
}

/// ADR-0002: a mixed reset is undone with `reset --soft`, so the branch comes back
/// and the index stays as the reset left it.
#[test]
fn a_mixed_reset_round_trips_the_branch_and_keeps_the_index_as_the_reset_left_it() {
    round_trip(false, reset("mixed", false));
}

#[test]
fn a_hard_reset_round_trips() {
    let trip = round_trip(true, reset("hard", false));
    assert_eq!((trip.saved_after_undo, trip.saved_after_redo), (0, 0));
}

#[test]
fn a_hard_reset_over_changes_round_trips_and_consumes_its_saved_discard() {
    let trip = round_trip(true, reset("hard", true));
    assert_eq!((trip.saved_after_undo, trip.saved_after_redo), (0, 1));
}

/// `feature` (f.txt) and `main` (m.txt) diverged from `Add b`.
fn diverged(path: &str) {
    git_ok(path, &["checkout", "-q", "-b", "feature"]);
    commit_file(path, "f.txt", "f\n", "Add f");
    git_ok(path, &["checkout", "-q", "main"]);
    commit_file(path, "m.txt", "m\n", "Add m");
}

#[test]
fn a_rebase_round_trips() {
    round_trip(true, |path| {
        diverged(path);
        git_ok(path, &["checkout", "-q", "feature"]);
        let op: Op = Box::new(|j, e, p| {
            assert_eq!(
                rebase_branch_recorded(j, e, p, "feature", "main"),
                RebaseResult::Rebased
            );
        });
        ("Rebase feature".into(), op)
    });
}

/// The drag-and-drop rebase: `git rebase <onto> <branch>` checks `branch` out, so the
/// undo also has to give back the branch that was checked out before.
#[test]
fn a_rebase_of_a_branch_that_was_not_checked_out_round_trips() {
    round_trip(true, |path| {
        diverged(path);
        let op: Op = Box::new(|j, e, p| {
            assert_eq!(
                rebase_branch_recorded(j, e, p, "feature", "main"),
                RebaseResult::Rebased
            );
        });
        ("Rebase feature".into(), op)
    });
}

#[test]
fn an_interactive_rebase_round_trips() {
    round_trip(true, |path| {
        let base = sha(path, "HEAD");
        commit_file(path, "c.txt", "c\n", "Add c");
        commit_file(path, "d.txt", "d\n", "Add d");
        let todo = vec![
            RebaseTodoEntry {
                action: "pick".into(),
                sha: sha(path, "HEAD~1"),
                message: "Add c".into(),
            },
            RebaseTodoEntry {
                action: "drop".into(),
                sha: sha(path, "HEAD"),
                message: "Add d".into(),
            },
        ];
        let op: Op = Box::new(move |j, e, p| {
            let result = apply_rebase_recorded(j, e, p, &base, &todo).expect("rebase -i");
            assert_eq!(result, RebaseResult::Rebased);
        });
        ("Interactive rebase main".into(), op)
    });
}

#[test]
fn a_merge_round_trips() {
    round_trip(true, |path| {
        diverged(path);
        let op: Op = Box::new(|j, e, p| {
            let result = merge_branch_recorded(j, e, p, "feature", false, false).expect("merge");
            assert_eq!(result, MergeResult::Success);
        });
        ("Merge feature into main".into(), op)
    });
}

#[test]
fn a_fast_forward_merge_round_trips() {
    round_trip(true, |path| {
        git_ok(path, &["checkout", "-q", "-b", "feature"]);
        commit_file(path, "f.txt", "f\n", "Add f");
        git_ok(path, &["checkout", "-q", "main"]);
        let op: Op = Box::new(|j, e, p| {
            let result = merge_branch_recorded(j, e, p, "feature", false, false).expect("merge");
            assert_eq!(result, MergeResult::FastForward);
        });
        ("Merge feature into main".into(), op)
    });
}

#[test]
fn a_cherry_pick_round_trips() {
    round_trip(true, |path| {
        diverged(path);
        let picked = sha(path, "feature");
        let label = format!("Cherry-pick {}", short_sha(&picked));
        let op: Op = Box::new(move |j, e, p| {
            let result = cherry_pick_recorded(j, e, p, &picked).expect("cherry-pick");
            assert_eq!(result, PatchApplyResult::Applied);
        });
        (label, op)
    });
}

#[test]
fn a_revert_round_trips() {
    round_trip(true, |path| {
        let reverted = sha(path, "HEAD");
        let label = format!("Revert {}", short_sha(&reverted));
        let op: Op = Box::new(move |j, e, p| {
            let result = revert_commit_recorded(j, e, p, &reverted).expect("revert");
            assert_eq!(result, PatchApplyResult::Applied);
        });
        (label, op)
    });
}

#[test]
fn a_branch_create_round_trips() {
    round_trip(true, |_| {
        let op: Op = Box::new(|j, e, p| {
            create_branch_recorded(j, e, p, "topic", None, false).expect("create");
        });
        ("Create branch topic".into(), op)
    });
}

#[test]
fn a_branch_delete_round_trips_with_its_unique_commit_and_upstream() {
    round_trip(true, |path| {
        git_ok(path, &["checkout", "-q", "-b", "topic"]);
        commit_file(path, "t.txt", "t\n", "Add t");
        git_ok(path, &["checkout", "-q", "main"]);
        git_ok(path, &["config", "branch.topic.remote", "origin"]);
        git_ok(path, &["config", "branch.topic.merge", "refs/heads/topic"]);
        let op: Op = Box::new(|j, e, p| {
            delete_branch_recorded(j, e, p, "topic", true).expect("delete");
        });
        ("Delete branch topic".into(), op)
    });
}

#[test]
fn a_branch_rename_round_trips() {
    round_trip(true, |path| {
        git_ok(path, &["branch", "topic"]);
        let op: Op = Box::new(|j, e, p| {
            rename_branch_recorded(j, e, p, "topic", "renamed").expect("rename");
        });
        ("Rename branch topic to renamed".into(), op)
    });
}

/// `git branch -m` carries HEAD along, so the checked-out branch is renamed back in place.
#[test]
fn a_rename_of_the_checked_out_branch_round_trips() {
    round_trip(true, |_| {
        let op: Op = Box::new(|j, e, p| {
            rename_branch_recorded(j, e, p, "main", "renamed").expect("rename");
        });
        ("Rename branch main to renamed".into(), op)
    });
}

#[test]
fn a_lightweight_tag_delete_round_trips() {
    round_trip(true, |path| {
        git_ok(path, &["tag", "v1", "HEAD~1"]);
        let op: Op = Box::new(|j, e, p| delete_tag_recorded(j, e, p, "v1").expect("delete tag"));
        ("Delete tag v1".into(), op)
    });
}

#[test]
fn an_annotated_tag_delete_round_trips() {
    round_trip(true, |path| {
        git_ok(path, &["tag", "-a", "v1", "-m", "Release one\n\nNotes"]);
        let op: Op = Box::new(|j, e, p| delete_tag_recorded(j, e, p, "v1").expect("delete tag"));
        ("Delete tag v1".into(), op)
    });
}

#[test]
fn a_stash_drop_round_trips() {
    round_trip(true, |path| {
        write_file(path, "a.txt", "stashed\n");
        git_ok(path, &["stash", "push", "-m", "wip"]);
        let op: Op = Box::new(|j, e, p| stash_drop_recorded(j, e, p, 0).expect("drop"));
        ("Drop stash \"On main: wip\"".into(), op)
    });
}

#[test]
fn a_stash_pop_with_an_untracked_file_round_trips() {
    round_trip(true, |path| {
        write_file(path, "a.txt", "stashed\r\n");
        write_file(path, "u.txt", "untracked in the stash\n");
        git_ok(path, &["stash", "push", "-u", "-m", "wip"]);
        let op: Op = Box::new(|j, e, p| stash_apply_recorded(j, e, p, 0, true).expect("pop"));
        ("Pop stash \"On main: wip\"".into(), op)
    });
}

/// `git stash pop` stages a file that was new in the stash, so the undo has to take it
/// out of the index too, or the redo's pop leaves it deleted.
#[test]
fn a_stash_pop_with_a_new_staged_file_round_trips() {
    round_trip(true, |path| {
        write_file(path, "n.txt", "new and staged\n");
        git_ok(path, &["add", "n.txt"]);
        git_ok(path, &["stash", "push", "-m", "wip"]);
        let op: Op = Box::new(|j, e, p| stash_apply_recorded(j, e, p, 0, true).expect("pop"));
        ("Pop stash \"On main: wip\"".into(), op)
    });
}

#[test]
fn a_stash_pop_whose_new_file_was_unstaged_since_is_still_undone() {
    let (_dir, path) = repo();
    write_file(
        &path,
        "n.txt",
        "new and staged
",
    );
    git_ok(&path, &["add", "n.txt"]);
    git_ok(&path, &["stash", "push", "-m", "wip"]);
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    stash_apply_recorded(&journals, &events, &path, 0, true).expect("pop");
    git_ok(&path, &["restore", "--staged", "n.txt"]);

    assert_eq!(
        undo_inner(&journals, &events, &path),
        done("Pop stash \"On main: wip\"")
    );
    assert!(!Path::new(&path).join("n.txt").exists());
}

#[test]
#[allow(clippy::permissions_set_readonly_false)]
fn a_failed_pop_undo_leaves_a_file_the_user_unstaged_unstaged() {
    let (_dir, path) = repo();
    write_file(
        &path,
        "n.txt",
        "new and staged
",
    );
    git_ok(&path, &["add", "n.txt"]);
    write_file(
        &path,
        "a.txt",
        "edited in the stash
",
    );
    git_ok(&path, &["stash", "push", "-m", "wip"]);
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    stash_apply_recorded(&journals, &events, &path, 0, true).expect("pop");
    git_ok(&path, &["restore", "--staged", "n.txt"]);
    let locked = Path::new(&path).join("a.txt");
    let mut perms = std::fs::metadata(&locked)
        .expect("stat a.txt")
        .permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&locked, perms.clone()).expect("lock a.txt");

    let result = undo_inner(&journals, &events, &path);

    perms.set_readonly(false);
    std::fs::set_permissions(&locked, perms).expect("unlock a.txt");
    assert!(matches!(result, UndoOutcome::Failed { .. }), "{result:?}");
    assert_eq!(git_ok(&path, &["diff", "--cached", "--name-only"]), "");
}

#[test]
fn a_stash_pop_of_a_new_file_git_pairs_with_a_staged_deletion_round_trips() {
    round_trip(true, |path| {
        let body = "one
two
three
four
five
";
        write_file(path, "old.txt", body);
        git_ok(path, &["add", "old.txt"]);
        git_ok(path, &["commit", "-q", "-m", "old"]);
        write_file(path, "new.txt", body);
        git_ok(path, &["add", "new.txt"]);
        git_ok(path, &["stash", "push", "-m", "wip"]);
        git_ok(path, &["rm", "-q", "old.txt"]);
        let op: Op = Box::new(|j, e, p| stash_apply_recorded(j, e, p, 0, true).expect("pop"));
        ("Pop stash \"On main: wip\"".into(), op)
    });
}

fn discard(files: &'static [&'static str]) -> Op {
    Box::new(move |j, e, p| {
        discard_changes_recorded(j, e, p, &names(files)).expect("discard");
    })
}

#[test]
fn a_file_discard_round_trips_and_leaves_staged_content_alone() {
    let trip = round_trip(true, |path| {
        write_file(path, "a.txt", "staged\n");
        git_ok(path, &["add", "a.txt"]);
        write_file(path, "a.txt", "staged\r\nthen edited, no newline");
        ("Discard a.txt".into(), discard(&["a.txt"]))
    });
    assert_eq!((trip.saved_after_undo, trip.saved_after_redo), (0, 1));
}

#[test]
fn a_discard_of_a_tracked_and_an_untracked_binary_file_round_trips() {
    let trip = round_trip(true, |path| {
        write_file(path, "a.txt", "edited\n");
        std::fs::write(Path::new(path).join("bin.dat"), [0u8, 255, 13, 10, 0, 7])
            .expect("write bin.dat");
        ("Discard 2 files".into(), discard(&["a.txt", "bin.dat"]))
    });
    assert_eq!((trip.saved_after_undo, trip.saved_after_redo), (0, 1));
}

fn dirty_everywhere(path: &str) {
    write_file(path, "a.txt", "crlf\r\nlines\r\n");
    std::fs::remove_file(Path::new(path).join("b.txt")).expect("delete b.txt");
    write_file(path, "dir/new file ñ.txt", "untracked\n");
    std::fs::write(Path::new(path).join("bin.dat"), [0u8, 255, 13, 10, 0]).expect("bin.dat");
}

#[test]
fn a_discard_all_with_untracked_files_round_trips() {
    let trip = round_trip(true, |path| {
        dirty_everywhere(path);
        ("Discard all changes".into(), discard(&[]))
    });
    assert_eq!((trip.saved_after_undo, trip.saved_after_redo), (0, 1));
}

#[test]
fn a_discard_all_round_trips_with_autocrlf_true() {
    let trip = round_trip(true, |path| {
        git_ok(path, &["config", "core.autocrlf", "true"]);
        dirty_everywhere(path);
        ("Discard all changes".into(), discard(&[]))
    });
    assert_eq!((trip.saved_after_undo, trip.saved_after_redo), (0, 1));
}

#[cfg(unix)]
#[test]
fn a_discard_all_round_trips_the_executable_bit() {
    round_trip(true, |path| {
        let tool = Path::new(path).join("tool.sh");
        std::fs::write(&tool, "#!/bin/sh\n").expect("tool.sh");
        set_executable(&tool);
        git_ok(path, &["add", "tool.sh"]);
        git_ok(path, &["commit", "-q", "-m", "Add tool"]);
        std::fs::write(&tool, "#!/bin/sh\necho edited\n").expect("edit tool.sh");
        let script = Path::new(path).join("new.sh");
        std::fs::write(&script, "#!/bin/sh\n").expect("new.sh");
        set_executable(&script);
        ("Discard all changes".into(), discard(&[]))
    });
}

const TWELVE: &str = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\n";

#[test]
fn a_hunk_discard_round_trips() {
    let trip = round_trip(true, |path| {
        commit_file(path, "h.txt", TWELVE, "Add h");
        write_file(
            path,
            "h.txt",
            &TWELVE
                .replace("l2\n", "changed 2\n")
                .replace("l11\n", "changed 11\n"),
        );
        let diff = raw(path, &["diff", "--no-color", "--", "h.txt"]);
        let second = diff.match_indices("\n@@").nth(1).expect("two hunks").0;
        let first_hunk = diff[..=second].to_owned();
        let op: Op = Box::new(move |j, e, p| {
            apply_patch_recorded(j, e, p, &first_hunk, true, false, None).expect("discard hunk");
        });
        ("Discard hunk in h.txt".into(), op)
    });
    assert_eq!((trip.saved_after_undo, trip.saved_after_redo), (0, 1));
}

// --- refusals -------------------------------------------------------------

#[derive(Clone, Copy)]
enum Step {
    Undo,
    Redo,
}

/// AC-17: a refusal names its reason, leaves every ref, the index and every byte as
/// they were, keeps both halves of the stack and emits nothing.
fn assert_refused(journals: &UndoJournals, path: &str, step: Step, expected: Refusal) {
    let state = State::of(path);
    let stack = labels(journals, path);
    let events = RecordedEvents::default();

    let outcome = match step {
        Step::Undo => undo_inner(journals, &events, path),
        Step::Redo => redo_inner(journals, &events, path),
    };

    assert_eq!(outcome, UndoOutcome::Refused { reason: expected });
    assert_eq!(State::of(path), state, "a refusal touched the repository");
    assert_eq!(labels(journals, path), stack, "a refusal changed the stack");
    assert!(events.all().is_empty(), "a refusal emitted an event");
}

fn conflicted() -> (TempDir, String) {
    let (dir, path) = conflict_repo();
    (dir, git_path(Path::new(&path)))
}

fn start_conflicting_merge(path: &str) {
    let out = git(path, &["merge", "feature"]);
    assert!(!out.status.success(), "the merge was expected to stop");
}

#[test]
fn a_stopped_merge_refuses_the_undo() {
    let (_dir, path) = conflicted();
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    create_branch_recorded(&journals, &events, &path, "topic", None, false).expect("create");
    start_conflicting_merge(&path);

    assert_refused(
        &journals,
        &path,
        Step::Undo,
        Refusal::StoppedOperation {
            operation: StoppedKind::Merge,
        },
    );
}

// --- a stopped operation finished or aborted outside Continue/Abort --------

/// `topic` recorded, then a merge of `feature` into `main` recorded as stopped on conflicts.
fn stopped_recorded_merge() -> (TempDir, String, UndoJournals, RecordedEvents, String) {
    let (dir, path) = conflicted();
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    create_branch_recorded(&journals, &events, &path, "topic", None, false).expect("create");
    let before = sha(&path, "main");
    let result = merge_branch_recorded(&journals, &events, &path, "feature", false, false);
    assert!(
        matches!(result, Ok(MergeResult::Conflicts { .. })),
        "{result:?}"
    );
    write_file(&path, "file.txt", "resolved\n");
    git_ok(&path, &["add", "file.txt"]);
    (dir, path, journals, events, before)
}

#[test]
fn a_stopped_merge_committed_from_the_composer_never_blocks_the_stack() {
    let (_dir, path, journals, events, before) = stopped_recorded_merge();
    create_commit_recorded(
        &journals,
        &events,
        &path,
        "Merge feature",
        false,
        false,
        false,
    )
    .expect("commit");

    assert_eq!(
        undo_inner(&journals, &events, &path),
        done("Commit \"Merge feature\"")
    );
    assert_eq!(sha(&path, "main"), before);
    assert_eq!(
        undo_inner(&journals, &events, &path),
        done("Create branch topic")
    );
}

#[test]
fn a_stopped_merge_committed_in_a_terminal_leaves_the_stack_and_the_commit() {
    let (_dir, path, journals, events, _) = stopped_recorded_merge();
    git_ok(&path, &["commit", "--no-edit"]);
    let merged = sha(&path, "main");

    assert_eq!(
        undo_inner(&journals, &events, &path),
        done("Create branch topic")
    );
    assert_eq!(sha(&path, "main"), merged);
}

#[test]
fn a_stopped_merge_aborted_in_a_terminal_leaves_the_stack() {
    let (_dir, path, journals, events, _) = stopped_recorded_merge();
    git_ok(&path, &["merge", "--abort"]);

    assert_eq!(
        undo_inner(&journals, &events, &path),
        done("Create branch topic")
    );
}

#[test]
fn a_stopped_merge_aborted_in_a_terminal_never_adopts_the_commits_made_after() {
    let (_dir, path, journals, events, _) = stopped_recorded_merge();
    git_ok(&path, &["merge", "--abort"]);
    write_file(
        &path,
        "later.txt",
        "made in a terminal
",
    );
    git_ok(&path, &["add", "later.txt"]);
    git_ok(&path, &["commit", "-q", "-m", "terminal work"]);
    let terminal = sha(&path, "main");

    assert_eq!(
        undo_inner(&journals, &events, &path),
        done("Create branch topic")
    );
    assert_eq!(sha(&path, "main"), terminal);
}

#[test]
fn a_stopped_merge_finished_in_a_terminal_is_settled_before_the_next_operation_is_recorded() {
    let (_dir, path, journals, events, _) = stopped_recorded_merge();
    git_ok(&path, &["commit", "--no-edit"]);
    let merged = sha(&path, "main");
    create_branch_recorded(&journals, &events, &path, "other", None, false).expect("create");

    assert_eq!(
        undo_inner(&journals, &events, &path),
        done("Create branch other")
    );
    assert_eq!(
        undo_inner(&journals, &events, &path),
        done("Create branch topic")
    );
    assert_eq!(sha(&path, "main"), merged);
}

#[test]
fn a_stopped_operation_that_clears_the_redo_half_says_so() {
    let (_dir, path) = conflicted();
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    create_branch_recorded(&journals, &events, &path, "topic", None, false).expect("create");
    assert_eq!(
        undo_inner(&journals, &events, &path),
        done("Create branch topic")
    );
    events.clear();

    let result = merge_branch_recorded(&journals, &events, &path, "feature", false, false);

    assert!(
        matches!(result, Ok(MergeResult::Conflicts { .. })),
        "{result:?}"
    );
    let last = events.all().pop().expect("an undo-stack-changed event");
    assert_eq!(last.redo_label, None);
}

#[test]
fn a_ref_moved_since_the_operation_refuses_the_undo() {
    let (_dir, path) = repo();
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    create_branch_recorded(&journals, &events, &path, "topic", None, false).expect("create");
    git_ok(&path, &["branch", "-f", "topic", "HEAD~1"]);

    assert_refused(
        &journals,
        &path,
        Step::Undo,
        Refusal::RefMoved {
            refs: vec!["refs/heads/topic".into()],
        },
    );
}

#[test]
fn another_checked_out_branch_refuses_the_undo() {
    let (_dir, path) = repo();
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    write_file(&path, "c.txt", "c\n");
    git_ok(&path, &["add", "c.txt"]);
    create_commit_recorded(&journals, &events, &path, "Add c", false, false, false)
        .expect("commit");
    git_ok(&path, &["checkout", "-q", "-b", "other"]);

    assert_refused(
        &journals,
        &path,
        Step::Undo,
        Refusal::CheckedOutChanged {
            expected: "main".into(),
            actual: Some("other".into()),
        },
    );
}

#[test]
fn a_commit_pushed_to_the_upstream_refuses_the_undo_and_offers_a_revert() {
    let (_remote, _clone, path) = init_remote_and_clone();
    let path = git_path(Path::new(&path));
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    write_file(&path, "c.txt", "c\n");
    git_ok(&path, &["add", "c.txt"]);
    create_commit_recorded(&journals, &events, &path, "Add c", false, false, false)
        .expect("commit");
    git_ok(&path, &["push", "-q", "origin", "main"]);

    assert_refused(
        &journals,
        &path,
        Step::Undo,
        Refusal::Published {
            commits: vec![sha(&path, "HEAD")],
            can_revert: true,
        },
    );
}

#[test]
fn undoing_a_branch_that_alone_reaches_a_commit_is_refused_as_unique_commits() {
    let (_dir, path) = repo();
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    commit_file(&path, "c.txt", "c\n", "Add c");
    let rescued = sha(&path, "HEAD");
    git_ok(&path, &["reset", "-q", "--hard", "HEAD~1"]);
    git_ok(&path, &["reflog", "expire", "--expire=now", "--all"]);
    create_branch_recorded(&journals, &events, &path, "rescue", Some(&rescued), false)
        .expect("create");

    assert_refused(
        &journals,
        &path,
        Step::Undo,
        Refusal::UniqueCommits {
            branch: "rescue".into(),
        },
    );
}

#[test]
fn undoing_a_branch_created_and_checked_out_is_refused_as_checked_out() {
    let (_dir, path) = repo();
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    create_branch_recorded(&journals, &events, &path, "topic", None, true).expect("create");

    assert_refused(
        &journals,
        &path,
        Step::Undo,
        Refusal::CheckedOut {
            branch: "topic".into(),
        },
    );
}

#[test]
fn bringing_back_a_branch_whose_name_is_now_taken_is_refused() {
    let (_dir, path) = repo();
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    git_ok(&path, &["branch", "feat"]);
    delete_branch_recorded(&journals, &events, &path, "feat", false).expect("delete");
    git_ok(&path, &["branch", "feat/x"]);

    assert_refused(
        &journals,
        &path,
        Step::Undo,
        Refusal::NameTaken {
            name: "feat".into(),
        },
    );
}

#[test]
fn a_discarded_file_edited_again_refuses_the_undo_and_keeps_its_saved_discard() {
    let (_dir, path) = repo();
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    write_file(&path, "a.txt", "edited\n");
    discard_changes_recorded(&journals, &events, &path, &names(&["a.txt"])).expect("discard");
    write_file(&path, "a.txt", "edited again\n");
    let saved = saved_ids(&path);

    assert_refused(
        &journals,
        &path,
        Step::Undo,
        Refusal::FilesChanged {
            paths: vec!["a.txt".into()],
        },
    );
    assert_eq!(saved_ids(&path), saved);
    assert_eq!(saved.len(), 1);
}

/// AC-15c: `reset --keep` would rewrite a.txt, which holds an uncommitted edit.
#[test]
fn an_uncommitted_edit_on_a_file_the_keep_mode_undo_rewrites_is_refused() {
    let (_dir, path) = repo();
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    git_ok(&path, &["checkout", "-q", "-b", "feature"]);
    commit_file(&path, "a.txt", "picked\n", "Change a");
    let picked = sha(&path, "HEAD");
    git_ok(&path, &["checkout", "-q", "main"]);
    let result = cherry_pick_recorded(&journals, &events, &path, &picked).expect("pick");
    assert_eq!(result, PatchApplyResult::Applied);
    write_file(&path, "a.txt", "my later edit\n");

    assert_refused(
        &journals,
        &path,
        Step::Undo,
        Refusal::FilesChanged {
            paths: vec!["a.txt".into()],
        },
    );
}

#[test]
fn a_commit_pruned_after_the_undo_refuses_the_redo_as_object_missing() {
    let (_dir, path) = repo();
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    write_file(&path, "c.txt", "c\n");
    git_ok(&path, &["add", "c.txt"]);
    create_commit_recorded(&journals, &events, &path, "Add c", false, false, false)
        .expect("commit");
    let committed = sha(&path, "HEAD");
    assert_eq!(
        undo_inner(&journals, &events, &path),
        done("Commit \"Add c\"")
    );
    let _ = git(&path, &["update-ref", "-d", "ORIG_HEAD"]);
    git_ok(&path, &["reflog", "expire", "--expire=now", "--all"]);
    git_ok(&path, &["prune", "--expire=now"]);
    assert!(
        !git(&path, &["cat-file", "-e", &committed]).status.success(),
        "the commit should be gone"
    );

    assert_refused(
        &journals,
        &path,
        Step::Redo,
        Refusal::ObjectMissing { sha: committed },
    );
}

#[test]
fn an_empty_stack_refuses_undo_and_redo() {
    let (_dir, path) = repo();
    let journals = UndoJournals::default();

    assert_refused(&journals, &path, Step::Undo, Refusal::NothingToUndo);
    assert_refused(&journals, &path, Step::Redo, Refusal::NothingToRedo);
}

/// SAD §6 critical flow 1: a moved ref and a stopped merge both hold; the stopped
/// operation comes first in the chain.
#[test]
fn the_earliest_refusal_in_the_chain_wins() {
    let (_dir, path) = conflicted();
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    create_branch_recorded(&journals, &events, &path, "topic", None, false).expect("create");
    git_ok(&path, &["branch", "-f", "topic", "feature"]);
    start_conflicting_merge(&path);

    assert_refused(
        &journals,
        &path,
        Step::Undo,
        Refusal::StoppedOperation {
            operation: StoppedKind::Merge,
        },
    );
}

// --- cross-cutting --------------------------------------------------------

/// AC-05: a new recorded operation after an undo leaves nothing to redo.
#[test]
fn a_new_operation_after_an_undo_clears_the_redo_half() {
    let (_dir, path) = repo();
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    create_branch_recorded(&journals, &events, &path, "one", None, false).expect("create");
    assert_eq!(
        undo_inner(&journals, &events, &path),
        done("Create branch one")
    );
    assert_eq!(
        labels(&journals, &path),
        (None, Some("Create branch one".into()))
    );

    create_branch_recorded(&journals, &events, &path, "two", None, false).expect("create");

    assert_eq!(
        labels(&journals, &path),
        (Some("Create branch two".into()), None)
    );
    assert_refused(&journals, &path, Step::Redo, Refusal::NothingToRedo);
    assert!(
        git(&path, &["rev-parse", "--verify", "-q", "refs/heads/one"])
            .stdout
            .is_empty()
    );
}

/// A branch create below the discard shows which entry Undo names afterwards.
fn discarded_after_a_branch_create() -> (TempDir, String, UndoJournals, String) {
    let (dir, path) = repo();
    let (journals, events) = (UndoJournals::default(), RecordedEvents::default());
    create_branch_recorded(&journals, &events, &path, "topic", None, false).expect("create");
    write_file(&path, "a.txt", "edited\r\n");
    discard_changes_recorded(&journals, &events, &path, &names(&["a.txt"])).expect("discard");
    let ids = saved_ids(&path);
    assert_eq!(ids.len(), 1);
    let id = ids[0].clone();
    (dir, path, journals, id)
}

#[test]
fn restoring_a_saved_discard_writes_it_back_and_drops_its_entry() {
    let (_dir, path, journals, id) = discarded_after_a_branch_create();
    let events = RecordedEvents::default();

    let outcome = restore_saved_discard_inner(&journals, &events, &path, &id);

    assert_eq!(outcome, done("Discard a.txt"));
    assert_eq!(
        std::fs::read(Path::new(&path).join("a.txt")).expect("a.txt"),
        b"edited\r\n"
    );
    assert!(saved_ids(&path).is_empty());
    assert_eq!(
        labels(&journals, &path),
        (Some("Create branch topic".into()), None)
    );
    assert_eq!(events.all().len(), 1);
}

#[test]
fn deleting_a_saved_discard_removes_it_and_drops_its_entry() {
    let (_dir, path, journals, id) = discarded_after_a_branch_create();
    let events = RecordedEvents::default();
    let before = State::of(&path);

    delete_saved_discard_inner(&journals, &events, &path, &id).expect("delete");

    assert!(saved_ids(&path).is_empty());
    let folder = Path::new(&path)
        .join(".git")
        .join("yoru-merge")
        .join("discards")
        .join(&id);
    assert!(
        !folder.exists(),
        "the saved discard's folder is still on disk"
    );
    assert_eq!(State::of(&path), before, "deleting touched the work tree");
    assert_eq!(
        labels(&journals, &path),
        (Some("Create branch topic".into()), None)
    );
    assert_eq!(events.all().len(), 1);
}
