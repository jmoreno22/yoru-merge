use serde::{Deserialize, Serialize};

use crate::undo::entry::OperationKind;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UndoOutcome {
    Done { label: String },
    Refused { reason: Refusal },
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Refusal {
    StoppedOperation {
        operation: StoppedKind,
    },
    RefMoved {
        refs: Vec<String>,
    },
    CheckedOutChanged {
        expected: String,
        actual: Option<String>,
    },
    Published {
        commits: Vec<String>,
        can_revert: bool,
    },
    UniqueCommits {
        branch: String,
    },
    CheckedOut {
        branch: String,
    },
    NameTaken {
        name: String,
    },
    FilesChanged {
        paths: Vec<String>,
    },
    ObjectMissing {
        sha: String,
    },
    NothingToUndo,
    NothingToRedo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoppedKind {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoSummary {
    pub undo_label: Option<String>,
    pub redo_label: Option<String>,
    pub undo_kind: Option<OperationKind>,
    pub redo_kind: Option<OperationKind>,
}

/// Payload of `undo-stack-changed`: the summary of one working tree's stack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoStackChanged {
    pub path: String,
    pub undo_label: Option<String>,
    pub redo_label: Option<String>,
    pub undo_kind: Option<OperationKind>,
    pub redo_kind: Option<OperationKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiscardTarget {
    Files { files: Vec<String> },
    TrackedChanges,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscardPreview {
    pub not_recoverable: Vec<NotRecoverableFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotRecoverableFile {
    pub path: String,
    pub size: u64,
    pub reason: NotRecoverableReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotRecoverableReason {
    FileTooLarge,
    DiscardTooLarge,
    UnsupportedName,
    NotRegularFile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedDiscardInfo {
    pub id: String,
    pub created_at: String,
    pub operation: DiscardOperation,
    pub file_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscardOperation {
    DiscardFile,
    DiscardHunk,
    DiscardLines,
    DiscardAll,
    HardReset,
    ForcedCheckout,
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;

    fn to_json<T: Serialize>(value: &T) -> Value {
        serde_json::to_value(value).expect("serialize")
    }

    #[test]
    fn done_outcome_is_tagged_with_its_label() {
        let outcome = UndoOutcome::Done {
            label: "Commit \"Fix the parser\"".into(),
        };
        assert_eq!(
            to_json(&outcome),
            json!({ "kind": "done", "label": "Commit \"Fix the parser\"" })
        );
    }

    #[test]
    fn failed_outcome_carries_the_git_message() {
        let outcome = UndoOutcome::Failed {
            message: "Unable to create 'C:/work/demo/.git/index.lock': File exists.".into(),
        };
        assert_eq!(
            to_json(&outcome),
            json!({
                "kind": "failed",
                "message": "Unable to create 'C:/work/demo/.git/index.lock': File exists."
            })
        );
    }

    #[test]
    fn refused_published_nests_the_reason_with_its_own_tag() {
        let outcome = UndoOutcome::Refused {
            reason: Refusal::Published {
                commits: vec!["3f2a9c1".into()],
                can_revert: true,
            },
        };
        assert_eq!(
            to_json(&outcome),
            json!({
                "kind": "refused",
                "reason": { "kind": "published", "commits": ["3f2a9c1"], "can_revert": true }
            })
        );
    }

    #[test]
    fn refused_stopped_operation_names_the_operation_in_snake_case() {
        let outcome = UndoOutcome::Refused {
            reason: Refusal::StoppedOperation {
                operation: StoppedKind::Rebase,
            },
        };
        assert_eq!(
            to_json(&outcome),
            json!({
                "kind": "refused",
                "reason": { "kind": "stopped_operation", "operation": "rebase" }
            })
        );
    }

    #[test]
    fn refused_files_changed_lists_the_paths() {
        let outcome = UndoOutcome::Refused {
            reason: Refusal::FilesChanged {
                paths: vec!["src/a.ts".into()],
            },
        };
        assert_eq!(
            to_json(&outcome),
            json!({
                "kind": "refused",
                "reason": { "kind": "files_changed", "paths": ["src/a.ts"] }
            })
        );
    }

    #[test]
    fn every_stopped_kind_serialises_in_snake_case() {
        let kinds = [
            (StoppedKind::Merge, "merge"),
            (StoppedKind::Rebase, "rebase"),
            (StoppedKind::CherryPick, "cherry_pick"),
            (StoppedKind::Revert, "revert"),
        ];
        for (kind, expected) in kinds {
            assert_eq!(to_json(&kind), json!(expected));
        }
    }

    #[test]
    fn every_refusal_variant_serialises_with_its_snake_case_kind() {
        let cases = [
            (
                Refusal::RefMoved {
                    refs: vec!["main".into()],
                },
                json!({ "kind": "ref_moved", "refs": ["main"] }),
            ),
            (
                Refusal::CheckedOutChanged {
                    expected: "main".into(),
                    actual: None,
                },
                json!({ "kind": "checked_out_changed", "expected": "main", "actual": null }),
            ),
            (
                Refusal::CheckedOutChanged {
                    expected: "main".into(),
                    actual: Some("dev".into()),
                },
                json!({ "kind": "checked_out_changed", "expected": "main", "actual": "dev" }),
            ),
            (
                Refusal::UniqueCommits {
                    branch: "topic".into(),
                },
                json!({ "kind": "unique_commits", "branch": "topic" }),
            ),
            (
                Refusal::CheckedOut {
                    branch: "topic".into(),
                },
                json!({ "kind": "checked_out", "branch": "topic" }),
            ),
            (
                Refusal::NameTaken {
                    name: "topic".into(),
                },
                json!({ "kind": "name_taken", "name": "topic" }),
            ),
            (
                Refusal::ObjectMissing {
                    sha: "3f2a9c1".into(),
                },
                json!({ "kind": "object_missing", "sha": "3f2a9c1" }),
            ),
            (Refusal::NothingToUndo, json!({ "kind": "nothing_to_undo" })),
            (Refusal::NothingToRedo, json!({ "kind": "nothing_to_redo" })),
        ];
        for (refusal, expected) in cases {
            assert_eq!(to_json(&refusal), expected, "{refusal:?}");
        }
    }

    #[test]
    fn summary_serialises_labels_and_kinds_with_null_for_an_empty_side() {
        let summary = UndoSummary {
            undo_label: Some("Commit \"Fix\"".into()),
            redo_label: None,
            undo_kind: Some(OperationKind::StashPop),
            redo_kind: None,
        };
        assert_eq!(
            to_json(&summary),
            json!({
                "undo_label": "Commit \"Fix\"",
                "redo_label": null,
                "undo_kind": "stash_pop",
                "redo_kind": null
            })
        );
    }

    #[test]
    fn operation_kind_serialises_in_snake_case() {
        assert_eq!(
            to_json(&OperationKind::BranchDelete),
            json!("branch_delete")
        );
        assert_eq!(
            to_json(&OperationKind::InteractiveRebase),
            json!("interactive_rebase")
        );
        assert_eq!(to_json(&OperationKind::ResetHard), json!("reset_hard"));
    }

    #[test]
    fn discard_preview_pins_the_not_recoverable_example() {
        let preview = DiscardPreview {
            not_recoverable: vec![NotRecoverableFile {
                path: "assets/video.mp4".into(),
                size: 73_400_320,
                reason: NotRecoverableReason::FileTooLarge,
            }],
        };
        assert_eq!(
            to_json(&preview),
            json!({
                "not_recoverable": [
                    { "path": "assets/video.mp4", "size": 73400320, "reason": "file_too_large" }
                ]
            })
        );
        assert_eq!(
            to_json(&NotRecoverableReason::DiscardTooLarge),
            json!("discard_too_large")
        );
    }

    #[test]
    fn saved_discard_info_pins_the_list_example() {
        let info = SavedDiscardInfo {
            id: "20261204T101530Z-01".into(),
            created_at: "2026-12-04T10:15:30Z".into(),
            operation: DiscardOperation::DiscardAll,
            file_count: 3,
        };
        assert_eq!(
            to_json(&info),
            json!({
                "id": "20261204T101530Z-01",
                "created_at": "2026-12-04T10:15:30Z",
                "operation": "discard_all",
                "file_count": 3
            })
        );
    }

    #[test]
    fn every_discard_operation_serialises_in_snake_case() {
        let ops = [
            (DiscardOperation::DiscardFile, "discard_file"),
            (DiscardOperation::DiscardHunk, "discard_hunk"),
            (DiscardOperation::DiscardLines, "discard_lines"),
            (DiscardOperation::DiscardAll, "discard_all"),
            (DiscardOperation::HardReset, "hard_reset"),
            (DiscardOperation::ForcedCheckout, "forced_checkout"),
        ];
        for (op, expected) in ops {
            assert_eq!(to_json(&op), json!(expected));
        }
    }

    #[test]
    fn discard_target_deserialises_from_the_ipc_argument() {
        let files: DiscardTarget = serde_json::from_value(
            json!({ "kind": "files", "files": ["assets/video.mp4", "src/a.ts"] }),
        )
        .expect("files target");
        assert_eq!(
            files,
            DiscardTarget::Files {
                files: vec!["assets/video.mp4".into(), "src/a.ts".into()]
            }
        );

        let tracked: DiscardTarget =
            serde_json::from_value(json!({ "kind": "tracked_changes" })).expect("tracked target");
        assert_eq!(tracked, DiscardTarget::TrackedChanges);
    }
}
