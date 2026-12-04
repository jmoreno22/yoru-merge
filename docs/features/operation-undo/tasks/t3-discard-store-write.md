---
id: T3
title: "Write saved discards all-or-nothing with the recoverable limits"
layer: "infra"
deps: ["T1"]
acs: ["AC-08", "AC-09"]
files_hint: ["src-tauri/src/undo/discards.rs", "src-tauri/src/commands/git.rs"]
owner: "Jhoan Moreno"
estimate: "M"
status: "done"
---

# T3 — Write saved discards all-or-nothing with the recoverable limits

## Why

Derives from [ADR-0003](../adr/0003-store-saved-discards-as-raw-file-copies-in-the-worktree-git-directory.md), [sad §6 critical flow 2](../sad.md), [spec §6](../spec.md) limits. Satisfies [AC-08](../spec.md), [AC-09](../spec.md).

## What

`discards.rs` write side: stage under a temp name in `<git-dir>/yoru-merge/discards/`, copy raw bytes + executable bit, write the manifest (path, tracked/untracked, size), rename into place; `preview(target)` computes `not_recoverable` (whole-file sizes, largest beyond the total first); `record_post_fingerprints` after git ran. Add `validate_discard_id` to `commands/git.rs`. Id = UTC timestamp + per-second counter.

## Definition of Done

- [ ] Tests against a temporary repository show a complete folder + manifest written before any discard, nothing left behind on an injected copy failure, and `preview` naming files over 50 MB and beyond the 500 MB total.
- [ ] copy failure (read-only target) → `Err` naming the file, no folder left, working tree untouched
- [ ] limits tested with sparse files: 50 MB per file, 500 MB per discard
- [ ] non-UTF-8 file name → reported as not recoverable (sad §11)
- [ ] `validate_discard_id` rejects a leading `-`, NUL and path separators
- [ ] gate clean: `pnpm test`, `pnpm lint`, `cargo test --all-features`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`

## Notes

Content is never logged (sad §8 Privacy). Paths gathered with `-z`, forward slashes.
