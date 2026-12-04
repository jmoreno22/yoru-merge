pub mod apply;
pub mod checks;
pub mod discards;
pub mod entry;
pub mod observe;

#[cfg(test)]
mod matrix_tests;
pub use entry::*;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::models::undo::{UndoStackChanged, UndoSummary};

/// Spec §6: the last 50 undoable operations per repository.
pub const MAX_DEPTH: usize = 50;

/// One stack per working tree: `entries[..cursor]` is the undo half and
/// `entries[cursor..]` the redo half.
#[derive(Debug, Default)]
pub struct UndoJournal {
    entries: Vec<JournalEntry>,
    cursor: usize,
}

impl UndoJournal {
    /// Records an operation: truncates the redo half, drops the oldest past `MAX_DEPTH`.
    pub fn push(&mut self, entry: JournalEntry) {
        self.entries.truncate(self.cursor);
        self.entries.push(entry);
        if self.entries.len() > MAX_DEPTH {
            self.entries.remove(0);
        }
        self.cursor = self.entries.len();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn labels(&self) -> Vec<String> {
        self.entries.iter().map(|e| e.label.clone()).collect()
    }

    /// Label of the entry an undo would act on; `None` when that side is empty.
    pub fn undo_label(&self) -> Option<&str> {
        let top = self.cursor.checked_sub(1)?;
        Some(self.entries[top].label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.entries.get(self.cursor).map(|e| e.label.as_str())
    }

    /// Moves the cursor back over the latest entry and returns it.
    pub fn step_back(&mut self) -> Option<&JournalEntry> {
        self.cursor = self.cursor.checked_sub(1)?;
        self.entries.get(self.cursor)
    }

    /// Moves the cursor forward over the next redo entry and returns it.
    pub fn step_forward(&mut self) -> Option<&JournalEntry> {
        let entry = self.entries.get(self.cursor)?;
        self.cursor += 1;
        Some(entry)
    }

    /// The entry an undo would act on.
    pub fn undo_top_mut(&mut self) -> Option<&mut JournalEntry> {
        let top = self.cursor.checked_sub(1)?;
        self.entries.get_mut(top)
    }

    /// The entry a redo would act on.
    pub fn redo_next_mut(&mut self) -> Option<&mut JournalEntry> {
        self.entries.get_mut(self.cursor)
    }

    /// Label of the entry linked to the saved discard `id`, if it is still on the stack.
    pub fn label_of_discard(&self, id: &str) -> Option<String> {
        self.entries
            .iter()
            .find(|e| e.saved_discard_id.as_deref() == Some(id))
            .map(|e| e.label.clone())
    }

    pub fn summary(&self) -> UndoSummary {
        let undo = self.cursor.checked_sub(1).and_then(|i| self.entries.get(i));
        let redo = self.entries.get(self.cursor);
        UndoSummary {
            undo_label: undo.map(|e| e.label.clone()),
            redo_label: redo.map(|e| e.label.clone()),
            undo_kind: undo.map(|e| e.kind),
            redo_kind: redo.map(|e| e.kind),
        }
    }

    /// The `undo-stack-changed` payload for this journal, kept at `path`.
    pub fn changed_event(&self, path: &str) -> UndoStackChanged {
        let summary = self.summary();
        UndoStackChanged {
            path: path.to_owned(),
            undo_label: summary.undo_label,
            redo_label: summary.redo_label,
            undo_kind: summary.undo_kind,
            redo_kind: summary.redo_kind,
        }
    }

    /// Removes the entry linked to a saved discard; `false` when none is.
    pub fn remove_by_discard_id(&mut self, id: &str) -> bool {
        let Some(index) = self
            .entries
            .iter()
            .position(|e| e.saved_discard_id.as_deref() == Some(id))
        else {
            return false;
        };
        self.entries.remove(index);
        if index < self.cursor {
            self.cursor -= 1;
        }
        true
    }

    /// Completes the stopped entry on top of the stack; `false` when none is pending.
    pub fn finalise_pending(&mut self) -> bool {
        match self.entries.last_mut() {
            Some(entry) if entry.pending => {
                entry.finalise();
                true
            }
            _ => false,
        }
    }

    /// Discards the stopped entry on top of the stack (abort); `false` when none is pending.
    pub fn drop_pending(&mut self) -> bool {
        if !self.entries.last().is_some_and(|e| e.pending) {
            return false;
        }
        self.entries.pop();
        self.cursor = self.cursor.min(self.entries.len());
        true
    }
}

/// Tauri managed state: one locked journal per working-tree path.
#[derive(Debug, Default)]
pub struct UndoJournals(Mutex<HashMap<PathBuf, Arc<Mutex<UndoJournal>>>>);

impl UndoJournals {
    /// Runs `f` on the journal of `path`, holding that journal's lock.
    pub fn with<R>(&self, path: &Path, f: impl FnOnce(&mut UndoJournal) -> R) -> R {
        // The map lock is released before `f` runs so a slow operation on one
        // repository never blocks another. A poisoned lock still holds a valid stack.
        let journal = {
            let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
            Arc::clone(map.entry(path.to_path_buf()).or_default())
        };
        let mut journal = journal.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut journal)
    }
}

/// Where `undo-stack-changed` goes: the app handle in production, a recorder in tests.
pub trait StackEvents {
    fn stack_changed(&self, event: UndoStackChanged);
}

/// Records a completed operation on the stack of `path`: pushes `entry`, which clears
/// the redo half, and emits the new labels.
pub fn record(journals: &UndoJournals, path: &str, entry: JournalEntry, events: &impl StackEvents) {
    let event = journals.with(Path::new(path), |j| {
        j.push(entry);
        j.changed_event(path)
    });
    events.stack_changed(event);
}

#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct RecordedEvents(Mutex<Vec<UndoStackChanged>>);

#[cfg(test)]
impl RecordedEvents {
    pub fn all(&self) -> Vec<UndoStackChanged> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn clear(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

#[cfg(test)]
impl StackEvents for RecordedEvents {
    fn stack_changed(&self, event: UndoStackChanged) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(label: &str) -> JournalEntry {
        JournalEntry::new(OperationKind::Commit, label, Vec::new())
    }

    fn discard_entry(label: &str, id: &str) -> JournalEntry {
        JournalEntry {
            saved_discard_id: Some(id.into()),
            ..JournalEntry::new(OperationKind::DiscardAll, label, Vec::new())
        }
    }

    #[test]
    fn each_working_tree_path_has_its_own_journal() {
        let journals = UndoJournals::default();
        let a = Path::new("C:/work/a");
        let b = Path::new("C:/work/b");

        journals.with(a, |j| j.push(entry("on a")));

        assert_eq!(journals.with(a, |j| j.len()), 1);
        assert_eq!(journals.with(b, |j| j.len()), 0);
        assert_eq!(
            journals.with(b, |j| j.undo_label().map(str::to_owned)),
            None
        );
        assert_eq!(
            journals.with(a, |j| j.undo_label().map(str::to_owned)),
            Some("on a".into())
        );
    }

    #[test]
    fn the_same_path_reaches_the_same_journal_on_every_call() {
        let journals = UndoJournals::default();
        let path = Path::new("C:/work/a");

        journals.with(path, |j| j.push(entry("first")));
        journals.with(path, |j| j.push(entry("second")));

        assert_eq!(journals.with(path, |j| j.labels()), ["first", "second"]);
    }

    #[test]
    fn an_empty_journal_has_nothing_to_undo_or_redo() {
        let mut journal = UndoJournal::default();

        assert!(journal.is_empty());
        assert_eq!(journal.undo_label(), None);
        assert_eq!(journal.redo_label(), None);
        assert!(journal.step_back().is_none());
        assert!(journal.step_forward().is_none());
    }

    #[test]
    fn depth_is_fifty_and_the_oldest_entry_is_dropped() {
        let mut journal = UndoJournal::default();

        for n in 1..=(MAX_DEPTH + 1) {
            journal.push(entry(&format!("op {n}")));
        }

        let labels = journal.labels();
        assert_eq!(labels.len(), MAX_DEPTH);
        assert_eq!(labels.first().map(String::as_str), Some("op 2"));
        assert_eq!(labels.last().map(String::as_str), Some("op 51"));
        assert_eq!(journal.undo_label(), Some("op 51"));
    }

    #[test]
    fn stepping_back_and_forward_moves_an_entry_between_the_halves() {
        let mut journal = UndoJournal::default();
        journal.push(entry("one"));
        journal.push(entry("two"));

        let undone = journal.step_back().map(|e| e.label.clone());
        assert_eq!(undone.as_deref(), Some("two"));
        assert_eq!(journal.undo_label(), Some("one"));
        assert_eq!(journal.redo_label(), Some("two"));

        let redone = journal.step_forward().map(|e| e.label.clone());
        assert_eq!(redone.as_deref(), Some("two"));
        assert_eq!(journal.undo_label(), Some("two"));
        assert_eq!(journal.redo_label(), None);
    }

    #[test]
    fn a_push_clears_the_redo_half() {
        let mut journal = UndoJournal::default();
        journal.push(entry("one"));
        journal.push(entry("two"));
        journal.step_back();
        assert_eq!(journal.redo_label(), Some("two"));

        journal.push(entry("three"));

        assert_eq!(journal.redo_label(), None);
        assert_eq!(journal.labels(), ["one", "three"]);
        assert_eq!(journal.undo_label(), Some("three"));
    }

    #[test]
    fn an_entry_is_removed_by_its_saved_discard_id_from_the_undo_half() {
        let mut journal = UndoJournal::default();
        journal.push(entry("one"));
        journal.push(discard_entry("discard", "20261204T101530Z-01"));
        journal.push(entry("three"));

        assert!(journal.remove_by_discard_id("20261204T101530Z-01"));

        assert_eq!(journal.labels(), ["one", "three"]);
        assert_eq!(journal.undo_label(), Some("three"));
        assert_eq!(journal.redo_label(), None);
    }

    #[test]
    fn an_entry_is_removed_by_its_saved_discard_id_from_the_redo_half() {
        let mut journal = UndoJournal::default();
        journal.push(entry("one"));
        journal.push(discard_entry("discard", "20261204T101530Z-01"));
        journal.step_back();

        assert!(journal.remove_by_discard_id("20261204T101530Z-01"));

        assert_eq!(journal.labels(), ["one"]);
        assert_eq!(journal.undo_label(), Some("one"));
        assert_eq!(journal.redo_label(), None);
    }

    #[test]
    fn an_unknown_discard_id_removes_nothing() {
        let mut journal = UndoJournal::default();
        journal.push(entry("one"));
        journal.push(discard_entry("discard", "20261204T101530Z-01"));

        assert!(!journal.remove_by_discard_id("20261204T101530Z-02"));

        assert_eq!(journal.labels(), ["one", "discard"]);
    }

    #[test]
    fn finalising_a_pending_entry_makes_it_the_next_undo() {
        let mut journal = UndoJournal::default();
        journal.push(entry("one"));
        journal.push(JournalEntry::stopped(
            OperationKind::Merge,
            "Merge topic",
            Vec::new(),
        ));

        assert!(journal.finalise_pending());

        assert_eq!(journal.undo_label(), Some("Merge topic"));
        assert_eq!(journal.labels(), ["one", "Merge topic"]);
        assert!(!journal.finalise_pending());
    }

    #[test]
    fn dropping_a_pending_entry_leaves_the_rest_of_the_stack_untouched() {
        let mut journal = UndoJournal::default();
        journal.push(entry("one"));
        journal.push(JournalEntry::stopped(
            OperationKind::Merge,
            "Merge topic",
            Vec::new(),
        ));

        assert!(journal.drop_pending());

        assert_eq!(journal.labels(), ["one"]);
        assert_eq!(journal.undo_label(), Some("one"));
        assert!(!journal.drop_pending());
    }

    #[test]
    fn dropping_with_no_pending_entry_keeps_a_completed_one() {
        let mut journal = UndoJournal::default();
        journal.push(entry("one"));

        assert!(!journal.drop_pending());

        assert_eq!(journal.labels(), ["one"]);
    }

    // --- record ---------------------------------------------------------

    fn summary_of(
        path: &str,
        undo: Option<(&str, OperationKind)>,
        redo: Option<(&str, OperationKind)>,
    ) -> UndoStackChanged {
        UndoStackChanged {
            path: path.into(),
            undo_label: undo.map(|(l, _)| l.to_owned()),
            redo_label: redo.map(|(l, _)| l.to_owned()),
            undo_kind: undo.map(|(_, k)| k),
            redo_kind: redo.map(|(_, k)| k),
        }
    }

    #[test]
    fn recording_pushes_the_entry_and_emits_the_new_labels_for_its_path() {
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();

        record(&journals, "C:/work/a", entry("Commit \"Fix\""), &events);

        assert_eq!(
            journals.with(Path::new("C:/work/a"), |j| j.labels()),
            ["Commit \"Fix\""]
        );
        assert_eq!(
            events.all(),
            [summary_of(
                "C:/work/a",
                Some(("Commit \"Fix\"", OperationKind::Commit)),
                None
            )]
        );
    }

    #[test]
    fn recording_clears_the_redo_half_and_the_event_says_so() {
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        let path = Path::new("C:/work/a");
        journals.with(path, |j| {
            j.push(entry("one"));
            j.step_back();
        });

        record(
            &journals,
            "C:/work/a",
            JournalEntry::new(OperationKind::BranchCreate, "Create branch x", Vec::new()),
            &events,
        );

        assert_eq!(journals.with(path, |j| j.labels()), ["Create branch x"]);
        assert_eq!(
            journals.with(path, |j| j.redo_label().map(str::to_owned)),
            None
        );
        assert_eq!(
            events.all(),
            [summary_of(
                "C:/work/a",
                Some(("Create branch x", OperationKind::BranchCreate)),
                None
            )]
        );
    }

    #[test]
    fn recording_on_one_path_leaves_every_other_stack_alone() {
        let journals = UndoJournals::default();
        let events = RecordedEvents::default();
        journals.with(Path::new("C:/work/b"), |j| j.push(entry("on b")));

        record(&journals, "C:/work/a", entry("on a"), &events);

        assert_eq!(
            journals.with(Path::new("C:/work/b"), |j| j.labels()),
            ["on b"]
        );
        let paths: Vec<String> = events.all().into_iter().map(|e| e.path).collect();
        assert_eq!(paths, ["C:/work/a"]);
    }
}
