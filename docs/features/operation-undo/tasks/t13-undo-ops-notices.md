---
id: T13
title: "Add undo-ops and map every outcome to a toast or refusal notice"
layer: "app"
deps: ["T12"]
acs: ["AC-03", "AC-03b", "AC-04", "AC-05b", "AC-10", "AC-14", "AC-15", "AC-16", "AC-17"]
files_hint: ["src/app/core/services/ops/undo-ops.ts", "src/app/core/services/current-repo.service.ts"]
owner: "Jhoan Moreno"
estimate: "M"
status: "todo"
---

# T13 — Add undo-ops and map every outcome to a toast or refusal notice

## Why

Derives from [screens SCR-04, SCR-06](../screens.md), [ADR-0004](../adr/0004-report-undo-outcomes-as-a-typed-enum-and-stack-changes-as-an-event.md). Satisfies [AC-03](../spec.md), [AC-03b](../spec.md), [AC-04](../spec.md), [AC-05b](../spec.md), [AC-10](../spec.md), [AC-14](../spec.md), [AC-15](../spec.md), [AC-16](../spec.md), [AC-17](../spec.md).

## What

`undo-ops.ts`: `undo()`, `redo()`, `restore(id)`, `deleteSavedDiscard(id)`; a pure `outcomeToNotice` mapping. Actions reuse the centre block switch to `'reflog'`, the Stashes view, and `commit-actions.service`'s revert confirm. Undo of a branch deleted with its remote adds "the remote branch stays deleted" (spec AC-03). Expose them on the `CurrentRepoService` façade.

## Definition of Done

- [ ] Pure TS tests map every `UndoOutcome` / `Refusal` variant to the SCR-04 / SCR-06 message, level and action (Open Reflog, Open Stashes, Revert… only for one commit, Retry), with lists cut to 3 names + "and N more".
- [ ] one test per SCR-06 row
- [ ] `Failed` → error toast with **Retry** calling the same command
- [ ] refusal notices pair an icon with words (DESIGN.md § Accessibility)
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Reuses `ToastService` (warning level, 10 s), `lucideTriangleAlert`. No new component.
