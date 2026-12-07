use serde::{Deserialize, Serialize};

/// Ref position recorded around an operation; `None` = the ref did not exist
/// (`before`) or was deleted (`after`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefPosition {
    pub name: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFingerprint {
    pub path: String,
    pub oid: Option<String>,
}

/// Upstream configuration of a local branch (`branch.<name>.remote` / `.merge`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchUpstream {
    pub remote: String,
    pub merge: String,
}

/// A stash entry identified by its commit; its `stash@{n}` position shifts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashRecord {
    pub commit: String,
    pub message: String,
}

/// A working-tree file's content as recorded; `None` = the file did not exist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileContent {
    pub path: String,
    pub content: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationKind {
    Commit,
    Amend,
    ResetSoft,
    ResetMixed,
    ResetHard,
    Rebase,
    InteractiveRebase,
    Merge,
    CherryPick,
    Revert,
    BranchCreate,
    BranchDelete,
    BranchRename,
    TagDelete,
    StashDrop,
    StashPop,
    DiscardFile,
    DiscardHunk,
    DiscardLines,
    DiscardAll,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalEntry {
    pub kind: OperationKind,
    pub label: String,
    pub refs: Vec<RefPosition>,
    pub touched_files: Vec<FileFingerprint>,
    pub saved_discard_id: Option<String>,
    pub pending: bool,
    /// The branch the operation left checked out; `None` when it does not move HEAD.
    pub head_branch: Option<String>,
    /// The branch checked out before an operation that checked `head_branch` out
    /// itself (a rebase of another branch); undo returns to it.
    pub previous_branch: Option<String>,
    /// Upstream a deleted branch had, so undo can give it back.
    pub upstream: Option<BranchUpstream>,
    /// Object id of a deleted annotated tag; `refs` only hold the peeled commit.
    pub tag_object: Option<String>,
    /// The stash a drop or pop acted on.
    pub stash: Option<StashRecord>,
    /// Pre-pop content of every file a pop touched, in the order to restore them.
    pub restore_files: Vec<FileContent>,
    /// Files a stash pop added to the index; its undo takes them out again.
    pub index_added: Vec<String>,
}

impl JournalEntry {
    /// A completed operation, undoable straight away.
    pub fn new(kind: OperationKind, label: &str, refs: Vec<RefPosition>) -> Self {
        Self {
            kind,
            label: label.to_owned(),
            refs,
            touched_files: Vec::new(),
            saved_discard_id: None,
            pending: false,
            head_branch: None,
            previous_branch: None,
            upstream: None,
            tag_object: None,
            stash: None,
            restore_files: Vec::new(),
            index_added: Vec::new(),
        }
    }

    pub fn with_head_branch(mut self, branch: &str) -> Self {
        self.head_branch = Some(branch.to_owned());
        self
    }

    pub fn with_previous_branch(mut self, branch: Option<String>) -> Self {
        self.previous_branch = branch;
        self
    }

    pub fn with_upstream(mut self, remote: &str, merge: &str) -> Self {
        self.upstream = Some(BranchUpstream {
            remote: remote.to_owned(),
            merge: merge.to_owned(),
        });
        self
    }

    pub fn with_tag_object(mut self, oid: &str) -> Self {
        self.tag_object = Some(oid.to_owned());
        self
    }

    pub fn with_stash(mut self, commit: &str, message: &str) -> Self {
        self.stash = Some(StashRecord {
            commit: commit.to_owned(),
            message: message.to_owned(),
        });
        self
    }

    pub fn with_restore_files(mut self, files: Vec<FileContent>) -> Self {
        self.restore_files = files;
        self
    }

    /// An operation stopped on conflicts: not undoable until finalised.
    pub fn stopped(kind: OperationKind, label: &str, refs: Vec<RefPosition>) -> Self {
        Self {
            pending: true,
            ..Self::new(kind, label, refs)
        }
    }

    pub fn finalise(&mut self) {
        self.pending = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn main_moved() -> Vec<RefPosition> {
        vec![RefPosition {
            name: "refs/heads/main".into(),
            before: Some("aaa".into()),
            after: Some("bbb".into()),
        }]
    }

    #[test]
    fn a_new_entry_is_complete_and_keeps_what_it_was_given() {
        let entry = JournalEntry::new(OperationKind::Commit, "Commit \"Fix\"", main_moved());

        assert!(!entry.pending);
        assert_eq!(entry.kind, OperationKind::Commit);
        assert_eq!(entry.label, "Commit \"Fix\"");
        assert_eq!(entry.refs, main_moved());
        assert_eq!(entry.saved_discard_id, None);
        assert!(entry.touched_files.is_empty());
    }

    #[test]
    fn a_stopped_entry_is_pending_until_it_is_finalised() {
        let mut entry = JournalEntry::stopped(OperationKind::Merge, "Merge topic", main_moved());
        assert!(entry.pending);

        entry.finalise();

        assert!(!entry.pending);
        assert_eq!(entry.label, "Merge topic");
        assert_eq!(entry.refs, main_moved());
    }
}
