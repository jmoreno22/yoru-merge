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

use git2::Repository;

use crate::commands::git::validate_repo_path;
use crate::models::undo::{UndoStackChanged, UndoSummary};
use crate::models::RepoState;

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

    /// Settles a stopped entry on top of the undo half whose operation git no longer
    /// reports as in progress, i.e. finished or aborted outside the app: it becomes
    /// undoable when its refs moved, else it is dropped. `position` reads where a ref
    /// is now. Returns whether the stack changed.
    pub fn settle_pending(&mut self, position: impl Fn(&str) -> Option<String>) -> bool {
        let Some(top) = self.cursor.checked_sub(1) else {
            return false;
        };
        let entry = &mut self.entries[top];
        if !entry.pending {
            return false;
        }
        let now: Vec<Option<String>> = entry.refs.iter().map(|r| position(&r.name)).collect();
        if entry.refs.iter().zip(&now).any(|(r, now)| *now != r.before) {
            for (r, now) in entry.refs.iter_mut().zip(now) {
                r.after = now;
            }
            entry.finalise();
        } else {
            self.entries.remove(top);
            self.cursor = top;
        }
        true
    }

    /// Pushes an operation the app just ran. A stopped entry still on top whose
    /// operation is no longer in progress was ended by this one (a commit or a hard
    /// reset), which stands for it. Returns whether to tell the UI: always for a
    /// completed operation, for a stopped one only when it cleared the redo half.
    pub fn record(&mut self, entry: JournalEntry, stopped_now: bool) -> bool {
        if !stopped_now && self.undo_top_mut().is_some_and(|e| e.pending) {
            self.cursor -= 1;
            self.entries.remove(self.cursor);
        }
        let tell = !entry.pending || self.cursor < self.entries.len();
        self.push(entry);
        tell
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
    recorded(journals, events, path, || ((), Some(entry)));
}

/// Runs one undoable operation on the working tree at `path` and records the entry
/// `op` returns, if any. A stopped operation left on the stack is settled first.
/// Everything runs under the journal lock (ADR-0001), so `op` must not lock it again.
pub fn recorded<T>(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
    op: impl FnOnce() -> (T, Option<JournalEntry>),
) -> T {
    let (result, event) = journals.with(Path::new(path), |j| {
        let mut changed = settle(j, path);
        let (result, entry) = op();
        if let Some(entry) = entry {
            changed |= j.record(entry, in_progress(path));
        }
        (result, changed.then(|| j.changed_event(path)))
    });
    if let Some(event) = event {
        events.stack_changed(event);
    }
    result
}

fn open(path: &str) -> Option<Repository> {
    validate_repo_path(path).ok()?;
    Repository::open(path).ok()
}

/// Whether git reports a merge, rebase, cherry-pick or revert as stopped at `path`.
fn in_progress(path: &str) -> bool {
    open(path).is_some_and(|repo| observe::stopped_operation(&repo) != RepoState::Clean)
}

/// [`UndoJournal::settle_pending`] against the repository at `path`.
pub(crate) fn settle(journal: &mut UndoJournal, path: &str) -> bool {
    let Some(repo) = open(path) else {
        return false;
    };
    if observe::stopped_operation(&repo) != RepoState::Clean {
        return false;
    }
    journal.settle_pending(|name| observe::ref_position(&repo, name))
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

    /// ADR-0001: reading the before-position, running git and pushing the entry are one
    /// critical section, so an undo cannot move the branch in between.
    #[test]
    fn the_journal_stays_locked_from_the_start_of_an_operation_until_its_entry_is_pushed() {
        let journals = Arc::new(UndoJournals::default());
        let (started, operation_running) = std::sync::mpsc::channel();
        let worker = {
            let journals = Arc::clone(&journals);
            std::thread::spawn(move || {
                let events = RecordedEvents::default();
                recorded(&journals, &events, "C:/work/a", || {
                    started.send(()).expect("signal the start");
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    ((), Some(entry("slow operation")))
                });
            })
        };
        operation_running.recv().expect("the operation started");

        let seen = journals.with(Path::new("C:/work/a"), |j| j.labels());

        worker.join().expect("worker");
        assert_eq!(
            seen,
            ["slow operation"],
            "the journal was reachable while the operation ran"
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
