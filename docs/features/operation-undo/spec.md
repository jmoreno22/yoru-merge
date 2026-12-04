---
status: Draft
owner: "Jhoan Moreno"
reviewers: ["Tech Lead", "Security Lead"]
updated_at: "2026-12-04"
feature_size: "M"
---

# Spec — operation-undo

> **Glossary:** [CONTEXT](../../../CONTEXT.md) — `developer`, `undoable operation`, `undo stack`, `saved discard`, `refs panel`, `centre view`.
> **Reference module / docs / channels used:** `DESIGN.md` (§ Sakura is not red, § Accessibility, § Keyboard); the interview; CONTEXT.

## 1. Context

Every action YoruMerge offers that rewrites the repository — commit, amend, reset, rebase, merge, cherry-pick, revert, deleting or renaming a branch, deleting a tag, dropping or popping a stash, discarding working-tree changes — is one click away, and the only way back is the Reflog view plus a manually chosen reset, which assumes the developer knows which reflog entry and which reset mode to pick. Discarding is worse: the content of a discarded file, hunk or line, and of every untracked file removed by "discard all", is not recorded anywhere, so a misclick destroys work outright. The developer most exposed is the one who leans on the GUI precisely so as not to think in reset modes.

Why now: the core client is complete (v1.2.0), and the next gap between YoruMerge and the clients it is compared with is a safety net. Among graphical clients only one recovers discards, and only one step back; two others cannot recover discards at all, and the terminal client that undoes through the reflog cannot see the working tree. A recoverable discard plus a multi-step undo and redo is a gap no compared client fills.

Committed approach: a per-repository **undo stack** for the current session, with undo and redo, covering local history operations, local branch and tag changes, stash drop and pop, and discards; discarded content — including the uncommitted changes a hard reset or a forced checkout would destroy — is kept as a **saved discard** for 7 days and can be restored from the Stashes view even after a restart. Three rules come with it: a discard is all-or-nothing (if a fault prevents the copy from being saved in full, nothing is discarded — the only files ever discarded without a copy are those above the recoverable size limits, named in the confirm prompt); while an operation is stopped in conflict there is no undo — Abort in the state banner is the way out — and once it completes it undoes as one unit; and every saved discard can be deleted on demand so a discarded secret is not retained for a week. The sharpest failure the adversarial pass found — a discard that runs after its copy failed — is what the all-or-nothing rule closes; the success criterion is that a mistaken operation costs one keystroke instead of a trip to the reflog.

Traceability: discarding today keeps no copy of what it removes, and only removes unstaged changes — staged content stays in the index; every discard scope (file, hunk, lines, all) already asks through a **confirm prompt** (the dialog shown before a destructive action), and destructive prompts use the danger tone (DESIGN.md § Sakura is not red); a **result toast** (shown after an operation completes) already carries one action button that stays visible for 10 s.

## 2. Goals

- A mistaken undoable operation can be reversed from inside the app without opening the Reflog view or knowing which reset to use.
- Discarding working-tree changes stops being irreversible, including after the app is closed, within a bounded retention window.
- Undo never makes things worse: it never overwrites later work, never silently diverges from a published branch, and never acts on a state it does not recognise.

## 3. Non-goals

- Undoing a push, or a remote branch or tag deletion — they change other clones, and reversing them would itself need a force push.
- An operation log that survives a restart — only saved discards persist; after a restart the reflog remains the recovery path for history operations, which keeps the feature free of a persisted journal to version and reconcile.
- Undoing anything done outside the app (a terminal, another tool) — the app cannot know the developer's intent for those, and the reflog already covers them.
- A permanent undo/redo button pair in the toolbar or a dedicated operations panel — the toast, the shortcut and the command palette are the surfaces; the toolbar was just compacted and stays as it is.
- Recovering changes inside a submodule — a submodule is its own repository and is out of this feature's reach.
- Undoing creating a tag, a pull, the Fast-forward action (including the one a double-click on a remote branch triggers), or saving or applying a stash — the undo stack holds exactly the 16 operation types counted in §7; the reflog remains the recovery path for these. A merge run through the Merge action is undoable as a merge even when it ends as a fast-forward.

## 4. User stories

### US-01: Undo the last operation

**As a** developer
**I want** to undo the most recent undoable operation I performed on the open repository
**So that** a mistake costs one keystroke instead of a search through the reflog

### US-02: Redo an undone operation

**As a** developer
**I want** to redo an operation I just undid
**So that** an undo pressed by mistake is not a second trap

### US-03: Recover a discard in the same session

**As a** developer
**I want** to undo a discard of a file, a hunk, selected lines or all changes, including untracked files
**So that** discarded work comes back exactly as it was

### US-04: Recover a saved discard after a restart

**As a** developer
**I want** to find recent saved discards in the Stashes view, see what each contains and restore it
**So that** a discard I regret the next day is still recoverable

### US-05: Delete a saved discard now

**As a** developer
**I want** to delete a saved discard immediately
**So that** content I discarded on purpose — a secret, a credential — is not retained for a week

### US-06: Know what will be undone

**As a** developer
**I want** every undoable operation to name itself when it completes and the undo and redo commands to say which operation they would reverse
**So that** I never undo blind

### US-07: Be protected from unsafe undos

**As a** developer
**I want** an undo that would lose later work, diverge from a published branch or act during a pending conflict to be refused with an explanation and a way forward
**So that** the safety net never becomes the cause of lost work

### US-08: Type without fear

**As a** developer
**I want** the undo and redo shortcuts to edit the text when I am typing in a field
**So that** correcting a typo in a commit message never rewrites the repository

## 5. Acceptance criteria

### AC-01 (US-01) — happy

**Given** the developer created a commit through the app on the current branch and the branch still points at that commit
**When** the developer undoes
**Then** the branch points where it pointed before the commit, the commit's changes are staged again, every change made after the commit is still present, and a result toast confirms the undo naming the commit's summary

### AC-02 (US-01) — happy

**Given** the developer completed an amend, reset, rebase (including an interactive rebase), merge, cherry-pick or revert through the app, and has uncommitted changes made afterwards
**When** the developer undoes
**Then** the branch and the checked-out position return to where they were before that operation as a single step, and every uncommitted change is still present

### AC-02b (US-03) — happy

**Given** the developer ran, through the app, a reset that discards uncommitted changes or a checkout that overwrites them
**When** the operation runs
**Then** the changes it overwrites are first kept as a saved discard under the same rules as a discard (AC-08, AC-09); the hard reset is one entry on the undo stack, and undoing it returns the branch to where it was and those changes to the working tree byte-identical and unstaged — or, if any of those files changed since the reset, refuses as a whole as in AC-10; an index state that differs from both the commit and the working tree is not kept; a forced checkout, not being an undoable operation, leaves its saved discard restorable from the Stashes view

### AC-03 (US-01) — happy

**Given** the developer deleted or renamed a local branch, created a local branch, or deleted a local tag through the app
**When** the developer undoes
**Then** a deleted branch is back on the same commit with the same upstream, a renamed branch has its previous name, a created branch is gone, and a deleted tag is back on the same commit with the same kind and message; when the branch was deleted together with its remote branch, only the local branch comes back and the result toast says the remote branch stays deleted

### AC-03b (US-07) — domain invariant

**Given** undoing a branch or tag change would delete a branch that has commits no other branch, remote branch or tag reaches, delete the checked-out branch (including one created and checked out in the same action, which is a single creation), or bring back a branch or tag name that is now taken
**When** the developer undoes
**Then** the app refuses, names what is in the way, deletes and overwrites nothing, and when commits are involved points to the Reflog view

### AC-04 (US-01) — domain invariant

**Given** the developer dropped or popped a stash through the app
**When** the developer undoes
**Then** the same stash — same content, including any untracked files it holds — is back in the stash list, even if other stashes were created since and its position changed; for a pop, the changes it applied are removed only if every file the pop touched is still exactly as the pop left it — otherwise the app refuses and names the files that changed after the pop. A pop that stopped on conflicts left the stash in the list and is not an undoable operation: undo does not offer it

### AC-05 (US-02) — happy

**Given** the developer undid an operation and has done nothing else since
**When** the developer redoes
**Then** the operation's result is restored exactly as it was — the same commits, without running hooks again — and a result toast confirms it; redoing a discard first keeps a new saved discard under the same all-or-nothing rule; and if the developer instead performs a new undoable operation after the undo, there is nothing left to redo

### AC-05b (US-07) — domain invariant

**Given** the developer undid an operation, and since then a branch, tag or stash the redo would change moved (a stash is recognised by its content, not its position in the list), the checked-out branch changed, a file a redone discard would remove changed, or a commit the redo needs is no longer in the repository
**When** the developer redoes
**Then** the app refuses, says what changed since the undo, and the repository is not touched

### AC-06 (US-01) — authorization

**Given** an operation was performed in a terminal, in another tool, or on another repository open in the app
**When** the developer undoes on this repository
**Then** that operation is never reversed because it is not on this repository's undo stack; with an empty undo stack nothing changes and the command palette shows there is nothing to undo

### AC-07 (US-03) — happy

**Given** the developer discarded a file, a hunk, selected lines or all changes, including untracked files, through the app
**When** the developer undoes
**Then** every discarded byte is back in the working tree and the files reappear in Changes with exactly the content they had before the discard; staged content is untouched by both the discard and its undo; and the saved discard is consumed — it no longer appears in the Stashes view

### AC-08 (US-03) — error

**Given** the developer asks to discard changes and the app cannot keep a complete copy of them (the disk is full, a file is locked)
**When** the discard runs
**Then** nothing is discarded, and the app names the file that could not be kept and why

### AC-09 (US-03) — domain invariant

**Given** the developer asks to discard changes — or to run a hard reset or a forced checkout over them — that include a file larger than the per-file recoverable size limit, or whose total size exceeds the per-discard recoverable limit; sizes are those of whole files, also for a hunk or lines discard
**When** the confirm prompt appears
**Then** it names as not recoverable every file above the per-file limit and, while the total still exceeds the per-discard limit, the largest remaining files; after confirming, every other file is kept as a saved discard

### AC-10 (US-03) — domain invariant

**Given** the developer discarded changes and then changed at least one of those files again — its bytes in the working tree differ from what the discard left, or a file the discard removed exists again; staging it or touching its modification time alone is not a change
**When** the developer undoes the discard or restores it from the Stashes view
**Then** nothing is restored, not even the unchanged files; the app names the files that changed after the discard, and the saved discard stays available in the Stashes view

### AC-11 (US-04) — happy

**Given** the developer discarded changes through the app within the retention window and has since closed and reopened the app
**When** the developer opens the Stashes view
**Then** a "Recent discards" group lists each saved discard with its date and number of files, the developer can see its diff, and restoring it brings the content back into the working tree and removes it from the list — and if its discard is still on the undo stack that entry is removed too, so Undo names the operation before it

### AC-12 (US-04) — domain invariant

**Given** a saved discard is older than the retention window, counted from the moment it was kept
**When** the developer opens the repository — expiry runs only then; a repository that is never reopened keeps it until it is, and Delete now (AC-13) is the immediate way out
**Then** the saved discard no longer appears in the Stashes view and its content is removed from the disk, as in AC-13

### AC-13 (US-05) — happy

**Given** a saved discard is listed in the Stashes view
**When** the developer chooses to delete it now and accepts the confirm prompt
**Then** it disappears from the list, its content is removed from the disk — no file the app wrote for it, in any form, remains (recovering deleted blocks with forensic tools is out of scope) — and if its discard is still on the undo stack that entry is removed too, so Undo names the operation before it

### AC-14 (US-07) — cross-context

**Given** undoing the top operation would remove from the branch commits that are published — reachable from the branch's upstream as last fetched; no fetch is made to decide, and a branch without an upstream has nothing published
**When** the developer undoes
**Then** the app refuses and explains that those commits are already published; when the operation added exactly one published commit (commit, cherry-pick, revert, merge) it offers to revert it through the existing revert action and its confirm prompt; when it added more than one (a merge that ended as a fast-forward), or otherwise (amend, rebase, reset), it points to the Reflog view

### AC-15 (US-07) — domain invariant

**Given** after the operation a branch, tag or stash it changed is no longer where the operation left it (a stash is recognised by its content, not its position in the list), or the checked-out branch is now a different one
**When** the developer undoes
**Then** the app refuses, says what changed since the operation, and points to the Reflog view

### AC-15b (US-01) — happy

**Given** after the operation the developer only staged, unstaged, fetched or edited files, and every branch, tag and stash it changed is still where the operation left it
**When** the developer undoes
**Then** the undo proceeds and every one of those later changes is still present

### AC-15c (US-07) — domain invariant

**Given** after the operation the developer edited a file that the undo would have to rewrite
**When** the developer undoes
**Then** nothing is undone, the app names the file in the way, and the operation stays on the undo stack

### AC-16 (US-07) — domain invariant

**Given** a merge, rebase, cherry-pick or revert is stopped, waiting for conflicts to be resolved or paused by the developer (an interactive rebase stopped to edit a commit)
**When** the developer undoes, redoes or restores a saved discard
**Then** nothing is undone, redone or restored and the app explains that the operation in progress must be continued or aborted from the state banner first

### AC-17 (US-07) — error

**Given** an undo starts and cannot finish (a file is locked, a hook rejects it)
**When** the failure happens
**Then** the repository is left as it was before the undo attempt, the app explains why, and the operation stays on the undo stack so the developer can retry; every refusal (AC-03b, AC-04, AC-05b, AC-10, AC-14, AC-15, AC-15c, AC-16) likewise leaves its entry on the undo or redo stack — undo never skips past it to an older operation

### AC-18 (US-06) — happy

**Given** the developer completes an undoable operation through the app
**When** the operation finishes
**Then** a result toast names the operation and offers Undo for 10 s, replacing any result toast still showing, and the command palette lists "Undo: <operation>" and "Redo: <operation>" for whatever would be reversed or reapplied

### AC-19 (US-08) — error

**Given** the focus is in a text field, or a dialog is open
**When** the developer presses the undo shortcut (Ctrl+Z) or the redo shortcut (Ctrl+Y)
**Then** the shortcut edits the text or does nothing, and the repository is not touched; choosing "Undo: …" or "Redo: …" in the command palette still acts, and Ctrl+Shift+Z keeps toggling Zen mode

## 6. Non-functional requirements

| Aspect | Target | Measurement |
|---|---|---|
| Latency p95 — undo or redo of a history, branch, tag or stash operation | ≤ 500 ms | release checklist, timed on the 12.9k-commit reference repository |
| Discard overhead — ≤ 50 files totalling ≤ 10 MB | ≤ 300 ms added versus discarding without a copy | release checklist on the reference repository, Windows and Linux |
| Restore fidelity | 100 % byte-identical, including line endings and the executable bit | automated test matrix (tracked, untracked, binary, hunk, line, all) |
| Recoverable size limit | files ≤ 50 MB each are kept; larger files are named as not recoverable | automated test |
| Per-discard recoverable limit | ≤ 500 MB kept per discard in total; the largest files beyond it are named as not recoverable | automated test |
| Retention | saved discards kept 7 days, then removed the first time the repository is opened after that | automated test with a moved clock |
| Undo stack depth | last 50 undoable operations per repository; the oldest is dropped, and its saved discard, if any, stays in the Stashes view until it expires | automated test |
| Safety | 0 undos that overwrite later work or act on an unrecognised state | refusal rules (AC-03b, AC-04, AC-05b, AC-10, AC-14, AC-15, AC-15c, AC-16) each covered by an automated test |

## 6.1 Security / privacy

- **Data classification:** confidential — saved discards hold source code and, by the nature of discarding, sometimes secrets the developer meant to throw away.
- **Personal data touched:** none new; saved discards may incidentally contain whatever the discarded files held.
- **AuthZ/AuthN impact:** no new permission boundary — YoruMerge is single-user and local; access to saved discards is never wider than access to the repository itself.
- **Abuse cases:**
  - Secret retention — a discarded credential stays recoverable for 7 days: every saved discard can be deleted now (AC-13), and retention is bounded (AC-12); deleting or expiring removes the content from the disk, not only from the list.
  - Leak through publishing — saved discards must never be sent anywhere by a push the app performs, nor be listed among the repository's branches or tags.
  - Disk exhaustion — a "discard all" over large build output could fill the disk: the per-file and per-discard recoverable limits together cap what one discard keeps (AC-09).
  - Path tricks — discarded file names containing option-like prefixes or unusual characters must be restored to exactly the same path and nowhere else.
- **Security review:** Required — a new persisted store of possibly sensitive content.

## 7. Metrics / KPIs

- **Operation types undoable from the app** — baseline: 0, target: 16 (7 history, 4 branch and tag, 2 stash, 3 discard scopes: file, hunk or lines, all) in the first release that ships the feature.
- **Irrecoverable discards** — baseline: every discard, target: only files above the recoverable size limit, in that same release.
- **Lost-work issues on the project's issue tracker attributed to discard or undo** — baseline: 0 (no issues filed to date), target: still 0 during the 90 days after the release.

## 8. Open questions

- [x] Should checking out a branch through the app be an undoable operation, so that switching branches after a commit does not block undoing that commit (AC-15)? **Resolved 2026-12-04 (owner, `design`):** no — the undo is refused until the developer switches back (SAD §4.4).
- [x] When the same repository is open in two tabs (or two linked worktrees share refs), do those tabs share one undo stack or does each keep its own? **Resolved 2026-12-04 (`design`, ADR-0001):** a path opens in one tab only; each working-tree path keeps its own stack, and a ref moved from a linked worktree makes the other's undo refuse (AC-15, AC-05b).
- [x] Are 50 MB per file and 500 MB per discard the right recoverable limits for the repositories this app targets? **Resolved 2026-12-04 (owner):** yes — 50 MB per file and 500 MB per discard, as in §6.
- [x] Where do saved discards live — inside the repository's `.git` directory outside git's object store, or in the app's data directory — and how is their content removed on delete and expiry so that AC-12 and AC-13 hold? **Resolved 2026-12-04 (`design`, ADR-0003):** raw file copies under the worktree's git directory, outside the object store; delete and expiry remove the folder.
- [x] AC-11 should state that restoring a saved discard whose discard is still on the undo stack also removes that entry, so Undo names the operation before it. **Resolved 2026-12-04 (`clarify`):** added to AC-11.
- [x] AC-05b should list a redo refused because a commit it needs is no longer in the repository. **Resolved 2026-12-04 (`clarify`):** added to AC-05b.
- [x] AC-14's revert offer goes through the existing single-commit revert action; when the published commits are more than one (a fast-forward merge), should the notice point to the Reflog view instead? **Resolved 2026-12-04 (`clarify`):** yes, AC-14 tightened.
