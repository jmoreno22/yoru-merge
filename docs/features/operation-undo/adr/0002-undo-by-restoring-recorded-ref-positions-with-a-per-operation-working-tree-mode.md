---
status: Accepted
owner: "Jhoan Moreno"
reviewers: ["Tech Lead"]
updated_at: "2026-12-04"
feature_size: "M"
ticket: "operation-undo"
---

# 0002 — Undo by restoring recorded ref positions with a per-operation working-tree mode

- **Status:** Accepted
- **Date:** 2026-12-04
- **Deciders:** Jhoan Moreno (Tech Lead), during the design Socratic walk

## Context

The spec asks undo to return the branch and checked-out position to where they were before the operation (AC-01, AC-02), to bring back deleted branches with their upstream and deleted tags with their kind and message (AC-03), to bring back the same stash even if its position changed (AC-04), to redo "the same commits, without running hooks again" (AC-05), to refuse when anything the operation changed has moved since (AC-15, AC-05b), and to leave the repository untouched when an undo cannot finish (AC-17). Git offers three ways to walk back: move refs to recorded positions, run an inverse command, or reset to a reflog entry.

## Decision drivers

- §1 quality goal 1, Safety — never overwrite later work; refuse on any unrecognised state (spec §6 Safety).
- Spec AC-05 — redo restores the same commits without running hooks.
- Spec AC-06 — an operation done outside the app is never reversed.
- Spec AC-15b — staging, unstaging, fetching or editing files after the operation does not block the undo, and those changes survive.

## Considered options

1. **Restore recorded ref positions** — the journal entry records every touched ref (and upstream configuration) before and after; undo/redo verify the current position and move the refs, the checked-out branch with a working-tree mode fixed per operation type.
2. **Inverse commands** — commit → `revert`, branch create → branch delete, tag delete → tag create, and so on.
3. **Reflog-driven reset** — undo resets the affected ref to its previous reflog entry.

## Decision outcome

**Chosen:** Option 1. It is the only option that covers all 16 types with one rule and meets AC-05 by construction: the commits being restored already exist, so nothing is re-committed and no hook runs. Option 2 adds a new commit instead of going back (a revert is not an undo for AC-01), has no inverse for a rebase or a merge short of a reset, recreates an annotated tag as a new object, and re-runs hooks on redo. Option 3 cannot tell the app's moves from a terminal's (AC-06), loses its history when a branch is deleted (AC-03), and does not cover stashes or tags.

Per-type rules the decision fixes:

| Operation | Undo | Redo |
|---|---|---|
| commit, amend | `reset --soft` to the recorded "before" (its changes are staged again) | `reset --soft` to the recorded "after" |
| reset (soft, mixed) | `reset --soft` to "before" | `reset --soft` to "after" |
| reset (hard), rebase incl. interactive, merge, cherry-pick, revert | `reset --keep` to "before" (moves only files that differ between the two commits; aborts without touching anything if a local change conflicts); a hard reset then restores its saved discard | `reset --keep` to "after" |
| branch create / delete / rename | delete / recreate at the recorded commit with the recorded upstream / rename back | the forward move again |
| tag delete | `update-ref` recreating `refs/tags/<name>` at the recorded tag object (same kind and message) | delete again |
| stash drop / pop | `stash store` of the recorded stash commit with its message; for a pop, then restore every touched file to its pre-pop content (the safety chain has already verified each still has its post-pop fingerprint). Git step first, file writes last: a failed write rewrites the files already touched with their post-pop content, read beforehand, and drops the stored entry (AC-17) | drop / pop the entry holding that commit again |

Every move of a ref that is not checked out uses `git update-ref` with the expected old value (compare-and-swap), so a ref moved by something else makes the step fail instead of being overwritten. The checked-out branch is verified under the journal lock immediately before its `reset`.

## Consequences

**Positive**
- One verification rule — "is every recorded ref still where the operation (or the undo) left it?" — implements AC-15 and AC-05b for all types.
- Redo is exact and hook-free; undo of a deleted tag restores the original tag object.
- `reset --keep` gives AC-02, AC-15b and AC-17 their behaviour from git itself: uncommitted changes survive, a conflicting one aborts the step whole.

**Negative**
- The recorded commits must still exist when the undo or redo runs. They are kept alive by the reflog and git's default prune grace period, but a `git gc --prune=now` from a terminal can remove an undone commit; the redo then refuses (§11).
- A hard reset destroys staged-only content (index states that differ from both `HEAD` and the working tree); the saved discard keeps the working tree only, so that intermediate index state is not recoverable (accepted debt, §11).

**Neutral**
- The rules table is the per-type contract the `tasks` stage splits by; adding a 17th type means adding one row.

## Links

- Spec: [[../spec.md]] — AC-01, AC-02, AC-02b, AC-03, AC-03b, AC-04, AC-05, AC-05b, AC-15, AC-15b, AC-16, AC-17
- SAD: [[../sad.md]] §4 (choice 2), §6
- Related ADR: [[0001-own-the-undo-stack-in-a-rust-operation-journal-keyed-by-working-tree]], [[0003-store-saved-discards-as-raw-file-copies-in-the-worktree-git-directory]]
