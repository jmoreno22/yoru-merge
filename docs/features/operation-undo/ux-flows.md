---
status: approved
feature_size: "M"
updated_at: "2026-12-04"
---

# UX flows — operation-undo

> User flows for every UI-touching §4 user story, produced by `ux-flows` (after `clarify`, before
> `design`) and read by `design` (evidence for the target-surface + UI-architecture decisions),
> `sequences` (UI-driven flows align on SCR ids), `screens` (details every inventory row) and
> `plan-tests` (the e2e-through-UI paths). **Always markdown + mermaid `flowchart`**, whatever the
> design tool — this artifact is flow-altitude, not visual design.

## Platform decisions

- **Posture:** desktop-first — per `DESIGN.md` (no `docs/design-system.md` yet): a Tauri desktop client on Windows and Linux, keyboard and pointer, one window.
- **No new screen.** Every step happens on a surface the app already has — the centre views, the refs panel, the confirm prompt, the result toast, the command palette, the state banner; spec §3 rules out a toolbar button pair and an operations panel.
- **Three ways to undo, two to redo.** Undo: Ctrl+Z, the Undo action on the result toast, or "Undo: <operation>" in the command palette. Redo: Ctrl+Y or "Redo: <operation>" in the palette. All of them converge on the same safety checks (Flow US-07).
- **Saved discards live in the Stashes view** as a "Recent discards" group beside the stash list — not a new rail item and not a separate view.
- **Destructive steps reuse the confirm prompt** — discarding, deleting a saved discard and the revert offered by a refusal each pass through it; undo and redo themselves never ask, so a mistake still costs one keystroke.
- **A refusal is a notice, never a dead end** — it says what blocked the undo and offers the way forward (the state banner, the Reflog view, a revert, or the Stashes view). Whether that notice is a toast or a dialog is a `screens` decision.
- **Confirmed at this stage (spec silent):** the "Undone: …" toast offers no Redo action — redo is Ctrl+Y or the palette; the "Recent discards" group is hidden while it has no entries; the safety checks run in a fixed order — stopped operation, moved refs, published commits, branch or tag collision, changed files — and the first refusal wins.
- **Design input (not decided here):** whether tabs on the same repository share one undo stack is spec §8 Q2; the flows read "this repository's undo stack" and work either way.

## Screen inventory

| ID | Screen | Purpose | Entry | Exit |
|---|---|---|---|---|
| SCR-01 | Changes view | Start a discard (file, hunk, lines, all); see restored files reappear; write a commit message | Rail; restore or undo of a discard | Confirm prompt (discard); result toast |
| SCR-02 | History view and refs panel | Start history, branch, tag and stash operations (commit list, graph, refs panel, Tags view, stash list) | Rail; refs panel | Confirm prompt (destructive ops); result toast |
| SCR-03 | Confirm prompt | Ask before a destructive step; for a discard, name every file that will not be recoverable | A discard, a hard reset, a forced checkout, deleting a saved discard, a revert offered by a refusal | Back to the origin view (cancel); the operation runs (confirm) |
| SCR-04 | Result toast | Name the operation just completed (or undone / redone) and offer Undo for 10 s; a newer toast replaces it | Any undoable operation, undo or redo completing | Undo action; times out |
| SCR-05 | Command palette | List "Undo: <operation>" and "Redo: <operation>", or show there is nothing to undo or redo | Palette shortcut | Runs the chosen entry; closes |
| SCR-06 | Refusal notice | Explain why an undo, redo, discard or restore did not happen, and offer the way forward | Any failed safety check or failed operation | State banner; Reflog view; confirm prompt (revert); Stashes view; dismiss |
| SCR-07 | Stashes view | Stash list plus the "Recent discards" group: date and file count per saved discard; restore; delete now | Rail; a refusal notice pointing to a kept saved discard | Saved discard diff; Changes view (after restore); confirm prompt (delete) |
| SCR-08 | Saved discard diff | Show the content a saved discard holds before restoring it | Selecting a saved discard in the Stashes view | Back to the Stashes view; restore |
| SCR-09 | Reflog view | The manual recovery path the app points to when it refuses | A refusal notice | — (existing view, unchanged) |
| SCR-10 | State banner | Continue or Abort a merge, rebase, cherry-pick or revert stopped on conflicts | A refusal notice during a stopped operation | — (existing surface, unchanged) |

## Flows

### Flow: US-01 — Undo the last operation

```mermaid
flowchart TD
    A["SCR-01 / SCR-02 developer completes an undoable operation"] --> B["SCR-04 result toast names it, offers Undo"]
    B --> C{"How is undo asked?"}
    C -->|"Undo on the toast"| D{"Anything on this repository's undo stack?"}
    C -->|"Ctrl+Z, focus not in a text field"| D
    C -->|"SCR-05 palette: Undo: operation"| D
    D -->|"empty"| E["SCR-05 palette shows nothing to undo; repository untouched"]
    D -->|"top entry"| F{"Safety checks pass? see Flow US-07"}
    F -->|"refused"| G["SCR-06 refusal notice, entry stays on the stack"]
    F -->|"pass"| H{"Undo finishes?"}
    H -->|"locked file or hook rejects"| I["SCR-06 explains why; repository as before; entry stays for a retry"]
    I -->|"retry"| D
    H -->|"done"| J["Repository as before the operation; later uncommitted changes kept"]
    J --> K["SCR-04 result toast: Undone: operation"]
    K --> L["SCR-01 / SCR-02 refreshed: branch, tag, stash or files back"]
```

The developer finishes any undoable operation in the Changes view or in History and the refs panel. The result toast names it and offers Undo. They can undo three ways: the toast's Undo, Ctrl+Z (when not typing), or "Undo: <operation>" in the palette. If this repository's undo stack is empty, nothing happens and the palette says there is nothing to undo; an operation done in a terminal or another repository never appears here. Otherwise the top entry goes through the safety checks of Flow US-07. A refusal leaves the entry on the stack. When the checks pass the undo runs. If it cannot finish (a locked file, a hook rejecting it), the repository stays as it was, the notice says why, and the entry stays so the developer can retry. On success the branch, tag, stash or files are back where they were, every later uncommitted change is still present, a result toast says what was undone, and the view refreshes.

### Flow: US-02 — Redo an undone operation

```mermaid
flowchart TD
    A["SCR-04 result toast: Undone: operation"] --> B{"Next action?"}
    B -->|"a new undoable operation"| C["Redo half cleared"]
    C --> D["SCR-05 palette shows nothing to redo"]
    B -->|"Ctrl+Y or SCR-05 Redo: operation"| E{"Safety checks pass? see Flow US-07"}
    E -->|"refused"| F["SCR-06 says what changed since the undo; repository untouched"]
    E -->|"pass"| G{"Redoing a discard?"}
    G -->|"yes"| H{"Complete copy kept first?"}
    H -->|"no"| I["SCR-06 names the file and why; nothing removed"]
    H -->|"yes"| J["Changes removed again; new saved discard listed in SCR-07"]
    G -->|"no"| K["Same commits and refs restored, no hooks run"]
    J --> L["SCR-04 result toast: Redone: operation, offers Undo"]
    K --> L
```

After an undo, the result toast confirms it. If the developer performs any new undoable operation, the redo half is cleared and the palette shows nothing to redo. Otherwise Ctrl+Y or "Redo: <operation>" in the palette asks for the redo. It goes through the same safety checks (Flow US-07), so if a branch, tag, stash or file it would change moved since the undo, it is refused with what changed and the repository is not touched. Redoing a discard first keeps a fresh complete copy: if that copy fails the notice names the file and nothing is removed; if it succeeds the changes leave again and a new saved discard appears in the Stashes view. Redoing anything else restores exactly the same commits and refs without running hooks. Either way a result toast confirms the redo and offers Undo again.

### Flow: US-03 — Recover a discard in the same session

```mermaid
flowchart TD
    A["SCR-01 discard a file, hunk, lines or all"] --> C["SCR-03 confirm prompt names files that will not be recoverable"]
    B["SCR-02 hard reset or forced checkout over uncommitted changes"] --> C
    C -->|"cancel"| D["Back to the origin view; nothing changes"]
    C -->|"confirm"| E{"Complete copy kept? per-file and per-discard limits apply"}
    E -->|"no: disk full, file locked"| F["SCR-06 names the file and why; nothing discarded"]
    E -->|"yes"| G{"Which operation?"}
    G -->|"discard or hard reset"| H["SCR-04 result toast offers Undo"]
    G -->|"forced checkout, not undoable"| I["Saved discard listed in SCR-07 only"]
    H -->|"Undo, Ctrl+Z or SCR-05"| J{"Any discarded file changed since?"}
    J -->|"yes"| K["SCR-06 names the changed files; nothing restored; saved discard stays in SCR-07"]
    J -->|"no"| L["SCR-01 files back byte-identical; staged content untouched; saved discard consumed"]
```

The developer starts a discard in the Changes view, or a hard reset or forced checkout over uncommitted changes from History or the refs panel. The confirm prompt names every file that will not be recoverable (over 50 MB, or beyond the 500 MB per-discard total). Cancel changes nothing. On confirm, the app first keeps a complete copy. If it cannot (disk full, a locked file), the notice names the file and why, and nothing is discarded. If the copy succeeds, a discard or hard reset shows the result toast with Undo. A forced checkout is not undoable, so its saved discard is only listed in the Stashes view. Undoing, by the toast, Ctrl+Z or the palette, checks whether any discarded file changed since. If one did, nothing is restored: the notice names the changed files and the saved discard stays in the Stashes view. Otherwise every file returns byte-identical to the Changes view, staged content is untouched, and the saved discard is consumed and leaves the Stashes view.

### Flow: US-04 — Recover a saved discard after a restart

```mermaid
flowchart TD
    A["Developer reopens the app and the repository"] --> B["Saved discards older than 7 days removed from disk"]
    B --> C["SCR-07 Stashes view via the rail"]
    C --> D{"Recent discards group has entries?"}
    D -->|"none"| E["Only the stash list is shown"]
    D -->|"entries with date and file count"| F["SCR-08 saved discard diff"]
    F -->|"back"| C
    F -->|"restore"| G{"Any of its files changed since the discard?"}
    G -->|"yes"| H["SCR-06 names the changed files; nothing restored; entry stays"]
    H --> C
    G -->|"no"| I["SCR-01 content back in the working tree"]
    I --> J["Entry removed from SCR-07"]
```

After reopening the app on a repository, any saved discard older than 7 days is removed silently and no longer takes disk space. The developer opens the Stashes view from the rail. When no saved discard is recent, only the stash list shows. Otherwise the "Recent discards" group lists each one with its date and number of files. Selecting one opens its diff. Going back returns to the list. Restoring checks whether any of its files changed since the discard: if so, nothing is restored, the notice names the changed files and the entry stays. If not, the content is back in the working tree, visible in the Changes view, and the entry leaves the list.

### Flow: US-05 — Delete a saved discard now

```mermaid
flowchart TD
    A["SCR-07 Stashes view: select a saved discard"] --> B["Delete now"]
    B --> C["SCR-03 danger-tone confirm prompt"]
    C -->|"cancel"| A
    C -->|"confirm"| D["Content removed from disk; entry gone from SCR-07"]
    D --> E{"Its discard still on the undo stack?"}
    E -->|"yes"| F["That entry removed; SCR-05 Undo now names the operation before it"]
    E -->|"no"| G["Nothing else changes"]
```

In the Stashes view, the developer selects a saved discard and chooses to delete it now. The confirm prompt asks in the danger tone; cancelling returns to the list. Confirming removes its content from the disk, so no copy the app made can bring it back, and the entry leaves the list. If that discard was still on this session's undo stack, its entry goes too, so Undo in the palette now names the operation before it; otherwise nothing else changes.

### Flow: US-06 — Know what will be undone

```mermaid
flowchart TD
    A["Undoable operation completes"] --> B["SCR-04 result toast names it, offers Undo for 10 s"]
    B -->|"another operation within 10 s"| C["New toast replaces it"]
    C --> B
    B -->|"10 s pass"| D["Toast gone; undo still on Ctrl+Z and SCR-05"]
    D --> E["SCR-05 palette lists Undo: operation and Redo: operation"]
    B -->|"open the palette"| E
    E --> F{"Entry available?"}
    F -->|"stack empty"| G["Palette shows nothing to undo or redo"]
    F -->|"yes"| H["Choose the entry; Flow US-01 or US-02"]
```

Every undoable operation that completes shows a result toast that names it and offers Undo for 10 seconds. A newer operation's toast replaces it. Once the toast is gone, undo stays available through Ctrl+Z and the palette. In the palette the developer always sees "Undo: <operation>" and "Redo: <operation>" naming exactly what would be reversed or reapplied, or that there is nothing to undo or redo. Choosing an entry continues as in Flow US-01 or US-02.

### Flow: US-07 — Be protected from unsafe undos

```mermaid
flowchart TD
    A["Undo or redo asked, from Flow US-01 or US-02"] --> B{"Merge, rebase, cherry-pick or revert stopped on conflicts?"}
    B -->|"yes"| C["SCR-06 continue or abort first"] --> C2["SCR-10 state banner"]
    B -->|"no"| D{"A branch, tag or stash it changed moved, or another branch checked out?"}
    D -->|"yes"| E["SCR-06 says what changed"] --> E2["SCR-09 Reflog view"]
    D -->|"no"| F{"Would remove published commits from the branch?"}
    F -->|"yes"| G{"Did the operation add those commits?"}
    G -->|"commit, cherry-pick, revert, merge"| H["SCR-06 offers to revert them"]
    H -->|"accept"| I["SCR-03 revert confirm prompt"] --> I2["Revert runs; SCR-04 result toast"]
    G -->|"amend, rebase, reset"| E
    F -->|"no"| J{"Branch or tag undo blocked? unique commits, checked out, name taken"}
    J -->|"yes"| K["SCR-06 names what is in the way; nothing deleted or overwritten"]
    K -->|"commits involved"| E2
    J -->|"no"| L{"Files it would touch changed since? stash pop, discard, redo"}
    L -->|"yes"| M["SCR-06 names the changed files"]
    M -->|"discard"| M2["Saved discard stays in SCR-07"]
    L -->|"no"| N["Checks pass; undo or redo runs"]
```

Every undo or redo runs this chain, first refusal wins. If a merge, rebase, cherry-pick or revert is stopped on conflicts, nothing is undone and the notice sends the developer to the state banner to continue or abort. If a branch, tag or stash the operation changed is no longer where it left it, or another branch is checked out, the notice says what changed and points to the Reflog view. If the undo would remove commits already reachable from the branch's upstream (as last fetched), it is refused: when the operation added those commits, the notice offers a revert, which goes through the revert confirm prompt and ends in a result toast; when it was an amend, rebase or reset, it points to the Reflog view. A branch or tag undo that would delete a branch with unique commits or the checked-out branch, or bring back a name now taken, is refused naming what is in the way, with the Reflog view when commits are involved. If the files the undo or redo would touch changed since (after a stash pop, a discard, or since an undo for a redo), the notice names them, and a discard's saved copy stays in the Stashes view. Only when every check passes does the undo or redo run.

### Flow: US-08 — Type without fear

```mermaid
flowchart TD
    A["Developer presses Ctrl+Z or Ctrl+Y"] --> B{"Focus in a text field?"}
    B -->|"yes, e.g. the commit message on SCR-01"| C["Text edit undone or redone; repository untouched"]
    B -->|"no"| D{"A dialog open?"}
    D -->|"yes"| E["Nothing happens; repository untouched"]
    D -->|"no"| F["Undo: Flow US-01, Redo: Flow US-02"]
    G["SCR-05 palette open, entry chosen"] --> F
    H["Developer presses Ctrl+Shift+Z"] --> I["Zen mode toggles; repository untouched"]
```

Pressing Ctrl+Z or Ctrl+Y while typing in a text field — the commit message in the Changes view, a search box — edits the text and never touches the repository. With a dialog open, the shortcut does nothing. Only with focus elsewhere does it undo or redo, continuing as Flows US-01 and US-02. The command palette is the exception to the dialog rule: choosing "Undo: …" or "Redo: …" there always acts. Ctrl+Shift+Z keeps toggling Zen mode and never touches the repository.

## AC coverage

| AC | Shown by | Notes |
|---|---|---|
| AC-01 | Flow US-01 → J, K | Commit case of the happy path; changes re-staged is a repository outcome, not a flow step |
| AC-02 | Flow US-01 → J | History operations undo as one step; later uncommitted changes kept |
| AC-02b | Flow US-03 → B, E, G | Hard reset joins the discard path; forced checkout ends in SCR-07 only |
| AC-03 | Flow US-01 → L | Branch or tag back, renamed back or removed |
| AC-03b | Flow US-07 → J, K | Unique commits, checked out, name taken |
| AC-04 | Flow US-07 → L, M | Per-file check after a stash pop; a pop stopped on conflicts never reaches the stack |
| AC-05 | Flow US-02 → C, D, G–L | Restore, not replay; redo of a discard keeps a new copy |
| AC-05b | Flow US-02 → E, F; Flow US-07 | Redo refused when something moved since the undo |
| AC-06 | Flow US-01 → D, E | Operations from elsewhere never appear on this stack |
| AC-07 | Flow US-03 → H, J, L | Byte-identical restore, staged content untouched, saved discard consumed |
| AC-08 | Flow US-03 → E, F; Flow US-02 → H, I | All-or-nothing copy, for the discard and its redo |
| AC-09 | Flow US-03 → C | Prompt names files above the per-file or per-discard limit |
| AC-10 | Flow US-03 → J, K; Flow US-04 → G, H | Whole-set refusal, from undo and from the Stashes view |
| AC-11 | Flow US-04 → C, D, F, G, I, J | Group with date and file count; diff; restore consumes |
| AC-12 | Flow US-04 → B | Expiry happens on opening the repository; no UI step |
| AC-13 | Flow US-05 | Content off the disk; matching undo entry removed |
| AC-14 | Flow US-07 → F, G, H, I | Revert offered only when the operation added the commits |
| AC-15 | Flow US-07 → D, E | Moved refs or another checked-out branch |
| AC-15b | Flow US-01 → F, J | Stage, unstage, fetch or edits do not block the undo |
| AC-16 | Flow US-07 → B, C | Continue or abort from the state banner |
| AC-17 | Flow US-01 → H, I | Repository unchanged on failure; entry kept for retry |
| AC-18 | Flow US-06 | Toast for 10 s, replaced by a newer one; palette entries |
| AC-19 | Flow US-08 | Text field, open dialog, palette exception, Zen mode on Ctrl+Shift+Z |
