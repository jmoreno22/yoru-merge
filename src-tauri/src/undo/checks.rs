use std::collections::{HashMap, HashSet};

use crate::models::undo::{Refusal, StoppedKind};

use super::entry::{JournalEntry, OperationKind};

const STASH_REF: &str = "refs/stash";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Undo,
    Redo,
}

/// An operation stopped on conflicts, or paused by the developer (an interactive
/// rebase stopped to edit a commit). Both refuse the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoppedOperation {
    pub kind: StoppedKind,
    pub paused: bool,
}

/// A commit the undo would remove from the branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedCommit {
    pub sha: String,
    /// Reachable from the branch's upstream as last fetched.
    pub published: bool,
}

/// The repository as it is right now, as plain data: the chain reads no git and
/// no filesystem. An absent ref means it does not exist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Observation {
    pub stopped: Option<StoppedOperation>,
    /// Current commit of every ref the entry records, by full ref name, except stashes.
    pub ref_positions: HashMap<String, String>,
    /// Commits of the stashes in the list now; a stash is its commit, never its index.
    pub stashes: HashSet<String>,
    /// The checked-out branch by short name; `None` = detached.
    pub checked_out: Option<String>,
    /// Commits an undo would remove, in branch order.
    pub added_commits: Vec<AddedCommit>,
    /// Branches (full ref name) whose commits another branch, remote-tracking
    /// branch or tag reaches. A branch absent here is taken to have unique commits.
    pub reachable_elsewhere: HashSet<String>,
    /// Full ref names the entry would recreate that cannot be created now.
    pub name_taken: Vec<String>,
    /// Entry files whose bytes now differ from what the operation left (or, for a
    /// removed file, that exist again).
    pub touched_files_changed: Vec<String>,
    /// Uncommitted files that differ between the two commits of a keep-mode reset.
    pub keep_overlap: Vec<String>,
    /// Commits the redo needs that the repository no longer has.
    pub missing_objects: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Proceed,
    Refused(Refusal),
}

/// Runs the ordered safety chain; the first refusal wins.
pub fn check(entry: &JournalEntry, observation: &Observation, direction: Direction) -> Verdict {
    let refusal = stopped(observation)
        .or_else(|| ref_moved(entry, observation, direction))
        .or_else(|| checked_out_changed(entry, observation, direction))
        .or_else(|| published(entry, observation, direction))
        .or_else(|| branch_or_tag_blocked(entry, observation, direction))
        .or_else(|| files_changed(entry, observation, direction))
        .or_else(|| object_missing(observation, direction));
    refusal.map_or(Verdict::Proceed, Verdict::Refused)
}

fn stopped(observation: &Observation) -> Option<Refusal> {
    observation
        .stopped
        .map(|s| Refusal::StoppedOperation { operation: s.kind })
}

fn ref_moved(
    entry: &JournalEntry,
    observation: &Observation,
    direction: Direction,
) -> Option<Refusal> {
    let moved: Vec<String> = entry
        .refs
        .iter()
        .filter(|r| {
            let (expected, other) = match direction {
                Direction::Undo => (&r.after, &r.before),
                Direction::Redo => (&r.before, &r.after),
            };
            if r.name == STASH_REF {
                // A stash is its commit: the list index shifts as others come and go.
                match expected {
                    Some(oid) => !observation.stashes.contains(oid),
                    None => other
                        .as_ref()
                        .is_some_and(|oid| observation.stashes.contains(oid)),
                }
            } else {
                observation.ref_positions.get(&r.name) != expected.as_ref()
            }
        })
        .map(|r| r.name.clone())
        .collect();
    (!moved.is_empty()).then_some(Refusal::RefMoved { refs: moved })
}

fn checked_out_changed(
    entry: &JournalEntry,
    observation: &Observation,
    direction: Direction,
) -> Option<Refusal> {
    // A redo starts where its undo left HEAD.
    let expected = match direction {
        Direction::Redo => entry
            .previous_branch
            .as_ref()
            .or(entry.head_branch.as_ref()),
        Direction::Undo => entry.head_branch.as_ref(),
    }?;
    (observation.checked_out.as_ref() != Some(expected)).then(|| Refusal::CheckedOutChanged {
        expected: expected.clone(),
        actual: observation.checked_out.clone(),
    })
}

fn published(
    entry: &JournalEntry,
    observation: &Observation,
    direction: Direction,
) -> Option<Refusal> {
    if direction == Direction::Redo {
        return None;
    }
    let commits: Vec<String> = observation
        .added_commits
        .iter()
        .filter(|c| c.published)
        .map(|c| c.sha.clone())
        .collect();
    if commits.is_empty() {
        return None;
    }
    // A revert undoes exactly one commit; several would need a reflog reset.
    let can_revert = observation.added_commits.len() == 1
        && matches!(
            entry.kind,
            OperationKind::Commit
                | OperationKind::CherryPick
                | OperationKind::Revert
                | OperationKind::Merge
        );
    Some(Refusal::Published {
        commits,
        can_revert,
    })
}

fn short_name(full: &str) -> &str {
    full.strip_prefix("refs/heads/")
        .or_else(|| full.strip_prefix("refs/tags/"))
        .unwrap_or(full)
}

fn branch_or_tag_blocked(
    entry: &JournalEntry,
    observation: &Observation,
    direction: Direction,
) -> Option<Refusal> {
    // A rename's new name is renamed back, carrying its commits and HEAD, not deleted.
    if direction == Direction::Undo && entry.kind != OperationKind::BranchRename {
        // Undoing deletes every branch the operation created.
        for r in entry
            .refs
            .iter()
            .filter(|r| r.before.is_none() && r.name.starts_with("refs/heads/"))
        {
            if !observation.reachable_elsewhere.contains(&r.name) {
                return Some(Refusal::UniqueCommits {
                    branch: short_name(&r.name).to_owned(),
                });
            }
            if observation.checked_out.as_deref() == Some(short_name(&r.name)) {
                return Some(Refusal::CheckedOut {
                    branch: short_name(&r.name).to_owned(),
                });
            }
        }
    }
    observation
        .name_taken
        .first()
        .map(|name| Refusal::NameTaken {
            name: short_name(name).to_owned(),
        })
}

fn files_changed(
    entry: &JournalEntry,
    observation: &Observation,
    direction: Direction,
) -> Option<Refusal> {
    let keeps_worktree = direction == Direction::Undo
        && matches!(
            entry.kind,
            OperationKind::Merge
                | OperationKind::Rebase
                | OperationKind::InteractiveRebase
                | OperationKind::CherryPick
                | OperationKind::Revert
                | OperationKind::ResetHard
        );
    let paths = if !observation.touched_files_changed.is_empty() {
        &observation.touched_files_changed
    } else if keeps_worktree {
        &observation.keep_overlap
    } else {
        return None;
    };
    (!paths.is_empty()).then(|| Refusal::FilesChanged {
        paths: paths.clone(),
    })
}

fn object_missing(observation: &Observation, direction: Direction) -> Option<Refusal> {
    if direction == Direction::Undo {
        return None;
    }
    observation
        .missing_objects
        .first()
        .map(|sha| Refusal::ObjectMissing { sha: sha.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::undo::entry::{FileFingerprint, OperationKind, RefPosition};

    use Direction::{Redo, Undo};

    const MAIN: &str = "refs/heads/main";
    const TOPIC: &str = "refs/heads/topic";

    fn pos(name: &str, before: Option<&str>, after: Option<&str>) -> RefPosition {
        RefPosition {
            name: name.into(),
            before: before.map(Into::into),
            after: after.map(Into::into),
        }
    }

    fn entry(kind: OperationKind, refs: Vec<RefPosition>) -> JournalEntry {
        JournalEntry::new(kind, "op", refs)
    }

    fn on_main(kind: OperationKind) -> JournalEntry {
        entry(kind, vec![pos(MAIN, Some("aaa"), Some("bbb"))]).with_head_branch("main")
    }

    fn discard() -> JournalEntry {
        JournalEntry {
            touched_files: vec![FileFingerprint {
                path: "src/a.ts".into(),
                oid: Some("f1".into()),
            }],
            ..entry(OperationKind::DiscardFile, Vec::new())
        }
    }

    fn stash_drop() -> JournalEntry {
        entry(
            OperationKind::StashDrop,
            vec![pos("refs/stash", Some("s1"), None)],
        )
    }

    fn stash_pop() -> JournalEntry {
        JournalEntry {
            touched_files: vec![FileFingerprint {
                path: "src/a.ts".into(),
                oid: Some("f1".into()),
            }],
            ..entry(
                OperationKind::StashPop,
                vec![pos("refs/stash", Some("s1"), None)],
            )
        }
    }

    /// The repository exactly as the operation (Undo) or the undo (Redo) left it,
    /// with `main` checked out: no check may refuse it.
    fn at(entry: &JournalEntry, direction: Direction) -> Observation {
        let mut observation = Observation {
            checked_out: Some("main".into()),
            ..Observation::default()
        };
        for r in &entry.refs {
            let expected = match direction {
                Undo => &r.after,
                Redo => &r.before,
            };
            if r.name == "refs/stash" {
                if let Some(oid) = expected {
                    observation.stashes.insert(oid.clone());
                }
            } else if let Some(oid) = expected {
                observation
                    .ref_positions
                    .insert(r.name.clone(), oid.clone());
            }
        }
        observation
    }

    fn refused(refusal: Refusal) -> Verdict {
        Verdict::Refused(refusal)
    }

    fn added(sha: &str, published: bool) -> AddedCommit {
        AddedCommit {
            sha: sha.into(),
            published,
        }
    }

    // AC-16

    #[test]
    fn a_merge_stopped_on_conflicts_refuses_undo_and_redo() {
        let e = on_main(OperationKind::Merge);
        for direction in [Undo, Redo] {
            let obs = Observation {
                stopped: Some(StoppedOperation {
                    kind: StoppedKind::Merge,
                    paused: false,
                }),
                ..at(&e, direction)
            };
            assert_eq!(
                check(&e, &obs, direction),
                refused(Refusal::StoppedOperation {
                    operation: StoppedKind::Merge
                }),
                "{direction:?}"
            );
        }
    }

    #[test]
    fn an_interactive_rebase_paused_by_the_developer_refuses_undo() {
        let e = on_main(OperationKind::Commit);
        let obs = Observation {
            stopped: Some(StoppedOperation {
                kind: StoppedKind::Rebase,
                paused: true,
            }),
            ..at(&e, Undo)
        };

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::StoppedOperation {
                operation: StoppedKind::Rebase
            })
        );
    }

    // AC-15 / AC-05b

    #[test]
    fn an_untouched_repository_lets_every_kind_proceed() {
        let e = on_main(OperationKind::Commit);

        assert_eq!(check(&e, &at(&e, Undo), Undo), Verdict::Proceed);
        assert_eq!(check(&e, &at(&e, Redo), Redo), Verdict::Proceed);
    }

    #[test]
    fn a_branch_moved_after_the_operation_refuses_undo_naming_it() {
        let e = on_main(OperationKind::Commit);
        let mut obs = at(&e, Undo);
        obs.ref_positions.insert(MAIN.into(), "ccc".into());

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::RefMoved {
                refs: vec![MAIN.into()]
            })
        );
    }

    #[test]
    fn a_ref_deleted_after_the_operation_counts_as_moved() {
        let e = on_main(OperationKind::Commit);
        let mut obs = at(&e, Undo);
        obs.ref_positions.clear();

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::RefMoved {
                refs: vec![MAIN.into()]
            })
        );
    }

    #[test]
    fn a_tag_moved_after_the_operation_refuses_undo() {
        let e = entry(
            OperationKind::TagDelete,
            vec![pos("refs/tags/v1", Some("t1"), None)],
        );
        let mut obs = at(&e, Undo);
        obs.ref_positions.insert("refs/tags/v1".into(), "t2".into());

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::RefMoved {
                refs: vec!["refs/tags/v1".into()]
            })
        );
    }

    #[test]
    fn every_moved_ref_is_named_not_only_the_first() {
        let e = entry(
            OperationKind::BranchRename,
            vec![
                pos("refs/heads/old", Some("x1"), None),
                pos("refs/heads/new", None, Some("x1")),
            ],
        );
        let mut obs = at(&e, Undo);
        obs.ref_positions
            .insert("refs/heads/new".into(), "x2".into());
        obs.ref_positions
            .insert("refs/heads/old".into(), "x3".into());

        let Verdict::Refused(Refusal::RefMoved { mut refs }) = check(&e, &obs, Undo) else {
            panic!("expected RefMoved");
        };
        refs.sort();
        assert_eq!(refs, ["refs/heads/new", "refs/heads/old"]);
    }

    #[test]
    fn a_stash_is_recognised_by_its_commit_not_its_position() {
        let drop = stash_drop();
        let mut undo = at(&drop, Undo);
        undo.stashes = ["s9".to_string(), "s8".to_string()].into();
        assert_eq!(check(&drop, &undo, Undo), Verdict::Proceed);

        let mut redo = at(&drop, Redo);
        redo.stashes = ["s9".to_string(), "s1".to_string()].into();
        assert_eq!(check(&drop, &redo, Redo), Verdict::Proceed);
    }

    #[test]
    fn a_dropped_stash_that_is_back_in_the_list_refuses_undo() {
        let drop = stash_drop();
        let mut obs = at(&drop, Undo);
        obs.stashes.insert("s1".into());

        assert_eq!(
            check(&drop, &obs, Undo),
            refused(Refusal::RefMoved {
                refs: vec!["refs/stash".into()]
            })
        );
    }

    #[test]
    fn a_stash_gone_from_the_list_refuses_redo() {
        let drop = stash_drop();
        let mut obs = at(&drop, Redo);
        obs.stashes.clear();

        assert_eq!(
            check(&drop, &obs, Redo),
            refused(Refusal::RefMoved {
                refs: vec!["refs/stash".into()]
            })
        );
    }

    #[test]
    fn a_different_checked_out_branch_refuses_undo() {
        let e = on_main(OperationKind::Commit);
        let obs = Observation {
            checked_out: Some("dev".into()),
            ..at(&e, Undo)
        };

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::CheckedOutChanged {
                expected: "main".into(),
                actual: Some("dev".into())
            })
        );
    }

    #[test]
    fn a_detached_head_after_a_branch_operation_refuses_undo() {
        let e = on_main(OperationKind::Commit);
        let obs = Observation {
            checked_out: None,
            ..at(&e, Undo)
        };

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::CheckedOutChanged {
                expected: "main".into(),
                actual: None
            })
        );
    }

    #[test]
    fn a_ref_moved_since_the_undo_refuses_redo() {
        let e = on_main(OperationKind::Commit);
        let mut obs = at(&e, Redo);
        obs.ref_positions.insert(MAIN.into(), "ccc".into());

        assert_eq!(
            check(&e, &obs, Redo),
            refused(Refusal::RefMoved {
                refs: vec![MAIN.into()]
            })
        );
    }

    #[test]
    fn a_different_checked_out_branch_refuses_redo() {
        let e = on_main(OperationKind::Commit);
        let obs = Observation {
            checked_out: Some("dev".into()),
            ..at(&e, Redo)
        };

        assert_eq!(
            check(&e, &obs, Redo),
            refused(Refusal::CheckedOutChanged {
                expected: "main".into(),
                actual: Some("dev".into())
            })
        );
    }

    #[test]
    fn a_redone_discard_whose_files_changed_since_the_undo_refuses() {
        let e = discard();
        let obs = Observation {
            touched_files_changed: vec!["src/a.ts".into()],
            ..at(&e, Redo)
        };

        assert_eq!(
            check(&e, &obs, Redo),
            refused(Refusal::FilesChanged {
                paths: vec!["src/a.ts".into()]
            })
        );
    }

    #[test]
    fn a_commit_the_redo_needs_that_is_gone_refuses_naming_it() {
        let e = on_main(OperationKind::Commit);
        let obs = Observation {
            missing_objects: vec!["bbb".into()],
            ..at(&e, Redo)
        };

        assert_eq!(
            check(&e, &obs, Redo),
            refused(Refusal::ObjectMissing { sha: "bbb".into() })
        );
    }

    // AC-14

    #[test]
    fn undoing_one_published_commit_offers_the_revert() {
        let e = on_main(OperationKind::Commit);
        let obs = Observation {
            added_commits: vec![added("bbb", true)],
            ..at(&e, Undo)
        };

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::Published {
                commits: vec!["bbb".into()],
                can_revert: true
            })
        );
    }

    #[test]
    fn several_published_commits_point_to_the_reflog_instead_of_a_revert() {
        let e = on_main(OperationKind::Merge);
        let obs = Observation {
            added_commits: vec![added("c2", true), added("c1", true)],
            ..at(&e, Undo)
        };

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::Published {
                commits: vec!["c2".into(), "c1".into()],
                can_revert: false
            })
        );
    }

    #[test]
    fn a_revert_is_offered_for_commit_cherry_pick_revert_and_merge_only() {
        for (kind, can_revert) in [
            (OperationKind::Commit, true),
            (OperationKind::CherryPick, true),
            (OperationKind::Revert, true),
            (OperationKind::Merge, true),
            (OperationKind::Amend, false),
            (OperationKind::Rebase, false),
            (OperationKind::ResetHard, false),
        ] {
            let e = on_main(kind);
            let obs = Observation {
                added_commits: vec![added("bbb", true)],
                ..at(&e, Undo)
            };
            assert_eq!(
                check(&e, &obs, Undo),
                refused(Refusal::Published {
                    commits: vec!["bbb".into()],
                    can_revert
                }),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn only_the_published_commits_are_listed() {
        let e = on_main(OperationKind::Merge);
        let obs = Observation {
            added_commits: vec![added("c2", false), added("c1", true)],
            ..at(&e, Undo)
        };

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::Published {
                commits: vec!["c1".into()],
                can_revert: false
            })
        );
    }

    #[test]
    fn unpublished_commits_and_a_branch_without_upstream_proceed() {
        let e = on_main(OperationKind::Commit);
        let obs = Observation {
            added_commits: vec![added("bbb", false)],
            ..at(&e, Undo)
        };

        assert_eq!(check(&e, &obs, Undo), Verdict::Proceed);
    }

    #[test]
    fn a_redo_never_checks_published_commits() {
        let e = on_main(OperationKind::Commit);
        let obs = Observation {
            added_commits: vec![added("bbb", true)],
            ..at(&e, Redo)
        };

        assert_eq!(check(&e, &obs, Redo), Verdict::Proceed);
    }

    // AC-03b

    fn branch_create() -> JournalEntry {
        entry(
            OperationKind::BranchCreate,
            vec![pos(TOPIC, None, Some("t1"))],
        )
    }

    #[test]
    fn undoing_a_branch_creation_refuses_when_it_has_unique_commits() {
        let e = branch_create();
        let obs = at(&e, Undo);

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::UniqueCommits {
                branch: "topic".into()
            })
        );
    }

    #[test]
    fn commits_reached_by_another_ref_do_not_block_deleting_the_branch() {
        let e = branch_create();
        let mut obs = at(&e, Undo);
        obs.reachable_elsewhere.insert(TOPIC.into());

        assert_eq!(check(&e, &obs, Undo), Verdict::Proceed);
    }

    #[test]
    fn undoing_the_creation_of_the_checked_out_branch_refuses() {
        let e = branch_create();
        let mut obs = at(&e, Undo);
        obs.reachable_elsewhere.insert(TOPIC.into());
        obs.checked_out = Some("topic".into());

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::CheckedOut {
                branch: "topic".into()
            })
        );
    }

    #[test]
    fn bringing_back_a_name_that_is_now_taken_refuses() {
        let e = entry(
            OperationKind::BranchDelete,
            vec![pos(TOPIC, Some("t1"), None)],
        );
        let obs = Observation {
            name_taken: vec![TOPIC.into()],
            ..at(&e, Undo)
        };

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::NameTaken {
                name: "topic".into()
            })
        );
    }

    #[test]
    fn a_tag_name_that_is_now_taken_refuses() {
        let e = entry(
            OperationKind::TagDelete,
            vec![pos("refs/tags/v1", Some("t1"), None)],
        );
        let obs = Observation {
            name_taken: vec!["refs/tags/v1".into()],
            ..at(&e, Undo)
        };

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::NameTaken { name: "v1".into() })
        );
    }

    #[test]
    fn undoing_a_tag_creation_never_needs_unique_commits() {
        let e = entry(
            OperationKind::TagDelete,
            vec![pos("refs/tags/v1", None, Some("t1"))],
        );

        assert_eq!(check(&e, &at(&e, Undo), Undo), Verdict::Proceed);
    }

    // AC-04, AC-10, AC-15c

    #[test]
    fn undoing_a_discard_refuses_when_a_discarded_file_changed_again() {
        let e = discard();
        let obs = Observation {
            touched_files_changed: vec!["src/a.ts".into()],
            ..at(&e, Undo)
        };

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::FilesChanged {
                paths: vec!["src/a.ts".into()]
            })
        );
    }

    #[test]
    fn undoing_a_stash_pop_refuses_naming_files_changed_after_the_pop() {
        let e = stash_pop();
        let obs = Observation {
            touched_files_changed: vec!["src/a.ts".into()],
            ..at(&e, Undo)
        };

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::FilesChanged {
                paths: vec!["src/a.ts".into()]
            })
        );
    }

    #[test]
    fn undoing_a_stash_pop_proceeds_when_every_file_is_as_the_pop_left_it() {
        let e = stash_pop();

        assert_eq!(check(&e, &at(&e, Undo), Undo), Verdict::Proceed);
    }

    #[test]
    fn a_keep_mode_undo_refuses_on_an_uncommitted_file_the_reset_would_touch() {
        for kind in [
            OperationKind::Merge,
            OperationKind::Rebase,
            OperationKind::InteractiveRebase,
            OperationKind::CherryPick,
            OperationKind::Revert,
            OperationKind::ResetHard,
        ] {
            let e = on_main(kind);
            let obs = Observation {
                keep_overlap: vec!["src/b.ts".into()],
                ..at(&e, Undo)
            };
            assert_eq!(
                check(&e, &obs, Undo),
                refused(Refusal::FilesChanged {
                    paths: vec!["src/b.ts".into()]
                }),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_soft_undo_ignores_uncommitted_files() {
        for kind in [
            OperationKind::Commit,
            OperationKind::Amend,
            OperationKind::ResetSoft,
            OperationKind::ResetMixed,
        ] {
            let e = on_main(kind);
            let obs = Observation {
                keep_overlap: vec!["src/b.ts".into()],
                ..at(&e, Undo)
            };
            assert_eq!(check(&e, &obs, Undo), Verdict::Proceed, "{kind:?}");
        }
    }

    // AC-15b

    #[test]
    fn staging_changes_nothing_the_chain_looks_at() {
        let e = discard();

        assert_eq!(check(&e, &at(&e, Undo), Undo), Verdict::Proceed);
    }

    #[test]
    fn a_fetch_that_moved_only_unrelated_refs_still_proceeds() {
        let e = on_main(OperationKind::Commit);
        let mut obs = at(&e, Undo);
        obs.ref_positions
            .insert("refs/remotes/origin/main".into(), "fff".into());
        obs.added_commits = vec![added("bbb", false)];

        assert_eq!(check(&e, &obs, Undo), Verdict::Proceed);
    }

    #[test]
    fn editing_a_file_the_reset_would_not_touch_still_proceeds() {
        let e = on_main(OperationKind::Merge);
        let obs = Observation {
            added_commits: vec![added("bbb", false)],
            keep_overlap: Vec::new(),
            ..at(&e, Undo)
        };

        assert_eq!(check(&e, &obs, Undo), Verdict::Proceed);
    }

    // Chain order

    #[test]
    fn the_first_refusal_in_chain_order_wins() {
        let e = entry(
            OperationKind::Merge,
            vec![
                pos(MAIN, Some("aaa"), Some("bbb")),
                pos(TOPIC, None, Some("t1")),
            ],
        )
        .with_head_branch("main");
        let mut obs = Observation {
            stopped: Some(StoppedOperation {
                kind: StoppedKind::Merge,
                paused: false,
            }),
            added_commits: vec![added("bbb", true)],
            keep_overlap: vec!["src/b.ts".into()],
            ..at(&e, Undo)
        };
        obs.ref_positions.insert(MAIN.into(), "zzz".into());
        obs.checked_out = Some("dev".into());

        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::StoppedOperation {
                operation: StoppedKind::Merge
            })
        );

        obs.stopped = None;
        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::RefMoved {
                refs: vec![MAIN.into()]
            })
        );

        obs.ref_positions.insert(MAIN.into(), "bbb".into());
        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::CheckedOutChanged {
                expected: "main".into(),
                actual: Some("dev".into())
            })
        );

        obs.checked_out = Some("main".into());
        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::Published {
                commits: vec!["bbb".into()],
                can_revert: true
            })
        );

        obs.added_commits.clear();
        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::UniqueCommits {
                branch: "topic".into()
            })
        );

        obs.reachable_elsewhere.insert(TOPIC.into());
        assert_eq!(
            check(&e, &obs, Undo),
            refused(Refusal::FilesChanged {
                paths: vec!["src/b.ts".into()]
            })
        );

        obs.keep_overlap.clear();
        assert_eq!(check(&e, &obs, Undo), Verdict::Proceed);
    }

    #[test]
    fn changed_files_are_reported_before_a_missing_object_on_redo() {
        let e = discard();
        let obs = Observation {
            touched_files_changed: vec!["src/a.ts".into()],
            missing_objects: vec!["bbb".into()],
            ..at(&e, Redo)
        };

        assert_eq!(
            check(&e, &obs, Redo),
            refused(Refusal::FilesChanged {
                paths: vec!["src/a.ts".into()]
            })
        );
    }
}
