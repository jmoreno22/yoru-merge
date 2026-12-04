---
id: T4
title: "List, diff, restore, delete and expire saved discards"
layer: "infra"
deps: ["T3"]
acs: ["AC-10", "AC-11", "AC-12", "AC-13"]
files_hint: ["src-tauri/src/undo/discards.rs"]
owner: "Jhoan Moreno"
estimate: "M"
status: "todo"
---

# T4 — List, diff, restore, delete and expire saved discards

## Why

Derives from [ADR-0003](../adr/0003-store-saved-discards-as-raw-file-copies-in-the-worktree-git-directory.md), [sad §6 flows 5, 7, 8](../sad.md), [data-model.md](../data-model.md) manifest. Satisfies [AC-10](../spec.md), [AC-11](../spec.md), [AC-12](../spec.md), [AC-13](../spec.md).

## What

`list` (newest first, `SavedDiscardInfo`), `diff` (copy vs working tree, unified), `restore` (fingerprint check via `git2::Oid::hash_file`, re-validate every manifest path inside the working tree, write bytes + mode, compensate on a failed write), `delete` (recursive), `expire(now)` with an injected clock.

## Definition of Done

- [ ] Tests show restore writes byte-identical files only when every post-discard fingerprint still matches, delete and expiry leave no file under the store, and expiry with a moved clock removes only discards older than 7 days.
- [ ] restore refuses with the changed paths and restores nothing when one file changed (AC-10); staging or touching mtime alone is not a change
- [ ] a manifest path escaping the working tree is rejected before any write (spec §6.1)
- [ ] after delete / expiry the store folder lists nothing for that id
- [ ] moved-clock test: 7 days + 1 s removed, 7 days − 1 s kept
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Shares `discards.rs` with T3 → same lane.
