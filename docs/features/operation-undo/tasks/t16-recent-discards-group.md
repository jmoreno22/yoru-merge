---
id: T16
title: "Add the Recent discards group to the Stashes section"
layer: "ui"
deps: ["T13"]
acs: ["AC-11", "AC-12", "AC-13"]
files_hint: ["src/app/shared/components/sidebar/refs-tree.ts", "src/app/shared/components/sidebar/refs-menus.ts", "src/app/shared/components/sidebar/refs-actions.service.ts"]
owner: "Jhoan Moreno"
estimate: "M"
status: "todo"
---

# T16 — Add the Recent discards group to the Stashes section

## Why

Derives from [screens SCR-07 (wireframe E), SCR-03 delete saved discard](../screens.md). Satisfies [AC-11](../spec.md), [AC-12](../spec.md), [AC-13](../spec.md).

## What

New `refs-tree` node kind for a saved discard (archive icon + "<n> files · <operation> · <relative date>", exact date in the tooltip), loaded with the refs panel on open/activate. Row menu: Show diff (also dblclick) → T17, Restore → `undo-ops.restore`, Delete now… → `ConfirmDialog` danger "Delete this saved discard? Its N files are removed from disk and can't be restored."

## Definition of Done

- [ ] Component tests show the group listing saved discards newest first with file count, operation word and relative date, hidden when empty, a muted error line on a list error, and Restore / Delete now… (danger confirm) removing the row.
- [ ] one component test per SCR-07 state
- [ ] virtual-scroll stand-in from `src/testing/` where the tree needs it
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Reuses `yoru-section-header`, `yoru-context-menu`. Shares `refs-*` files with no other task.
