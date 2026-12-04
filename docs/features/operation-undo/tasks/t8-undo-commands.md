---
id: T8
title: "Expose undo, redo, summary and saved discard commands with the stack event"
layer: "ports"
deps: ["T2", "T4", "T5", "T6", "T7"]
acs: ["AC-05", "AC-05b", "AC-06", "AC-11", "AC-13", "AC-17"]
files_hint: ["src-tauri/src/commands/undo.rs", "src-tauri/src/commands/mod.rs", "src-tauri/src/lib.rs", "src-tauri/src/undo/mod.rs"]
owner: "Jhoan Moreno"
estimate: "M"
status: "done"
---

# T8 — Expose undo, redo, summary and saved discard commands with the stack event

## Why

Derives from [contract — new commands](../contracts/public-api.md), [events](../contracts/events.md), [ADR-0004](../adr/0004-report-undo-outcomes-as-a-typed-enum-and-stack-changes-as-an-event.md), [sad §6 flows 1, 4, 7, 8](../sad.md). Satisfies [AC-05](../spec.md), [AC-05b](../spec.md), [AC-06](../spec.md), [AC-11](../spec.md), [AC-13](../spec.md), [AC-17](../spec.md).

## What

`commands/undo.rs`: `undo`, `redo`, `undo_summary`, `preview_discard`, `list_saved_discards`, `saved_discard_diff`, `restore_saved_discard` (stopped-operation and changed-files refusals, then drop its entry), `delete_saved_discard`. A `record(...)` helper in `undo/mod.rs` that the changed commands call (push, clear redo, emit). Register every command in `generate_handler!`. Validate every argument before fs/git access.

## Definition of Done

- [ ] Command tests show `undo`/`redo` taking the lock, running observe → chain → executor, moving entries between halves and emitting `undo-stack-changed`; restore and delete drop the matching entry; empty sides return `nothing_to_undo` / `nothing_to_redo`.
- [ ] `undo` / `redo` never return `Err`; an invalid path → `Failed`
- [ ] event payload `{ path, undo_label, redo_label }` after every journal change
- [ ] restore during a stopped operation → `StoppedOperation`, nothing restored (AC-16)
- [ ] `cargo clippy --all-targets -- -D warnings` clean
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Holds the lock from observation to the end of the step (sad §8 Concurrency).
