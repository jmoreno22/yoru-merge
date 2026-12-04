---
id: T9
title: "Record commit, amend, reset, rebase, merge, cherry-pick and revert"
layer: "ports"
deps: ["T8", "T3"]
acs: ["AC-01", "AC-02", "AC-02b", "AC-16"]
files_hint: ["src-tauri/src/commands/staging.rs", "src-tauri/src/commands/advanced.rs", "src-tauri/src/commands/merge.rs", "src-tauri/src/commands/sequencer.rs"]
owner: "Jhoan Moreno"
estimate: "L"
status: "todo"
---

# T9 — Record commit, amend, reset, rebase, merge, cherry-pick and revert

## Why

Derives from [contract — changed commands](../contracts/public-api.md), [sad §6 flows 3 and 6](../sad.md). Satisfies [AC-01](../spec.md), [AC-02](../spec.md), [AC-02b](../spec.md), [AC-16](../spec.md).

## What

In place, signatures unchanged: `create_commit` (commit / amend), `reset_to_commit` (soft / mixed / hard — hard with changes: saved discard first, copy failure → `ResetResult::Error` naming the file, nothing reset), `rebase_branch` / `apply_rebase`, `merge_branch` (incl. a merge that ends as a fast-forward), `cherry_pick`, `revert_commit`; sequencer `continue_*` finalises, `abort_*` / `abort_merge` drop the pending entry.

## Definition of Done

- [ ] Command tests show each history command pushing one entry on success and none on failure, a hard reset over changes keeping a saved discard first, and a conflicted stop creating a pending entry that continue finalises and abort drops.
- [ ] one test per command: success → one entry with the right label; failure → none
- [ ] hard reset copy failure → nothing reset (AC-08 via AC-02b)
- [ ] conflicted merge → no event until continue; abort → entry gone
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Record at the command boundary only, never inside `_inner` helpers (sad §11 deadlock risk).
