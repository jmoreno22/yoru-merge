---
id: T18
title: "Run the restore-fidelity and refusal matrix end to end"
layer: "tests"
deps: ["T9", "T10", "T11"]
acs: ["AC-02b", "AC-05", "AC-07"]
files_hint: ["src-tauri/src/undo/matrix_tests.rs", "src-tauri/src/undo/mod.rs"]
owner: "Jhoan Moreno"
estimate: "M"
status: "done"
---

# T18 — Run the restore-fidelity and refusal matrix end to end

## Why

Derives from [spec §6 Restore fidelity, Safety](../spec.md), [sad §10 QG-1, QG-2](../sad.md). Satisfies [AC-02b](../spec.md), [AC-05](../spec.md), [AC-07](../spec.md).

## What

A `#[cfg(test)]` module `undo/matrix_tests.rs` (the repo keeps Rust tests inline, with the `git.rs` temporary-repository helpers) driving the real command functions: discard → undo and discard → restore for each scope, hard reset → undo, commit → undo → redo with a failing hook, and each refusal rule from the command entry point.

## Definition of Done

- [ ] An integration suite over temporary repositories passes the spec §6 fidelity matrix (tracked, untracked, binary, hunk, line, all; `core.autocrlf` true and false; executable bit) and, per refusal rule, compares every ref and fingerprint before and after the refused attempt.
- [ ] byte-identical including line endings and mode on Windows and Linux CI
- [ ] `cargo test --all-features` green
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Executable-bit cases are skipped on Windows (no mode bit) and asserted on Linux.
