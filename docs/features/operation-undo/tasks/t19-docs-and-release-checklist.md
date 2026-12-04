---
id: T19
title: "Document undo, the shortcuts and the release latency checks"
layer: "docs"
deps: ["T14", "T15", "T16", "T17", "T18"]
acs: ["AC-19"]
files_hint: ["README.md", "ARCHITECTURE.md", "CHANGELOG.md", "CONTRIBUTING.md"]
owner: "Jhoan Moreno"
estimate: "S"
status: "done"
---

# T19 — Document undo, the shortcuts and the release latency checks

## Why

Derives from [spec §6](../spec.md) measurements, [sad §7 Monitoring](../sad.md). Satisfies [AC-19](../spec.md).

## What

Update the three docs; add the two hand measurements (undo/redo p95 ≤ 500 ms on the 12.9k-commit reference repository; discard overhead ≤ 300 ms for ≤ 50 files / 10 MB on Windows and Linux) to a new "Release checklist" section in CONTRIBUTING.md — spec §6 cites a release checklist the repo does not have yet.

## Definition of Done

- [ ] README lists Ctrl+Z / Ctrl+Y, ARCHITECTURE.md describes the `undo/` module and the event, CHANGELOG has an Unreleased entry, and a new "Release checklist" section in CONTRIBUTING.md names the spec §6 latency and discard-overhead measurements.
- [ ] `pnpm lint` unaffected
- [ ] links in the docs resolve
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Security review (spec §6.1) is required before release — note it in the CHANGELOG entry's PR, not in the docs.
