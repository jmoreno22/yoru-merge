//! Read-only observation of the repository state the undo safety chain needs.
//!
//! Every reader returns plain values and never writes; `Observation` is filled
//! from them in the executor layer.

use std::collections::HashSet;

use git2::{Oid, Repository, StatusOptions};

use crate::commands::repo_state::detect_state;
use crate::models::RepoState;

fn commit_oid(repo: &Repository, spec: &str) -> Option<Oid> {
    repo.revparse_single(spec)
        .ok()?
        .peel_to_commit()
        .ok()
        .map(|c| c.id())
}

/// Whether `tip` is `commit` or has it as an ancestor.
fn reaches(repo: &Repository, tip: Oid, commit: Oid) -> bool {
    tip == commit || repo.graph_descendant_of(tip, commit).unwrap_or(false)
}

/// Commit `refname` points to, or `None` when the ref does not exist.
pub fn ref_position(repo: &Repository, refname: &str) -> Option<String> {
    let commit = repo.find_reference(refname).ok()?.peel_to_commit().ok()?;
    Some(commit.id().to_string())
}

/// Commit ids of every stash entry, newest first. Stashes are recognised by
/// commit, not by their `stash@{n}` position, which shifts.
pub fn stash_commits(repo: &Repository) -> Vec<String> {
    let Ok(reflog) = repo.reflog("refs/stash") else {
        return Vec::new();
    };
    reflog.iter().map(|e| e.id_new().to_string()).collect()
}

/// Short name of the checked-out branch; `None` when HEAD is detached.
pub fn checked_out_branch(repo: &Repository) -> Option<String> {
    let head = repo.head().ok()?;
    if !head.is_branch() {
        return None;
    }
    head.shorthand().ok().map(str::to_string)
}

/// The merge, rebase, cherry-pick or revert that is stopped; a rebase paused
/// on `edit` counts. `Clean` when none is.
pub fn stopped_operation(repo: &Repository) -> RepoState {
    match detect_state(repo).0 {
        RepoState::Bisecting => RepoState::Clean,
        state => state,
    }
}

/// Which of `commits` the upstream of `branch` already contains, as of the last
/// fetch. Empty when the branch has no upstream.
pub fn commits_reachable_from_upstream(
    repo: &Repository,
    branch: &str,
    commits: &[String],
) -> Vec<String> {
    let upstream = repo
        .find_branch(branch, git2::BranchType::Local)
        .and_then(|b| b.upstream())
        .ok()
        .and_then(|u| u.get().peel_to_commit().ok())
        .map(|c| c.id());
    let Some(upstream) = upstream else {
        return Vec::new();
    };
    commits
        .iter()
        .filter(|c| {
            Oid::from_str(c)
                .map(|oid| reaches(repo, upstream, oid))
                .unwrap_or(false)
        })
        .cloned()
        .collect()
}

/// Whether `commit` is reachable from a branch, remote-tracking branch or tag
/// other than the local branch `excluding_branch`.
pub fn reachable_from_other_refs(repo: &Repository, excluding_branch: &str, commit: &str) -> bool {
    let Some(commit) = commit_oid(repo, commit) else {
        return false;
    };
    let excluded = format!("refs/heads/{excluding_branch}");
    let Ok(refs) = repo.references() else {
        return false;
    };
    refs.flatten()
        .filter(|r| {
            r.name().is_ok_and(|n| {
                n != excluded
                    && ["refs/heads/", "refs/remotes/", "refs/tags/"]
                        .iter()
                        .any(|p| n.starts_with(p))
            })
        })
        .filter_map(|r| r.peel_to_commit().ok())
        .any(|c| reaches(repo, c.id(), commit))
}

/// Blob id of the working-tree file at `path`; `None` when it does not exist.
pub fn file_fingerprint(repo: &Repository, path: &str) -> Option<String> {
    let file = repo.workdir()?.join(path);
    Oid::hash_file(git2::ObjectType::Blob, file)
        .ok()
        .map(|oid| oid.to_string())
}

/// Files that differ between commits `before` and `after` and also carry
/// uncommitted changes (modified, staged or untracked) in the working tree.
pub fn uncommitted_overlap(repo: &Repository, before: &str, after: &str) -> Vec<String> {
    let tree =
        |spec: &str| commit_oid(repo, spec).and_then(|o| repo.find_commit(o).ok()?.tree().ok());
    let (Some(before), Some(after)) = (tree(before), tree(after)) else {
        return Vec::new();
    };
    let Ok(diff) = repo.diff_tree_to_tree(Some(&before), Some(&after), None) else {
        return Vec::new();
    };
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true);
    let Ok(statuses) = repo.statuses(Some(&mut options)) else {
        return Vec::new();
    };
    let dirty: HashSet<String> = statuses
        .iter()
        .filter_map(|e| e.path().ok().map(str::to_string))
        .collect();
    diff.deltas()
        .filter_map(|d| d.new_file().path()?.to_str().map(str::to_string))
        .filter(|p| dirty.contains(p))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::history::testutil::{
        commit_file, conflict_repo, git_ok, init_remote_and_clone, init_repo, write_file,
    };
    use std::process::Command;

    fn open(path: &str) -> Repository {
        Repository::open(path).expect("open repository")
    }

    fn rev(path: &str, spec: &str) -> String {
        git_ok(path, &["rev-parse", spec])
    }

    #[test]
    fn ref_position_reads_a_branch_and_reports_a_missing_ref_as_none() {
        let (_dir, path) = init_repo();
        git_ok(&path, &["tag", "v1"]);
        let head = rev(&path, "HEAD");
        let repo = open(&path);

        assert_eq!(ref_position(&repo, "refs/heads/main"), Some(head.clone()));
        assert_eq!(ref_position(&repo, "refs/tags/v1"), Some(head));
        assert_eq!(ref_position(&repo, "refs/heads/gone"), None);
    }

    #[test]
    fn ref_position_follows_a_ref_that_moved() {
        let (_dir, path) = init_repo();
        let before = rev(&path, "HEAD");
        commit_file(&path, "b.txt", "x\n", "second");
        let after = rev(&path, "HEAD");

        let repo = open(&path);

        assert_ne!(before, after);
        assert_eq!(ref_position(&repo, "refs/heads/main"), Some(after));
    }

    #[test]
    fn stash_commits_lists_stashes_by_commit_so_a_shifted_position_is_recognised() {
        let (_dir, path) = init_repo();
        write_file(&path, "a.txt", "first\n");
        git_ok(&path, &["stash", "push"]);
        let first = rev(&path, "stash@{0}");
        write_file(&path, "a.txt", "second\n");
        git_ok(&path, &["stash", "push"]);
        let second = rev(&path, "stash@{0}");

        let listed = stash_commits(&open(&path));

        assert_eq!(listed, [second, first]);
    }

    #[test]
    fn stash_commits_is_empty_without_stashes() {
        let (_dir, path) = init_repo();

        assert!(stash_commits(&open(&path)).is_empty());
    }

    #[test]
    fn checked_out_branch_names_the_branch_and_is_none_when_detached() {
        let (_dir, path) = init_repo();
        git_ok(&path, &["checkout", "-b", "topic"]);
        assert_eq!(checked_out_branch(&open(&path)).as_deref(), Some("topic"));

        git_ok(&path, &["checkout", "--detach"]);
        assert_eq!(checked_out_branch(&open(&path)), None);
    }

    #[test]
    fn stopped_operation_is_clean_on_a_quiet_repository() {
        let (_dir, path) = init_repo();

        assert_eq!(stopped_operation(&open(&path)), RepoState::Clean);
    }

    #[test]
    fn stopped_operation_sees_a_merge_stopped_on_conflicts() {
        let (_dir, path) = conflict_repo();
        assert!(
            !crate::commands::history::testutil::git(&path, &["merge", "feature"])
                .status
                .success()
        );

        assert_eq!(stopped_operation(&open(&path)), RepoState::Merging);
    }

    #[test]
    fn stopped_operation_sees_a_cherry_pick_stopped_on_conflicts() {
        let (_dir, path) = conflict_repo();
        assert!(
            !crate::commands::history::testutil::git(&path, &["cherry-pick", "feature"])
                .status
                .success()
        );

        assert_eq!(stopped_operation(&open(&path)), RepoState::CherryPicking);
    }

    #[test]
    fn stopped_operation_sees_a_revert_stopped_on_conflicts() {
        let (_dir, path) = conflict_repo();
        commit_file(&path, "file.txt", "main again\n", "main 2");
        let target = rev(&path, "HEAD~1");
        assert!(
            !crate::commands::history::testutil::git(&path, &["revert", "--no-edit", &target])
                .status
                .success()
        );

        assert_eq!(stopped_operation(&open(&path)), RepoState::Reverting);
    }

    #[test]
    fn stopped_operation_sees_a_rebase_paused_on_edit_without_conflicts() {
        let (_dir, path) = init_repo();
        commit_file(&path, "b.txt", "b\n", "second");
        commit_file(&path, "c.txt", "c\n", "third");
        let base = rev(&path, "HEAD~2");
        let out = Command::new("git")
            .args(["-C", &path, "rebase", "-i", &base])
            .env("GIT_SEQUENCE_EDITOR", "sed -i '1s/^pick/edit/'")
            .output()
            .expect("spawn git rebase");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(git_ok(&path, &["status"]).contains("interactive rebase in progress"));

        assert_eq!(stopped_operation(&open(&path)), RepoState::Rebasing);
    }

    #[test]
    fn commits_reachable_from_upstream_uses_the_last_fetched_state_only() {
        let (_remote, _clone, path) = init_remote_and_clone();
        let published = rev(&path, "HEAD");
        commit_file(&path, "b.txt", "b\n", "local only");
        let local = rev(&path, "HEAD");

        let found =
            commits_reachable_from_upstream(&open(&path), "main", &[published.clone(), local]);

        assert_eq!(found, [published]);
    }

    #[test]
    fn a_branch_without_an_upstream_has_nothing_published() {
        let (_dir, path) = init_repo();
        let head = rev(&path, "HEAD");

        assert!(commits_reachable_from_upstream(&open(&path), "main", &[head]).is_empty());
    }

    #[test]
    fn a_commit_only_the_branch_reaches_is_not_reachable_from_other_refs() {
        let (_dir, path) = init_repo();
        git_ok(&path, &["checkout", "-b", "topic"]);
        commit_file(&path, "b.txt", "b\n", "unique");
        let unique = rev(&path, "HEAD");

        assert!(!reachable_from_other_refs(&open(&path), "topic", &unique));
    }

    #[test]
    fn a_commit_another_branch_tag_or_remote_tracking_ref_reaches_is_reachable() {
        let (_remote, _clone, path) = init_remote_and_clone();
        let repo = open(&path);
        let published = rev(&path, "origin/main");
        // `main` is excluded, so only the remote-tracking ref reaches it.
        assert!(reachable_from_other_refs(&repo, "main", &published));

        git_ok(&path, &["checkout", "-b", "topic"]);
        commit_file(&path, "b.txt", "b\n", "tagged");
        let tagged = rev(&path, "HEAD");
        assert!(!reachable_from_other_refs(&open(&path), "topic", &tagged));
        git_ok(&path, &["tag", "keep"]);
        assert!(reachable_from_other_refs(&open(&path), "topic", &tagged));

        git_ok(&path, &["branch", "other"]);
        git_ok(&path, &["tag", "-d", "keep"]);
        assert!(reachable_from_other_refs(&open(&path), "topic", &tagged));
    }

    #[test]
    fn file_fingerprint_changes_with_the_content_and_is_none_for_a_missing_file() {
        let (_dir, path) = init_repo();
        let repo = open(&path);
        let at_rest = file_fingerprint(&repo, "a.txt");
        assert_eq!(at_rest, Some(git_ok(&path, &["hash-object", "a.txt"])));

        write_file(&path, "a.txt", "edited\n");
        let edited = file_fingerprint(&repo, "a.txt");

        assert_ne!(at_rest, edited);
        assert_eq!(edited, Some(git_ok(&path, &["hash-object", "a.txt"])));
        assert_eq!(file_fingerprint(&repo, "nope.txt"), None);
    }

    #[test]
    fn uncommitted_overlap_lists_only_files_that_differ_and_are_dirty() {
        let (_dir, path) = init_repo();
        commit_file(&path, "b.txt", "b\n", "base b");
        let before = rev(&path, "HEAD");
        commit_file(&path, "a.txt", "v2\n", "change a");
        commit_file(&path, "c.txt", "c\n", "add c");
        let after = rev(&path, "HEAD");
        // a.txt: differs and edited; c.txt: differs and untouched; b.txt: edited but identical
        // between the two commits.
        write_file(&path, "a.txt", "v2 edited\n");
        write_file(&path, "b.txt", "b edited\n");

        let overlap = uncommitted_overlap(&open(&path), &before, &after);

        assert_eq!(overlap, ["a.txt"]);
    }

    #[test]
    fn uncommitted_overlap_is_empty_on_a_clean_working_tree() {
        let (_dir, path) = init_repo();
        let before = rev(&path, "HEAD");
        commit_file(&path, "a.txt", "v2\n", "change a");
        let after = rev(&path, "HEAD");

        assert!(uncommitted_overlap(&open(&path), &before, &after).is_empty());
    }
}
