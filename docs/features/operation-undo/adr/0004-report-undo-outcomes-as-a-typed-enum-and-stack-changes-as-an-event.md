---
status: Accepted
owner: "Jhoan Moreno"
reviewers: ["Tech Lead"]
updated_at: "2026-12-04"
feature_size: "M"
ticket: "operation-undo"
---

# 0004 — Report undo outcomes as a typed enum and stack changes as an event

- **Status:** Accepted
- **Date:** 2026-12-04
- **Deciders:** Jhoan Moreno (Tech Lead), during the design Socratic walk

## Context

The journal (ADR-0001) lives in Rust, and the UI must (a) explain every refused undo, redo or restore and offer the matching way forward — the state banner (AC-16), the Reflog view (AC-03b, AC-14, AC-15), a revert through the existing confirm prompt (AC-14), the Stashes view (AC-10) — naming the refs, commits or files involved; and (b) keep "Undo: <operation>" / "Redo: <operation>" in the palette and the toast's Undo current (AC-18), although sixteen different commands, plus undo, redo, restore and delete, change the stack. Today commands return `Result<T, String>`, or a tagged enum where the UI branches (`SequencerResult`, `CheckoutResult`); the one place the UI branches on a string (`git-auth-error.ts`) is the fragile exception.

## Decision drivers

- Spec US-06 / AC-18 — the operation names itself and the palette always names what would be reversed or reapplied.
- Spec US-07 — every refusal explains and offers a way forward.
- §2 Constraint — a tagged enum when the UI branches on the outcome; models kept in sync by hand, `snake_case` on both sides.
- §1 quality goal 3 — no extra round trip after each operation.

## Considered options

1. **Typed outcome enum + stack-changed event** — undo, redo and restore return `UndoOutcome` (`Done { label }` | `Refused { reason }` | `Failed { message }`) with `reason` a `Refusal` enum carrying the names involved; after every change to a journal, Rust emits `undo-stack-changed { path, undo_label, redo_label }`.
2. **Strings + polling** — undo and redo return `Result<String, String>` with the message already written in Rust; each ops service calls `undo_summary` after each operation to refresh the labels.

## Decision outcome

**Chosen:** Option 1. The UI picks the way-forward action from the reason's variant instead of parsing text, the copy stays in the frontend with the rest of the app's wording, and the labels update wherever the stack changed without sixteen call sites remembering to refresh. `current-repo.service.ts` routes the event to the `RepoState` whose path matches, the same way it routes `repo-changed`. An `undo_summary` command exists only to read the initial labels when a repository is opened or its tab activated — never after an operation, which is the polling option 2 described and this decision rejects.

The `Refusal` variants, in the order the safety chain evaluates them (§6): `StoppedOperation { kind }` → `RefMoved { refs }` / `CheckedOutChanged { expected, actual }` → `Published { commits, can_revert }` → `UniqueCommits { branch }` / `CheckedOut { branch }` / `NameTaken { name }` → `FilesChanged { paths }`; plus `ObjectMissing { sha }` when a recorded commit no longer exists and `NothingToUndo` / `NothingToRedo` for an empty side.

## Consequences

**Positive**
- Each refusal maps one-to-one to a spec AC and to one notice with one way forward — directly testable in the pure-TS tier.
- No string parsing; renaming a message never breaks behaviour.

**Negative**
- Two more hand-synced enums in `models/undo.rs` and `undo.model.ts`; a variant added on one side and not the other compiles on both and fails at runtime (mitigated by a round-trip serde test, §8).

**Neutral**
- The event is per working-tree path; a tab on another path ignores it.
- The `api` stage documents this contract as the feature's IPC surface.

## Links

- Spec: [[../spec.md]] — US-06, US-07, AC-03b, AC-10, AC-14, AC-15, AC-16, AC-18
- SAD: [[../sad.md]] §5, §6, §8
- Related ADR: [[0001-own-the-undo-stack-in-a-rust-operation-journal-keyed-by-working-tree]]
