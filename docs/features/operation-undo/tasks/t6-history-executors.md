---
id: T6
title: "Undo and redo history operations by restoring ref positions"
layer: "app"
deps: ["T1", "T4"]
acs: ["AC-01", "AC-02", "AC-02b", "AC-15b", "AC-17"]
files_hint: ["src-tauri/src/undo/apply.rs"]
owner: "Jhoan Moreno"
estimate: "L"
status: "done"
---

# T6 — Undo and redo history operations by restoring ref positions

## Why

Derives from [ADR-0002](../adr/0002-undo-by-restoring-recorded-ref-positions-with-a-per-operation-working-tree-mode.md) rules table, [sad §6 critical flow 1 and flow 5](../sad.md). Satisfies [AC-01](../spec.md), [AC-02](../spec.md), [AC-02b](../spec.md), [AC-15b](../spec.md), [AC-17](../spec.md).

## What

`apply.rs` history executors: per the ADR-0002 table, `reset --soft` / `reset --keep` to the recorded before/after; the hard reset's undo runs the git step first, then T4's restore, and compensates the reset if the restore fails. Redo reuses the existing commits (no hook runs).

## Definition of Done

- [ ] Integration tests show commit/amend/soft/mixed reset undo and redo in `--soft`, hard reset/rebase/merge/cherry-pick/revert in `--keep` with the hard reset's saved discard restored, later uncommitted changes preserved, and a failed step leaving the repository as before.
- [ ] AC-01: commit undo restages the changes and keeps later edits
- [ ] AC-02: rebase (incl. interactive), merge, cherry-pick, revert return as one step
- [ ] AC-02b: hard reset undo returns the changes unstaged, byte-identical
- [ ] AC-17: injected `index.lock` → `Failed`, refs and files unchanged
- [ ] redo of a commit runs no hook (a failing `pre-commit` hook does not block it)
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Shares `apply.rs` with T7 → same lane.
