---
id: T1
title: "Add the undo journal module and the shared undo models"
layer: "domain"
deps: []
acs: ["AC-05", "AC-06", "AC-13"]
files_hint: ["src-tauri/src/undo/mod.rs", "src-tauri/src/undo/entry.rs", "src-tauri/src/models/undo.rs", "src-tauri/src/models/mod.rs", "src-tauri/src/lib.rs"]
owner: "Jhoan Moreno"
estimate: "M"
status: "done"
---

# T1 — Add the undo journal module and the shared undo models

## Why

Derives from [sad §5](../sad.md) internal decomposition, [ADR-0001](../adr/0001-own-the-undo-stack-in-a-rust-operation-journal-keyed-by-working-tree.md), [data-model.md](../data-model.md) journal entry, [contract models](../contracts/public-api.md). Satisfies [AC-05](../spec.md), [AC-06](../spec.md), [AC-13](../spec.md).

## What

Create `undo/` beside `graph/` with `UndoJournals` (Tauri managed state: per working-tree path, a lock, the stack and its redo half) and `entry.rs` (kind, label, ref positions before/after, pending flag, saved discard id, file fingerprints). Add `models/undo.rs` with every serde type of the contract (`UndoOutcome`, `Refusal`, `StoppedKind`, `UndoSummary`, `DiscardTarget`, `DiscardPreview`, `NotRecoverableFile`, `SavedDiscardInfo`, `DiscardOperation`). Register `.manage(UndoJournals)` in `lib.rs`. No commands yet.

## Definition of Done

- [ ] Pure Rust tests show one journal per working-tree path, a 50-entry depth that drops the oldest, a redo half cleared by every push, and an entry removable by its saved discard id.
- [ ] unit tests: per-path isolation, depth 50 drops the oldest (spec §6), push clears redo, remove-by-discard-id, pending entry finalise / drop
- [ ] serde tests pin the JSON of every `UndoOutcome` / `Refusal` variant to the contract examples
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

`models/undo.rs` is the contract file T12 mirrors in TS; its variant order follows the safety chain. The journal lock must not be re-entrant-sensitive: record only at command boundaries (sad §11).
