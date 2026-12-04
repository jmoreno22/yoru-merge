---
id: T14
title: "Wire the toast Undo action, palette entries and Ctrl+Z / Ctrl+Y"
layer: "ui"
deps: ["T13"]
acs: ["AC-06", "AC-18", "AC-19"]
files_hint: ["src/app/core/services/ops/ops-runner.ts", "src/app/features/command-palette/palette-commands.ts", "src/app/shared/ui/keyboard-shortcuts.service.ts"]
owner: "Jhoan Moreno"
estimate: "M"
status: "done"
---

# T14 — Wire the toast Undo action, palette entries and Ctrl+Z / Ctrl+Y

## Why

Derives from [screens SCR-01 typing, SCR-04, SCR-05](../screens.md), [sad §8 Keyboard, Toasts](../sad.md). Satisfies [AC-06](../spec.md), [AC-18](../spec.md), [AC-19](../spec.md).

## What

`ops-runner.ts`: the success toast of an undoable operation carries **Undo** (`ACTION_TIMEOUT_MS`) with one shared dedupe key. `palette-commands.ts`: "Undo: <label>" / "Redo: <label>" with `yoru-kbd`, empty variants that call nothing. `keyboard-shortcuts.service.ts`: Ctrl+Z / Ctrl+Y without `allowInInputs`, skipped while a dialog is open.

## Definition of Done

- [ ] Component tests show an undoable operation's result toast offering Undo for 10 s and replacing the previous one, palette entries naming the operation (or "nothing to undo"), and Ctrl+Z / Ctrl+Y ignored in text fields and dialogs while Ctrl+Shift+Z still toggles Zen mode.
- [ ] component test (jsdom): Ctrl+Z in `commit-composer` edits text, no `undo` invoke
- [ ] palette entry acts even when a text field had focus
- [ ] `pnpm test` and `pnpm lint` clean
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Reuses `yoru-toast-host`, `command-palette`, `yoru-kbd`. Zen mode binding untouched.
