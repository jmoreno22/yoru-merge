---
id: T15
title: "Show recoverability in the discard, hard reset and forced checkout prompts"
layer: "ui"
deps: ["T12"]
acs: ["AC-02b", "AC-08", "AC-09"]
files_hint: ["src/app/features/working-changes/discard-confirm-modal.ts", "src/app/features/working-changes/discard-confirm-modal.html", "src/app/features/commit-list/commit-actions.service.ts", "src/app/shared/components/sidebar/checkout-dirty-dialog.ts", "src/app/shared/components/sidebar/checkout-dirty-dialog.html"]
owner: "Jhoan Moreno"
estimate: "M"
status: "done"
---

# T15 — Show recoverability in the discard, hard reset and forced checkout prompts

## Why

Derives from [screens SCR-03 (wireframe A), SCR-06 copy failed](../screens.md), [screens ledger L2](../screens.md). Satisfies [AC-02b](../spec.md), [AC-08](../spec.md), [AC-09](../spec.md).

## What

`DiscardConfirmModal`: "Not recoverable" section (`yoru-section-header`, `yoru-badge`, sizes, "over 50 MB" / "over the 500 MB total"), spinner on the confirm button while the preview loads. Hard-reset confirm (`commit-actions.service`): "kept in Stashes → Recent discards for 7 days" + not-recoverable names, `doubleConfirm` kept. `CheckoutDirtyDialog` Force: same copy + list. Copy failure → "Nothing discarded: couldn't keep a copy of <file> (<reason>)."

## Definition of Done

- [ ] Component tests show each prompt calling `preview_discard` first, listing not-recoverable files with size and reason, disabling confirm while loading, closing with an error toast on a preview error, and the new copy about Recent discards.
- [ ] one component test per variant (discard default / not recoverable / loading / error, hard reset, forced checkout)
- [ ] danger tone kept (DESIGN.md § Sakura is not red)
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Reuses existing dialogs; no new component.
