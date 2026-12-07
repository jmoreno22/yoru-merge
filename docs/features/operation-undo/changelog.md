# Changelog — operation-undo

## operation-undo — undo and redo what the app does to a repository

**What:** `Ctrl+Z` undoes and `Ctrl+Y` redoes the last operation the app ran on the active repository: commit, amend, reset, rebase, merge, cherry-pick, revert, branch create/delete/rename, tag delete, stash drop/pop and discards. The stack holds the last 50 operations per working tree for the session. A result toast offers Undo for 10 s, and the command palette lists "Undo: …" / "Redo: …". Discarded changes are kept for 7 days as saved discards. This covers a file, hunk, lines or all changes, and the changes a hard reset or forced checkout overwrites. They are listed under Stashes → Recent discards, where each can be previewed, restored or deleted.

**Why:** a mistaken reset, discard or branch delete used to cost work unless the developer knew the reflog. See [spec](spec.md) §1/§2. Key decisions:
- [ADR-0001](adr/0001-own-the-undo-stack-in-a-rust-operation-journal-keyed-by-working-tree.md): one Rust journal per working tree, under one lock.
- [ADR-0002](adr/0002-undo-by-restoring-recorded-ref-positions-with-a-per-operation-working-tree-mode.md): undo restores the recorded ref positions, with a working-tree mode chosen per operation.
- [ADR-0003](adr/0003-store-saved-discards-as-raw-file-copies-in-the-worktree-git-directory.md): saved discards are raw copies under `<git-dir>/yoru-merge/discards/`.
- [ADR-0004](adr/0004-report-undo-outcomes-as-a-typed-enum-and-stack-changes-as-an-event.md): typed `UndoOutcome` / `Refusal` and an `undo-stack-changed` event.

Undo refuses, says why and leaves the entry on the stack in these cases:
- it would overwrite later work, for example after the branch moved or files changed since the operation;
- the commits are already on the upstream, where it offers Revert instead;
- an operation is stopped on conflicts.

An operation that stopped and was then finished or aborted outside the app is dropped from the stack, never adopted.

**How to use:** run an operation through the app, then press `Ctrl+Z` outside a text field, click Undo on the toast, or pick "Undo: …" in the palette. Redo works the same way with `Ctrl+Y`. To get discarded work back after the session, go to Stashes → Recent discards → Restore. IPC surface: `undo`, `redo`, `undo_summary`, `preview_discard`, `list_saved_discards`, `saved_discard_diff`, `restore_saved_discard`, `delete_saved_discard` ([contracts](contracts/)).

**Operational notes:**
- Migration: none. Saved discards are created on demand under `<git-dir>/yoru-merge/discards/` and expire after 7 days when the repository is opened.
- Feature flag / config: none. The limits are fixed: 50 MB per file and 500 MB per discard; larger files are named in the prompt and not kept.
- Rollback: revert the merge. Leftover `<git-dir>/yoru-merge/discards/` folders are inert and can be deleted by hand.
- User-visible change: the commit toast offers Undo instead of Push.

**Acceptance criteria delivered:** AC-01 to AC-19, including AC-02b, AC-03b, AC-05b, AC-15b and AC-15c. Review record: [`_review/review-2026-12-07.md`](_review/review-2026-12-07.md) (PASS).
