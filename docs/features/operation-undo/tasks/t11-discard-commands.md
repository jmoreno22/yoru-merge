---
id: T11
title: "Keep a saved discard before every discard and forced checkout, and expire on open"
layer: "ports"
deps: ["T8", "T3"]
acs: ["AC-02b", "AC-07", "AC-08", "AC-12"]
files_hint: ["src-tauri/src/commands/staging.rs", "src-tauri/src/commands/hunks.rs", "src-tauri/src/commands/branches.rs", "src-tauri/src/commands/repo.rs"]
owner: "Jhoan Moreno"
estimate: "M"
status: "done"
---

# T11 — Keep a saved discard before every discard and forced checkout, and expire on open

## Why

Derives from [contract — changed commands](../contracts/public-api.md), [sad §6 critical flow 2, flows 6 and 7](../sad.md), [ADR-0003](../adr/0003-store-saved-discards-as-raw-file-copies-in-the-worktree-git-directory.md). Satisfies [AC-02b](../spec.md), [AC-07](../spec.md), [AC-08](../spec.md), [AC-12](../spec.md).

## What

`discard_changes` and `apply_patch` with `reverse && !cached` (whole files of every file the patch touches): saved discard first, then git, then post-discard fingerprints, then record. `checkout_branch` with `force = true`: saved discard first, no entry. `open_repo`: call `expire(now)`.

## Definition of Done

- [ ] Command tests show file / all / hunk / lines discards and a forced checkout writing a complete saved discard before git runs (discards recorded, checkout not), a copy failure discarding nothing, and `open_repo` removing expired discards.
- [ ] staged content untouched by a discard (AC-07)
- [ ] untracked files removed by discard all are kept
- [ ] copy failure → existing error channel naming the file, working tree unchanged (AC-08)
- [ ] `for-each-ref` lists nothing new after a discard (spec §6.1)
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Shares `staging.rs` with T9 → same lane.
