---
id: T10
title: "Record branch, tag and stash operations"
layer: "ports"
deps: ["T8"]
acs: ["AC-03", "AC-04"]
files_hint: ["src-tauri/src/commands/branch_ops.rs", "src-tauri/src/commands/tags.rs", "src-tauri/src/commands/stash.rs"]
owner: "Jhoan Moreno"
estimate: "M"
status: "todo"
---

# T10 — Record branch, tag and stash operations

## Why

Derives from [contract — changed commands](../contracts/public-api.md), [spec AC-03, AC-04](../spec.md). Satisfies [AC-03](../spec.md), [AC-04](../spec.md).

## What

In place, signatures unchanged: `create_branch` (checkout flag → still one creation), `delete_branch` (records the upstream config so undo restores it), `rename_branch`, `delete_tag` (records the tag object), `stash_drop`, `stash_apply` with `pop = true` (records the stash commit + post-pop fingerprints of touched files; conflicted pop not recorded).

## Definition of Done

- [ ] Command tests show branch create (with or without checkout, one entry), delete, rename, tag delete, stash drop and a clean pop each pushing one entry, and a pop stopped on conflicts pushing none.
- [ ] one test per command
- [ ] remote deletions (`delete_remote_branch`, remote tag delete) record nothing (spec §3)
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Delete-both in the refs panel calls `delete_branch` and the remote delete separately: only the local half is recorded; T13 handles the toast wording.
