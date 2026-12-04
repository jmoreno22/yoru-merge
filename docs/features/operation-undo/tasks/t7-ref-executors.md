---
id: T7
title: "Undo and redo branch, tag and stash operations"
layer: "app"
deps: ["T1"]
acs: ["AC-03", "AC-04", "AC-17"]
files_hint: ["src-tauri/src/undo/apply.rs"]
owner: "Jhoan Moreno"
estimate: "M"
status: "done"
---

# T7 — Undo and redo branch, tag and stash operations

## Why

Derives from [ADR-0002](../adr/0002-undo-by-restoring-recorded-ref-positions-with-a-per-operation-working-tree-mode.md) rules table, [spec AC-03, AC-04](../spec.md). Satisfies [AC-03](../spec.md), [AC-04](../spec.md), [AC-17](../spec.md).

## What

Executors via `update-ref` with the expected old value: branch recreated at its commit with its upstream config, rename back, created branch deleted; annotated tag recreated at the recorded tag object; stash `store` of the recorded commit with its message, then for a pop restore each touched file to its pre-pop content (git step first, file writes last, compensation on failure).

## Definition of Done

- [ ] Integration tests show branch create/delete/rename, tag delete and stash drop/pop undone and redone with compare-and-swap ref updates, a stash restored by commit even after its position changed, and a pop's file restore compensated on failure.
- [ ] a deleted branch comes back with the same upstream; a deleted annotated tag keeps kind and message
- [ ] stash drop undone after a newer stash was saved → same stash back
- [ ] a ref moved by something else makes the CAS fail → `Failed`, nothing overwritten
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Shares `apply.rs` with T6 → same lane, serialized.
