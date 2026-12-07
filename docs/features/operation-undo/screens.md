---
status: draft
feature_size: "M"
tool: "code"
updated_at: "2026-12-04"
---

# Screens — operation-undo

> The canonical **screen manifest** — every screen in every state — read by `tasks`, `implement`
> and `review`. Downstream stages reference **only this manifest**.

## Source

- **Tool:** code — `docs/design-system.md` does not exist; the visual canon is `DESIGN.md`, the component inventory is `src/app/shared/ui/` (`yoru-*`) plus the existing feature components named below.
- **File:** inline wireframes below.
- **No new screen** (ux-flows Platform decisions): every SCR is an existing surface that gains states.

Owner decisions taken here (2026-12-04):
- **SCR-06 is a toast, not a dialog**: `warning` level, icon + words, at most one action, shown for `ACTION_TIMEOUT_MS` (10 s) with or without an action. Lists of files, refs or commits are cut to 3 names + "and N more".

Rules every screen follows: Git state never by colour alone (icon or word beside it); destructive confirms use `tone: 'danger'` (DESIGN.md § Sakura is not red); English copy.

## Screens

### SCR-01 — Changes view

| State | Trigger / condition | Components (from the inventory) | Source-ref |
|---|---|---|---|
| default | unchanged; discard entries in the file menu and hunk/line toolbar keep their labels | `working-changes`, `changes-list` / `changes-tree`, `file-row`, `file-menu` | existing |
| success: restored | `undo` / `restore_saved_discard` → `Done` (AC-07, AC-11) | same list, refreshed by `repo-changed`; files reappear with their status | existing |
| typing | focus in the commit message (`commit-composer`) — Ctrl+Z / Ctrl+Y edit the text, repository untouched (AC-19) | `commit-composer` | existing |
| loading | N/A: no new async step on this view; discard waits on SCR-03 | — | — |
| empty | N/A: unchanged ("no changes" state already exists) | `yoru-empty-state` | existing |
| error | N/A here: every failure surfaces as SCR-06 | — | — |

### SCR-02 — History view and refs panel

| State | Trigger / condition | Components | Source-ref |
|---|---|---|---|
| default | unchanged; the 16 undoable operations keep their menus and confirms | `commit-list`, `branch-graph`, `sidebar` / `refs-tree`, `commit-menu`, `refs-menus` | existing |
| success: undone / redone | `Done` → refs, graph and lists refresh through `repo-changed` (AC-01..AC-05) | same | existing |
| loading / empty / error | N/A: unchanged; failures surface as SCR-06 | — | — |

### SCR-03 — Confirm prompt

Four variants, each on the component the app already uses for it.

| State | Trigger / condition | Components | Source-ref |
|---|---|---|---|
| discard · default | discard confirmed, `preview_discard` → `not_recoverable: []`; body adds "A copy is kept in Stashes → Recent discards for 7 days." | `DiscardConfirmModal` (`yoru-dialog` danger, `yoru-button`) | wireframe A |
| discard · not recoverable | `not_recoverable` non-empty (AC-09): a "Not recoverable" list under the file list, each row with its size and the word "over 50 MB" / "over the 500 MB total" | `DiscardConfirmModal` + `yoru-section-header`, `yoru-badge` | wireframe A |
| discard · loading | `preview_discard` pending: confirm button disabled with `yoru-spinner` | `yoru-button` + `yoru-spinner` | wireframe A |
| discard · error | `preview_discard` → `Err`: prompt closes, nothing discarded, error toast with the message | `ToastService.error` | — |
| hard reset | `reset_to_commit` `mode = 'hard'` with changes (AC-02b): body says "…changes are kept in Stashes → Recent discards for 7 days" instead of "thrown away"; not-recoverable files named in the body; `doubleConfirm` stays | `ConfirmDialog` via `dialogs.confirm` (`tone: 'danger'`) | existing |
| forced checkout | "Force" in `CheckoutDirtyDialog` (AC-02b): copy "Forcing discards these changes for good" → "Forcing keeps a copy in Stashes → Recent discards for 7 days"; not-recoverable files listed | `CheckoutDirtyDialog` | existing |
| delete saved discard | "Delete now" on SCR-07 (AC-13): "Delete this saved discard? Its N files are removed from disk and can't be restored." confirm label "Delete now" | `ConfirmDialog` (`tone: 'danger'`) | — |
| revert offer | SCR-06 "Revert…" action (AC-14): the existing revert confirm, unchanged | `commit-actions.service` revert confirm | existing |
| empty | N/A: a prompt always names at least one file or target | — | — |

```text
A — discard confirm with not-recoverable files
+------------------------------------------------------+
| Discard 3 files?                                     |
| A copy is kept in Stashes > Recent discards for 7 d. |
| +--------------------------------------------------+ |
| | src/a.ts                                         | |
| | notes.txt                              deleted   | |
| | assets/video.mp4                                 | |
| +--------------------------------------------------+ |
| NOT RECOVERABLE                                      |
|  [!] assets/video.mp4   70 MB   over 50 MB           |
|                         [Cancel]  [(spin) Discard 3] |
+------------------------------------------------------+
```

### SCR-04 — Result toast

| State | Trigger / condition | Components | Source-ref |
|---|---|---|---|
| default: operation done | an undoable operation completes (AC-18): `success`, "<label>", action **Undo**, 10 s, one shared dedupe key so a newer result toast replaces it | `yoru-toast-host` / `ToastService.show` | wireframe B |
| success: undone | `undo` → `Done` (AC-01): "Undone: <label>", no action (ux-flows decision) | same | wireframe B |
| success: redone | `redo` → `Done` (AC-05): "Redone: <label>", action **Undo** | same | — |
| success: restored | `restore_saved_discard` → `Done` (AC-11): "Restored <n> files" | same | — |
| timeout | 10 s pass: toast gone; Ctrl+Z and SCR-05 still undo | — | — |
| loading / error | N/A: the toast shows only after `Done`; refusals and failures are SCR-06 | — | — |

```text
B                                         (bottom-right)
+--------------------------------------------+
| (v) Commit "Fix the parser"   Undo      x  |
+--------------------------------------------+
| (v) Undone: Commit "Fix the parser"     x  |
+--------------------------------------------+
```

### SCR-05 — Command palette

| State | Trigger / condition | Components | Source-ref |
|---|---|---|---|
| default | labels present (AC-18): entries "Undo: <undo_label>" (`yoru-kbd` Ctrl+Z) and "Redo: <redo_label>" (`yoru-kbd` Ctrl+Y); they act even when a text field had focus (AC-19) | `command-palette`, `palette-commands`, `yoru-kbd` | wireframe C |
| empty | `undo_label` / `redo_label` null (AC-06): entries "Undo — nothing to undo" / "Redo — nothing to redo"; choosing one closes the palette and calls nothing | same | wireframe C |
| loading | N/A: labels come from `RepoState` signals fed by `undo_summary` + the event, never fetched on open | — | — |
| error | N/A: choosing an entry hands off to `undo` / `redo` → SCR-04 or SCR-06 | — | — |

```text
C
+---------------------------------------------------+
| > undo                                            |
|   Undo: Delete branch feature/x          Ctrl+Z   |
|   Redo — nothing to redo                 Ctrl+Y   |
+---------------------------------------------------+
```

### SCR-06 — Refusal notice

`warning` toast (owner decision above), icon `lucideTriangleAlert` + words, 10 s. One row per
`Refusal` variant from `contracts/public-api.md`; the copy states what is in the way.

| State | Trigger (contract) | Message | Action → |
|---|---|---|---|
| stopped operation | `stopped_operation` (AC-16) | "Can't <undo\|redo\|restore> while a <operation> is in progress. Continue or abort it from the banner." | none — SCR-10 is already on screen |
| ref moved | `ref_moved` (AC-15, AC-05b) | "Can't <undo\|redo>: <refs> moved since then." | **Open Reflog** → SCR-09 |
| checked-out changed | `checked_out_changed` (AC-15, AC-05b) | "Can't <undo\|redo>: <actual \| a detached HEAD> is checked out, not <expected>." | **Open Reflog** → SCR-09 |
| published, revertible | `published`, `can_revert` (AC-14) | "Can't undo: <n> commits are already published." | **Revert…** → SCR-03 revert confirm, when `commits.length === 1`; otherwise **Open Reflog** (see Ledger L1) |
| published, not revertible | `published`, `!can_revert` (AC-14) | same message | **Open Reflog** → SCR-09 |
| unique commits | `unique_commits` (AC-03b) | "Can't undo: deleting <branch> would lose commits no other branch or tag reaches." | **Open Reflog** → SCR-09 |
| checked out | `checked_out` (AC-03b) | "Can't undo: <branch> is checked out." | none |
| name taken | `name_taken` (AC-03b) | "Can't undo: the name <name> is taken." | none |
| files changed · discard | `files_changed` on a discard or restore (AC-10) | "Nothing restored: <paths> changed since the discard." | **Open Stashes** → SCR-07 |
| files changed · stash pop | `files_changed` on a pop (AC-04) | "Can't undo the pop: <paths> changed since." | none |
| object missing | `object_missing` (redo) | "Can't redo: commit <sha> is no longer in the repository." | none |
| failed | `Failed` (AC-17): `error` level | "Undo failed: <message>. Nothing changed." | **Retry** → same command |
| copy failed | a discard / hard reset / forced checkout `Err` naming the file (AC-08) | "Nothing discarded: couldn't keep a copy of <file> (<reason>)." `error` level | none |
| nothing to undo / redo | `nothing_to_undo` / `nothing_to_redo` (AC-06) | no notice — the UI does not call with an empty side (ux-flows US-01, flow 9) | — |

```text
D
+----------------------------------------------------------+
| /!\ Can't undo: 2 commits are already published.         |
|     Open Reflog                                       x  |
+----------------------------------------------------------+
| /!\ Nothing restored: src/a.ts changed since the discard.|
|     Open Stashes                                      x  |
+----------------------------------------------------------+
```

### SCR-07 — Stashes (refs panel)

"Recent discards" group below the stash list in the refs panel's Stashes section.

| State | Trigger / condition | Components | Source-ref |
|---|---|---|---|
| default | `list_saved_discards` non-empty (AC-11): header "Recent discards"; one row per saved discard, newest first: archive icon + "<n> files" + operation word ("discard", "hard reset", "forced checkout") + relative date (tooltip: exact date) | `sidebar` / `refs-tree` (new node kind), `yoru-section-header`, `yoru-context-menu` | wireframe E |
| row menu | right-click: **Show diff** (also dblclick, as stashes) → SCR-08; **Restore**; **Delete now…** → SCR-03 | `yoru-context-menu`, `refs-menus` | wireframe E |
| empty | no saved discards: group hidden (ux-flows decision) | — | — |
| success: restored / deleted | `Done` / `Ok` (AC-11, AC-13): row removed | `refs-tree` | — |
| expired | repository opened, entries > 7 days removed by `open_repo` (AC-12): they never appear | — | — |
| error | `list_saved_discards` → `Err`: group shows one muted line "Couldn't read saved discards" | `refs-tree` row | — |
| loading | N/A: loaded with the refs panel on open/activate, hidden until loaded | — | — |

```text
E
STASHES
  stash@{0}  WIP on main
RECENT DISCARDS
  [box] 3 files · discard           2 h ago
  [box] 1 file  · hard reset       yesterday
          +----------------+
          | Show diff      |
          | Restore        |
          | Delete now...  |
          +----------------+
```

### SCR-08 — Saved discard diff

Shown in the existing diff viewer, as a stash diff is.

| State | Trigger / condition | Components | Source-ref |
|---|---|---|---|
| default | **Show diff** → `saved_discard_diff` text set as `diffText`; `diffSource` gains a variant `{ kind: 'savedDiscard'; id }` so the header reads "Saved discard · <date>" with a **Restore** button | `diff-viewer`, `yoru-diff-source`, `yoru-button` | wireframe F |
| empty | diff is empty: info toast "<saved discard> has nothing to show", as `showStash` does | `ToastService.info` | — |
| error | `saved_discard_diff` → `Err`: error toast with the message | `ToastService.error` | — |
| loading | N/A: same synchronous handoff as the stash diff | — | — |

```text
F
+-----------------------------------------------------------+
| Saved discard · 4 Dec 10:15 · 3 files          [Restore]  |
|-----------------------------------------------------------|
| src/a.ts                                                  |
| - old line                                                |
| + discarded line                                          |
+-----------------------------------------------------------+
```

### SCR-09 — Reflog view

| State | Trigger / condition | Components | Source-ref |
|---|---|---|---|
| default | opened by an SCR-06 **Open Reflog** action (centre block `'reflog'`); existing view, unchanged | `ReflogView` (`main-content/reflog-view`) | existing |
| loading / empty / error | N/A: unchanged | — | — |

### SCR-10 — State banner

| State | Trigger / condition | Components | Source-ref |
|---|---|---|---|
| default | merge / rebase / cherry-pick / revert stopped on conflicts; unchanged — Continue finalises the pending entry, Abort drops it (flow 3) | `repo-state-banner` | existing |
| loading / empty / error | N/A: unchanged | — | — |

## Ledger (easy depth — derived, not asked)

- **L1 — AC-14 revert offer.** The existing revert action reverts one commit; for `published` with `can_revert` and more than one commit (a fast-forward merge), the notice offers **Open Reflog** instead. Save-as-OQ → `specify`: confirm or extend AC-14. Due before `sdd:tasks`.
- **L2 — copy change in `CheckoutDirtyDialog` and the hard-reset confirm.** "Thrown away" / "for good" became false with saved discards; both bodies change (SCR-03).
- **L3 — `DiffSource` gains `savedDiscard`.** `showStash` uses a `commit` variant as a workaround; a saved discard has no sha, so the union needs a variant. It's a model change, not a new component.

## New components

None — all screens compose the existing inventory. Extensions only: a `refs-tree` node kind
for saved discards, a `DiffSource` variant, a "Not recoverable" section in
`DiscardConfirmModal`.
