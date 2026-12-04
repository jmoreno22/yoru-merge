# Tracker — operation-undo

> Status of every task in the epic. `implement` updates `done` as it commits each task.
> States: `todo` · `in_progress` · `blocked` · `review` · `done`.
> Estimates: S ≈ half a day, M ≈ one day, L = a full day at the limit.

| # | Task | Layer | Owner | Estimate | Blocked by | Status |
|---|---|---|---|---|---|---|
| [T1](./t1-undo-journal-core.md) | Add the undo journal module and the shared undo models | domain | Jhoan Moreno | M | — | done |
| [T2](./t2-safety-chain.md) | Implement the ordered safety chain as a pure function | domain | Jhoan Moreno | M | T1 | done |
| [T3](./t3-discard-store-write.md) | Write saved discards all-or-nothing with the recoverable limits | infra | Jhoan Moreno | M | T1 | done |
| [T4](./t4-discard-store-read.md) | List, diff, restore, delete and expire saved discards | infra | Jhoan Moreno | M | T3 | done |
| [T5](./t5-repo-observation.md) | Observe the repository state the safety chain needs | infra | Jhoan Moreno | M | T1 | done |
| [T6](./t6-history-executors.md) | Undo and redo history operations by restoring ref positions | app | Jhoan Moreno | L | T1, T4 | done |
| [T7](./t7-ref-executors.md) | Undo and redo branch, tag and stash operations | app | Jhoan Moreno | M | T1 | done |
| [T8](./t8-undo-commands.md) | Expose undo, redo, summary and saved discard commands with the stack event | ports | Jhoan Moreno | M | T2, T4, T5, T6, T7 | done |
| [T9](./t9-record-history-ops.md) | Record commit, amend, reset, rebase, merge, cherry-pick and revert | ports | Jhoan Moreno | L | T8, T3 | done |
| [T10](./t10-record-ref-ops.md) | Record branch, tag and stash operations | ports | Jhoan Moreno | M | T8 | done |
| [T11](./t11-discard-commands.md) | Keep a saved discard before every discard and forced checkout, and expire on open | ports | Jhoan Moreno | M | T8, T3 | todo |
| [T12](./t12-frontend-undo-state.md) | Mirror the undo models in TS and route the stack event into RepoState | wiring | Jhoan Moreno | M | T1 | done |
| [T13](./t13-undo-ops-notices.md) | Add undo-ops and map every outcome to a toast or refusal notice | app | Jhoan Moreno | M | T12 | done |
| [T14](./t14-undo-surfaces.md) | Wire the toast Undo action, palette entries and Ctrl+Z / Ctrl+Y | ui | Jhoan Moreno | M | T13 | done |
| [T15](./t15-discard-confirm-prompts.md) | Show recoverability in the discard, hard reset and forced checkout prompts | ui | Jhoan Moreno | M | T12 | done |
| [T16](./t16-recent-discards-group.md) | Add the Recent discards group to the Stashes section | ui | Jhoan Moreno | M | T13 | done |
| [T17](./t17-saved-discard-diff.md) | Show a saved discard's diff with a Restore button | ui | Jhoan Moreno | S | T13 | done |
| [T18](./t18-fidelity-and-safety-matrix.md) | Run the restore-fidelity and refusal matrix end to end | tests | Jhoan Moreno | M | T9, T10, T11 | todo |
| [T19](./t19-docs-and-release-checklist.md) | Document undo, the shortcuts and the release latency checks | docs | Jhoan Moreno | S | T14, T15, T16, T17, T18 | todo |

**Total:** 19 tasks, ~18 person-days.
