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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
        }
    }

    pub fn with_head_branch(mut self, branch: &str) -> Self {
        self.head_branch = Some(branch.to_owned());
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
