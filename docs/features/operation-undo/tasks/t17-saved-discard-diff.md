---
id: T17
title: "Show a saved discard's diff with a Restore button"
layer: "ui"
deps: ["T13"]
acs: ["AC-11"]
files_hint: ["src/app/core/services/workspace.store.ts", "src/app/shared/ui/yoru-diff-source.ts", "src/app/shared/ui/yoru-diff-source.html", "src/app/core/services/ops/repo-ops.ts"]
owner: "Jhoan Moreno"
estimate: "S"
status: "done"
---

# T17 — Show a saved discard's diff with a Restore button

## Why

Derives from [screens SCR-08 (wireframe F), ledger L3](../screens.md). Satisfies [AC-11](../spec.md).

## What

`DiffSource` gains `{ kind: 'savedDiscard'; id }`; showing it mirrors `showStash` (`saved_discard_diff` → `diffText`); `yoru-diff-source` renders the header and Restore (→ `undo-ops.restore`).

## Definition of Done

- [ ] Component tests show Show diff opening the diff viewer with the header "Saved discard · <date>" and a Restore button, an info toast for an empty diff and an error toast on a diff error.
- [ ] component test per SCR-08 state
- [ ] `ng build` (strictTemplates) clean after the union change
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

`DiffSource` is a shared TS union: every exhaustive switch on it must handle the new variant in this same task (contract-task rule).
