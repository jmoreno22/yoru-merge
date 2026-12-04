---
status: Accepted
owner: "Jhoan Moreno"
reviewers: ["Tech Lead"]
updated_at: "2026-12-04"
feature_size: "M"
ticket: "operation-undo"
---

# 0001 — Own the undo stack in a Rust operation journal keyed by working tree

- **Status:** Accepted
- **Date:** 2026-12-04
- **Deciders:** Jhoan Moreno (Tech Lead), during the design Socratic walk

## Context

Undoing an operation needs the state immediately before and immediately after it — the position of every ref it touched and, for discards and stash pops, the fingerprint of every file — with nothing changing in between. Today the backend has no per-repository serialisation of git operations: only the frontend `OpsRunner` busy flags, which guard one tab. The 16 undoable operation types are spread across seven Rust command modules (`staging`, `hunks`, `advanced`, `merge`, `branch_ops`, `tags`, `stash`) and five frontend ops services. Spec §8 Q2 also asked whether tabs on the same repository share one undo stack.

## Decision drivers

- §1 quality goal 1, Safety — the capture must bracket the operation exactly (spec §6 Safety: 0 undos that act on an unrecognised state).
- §1 quality goal 3, Responsiveness — undo/redo p95 ≤ 500 ms (spec §6); no extra IPC round trips per operation.
- Spec AC-06 — an operation on another repository, or outside the app, is never on this repository's stack.
- §2 Constraint — a capability is a Rust command + a `tauri-git.service.ts` wrapper; features never `invoke` directly.

## Considered options

1. **Rust operation journal** — a Rust module holds one journal per working-tree path in Tauri managed state, behind a lock that serialises that repository's undoable operations; each undoable command records itself from the inside and the frontend reads `{ undo, redo }` labels.
2. **Frontend-owned stack** — the stack lives in each tab's `RepoState`; every ops service calls a Rust `snapshot` command before and after the operation and a `restore` command to undo.

## Decision outcome

**Chosen:** Option 1, Rust operation journal. The capture runs in the same process step as the operation, under the same lock, so no watcher refresh or terminal command can slip between "before" and the operation from inside the app; the stack has one owner; and the existing `invoke` calls keep their shape. Option 2 would still need a backend lock for serialisation, splitting the state across two sides, and adds two IPC round trips per operation.

The journal key is the canonical working-tree path. `WorkspaceStore.openWorkspace` reuses an existing tab for a path that is already open, so two tabs never share a path and spec §8 Q2 reduces to linked worktrees: they have different paths and keep separate journals, and a ref one of them moves is caught by the other's moved-ref check (AC-15, AC-05b).

## Consequences

**Positive**
- Before/after capture is consistent for every operation the app performs; concurrent undoable commands on one repository are serialised for the first time.
- One source of truth: palette entries, the toast's Undo and Ctrl+Z all read the same journal.
- The 16 operation commands keep their IPC signatures; the frontend change is additive (a summary event and the new commands listed in SAD §5).

**Negative**
- The Rust backend gains its first piece of mutable per-repository domain state beyond caches (`HistoryCache`, `WatcherState`); its tests need temporary repositories rather than pure functions for the capture paths.
- Every undoable command must be routed through the journal; a new undoable operation added later that forgets to do so is silently not undoable (a review-checklist item, §11).

**Neutral**
- The journal lives in process memory and is lost when the app closes — exactly the spec's session scope (§3 non-goals). Saved discards are persisted separately (ADR-0003).
- Moving the stack to the frontend later would mean re-routing all 16 types — the reason this is an ADR.

## Links

- Spec: [[../spec.md]] — US-01, US-02, US-06, AC-06, §8 Q2
- SAD: [[../sad.md]] §4 (choice 1), §5, §6
- Related ADR: [[0002-undo-by-restoring-recorded-ref-positions-with-a-per-operation-working-tree-mode]]
