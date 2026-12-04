---
id: T2
title: "Implement the ordered safety chain as a pure function"
layer: "domain"
deps: ["T1"]
acs: ["AC-03b", "AC-04", "AC-05b", "AC-10", "AC-14", "AC-15", "AC-15c", "AC-16"]
files_hint: ["src-tauri/src/undo/checks.rs", "src-tauri/src/undo/mod.rs"]
owner: "Jhoan Moreno"
estimate: "M"
status: "todo"
---

# T2 — Implement the ordered safety chain as a pure function

## Why

Derives from [sad §6 critical flow 1](../sad.md) chain order, [sad §10 QG-1](../sad.md), [contract `Refusal`](../contracts/public-api.md). Satisfies [AC-03b](../spec.md), [AC-04](../spec.md), [AC-05b](../spec.md), [AC-10](../spec.md), [AC-14](../spec.md), [AC-15](../spec.md), [AC-15c](../spec.md), [AC-16](../spec.md).

## What

`checks.rs`: `(entry, observation, direction) -> Proceed | Refusal`, in order: stopped operation (on conflicts or paused) → moved refs (stash by commit, not position) / different checked-out branch → published commits (with `can_revert` only for exactly one added commit) → branch or tag blocked (unique commits counting remote-tracking refs, checked out, name taken) → changed files (discard, pop, keep-mode overlap) → object missing (redo). Defines the `Observation` struct T5 fills.

## Definition of Done

- [ ] One pure test per refusal rule over `checks.rs` returns the expected `Refusal` (or Proceed) from a constructed entry + observation, and the first refusal in chain order wins.
- [ ] a pure test per rule: AC-03b ×3, AC-04, AC-05b (incl. `ObjectMissing`), AC-10, AC-14 (one vs several commits), AC-15, AC-15c, AC-16 (conflict and paused)
- [ ] a precedence test: two conditions at once → the earlier one is reported
- [ ] AC-15b: staged / fetched / edited-elsewhere observations → Proceed
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

No git, no filesystem: the observation is data. T5 owns how it is read.
