---
id: T12
title: "Mirror the undo models in TS and route the stack event into RepoState"
layer: "wiring"
deps: ["T1"]
acs: ["AC-06", "AC-18"]
files_hint: ["src/app/core/models/undo.model.ts", "src/app/core/services/tauri-git.service.ts", "src/app/core/services/workspace.store.ts", "src/app/core/services/current-repo.service.ts", "src/testing/tauri-git-stub.ts"]
owner: "Jhoan Moreno"
estimate: "M"
status: "done"
---

# T12 — Mirror the undo models in TS and route the stack event into RepoState

## Why

Derives from [ADR-0004](../adr/0004-report-undo-outcomes-as-a-typed-enum-and-stack-changes-as-an-event.md), [contract models](../contracts/public-api.md), [events](../contracts/events.md). Satisfies [AC-06](../spec.md), [AC-18](../spec.md).

## What

`undo.model.ts` (snake_case mirrors, tagged unions on `kind`), one `TauriGitService` wrapper per new command, `RepoState` gains `undoLabel`, `redoLabel` and `savedDiscards` signals; `current-repo.service.ts` listens to `undo-stack-changed` as it does `repo-changed` and calls `undo_summary` when a tab opens or activates.

## Definition of Done

- [ ] Pure TS tests show `undo-stack-changed` updating only the matching tab's labels, `undo_summary` read on open/activate, and the TS models parsing every contract example.
- [ ] event for another path leaves this tab untouched (AC-06)
- [ ] the contract JSON examples parse into the TS unions (serde round-trip pin, sad §8 Testing)
- [ ] `pnpm lint` and `ng build` (strictTemplates) clean
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Parallel branch: needs only the contract, not the commands. Shares `workspace.store.ts` with T17 → same lane.
