---
status: Accepted
owner: "Jhoan Moreno"
reviewers: ["Tech Lead", "Security Lead"]
updated_at: "2026-12-04"
feature_size: "M"
ticket: "operation-undo"
---

# 0003 — Store saved discards as raw file copies in the worktree git directory

- **Status:** Accepted
- **Date:** 2026-12-04
- **Deciders:** Jhoan Moreno (Tech Lead), during the design Socratic walk; the Security Lead reviews it in the security review spec §6.1 requires

## Context

A saved discard must survive an app restart for 7 days (AC-11, AC-12), restore byte-identical including line endings and the executable bit (spec §6 Restore fidelity), be removable from the disk on demand and on expiry so that no copy the app made remains recoverable (AC-13), never be published by a push nor listed among branches or tags (spec §6.1), and exist in full before anything is discarded (AC-08). Spec §8 Q4 left the location open. Git's object store (storing the content as blobs or a stash-like commit under a private ref) was excluded before the options were weighed: a deleted object stays on disk as a loose object until a garbage collection, which breaks AC-13, and a mirror push would publish a private ref.

## Decision drivers

- Spec §6.1 — access to saved discards is never wider than access to the repository itself; never published.
- Spec AC-13 — deleting removes the content from the disk.
- Spec §6 Restore fidelity — 100 % byte-identical, including line endings and the executable bit.
- Spec AC-08 — all-or-nothing: no complete copy, no discard.
- §2 Constraint — no new crates.

## Considered options

1. **Inside the worktree's git directory** — `<git-dir>/yoru-merge/discards/<id>/`, where `<git-dir>` is `git rev-parse --absolute-git-dir` of the working tree, holding raw copies plus `manifest.json`.
2. **In the app data directory** — `<app-data>/discards/<hash of the repository path>/<id>/`, same layout.

## Decision outcome

**Chosen:** Option 1. Access to the copies is exactly access to the repository, as spec §6.1 requires; they move and disappear with the repository; each linked worktree gets its own (its git directory is `.git/worktrees/<name>/`); and expiry "when the developer opens the repository" (AC-12) needs no global sweep. Option 2 orphans copies when a repository is moved or deleted, keys them by a path that a folder rename breaks, and puts a repository on a shared drive under a different access boundary than its discards.

Format and write protocol:

- **Raw copies, not patches.** Each recoverable file is copied byte for byte (`std::fs::copy`) from the working tree — no clean/smudge or autocrlf filter applies, so line endings survive; the executable bit is recorded in the manifest and reapplied on restore where the file system carries it (Linux); on Windows git keeps the bit in the index, which a discard never touches.
- **Manifest** per saved discard: id, creation time, operation (discard scope, hard reset, forced checkout), and per file the repository-relative path (forward slashes), tracked or untracked, executable bit, size, and the fingerprint (`git2::Oid::hash_file`) the file has right after the discard — or "absent" when the discard removes it. Restore and undo refuse unless every file still has that fingerprint (AC-10).
- **Write, then discard.** The folder is written as `<id>.partial`, every file flushed, then renamed to `<id>`; only after the rename does git touch the working tree. Any failure before the rename deletes the partial folder and discards nothing (AC-08). Files above the per-file or per-discard limits (AC-09) are listed in the manifest as not kept.
- **Delete and expire** remove the folder recursively. On SSDs and copy-on-write file systems a deleted file's blocks may remain physically recoverable with forensic tools; the app does not overwrite blocks (accepted, §11).

## Consequences

**Positive**
- The access boundary is the repository's, with no new location for the Security review to reason about.
- Restore fidelity is a byte copy, not a patch application that filters or whitespace rules could alter.
- Git, pushes and garbage collection ignore the folder entirely.

**Negative**
- Anyone who copies or archives the `.git` directory carries the last week's saved discards with it (named in the Security review, §11).
- A hunk or line discard keeps the whole file, not just the discarded lines — more disk per discard, bounded by the AC-09 limits.

**Neutral**
- `git worktree remove` deletes a linked worktree's git directory and its saved discards with it.
- Moving the store to the app data directory later would need a one-off migration of existing folders — the reason this is an ADR.

## Links

- Spec: [[../spec.md]] — US-03, US-04, US-05, AC-07 to AC-13, §6.1, §8 Q4
- SAD: [[../sad.md]] §4 (choice 3), §5, §8
- Related ADR: [[0002-undo-by-restoring-recorded-ref-positions-with-a-per-operation-working-tree-mode]]
