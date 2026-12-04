---
id: T5
title: "Observe the repository state the safety chain needs"
layer: "infra"
deps: ["T1"]
acs: ["AC-03b", "AC-14", "AC-15", "AC-15c", "AC-16"]
files_hint: ["src-tauri/src/undo/observe.rs"]
owner: "Jhoan Moreno"
estimate: "M"
status: "todo"
---

# T5 — Observe the repository state the safety chain needs

## Why

Derives from [sad §5](../sad.md) `observe.rs`, [ADR-0002](../adr/0002-undo-by-restoring-recorded-ref-positions-with-a-per-operation-working-tree-mode.md). Satisfies [AC-03b](../spec.md), [AC-14](../spec.md), [AC-15](../spec.md), [AC-15c](../spec.md), [AC-16](../spec.md).

## What

Read with git2 (+ `GitCmd` where git2 lacks it): ref positions the entry touched, stashes by commit, checked-out branch / detached, stopped merge/rebase/cherry-pick/revert including a rebase paused on `edit` (reuse `repo_state`), commits reachable from the upstream as last fetched (no fetch), reachability from any other ref including remote-tracking, file fingerprints, uncommitted files intersecting the files that differ between two commits.

## Definition of Done

- [ ] Integration tests on temporary repositories fill the `Observation` correctly for a stopped and a paused operation, moved refs, a different checked-out branch, published commits, unique commits and keep-mode overlapping files.
- [ ] one integration test per field above
- [ ] observation of the 12.9k-commit reference repository stays within the undo latency budget (logged by the test, not asserted)
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Reads only — never writes. The latency budget (≤ 500 ms p95) is measured with the checks included (sad §10).
