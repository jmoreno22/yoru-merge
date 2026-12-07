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
| [T11](./t11-discard-commands.md) | Keep a saved discard before every discard and forced checkout, and expire on open | ports | Jhoan Moreno | M | T8, T3 | done |
| [T12](./t12-frontend-undo-state.md) | Mirror the undo models in TS and route the stack event into RepoState | wiring | Jhoan Moreno | M | T1 | done |
| [T13](./t13-undo-ops-notices.md) | Add undo-ops and map every outcome to a toast or refusal notice | app | Jhoan Moreno | M | T12 | done |
| [T14](./t14-undo-surfaces.md) | Wire the toast Undo action, palette entries and Ctrl+Z / Ctrl+Y | ui | Jhoan Moreno | M | T13 | done |
| [T15](./t15-discard-confirm-prompts.md) | Show recoverability in the discard, hard reset and forced checkout prompts | ui | Jhoan Moreno | M | T12 | done |
| [T16](./t16-recent-discards-group.md) | Add the Recent discards group to the Stashes section | ui | Jhoan Moreno | M | T13 | done |
| [T17](./t17-saved-discard-diff.md) | Show a saved discard's diff with a Restore button | ui | Jhoan Moreno | S | T13 | done |
| [T18](./t18-fidelity-and-safety-matrix.md) | Run the restore-fidelity and refusal matrix end to end | tests | Jhoan Moreno | M | T9, T10, T11 | done |
| [T19](./t19-docs-and-release-checklist.md) | Document undo, the shortcuts and the release latency checks | docs | Jhoan Moreno | S | T14, T15, T16, T17, T18 | done |

| T20 | Undo a rename of the checked-out branch (review S1) | domain | Jhoan Moreno | S | T19 | done |
| T21 | Finalise or drop a pending entry whose stopped operation is gone (review S2) | app | Jhoan Moreno | S | T19 | done |
| T22 | Keep the saved discard when git fails part way (review S3) | ports | Jhoan Moreno | S | T19 | done |
| T23 | Reload Recent discards after every operation that adds or uses one (review S4) | ui | Jhoan Moreno | S | T19 | done |
| T24 | Preview recoverability in the hunk and lines discard prompt (review S5) | ui | Jhoan Moreno | S | T19 | done |
| T25 | Block Ctrl+Z / Ctrl+Y while any modal is open (review S6) | ui | Jhoan Moreno | S | T19 | done |
| T26 | Read, run and record each recorded command under the journal lock (review S7) | ports | Jhoan Moreno | S | T19 | done |
| T27 | Offer Undo after a Continue or Skip that completes the operation (review S8) | ui | Jhoan Moreno | S | T19 | done |
| T28 | Batch the paths tracked_among hands to git ls-files (review B1) | infra | Jhoan Moreno | S | T19 | done |
| T29 | Return to the previously checked-out branch when undoing a rebase of another branch (review B2) | app | Jhoan Moreno | S | T19 | done |
| T30 | Unstage the files a stash pop added when undoing it (review B3) | app | Jhoan Moreno | S | T19 | done |
| T31 | Record a lines discard as DiscardLines with its own label (review B4) | ports | Jhoan Moreno | S | T19 | done |
| T32 | Undo the tab that made the commit from the commit toast (review F1) | ui | Jhoan Moreno | S | T19 | done |
| T33 | Key the Undone and Redone toasts as undo-result (review F2) | app | Jhoan Moreno | S | T19 | done |
| T34 | Read the undo kind before the call for the remote-branch note (review F3) | app | Jhoan Moreno | S | T19 | done |
| T35 | Say the 7-day sentence once in the discard confirm (review F4) | ui | Jhoan Moreno | S | T19 | done |
| T36 | Use the command's verb in the stopped-conflict refusal (review F5) | app | Jhoan Moreno | S | T19 | done |
| T37 | Restore the Discard failed label (review F6) | app | Jhoan Moreno | S | T19 | dismissed |
| T38 | Reload Recent discards after a saved discard no stack event announces (re-review R1) | app | Jhoan Moreno | S | T36 | done |
| T39 | Drop a pending entry whose operation ended outside the app (re-review R2) | domain | Jhoan Moreno | S | T36 | done |
| T40 | Undo a pop whose added file was unstaged since (re-review R3) | app | Jhoan Moreno | S | T36 | done |
| T41 | Record new files a pop stages even when git pairs them as renames (re-review R4) | ports | Jhoan Moreno | S | T36 | done |
| T42 | Offer Undo after Continue or Skip only once the repository left the operation (re-review R5) | app | Jhoan Moreno | S | T36 | done |

**Total:** 42 tasks (T20–T37 are the fixes from the 2026-12-04 review; T37 dismissed by the owner, see the review record; T38–T42 are the fixes from the 2026-12-07 re-review).
