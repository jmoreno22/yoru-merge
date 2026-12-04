# Epic — operation-undo

> **Spec:** [spec.md](../spec.md) · **Design:** [sad.md](../sad.md) · **Data model:** [data-model.md](../data-model.md) · **API:** [public-api.md](../contracts/public-api.md) + [events.md](../contracts/events.md) · **Screens:** [screens.md](../screens.md) · **ADRs:** [adr/](../adr/)

## Goal

A mistaken undoable operation is reversed with one keystroke instead of a trip to the Reflog view, discarded work stays recoverable for 7 days across restarts, and undo never makes things worse (spec §2). Shipping this epic delivers the 16 undoable operation types of spec §7.

## Scope

- **In:** the new Rust `undo/` module and `commands/undo.rs`; the existing undoable, discard and forced-checkout commands (signatures unchanged); `open_repo` expiry; the TS models, `RepoState`, `undo-ops`, toast, palette, shortcuts, confirm prompts, the Recent discards group and the saved discard diff.
- **Out (spec §3):** undoing a push or a remote branch/tag deletion; a journal that survives a restart; operations done outside the app; a toolbar undo/redo pair or an operations panel; submodules; undoing tag creation, pull, the Fast-forward action, stash save or apply.

## Task map

Two parallel starts after T1: the backend chain (T2–T11) and the frontend state (T12 → T13 → T14/T16/T17, T15). They meet only in T19.

```mermaid
flowchart LR
    T1["T1 domain: undo journal core"]
    T2["T2 domain: safety chain"]
    T3["T3 infra: discard store write"]
    T4["T4 infra: discard store read"]
    T5["T5 infra: repo observation"]
    T6["T6 app: history executors"]
    T7["T7 app: ref executors"]
    T8["T8 ports: undo commands"]
    T9["T9 ports: record history ops"]
    T10["T10 ports: record ref ops"]
    T11["T11 ports: discard commands"]
    T12["T12 wiring: frontend undo state"]
    T13["T13 app: undo ops notices"]
    T14["T14 ui: undo surfaces"]
    T15["T15 ui: discard confirm prompts"]
    T16["T16 ui: recent discards group"]
    T17["T17 ui: saved discard diff"]
    T18["T18 tests: fidelity and safety matrix"]
    T19["T19 docs: docs and release checklist"]
    T1 --> T2
    T1 --> T3
    T3 --> T4
    T1 --> T5
    T1 --> T6
    T4 --> T6
    T1 --> T7
    T2 --> T8
    T4 --> T8
    T5 --> T8
    T6 --> T8
    T7 --> T8
    T8 --> T9
    T3 --> T9
    T8 --> T10
    T8 --> T11
    T3 --> T11
    T1 --> T12
    T12 --> T13
    T13 --> T14
    T12 --> T15
    T13 --> T16
    T13 --> T17
    T9 --> T18
    T10 --> T18
    T11 --> T18
    T14 --> T19
    T15 --> T19
    T16 --> T19
    T17 --> T19
    T18 --> T19
```

## Tasks

See [tracker.md](./tracker.md) for status. Machine contract: [tasks.json](../tasks.json).

| # | Task | Layer | Blocked by | ACs |
|---|---|---|---|---|
| [T1](./t1-undo-journal-core.md) | Add the undo journal module and the shared undo models | domain | — | AC-05, AC-06, AC-13 |
| [T2](./t2-safety-chain.md) | Implement the ordered safety chain as a pure function | domain | T1 | AC-03b, AC-04, AC-05b, AC-10, AC-14, AC-15, AC-15c, AC-16 |
| [T3](./t3-discard-store-write.md) | Write saved discards all-or-nothing with the recoverable limits | infra | T1 | AC-08, AC-09 |
| [T4](./t4-discard-store-read.md) | List, diff, restore, delete and expire saved discards | infra | T3 | AC-10, AC-11, AC-12, AC-13 |
| [T5](./t5-repo-observation.md) | Observe the repository state the safety chain needs | infra | T1 | AC-03b, AC-14, AC-15, AC-15c, AC-16 |
| [T6](./t6-history-executors.md) | Undo and redo history operations by restoring ref positions | app | T1, T4 | AC-01, AC-02, AC-02b, AC-15b, AC-17 |
| [T7](./t7-ref-executors.md) | Undo and redo branch, tag and stash operations | app | T1 | AC-03, AC-04, AC-17 |
| [T8](./t8-undo-commands.md) | Expose undo, redo, summary and saved discard commands with the stack event | ports | T2, T4, T5, T6, T7 | AC-05, AC-05b, AC-06, AC-11, AC-13, AC-17 |
| [T9](./t9-record-history-ops.md) | Record commit, amend, reset, rebase, merge, cherry-pick and revert | ports | T8, T3 | AC-01, AC-02, AC-02b, AC-16 |
| [T10](./t10-record-ref-ops.md) | Record branch, tag and stash operations | ports | T8 | AC-03, AC-04 |
| [T11](./t11-discard-commands.md) | Keep a saved discard before every discard and forced checkout, and expire on open | ports | T8, T3 | AC-02b, AC-07, AC-08, AC-12 |
| [T12](./t12-frontend-undo-state.md) | Mirror the undo models in TS and route the stack event into RepoState | wiring | T1 | AC-06, AC-18 |
| [T13](./t13-undo-ops-notices.md) | Add undo-ops and map every outcome to a toast or refusal notice | app | T12 | AC-03, AC-03b, AC-04, AC-05b, AC-10, AC-14, AC-15, AC-16, AC-17 |
| [T14](./t14-undo-surfaces.md) | Wire the toast Undo action, palette entries and Ctrl+Z / Ctrl+Y | ui | T13 | AC-06, AC-18, AC-19 |
| [T15](./t15-discard-confirm-prompts.md) | Show recoverability in the discard, hard reset and forced checkout prompts | ui | T12 | AC-02b, AC-08, AC-09 |
| [T16](./t16-recent-discards-group.md) | Add the Recent discards group to the Stashes section | ui | T13 | AC-11, AC-12, AC-13 |
| [T17](./t17-saved-discard-diff.md) | Show a saved discard's diff with a Restore button | ui | T13 | AC-11 |
| [T18](./t18-fidelity-and-safety-matrix.md) | Run the restore-fidelity and refusal matrix end to end | tests | T9, T10, T11 | AC-02b, AC-05, AC-07 |
| [T19](./t19-docs-and-release-checklist.md) | Document undo, the shortcuts and the release latency checks | docs | T14, T15, T16, T17, T18 | AC-19 |

## Risks / Hard rules

- Validate every argument before fs/git access with the `commands/git.rs` validators; shell out only through `GitCmd` (AGENTS.md).
- Record at the command boundary only, never inside `_inner` helpers — the per-working-tree lock is not re-entrant (sad §11).
- A discard runs only after its saved discard is complete (AC-08); content is never logged and crosses IPC only for the diff (sad §8 Privacy).
- Never encode Git state by colour alone; destructive confirms keep the danger tone (DESIGN.md).
- Latency: undo/redo p95 ≤ 500 ms with the safety checks included, never by skipping them (sad §10).
- Accepted debt: a hard reset does not keep an index state that differs from both `HEAD` and the working tree (ADR-0002).
- Security review required before release (spec §6.1).
