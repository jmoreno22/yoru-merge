---
status: Draft
owner: "Jhoan Moreno"
reviewers: ["Tech Lead", "Security Lead"]
updated_at: "2026-12-04"
feature_size: "M"
target_surfaces: [desktop-app]
---

# Software Architecture Document — operation-undo

<!-- 12 Arc42 sections. Empty section → <!-- N/A: <one-line reason> -->. -->
<!-- C4 Context (L1) lives inline in §3. C4 Container (L2) lives inline in §5. -->
<!-- Numbers in §10 come VERBATIM from spec.md §6 NFR — no inventing, no rounding. -->

## 1. Introduction and goals

**Intent.** YoruMerge gains a per-repository **undo stack** for the current session, with undo and redo, over the 16 **undoable operation** types (seven history operations, four local branch and tag changes, stash drop and pop, three discard scopes), and keeps discarded working-tree content as a **saved discard** for 7 days, recoverable from the Stashes view after a restart. The **developer** who leans on the GUI so as not to think in reset modes gets one keystroke back from a mistake instead of a trip to the Reflog view, and discarding stops being irreversible — without the undo ever making the repository worse than it was.

**Top-3 quality goals (1-liners; full scenarios in §10):**

1. **Safety** — an undo or redo never overwrites later work, never silently diverges from a published branch, and never acts on a state it does not recognise; when in doubt it refuses and names the way forward.
2. **Restore fidelity** — discarded content comes back byte-identical (line endings and executable bit included), and a discard whose copy cannot be kept in full discards nothing.
3. **Responsiveness** — undo and redo stay inside the spec's latency budget and keeping a copy adds a bounded overhead to a discard, measured after the safety checks, never by skipping them.

The order is the tie-break: when two goals conflict the earlier one wins. Privacy of saved discards (delete now, bounded retention, never published) is a fourth goal, expanded in §10 as QG-4.

**Stakeholders.**

| Role | Interest | Sign-off owner? |
|---|---|---|
| developer | Reverses mistaken operations and discards on the open repository; recovers saved discards after a restart | No |
| Tech Lead (Jhoan Moreno) | SAD approval; the Rust ↔ Angular contract and the per-operation undo rules | Yes |
| Security Lead | Required security review (spec §6.1): a new persisted store of possibly sensitive content | Yes |

<!-- Decision overrides (¶4) — populated by the critic resolution loop, empty otherwise. -->

## 2. Constraints

**Technical.**
- Rust 2021 edition backend on Tauri 2 (`tauri` 2, `tauri-plugin-store` 2 for preferences); Angular 22 frontend, zoneless, state in Signals; Tailwind CSS 4; Windows and Linux.
- Every write goes through the `git` CLI via the `GitCmd` builder (`commands/git.rs`) so the developer's own config and hooks apply; reads use `git2` 0.21 (`default-features = false`).
- **No new crates.** File fingerprints use `git2::Oid::hash_file` (git's blob SHA-1 over the raw bytes, no clean/smudge or autocrlf filters — exactly what a byte-identical check needs); copying and deleting use `std::fs`; timestamps use `chrono` 0.4; scratch directories use `tempfile` 3. The fingerprint only detects accidental change — there is no adversary on a single-user local app.
- Commands are `async fn` that run blocking work through `blocking(...)` (`commands/git.rs`); results are `Result<T, String>`, or a tagged enum when the UI branches on the outcome (`SequencerResult`, `CheckoutResult`).
- There is no backend serialisation of git operations per repository today; the frontend `OpsRunner` busy flags guard one tab only.

**Organisational.**
- One maintainer (Jhoan Moreno) who is also Tech Lead; no deadline.
- One feature branch off `develop`, one PR; feature docs ride with the code (no doc-only commits on `develop`).

**Conventions.**
- [AGENTS.md](../../../AGENTS.md), [ARCHITECTURE.md](../../../ARCHITECTURE.md), `src/app/AGENTS.md`, `src-tauri/AGENTS.md`: validate every git argument before any fs/git access with the `git.rs` validators; never `cmd /c` / `sh -c`; forward slashes and `-z` / `%x00` separators for paths; a capability is a Rust command registered in `lib.rs` + a wrapper in `tauri-git.service.ts` + the model on both sides (`snake_case` fields); features never `invoke()` directly, they go through `CurrentRepoService` and `core/services/ops/*`.
- [DESIGN.md](../../../DESIGN.md): Git state never encoded by colour alone; destructive prompts use the danger tone (§ Sakura is not red); keyboard rules (§ Keyboard).
- Biome (2 spaces, single quotes, 88 columns); Conventional Commits; tests in two frontend tiers (pure TS in node, component via TestBed + jsdom) and inline `#[cfg(test)]` Rust tests against temporary repositories built with the `git.rs` test helpers.

**Regulatory / external.**
- No external regulation: single-user local desktop app, no network service involved.
- Spec §6.1 makes a **security review mandatory** — saved discards are a new persisted store of possibly confidential content. They must never be sent by a push the app performs nor listed among the repository's branches or tags, and delete / expiry must remove the content from the disk (retention and storage per §4 and ADRs in §9).

## 3. Context and scope

The developer changes a local repository through YoruMerge, and the app runs every write through the developer's own `git`. operation-undo puts YoruMerge between the developer's mistakes and the repository: it remembers what each undoable operation it ran changed, reverses or reapplies it on request, and keeps a copy of anything a discard would destroy. The same repository is also changed by tools the app does not control — a terminal, another client — whose changes the app never undoes but must notice, so it refuses instead of overwriting them.

<!-- brownfield: Tauri 2 + Angular 22 zoneless + Rust; writes via the git CLI (GitCmd), reads via git2; per-tab RepoState in WorkspaceStore keyed by path (one tab per path); OpsRunner raises result toasts (10 s action); palette entries are plain {id,label,run}; KeyboardShortcutsService skips editable targets; repo_state detects merge/rebase/cherry-pick/revert in progress; watcher emits repo-changed; no backend per-repo serialisation; nothing written outside the repository except the preferences store. -->

**External systems (in / out):**

| Actor or system | Type | Interaction |
|---|---|---|
| developer | Person | Performs operations, undoes and redoes them, restores or deletes saved discards |
| git CLI | System (external) | Runs every write the app performs — the operations themselves and their reversal — with the developer's config and hooks |
| Local repository | System (external, data) | Working tree, index, refs, stashes and reflog the operations change; read directly for fingerprints and ref positions |
| Terminal and other Git tools | System (external) | Change the same repository outside the app; never undone, but their changes make an undo refuse |
| Remote repository | System (external) | Receives the app's pushes (which never carry saved discards); its last-fetched state decides which commits are published. Never contacted to decide an undo |

**C4 Context (L1):**

```mermaid
C4Context
    title operation-undo — System Context

    Person(developer, "developer", "Operates a local repository through YoruMerge")
    System(yoru, "YoruMerge", "Git desktop client; records undoable operations, reverses and reapplies them, keeps saved discards")
    System_Ext(gitcli, "git CLI", "The developer's git, with their config and hooks")
    SystemDb(repo, "Local repository", "Working tree, index, refs, stashes, reflog")
    System_Ext(othertools, "Terminal and other Git tools", "Change the same repository outside the app")
    System_Ext(remote, "Remote repository", "Upstream branches as last fetched")

    Rel(developer, yoru, "Performs, undoes and redoes operations; restores or deletes saved discards", "keyboard, pointer")
    Rel(yoru, gitcli, "Runs operations and their reversal", "process spawn")
    Rel(yoru, repo, "Reads ref positions and file fingerprints", "git2, filesystem")
    Rel(gitcli, repo, "Writes refs, index and working tree", "filesystem")
    Rel(othertools, repo, "Changes refs and files outside the app", "filesystem")
    Rel(gitcli, remote, "Pushes and fetches, never saved discards", "git protocols")
```

## 4. Solution strategy

**Target surface.** `[desktop-app]` — the existing Tauri application. The Rust core is drawn in §5 as the internal container it already is, not as a separate surface: it is not a separately deployable process, and the IPC contract the feature adds is documented at the `api` stage without the `backend-service` label (same call as inspector-diff-workspace).

**UI architecture (inline, no ADR).** The existing Angular 22 SPA inside the Tauri webview: standalone OnPush components, state in Signals, no router (`AppShell` is the root), the `yoru-*` UI kit, the existing result toast, confirm prompt and command palette. Nothing in the feature calls for a different delivery model, and there is no legitimate alternative to the app that already exists.

**Top strategic choices (the seeds for ADRs):**

1. **The Rust backend owns the undo stack as an operation journal** ([ADR-0001](adr/0001-own-the-undo-stack-in-a-rust-operation-journal-keyed-by-working-tree.md)). A new Rust module keeps, in Tauri managed state, one journal per **working-tree path**, with a lock that serialises that repository's undoable operations. Every existing undoable command records itself from the inside — capture before, run, capture after — so the frontend's `invoke` calls keep their shape and only learn the resulting `{ undo, redo }` labels. This puts the capture next to the operation with nothing in between (quality goal 1), keeps one source of truth, and costs no extra IPC round trip (goal 3). It also resolves spec §8 Q2: `WorkspaceStore` already reuses the tab when a path is open twice, so "tabs on the same repository" means one tab; linked worktrees have different paths and keep separate journals, and when one moves a ref the other's entry touches, the moved-ref check (AC-15, AC-05b) refuses.
2. **Undo and redo restore recorded ref positions; they never replay or invert commands** ([ADR-0002](adr/0002-undo-by-restoring-recorded-ref-positions-with-a-per-operation-working-tree-mode.md)). Each journal entry holds the position of every ref the operation touched — branch, `HEAD`, tag, stash entry, upstream configuration — before and after it. Undo first verifies every ref is still where the operation left it, then moves them back; redo verifies they are still where the undo left them, then moves them forward, reusing the commits that already exist, so no hook runs again (AC-05). The checked-out branch moves with a working-tree mode fixed per operation type (`--soft` after a commit, an amend or a soft or mixed reset (a commit's changes are staged again), `--keep` after a hard reset, a rebase, merge, cherry-pick or revert so uncommitted changes survive and a conflicting one aborts the whole step without touching anything); refs that are not checked out move through a compare-and-swap `update-ref` that only writes when the ref still holds the expected value. An operation stopped on conflicts keeps a pending entry that becomes undoable as one unit only when it completes, and disappears on abort (AC-16).
3. **Saved discards are raw file copies in the worktree's git directory, written before anything is discarded** ([ADR-0003](adr/0003-store-saved-discards-as-raw-file-copies-in-the-worktree-git-directory.md)). Each saved discard is a folder under `<git-dir>/yoru-merge/discards/` holding the byte-exact pre-discard content of every recoverable file plus a manifest (repository-relative path, executable bit, tracked or untracked, the fingerprint the file has right after the discard). The folder is written and closed **before** git touches the working tree, and only a complete folder lets the discard run — the all-or-nothing rule (AC-08). Git ignores unknown folders in its directory, so the copies never enter a commit, a push, a ref listing or `gc`; access to them is exactly access to the repository (spec §6.1); expiry happens when the repository opens (AC-12) and deletion removes the files (AC-13). The git object store was excluded up front: deleting from it leaves loose objects until a garbage collection, which breaks AC-13, and a mirror push would publish them.
4. **Checking out a branch stays outside the undo stack** (spec §8 Q1 resolved — owner, 2026-12-04, default kept). An undo whose operation left a different branch checked out is refused with a notice naming the branch to switch back to (AC-15); after switching back it proceeds. The stack keeps only operations that rewrite something, a checkout is trivial to repeat by hand, and the spec's 16 types, KPI and non-goals stay as written. Inline — no contract changes.

Each tactical decision in later sections traces to one of these seeds. Tactical decisions that *contradict* a strategic choice are red flags — surface them in §11.

## 5. Building block view

The feature follows the repo's three layers as they are — **Angular components → `CurrentRepoService` façade over per-tab `RepoState` signals → ops services → `TauriGitService` (typed `invoke`) → Rust commands → `GitCmd` / `git2`** — and adds one Rust domain module, `undo/`, beside the existing `graph/` module. Like `graph/`, it holds logic the commands call rather than commands itself: the operation journal (ADR-0001), the per-type undo and redo executors (ADR-0002), the saved discard store (ADR-0003) and the safety-check chain. The chain is a pure function from a journal entry plus an observed repository state to "proceed" or a refusal, so every refusal rule (spec §6 Safety) is tested without spawning git; only the observation and the executors need temporary repositories. A thin `commands/undo.rs` exposes the journal to the UI. The existing undoable commands are changed in place to record into the journal, so their frontend callers keep their signatures. The declared surface (`desktop-app`) is the Angular UI container; the Rust core, the journal and the saved discard store are drawn as the internal containers they are.

**IPC contract** ([ADR-0004](adr/0004-report-undo-outcomes-as-a-typed-enum-and-stack-changes-as-an-event.md)). Undo, redo and restore return a tagged `UndoOutcome` — `Done`, `Refused` with a typed `Refusal` reason naming the refs, commits or files involved, or `Failed` — from which the UI picks the notice and its way forward. After every change to a journal the Rust side emits `undo-stack-changed` with the working-tree path and the two labels; `current-repo.service.ts` routes it to the matching `RepoState`, as it routes `repo-changed`. `undo_summary` is called only when a repository is opened or its tab activated, to read the initial labels; after that the event is the only source.

**Internal decomposition:**

```
src-tauri/src/
├── undo/                         new domain module (no #[tauri::command] here)
│   ├── mod.rs                    UndoJournals managed state: per working-tree path, lock + stack + redo half
│   ├── entry.rs                  journal entry: kind, label, ref positions before/after, pending flag,
│   │                             saved discard id, touched-file fingerprints
│   ├── observe.rs                reads current ref positions, checked-out branch, stopped operation,
│   │                             upstream reachability and file fingerprints (git2 + GitCmd)
│   ├── checks.rs                 pure: ordered safety chain (entry, observed) → Proceed | Refusal
│   ├── apply.rs                  per-type undo / redo executors (the ADR-0002 rules table, via GitCmd)
│   └── discards.rs               saved discard store: write-then-rename, manifest, limits, list, diff,
│                                 restore, delete, expire
├── commands/
│   ├── undo.rs                   new: undo, redo, undo_summary (initial labels only), preview_discard, list_saved_discards,
│   │                             saved_discard_diff, restore_saved_discard, delete_saved_discard
│   ├── staging.rs, hunks.rs      discard (file, all, hunk, lines) → keep a saved discard first, then record
│   ├── advanced.rs, merge.rs,    commit, amend, reset, rebase (incl. interactive), merge, cherry-pick,
│   │   sequencer.rs              revert → record; continue finalises a pending entry, abort drops it
│   ├── branch_ops.rs, tags.rs    branch create / delete / rename, tag delete → record
│   ├── stash.rs                  stash drop / pop → record
│   ├── branches.rs               forced checkout → keep a saved discard first (not recorded, AC-02b)
│   └── repo.rs                   on open → expire saved discards older than the retention window
├── models/undo.rs                UndoSummary, UndoOutcome, Refusal, SavedDiscardInfo, DiscardPreview
└── lib.rs                        .manage(UndoJournals) + the new commands in generate_handler!

src/app/
├── core/models/undo.model.ts     TS mirrors (snake_case fields)
├── core/services/tauri-git.service.ts   one wrapper per new command
├── core/services/ops/undo-ops.ts new: undo / redo / restore / delete; maps an outcome to a toast or
│                                 refusal notice (the summary event is routed by current-repo.service.ts)
├── core/services/workspace.store.ts     RepoState gains undo/redo labels and saved discards signals
├── core/services/ops/ops-runner.ts      the success toast of an undoable operation carries Undo
├── features/command-palette/palette-commands.ts   "Undo: <op>" / "Redo: <op>" entries
├── shared/ui/keyboard-shortcuts.service.ts        Ctrl+Z / Ctrl+Y, skipped in text fields and dialogs
├── features/working-changes/discard-confirm-modal.ts   lists files that will not be recoverable
└── shared/components/sidebar/refs-tree.ts (+ sidebar)  Stashes section gains "Recent discards"
```

**C4 Container (L2):**

```mermaid
C4Container
    title operation-undo — Containers

    Person(developer, "developer")

    Container_Boundary(yoru, "YoruMerge") {
        Container(ui, "Angular UI", "Angular 22, Signals, Tauri webview", "Toast, palette, shortcuts, confirm prompt, Stashes section; undo-ops")
        Container(core, "Rust command layer", "Rust, Tauri 2 commands", "Existing operation commands, now recording; undo, redo and saved discard commands")
        Container(journal, "Operation journal", "Rust module, Tauri managed state", "Per working-tree undo stack, lock, safety checks, undo and redo executors")
        ContainerDb(discards, "Saved discard store", "Files under the worktree git dir", "Raw copies and a manifest per saved discard, 7-day retention")
    }

    System_Ext(gitcli, "git CLI", "The developer's git, config and hooks")
    SystemDb(repo, "Local repository", "Working tree, index, refs, stashes")

    Rel(developer, ui, "Performs, undoes, redoes; restores or deletes saved discards", "keyboard, pointer")
    Rel(ui, core, "Invokes operations and undo commands", "Tauri IPC, JSON")
    Rel(core, ui, "Emits the undo stack summary", "Tauri event")
    Rel(core, journal, "Records each undoable operation; asks for undo and redo")
    Rel(core, gitcli, "Runs operations", "process spawn")
    Rel(journal, gitcli, "Runs reversals and reapplications", "process spawn")
    Rel(journal, repo, "Observes ref positions and file fingerprints", "git2, filesystem")
    Rel(journal, discards, "Writes, lists, restores, deletes, expires", "std::fs")
    Rel(gitcli, repo, "Writes refs, index and working tree", "filesystem")
```

## 6. Runtime view

Two flows are seeded here because every other flow is a variation of them: the undo path (shared by redo and by restoring a saved discard from the Stashes view) and the discard path (shared by a hard reset and a forced checkout, which keep a saved discard the same way before git runs). The `sequences` stage covers every remaining spec §5 AC. Participants are the §5 containers.

**Critical flow 1: undo through the safety chain**

The journal lock is held from observation to the end of the step, so no other undoable operation on the same working tree can interleave. The chain runs in a fixed order and the first refusal wins: stopped operation, on conflicts or paused by the developer (AC-16) → moved refs or a different checked-out branch (AC-15, AC-05b) → published commits (AC-14) → branch or tag blocked (AC-03b) → changed files (AC-04, AC-10, AC-15c). For an entry undone in keep mode, "changed files" means an uncommitted change on a file that differs between the two commits: `reset --keep` would abort on exactly those files, so the chain names them as `FilesChanged` first and git stays the backstop under the lock. An undo made of several steps (a hard reset's `reset --keep` plus its saved discard, a stash pop's file restore plus `stash store`) runs its git steps first and its file writes last, and on a failure compensates the steps already done, so the repository ends as it was before the attempt (AC-17).

```mermaid
sequenceDiagram
    actor Dev as developer
    participant UI as Angular UI
    participant Core as Rust command layer
    participant Journal as Operation journal
    participant Repo as Local repository
    participant Git as git CLI
    Dev->>UI: Ctrl+Z outside a text field, toast Undo, or palette entry
    UI->>Core: undo for this working tree
    Core->>Journal: undo top entry
    Journal->>Repo: observe stopped operation, ref positions, checked-out branch, upstream, fingerprints, uncommitted files
    Journal->>Journal: run the safety chain on the top entry
    alt a check refuses
        Journal-->>Core: Refused with the typed reason
        Core-->>UI: Refused with the typed reason
        UI-->>Dev: refusal notice naming what is in the way, with its way forward
    else every check passes
        Journal->>Git: reset soft or keep, then compare-and-swap ref updates
        alt a step fails, file locked or hook rejects
            Journal->>Git: compensate the steps already done
            Journal-->>Core: Failed with the reason, entry stays on the stack
            Core-->>UI: Failed with the reason
            UI-->>Dev: notice explaining why, undo can be retried
        else all steps succeed
            Journal->>Journal: move the entry to the redo half
            Journal-->>Core: Done with the operation label
            Core-->>UI: undo-stack-changed with the new labels
            Core-->>UI: Done with the operation label
            UI-->>Dev: result toast naming what was undone
        end
    end
```

**Critical flow 2: discard with a saved discard first**

```mermaid
sequenceDiagram
    actor Dev as developer
    participant UI as Angular UI
    participant Core as Rust command layer
    participant Journal as Operation journal
    participant Store as Saved discard store
    participant Git as git CLI
    Dev->>UI: discard a file, hunk, lines or all
    UI->>Core: preview the discard
    Core-->>UI: files above the per-file or per-discard limit
    UI-->>Dev: confirm prompt naming files that will not be recoverable
    Dev->>UI: confirm
    UI->>Core: discard
    Core->>Journal: begin a discard under the working-tree lock
    Journal->>Store: write a partial folder with the copies and the manifest
    alt a copy cannot be kept, disk full or file locked
        Store-->>Journal: error naming the file
        Journal->>Store: delete the partial folder
        Journal-->>Core: Failed naming the file and why
        Core-->>UI: Failed naming the file and why
        UI-->>Dev: notice, nothing discarded
    else every copy kept
        Journal->>Store: rename the partial folder to its final name
        Core->>Git: restore, clean, or reverse-apply the patch
        alt git fails part way
            Core-->>UI: Failed, the saved discard stays listed in Stashes
            UI-->>Dev: notice pointing to the saved discard
        else discard done
            Journal->>Store: record each file's post-discard fingerprint
            Journal->>Journal: push the entry and clear the redo half
            Core-->>UI: undo-stack-changed with the new labels
            Core-->>UI: Done
            UI-->>Dev: result toast offering Undo for 10 s
        end
    end
```

The remaining flows below use the generic runtime vocabulary: `user` is the developer, `ui` the Angular UI, `service` the Rust command layer together with the operation journal, `data-store repository` the local repository (every write reaches it through the git CLI, §5), and `data-store saved discards` the saved discard store. Every flow is synchronous: `undo-stack-changed` is an in-process event with no queue behind it.

### Flow 3: record an undoable operation

```mermaid
sequenceDiagram
    autonumber
    actor U as user
    participant UI as ui
    participant S as service
    participant R as data-store repository
    Note over U,S: Precondition: the repository is open in a tab
    U->>UI: run an undoable history, branch, tag or stash operation
    UI->>S: invoke the operation for this working tree
    S->>S: take the working-tree lock
    S->>R: read the position of every ref the operation will touch
    S->>R: run the operation
    alt the operation fails
        S-->>UI: error with a readable message, nothing recorded
        UI-->>U: failure toast
    else a merge, rebase, cherry-pick or revert stops on conflicts
        S->>S: keep a pending entry that is not undoable yet
        UI-->>U: state banner offers Continue or Abort
        opt the developer continues to completion
            U->>UI: Continue
            UI->>S: continue the operation
            S->>R: finish the operation and read the refs after it
            S->>S: turn the pending entry into one undoable entry
            S-->>UI: undo-stack-changed with the new labels
        end
        opt the developer aborts
            U->>UI: Abort
            UI->>S: abort the operation
            S->>S: drop the pending entry
        end
    else a stash pop stops on conflicts
        S-->>UI: done with conflicts, nothing recorded, the stash stays listed
    else the operation completes
        S->>R: read the position of every touched ref after the operation
        S->>S: push the entry, drop the oldest past 50, clear the redo half
        Note over S: persists journal entry in memory, per working tree, lost on restart
        S-->>UI: undo-stack-changed with the undo and redo labels
        S-->>UI: done
        UI-->>U: result toast names the operation, offers Undo for 10 s, replaces any older result toast
        UI->>UI: palette lists the Undo and Redo entries by label
    end
    Note over U,S: Postcondition: only operations the app ran on this working tree are on its stack
```

### Flow 4: redo an undone operation

```mermaid
sequenceDiagram
    autonumber
    actor U as user
    participant UI as ui
    participant S as service
    participant R as data-store repository
    participant D as data-store saved discards
    Note over U,S: Precondition: the last undo is on the redo half and no undoable operation ran since
    U->>UI: Ctrl+Y outside a text field or dialog, or the palette Redo entry
    UI->>S: redo for this working tree
    S->>S: take the working-tree lock
    S->>R: observe ref positions, checked-out branch, fingerprints of files the redo would remove
    alt a ref moved, the checked-out branch changed, or a file to remove changed
        S-->>UI: Refused naming what changed since the undo
        UI-->>U: refusal notice, repository untouched
    else a commit to restore is no longer in the repository
        S-->>UI: Refused, commit missing
        UI-->>U: refusal notice pointing to the Reflog view
    else redo of a discard
        S->>D: write a new saved discard, all or nothing
        alt a copy cannot be kept
            S-->>UI: Failed naming the file and why
            UI-->>U: notice, nothing removed
        else every copy kept
            Note over S,D: persists saved discard, folder plus manifest
            S->>R: remove the changes again
            S->>S: move the entry back to the undo half
            S-->>UI: undo-stack-changed and Done
            UI-->>U: result toast Redone, offers Undo
        end
    else redo of a history, branch, tag or stash operation
        S->>R: move the refs forward to the recorded commits by compare-and-swap, no hook runs
        S->>S: move the entry back to the undo half
        S-->>UI: undo-stack-changed and Done
        UI-->>U: result toast Redone, offers Undo
    end
    Note over U,S: Postcondition: the repository is exactly as after the original operation, or untouched
```

### Flow 5: undo a discard or a hard reset

```mermaid
sequenceDiagram
    autonumber
    actor U as user
    participant UI as ui
    participant S as service
    participant R as data-store repository
    participant D as data-store saved discards
    Note over U,S: Precondition: the top entry is a discard, or a hard reset that kept a saved discard
    U->>UI: Undo from the toast, Ctrl+Z or the palette
    UI->>S: undo for this working tree
    S->>S: take the lock and run the safety chain of critical flow 1
    S->>D: read the manifest with each file's post-discard fingerprint
    S->>R: fingerprint those files now
    alt any file changed since the discard
        S-->>UI: Refused naming the changed files
        UI-->>U: refusal notice, nothing restored, the saved discard stays in Stashes
    else every file unchanged
        opt the entry is a hard reset
            S->>R: move the branch back in keep mode
        end
        S->>D: read the copies
        S->>R: write each file byte-identical with its executable bit, staged content untouched
        alt a write fails
            S->>R: compensate, undo the writes and the branch move
            S-->>UI: Failed with the reason, entry stays on the stack
            UI-->>U: notice explaining why
        else every file written
            S->>D: delete the saved discard
            Note over S,D: removes saved discard, consumed by the undo
            S->>S: move the entry to the redo half
            S-->>UI: undo-stack-changed and Done
            UI-->>U: result toast Undone, files back in Changes
        end
    end
    Note over U,S: Postcondition: the working tree holds the pre-discard bytes, or is untouched
```

### Flow 6: hard reset or forced checkout over uncommitted changes

```mermaid
sequenceDiagram
    autonumber
    actor U as user
    participant UI as ui
    participant S as service
    participant R as data-store repository
    participant D as data-store saved discards
    Note over U,S: Precondition: the working tree has uncommitted changes the step would overwrite
    U->>UI: hard reset or forced checkout
    UI->>S: preview the changes it would overwrite
    S->>R: list the overwritten files and their sizes
    S-->>UI: files above the recoverable limits
    UI-->>U: danger-tone confirm prompt naming files that will not be recoverable
    U->>UI: confirm
    UI->>S: run the reset or the checkout
    S->>S: take the working-tree lock
    S->>D: write the saved discard, all or nothing
    alt a copy cannot be kept
        S-->>UI: Failed naming the file and why
        UI-->>U: notice, nothing reset or checked out
    else every copy kept
        Note over S,D: persists saved discard, folder plus manifest
        S->>R: run the reset or the checkout
        alt hard reset
            S->>S: push an entry linked to the saved discard, clear the redo half
            S-->>UI: undo-stack-changed and Done
            UI-->>U: result toast offers Undo
        else forced checkout
            S-->>UI: Done, not recorded
            UI-->>U: saved discard listed in Recent discards
        end
    end
    Note over U,S: Postcondition: every overwritten recoverable file has a saved discard
```

### Flow 7: recover a saved discard after a restart

```mermaid
sequenceDiagram
    autonumber
    actor U as user
    participant UI as ui
    participant S as service
    participant D as data-store saved discards
    participant R as data-store repository
    Note over U,S: Precondition: the app restarted, saved discards from earlier sessions are on disk
    U->>UI: open the repository
    UI->>S: open the repository
    S->>D: list saved discards with their creation dates
    S->>D: delete every saved discard older than 7 days
    Note over S,D: removes expired saved discards from the disk
    U->>UI: open the Stashes view
    UI->>S: list saved discards
    S->>D: read the manifests
    S-->>UI: date and file count per saved discard
    UI-->>U: Recent discards group
    U->>UI: select a saved discard
    UI->>S: diff of the saved discard
    S->>D: read the copies
    S-->>UI: diff
    UI-->>U: saved discard diff
    U->>UI: restore
    UI->>S: restore the saved discard
    S->>S: take the working-tree lock
    S->>R: observe a stopped merge, rebase, cherry-pick or revert
    S->>R: fingerprint the files it holds
    alt an operation is stopped, on conflicts or paused
        S-->>UI: Refused, operation in progress
        UI-->>U: refusal notice pointing to the state banner, nothing restored, entry stays
    else any file changed since the discard
        S-->>UI: Refused naming the changed files
        UI-->>U: refusal notice, nothing restored, entry stays
    else every file unchanged
        S->>R: write each file byte-identical
        S->>D: delete the saved discard
        Note over S,D: removes the restored saved discard
        S->>S: drop its undo entry if still on the stack
        S-->>UI: Done
        UI-->>U: content back in Changes, entry gone from Recent discards
    end
    Note over U,S: Postcondition: no saved discard older than 7 days is listed or on disk
```

### Flow 8: delete a saved discard now

```mermaid
sequenceDiagram
    autonumber
    actor U as user
    participant UI as ui
    participant S as service
    participant D as data-store saved discards
    Note over U,S: Precondition: the saved discard is listed in Recent discards
    U->>UI: delete now
    UI-->>U: danger-tone confirm prompt
    alt the developer cancels
        UI-->>U: back to the Stashes view, nothing deleted
    else the developer confirms
        UI->>S: delete the saved discard
        S->>S: take the working-tree lock
        S->>D: delete the folder with every copy and the manifest
        Note over S,D: removes saved discard, no copy left in any form
        opt its discard is still on the undo stack
            S->>S: remove that entry
            S-->>UI: undo-stack-changed, Undo names the operation before it
        end
        S-->>UI: Done
        UI-->>U: entry gone from Recent discards
    end
    Note over U,S: Postcondition: nothing the app wrote for that saved discard remains
```

### Flow 9: undo and redo entry points

```mermaid
sequenceDiagram
    autonumber
    actor U as user
    participant UI as ui
    participant S as service
    Note over U,S: Precondition: the repository tab is open
    U->>UI: open or activate the repository tab
    UI->>S: read the undo summary for this working tree
    S-->>UI: undo and redo labels, empty when nothing is recorded
    U->>UI: Ctrl+Z, Ctrl+Y or Ctrl+Shift+Z
    alt focus is in a text field or a dialog is open
        UI-->>U: the field edits its text or nothing happens, no call to the service
    else Ctrl+Shift+Z
        UI-->>U: Zen mode toggles
    else the stack has nothing to undo or redo
        UI-->>U: nothing changes
    else an entry exists
        UI->>S: undo or redo for this working tree, critical flow 1 or flow 4
    end
    U->>UI: open the command palette
    alt labels present
        UI-->>U: Undo and Redo entries naming the operations
        U->>UI: choose an entry, even while a text field had focus
        UI->>S: undo or redo for this working tree
    else the stack is empty
        UI-->>U: palette shows there is nothing to undo
    end
    Note over U,S: Postcondition: another repository's operations or outside changes are never reached
```

### Coverage

| Spec item | Shown in |
|---|---|
| US-01 | Critical flow 1, flow 3 |
| US-02 | Flow 4 |
| US-03 | Critical flow 2, flows 5, 6 |
| US-04 | Flow 7 |
| US-05 | Flow 8 |
| US-06 | Flows 3, 9 |
| US-07 | Critical flow 1 (refusal branch), flow 4 |
| US-08 | Flow 9 |
| AC-01, AC-02, AC-15b | Critical flow 1 happy path (soft or keep mode, refs checked, later edits untouched); recording in flow 3 |
| AC-02b | Flow 6 (kept before the step), flow 5 (undo of the hard reset) |
| AC-03 | Critical flow 1 happy path (compare-and-swap ref updates) |
| AC-03b, AC-14, AC-15 | Critical flow 1 refusal branch; AC-14's revert offer runs the existing revert action |
| AC-04 | Critical flow 1 (changed-files refusal, stash restore); flow 3 (a conflicted pop is not recorded) |
| AC-05 | Flow 4; flow 3 (a new operation clears the redo half) |
| AC-05b | Flow 4 refusal branch |
| AC-06 | Flow 9 (per-working-tree calls, empty stack); flow 3 (only app operations are recorded) |
| AC-07 | Flow 5 happy path |
| AC-08 | Critical flow 2, flows 4 and 6 (copy failure) |
| AC-09 | Critical flow 2 preview, flow 6 preview |
| AC-10 | Flow 5, flow 7 refusal branches |
| AC-11 | Flow 7 |
| AC-12 | Flow 7 (expiry on open) |
| AC-13 | Flow 8 |
| AC-15c | Critical flow 1 refusal branch (changed files, keep mode) |
| AC-16 | Critical flow 1 refusal branch (undo and redo); flow 7 refusal branch (restore); flow 3 pending entry |
| AC-17 | Critical flow 1 Failed branch, flow 5 write failure |
| AC-18 | Flow 3 completion branch, flow 9 palette |
| AC-19 | Flow 9 |

**Flagged for design / tasks (no ADR written):**
- Flow 7 draws restoring a saved discard from the Stashes view as also removing its undo entry when that discard is still on the stack — the mirror of AC-13. Resolved: spec AC-11 says it (`clarify`, 2026-12-04).
- Flow 4 shows redo refusing when a commit it needs was pruned (`ObjectMissing`, §11). Resolved: spec AC-05b lists it (`clarify`, 2026-12-04).
- Flow 3 shows a merge, rebase, cherry-pick or revert that stops on conflicts emitting no `undo-stack-changed` until it completes or is aborted, since the labels do not change.

## 7. Deployment view

No new deployment unit: the feature ships inside the existing YoruMerge bundle (NSIS/MSI on Windows, AppImage/deb on Linux, built by `release.yml`), one process per app instance, the journal in that process's memory. The only new footprint is on disk, inside each repository's working-tree git directory: `<git-dir>/yoru-merge/discards/`, created on the first saved discard and pruned when the repository is opened (ADR-0003). Nothing is installed, migrated or configured; a downgrade leaves the folder in place, inert, and git ignores it.

**Monitoring:**
- No telemetry: the app sends nothing anywhere, and this feature adds nothing that would.
- Latency is measured by hand on the release checklist (spec §6): undo or redo p95 ≤ 500 ms on the 12.9k-commit reference repository; discard overhead ≤ 300 ms for ≤ 50 files totalling ≤ 10 MB on the reference repository, Windows and Linux.
- A failed undo, redo, restore or copy surfaces to the developer as a notice (§6); there is no log file to watch.

**Scaling thresholds (from spec §6):**
- Undo stack: the "last 50 undoable operations per repository; the oldest is dropped" — kept per working tree (ADR-0001), identical for a repository without linked worktrees (its saved discard, if any, stays in the Stashes view until it expires).
- One saved discard keeps files ≤ 50 MB each and ≤ 500 MB in total; larger files are named as not recoverable.
- Saved discards older than 7 days are removed when the repository is opened. There is no cap on the number of saved discards inside the window (§11).

## 8. Crosscutting concepts

| Concept | Convention | Where defined |
|---|---|---|
| Error handling | Plain commands keep `Result<T, String>` with a user-readable message (a failed copy names the file and the reason, AC-08). Undo, redo and restore return the tagged `UndoOutcome` with a typed `Refusal` (ADR-0004). | ARCHITECTURE.md § Commands; here |
| Concurrency | One lock per working-tree journal, held from observation to the end of the step; it serialises the undoable operations and undo / redo / restore / delete on that working tree only. Staging, fetching and editing are not serialised — AC-15b lets them happen, and any local ref they move that an entry touched is caught by the compare-and-swap and the moved-ref check. | here (ADR-0001) |
| Validation | Every path read back from a manifest is re-validated with `validate_pathspec` and must resolve inside the working tree before any write (spec §6.1 path tricks); saved discard ids pass a new `validate_discard_id` in `commands/git.rs` before any filesystem access; refs and shas use the existing validators. | AGENTS.md (validators in `git.rs`); here |
| ID strategy | Saved discard id = UTC timestamp plus a per-second counter (`20261204T101530Z-01`): sortable, collision-free within one process, no new crate. Journal entries need no persisted id. | here |
| Time and retention | `chrono` UTC; retention compares the manifest's `created_at` with now when the repository opens; the clock is injected so the 7-day rule is tested with a moved clock (spec §6 Retention). | here |
| Paths | Repository-relative, forward slashes, gathered with `-z`; restore writes to exactly the recorded path. | AGENTS.md |
| Events | `undo-stack-changed { path, undo_label, redo_label }`, routed by `current-repo.service.ts` to the `RepoState` with that path, like `repo-changed`. | here (ADR-0004) |
| Keyboard | Ctrl+Z / Ctrl+Y registered in `KeyboardShortcutsService` without `allowInInputs`, so text fields keep their own undo; ignored while a dialog is open; the palette entries always act; Ctrl+Shift+Z keeps toggling Zen mode (AC-19). | `shared/ui/keyboard-shortcuts.service.ts`; DESIGN.md § Keyboard |
| Toasts | Every undoable operation's result toast uses one shared dedupe key, so a newer one replaces the older (AC-18), and carries the Undo action for `ACTION_TIMEOUT_MS` (10 s). | `core/services/toast.service.ts` |
| Accessibility | Refusal notices pair an icon with words, never colour alone; "delete now" uses the danger tone. | DESIGN.md § Accessibility, § Sakura is not red |
| Privacy | A saved discard's content is never logged and crosses the IPC only to render its diff in the Stashes view; manifests hold paths, sizes and fingerprints, never content. | here (spec §6.1) |
| Testing | Safety chain (`undo/checks.rs`) and the outcome-to-notice mapping in pure tiers; executors, observation and the discard store against temporary repositories with the `git.rs` test helpers; a serde round-trip test pins `UndoOutcome` / `Refusal` across Rust and TS. | AGENTS.md § Testing; here |
| Logging / observability | No logging framework and no telemetry; outcomes surface as notices. | — |
| Internationalisation | N/A — the app is English only. | — |

## 9. Architecture decisions

| # | Title | Status | Section |
|---|---|---|---|
| 0001 | Own the undo stack in a Rust operation journal keyed by working tree | Accepted | §4 |
| 0002 | Undo by restoring recorded ref positions with a per-operation working-tree mode | Accepted | §4 |
| 0003 | Store saved discards as raw file copies in the worktree git directory | Accepted | §4 |
| 0004 | Report undo outcomes as a typed enum and stack changes as an event | Accepted | §5 |

ADR files live under `docs/features/operation-undo/adr/NNNN-<title>.md`.

## 10. Quality requirements

Each §1 goal expanded into a scenario. Numbers are quoted from spec §6 verbatim. Where the spec says "per repository" the design keys by working tree (ADR-0001): identical for a repository without linked worktrees; with them, each working tree gets its own stack of 50.

**QG-1. Safety**
- **When:** an undo, redo or restore is asked while any refusal condition holds — a merge, rebase, cherry-pick or revert stopped on conflicts or paused by the developer (AC-16); a ref the entry changed moved, or another branch is checked out (AC-15, AC-05b); the undo would remove commits reachable from the upstream as last fetched (AC-14); a branch or tag undo would delete a branch with unique commits or the checked-out branch, or bring back a name now taken (AC-03b); a file the step would touch changed since (AC-04, AC-10), including an uncommitted edit on a file a keep-mode undo would rewrite (AC-15c).
- **Then:** "0 undos that overwrite later work or act on an unrecognised state": the step is refused with the typed reason, the repository is untouched, and the entry stays on the stack; an undo that fails part way leaves the repository as it was before the attempt (AC-17).
- **How verify:** "refusal rules (AC-03b, AC-04, AC-05b, AC-10, AC-14, AC-15, AC-15c, AC-16) each covered by an automated test" — one pure Rust test per rule over `undo/checks.rs` with a constructed observation, plus one integration test per rule against a temporary repository that compares every ref and every file fingerprint before and after the refused attempt; AC-17 with an injected `index.lock`.

**QG-2. Restore fidelity**
- **When:** a discard (file, hunk, lines, all), a hard reset or a forced checkout runs, then is undone or restored from the Stashes view.
- **Then:** "100 % byte-identical, including line endings and the executable bit"; "files ≤ 50 MB each are kept; larger files are named as not recoverable"; "≤ 500 MB kept per discard in total; the largest files beyond it are named as not recoverable"; a copy that cannot be kept in full discards nothing (AC-08).
- **How verify:** "automated test matrix (tracked, untracked, binary, hunk, line, all)" comparing raw bytes and mode before the discard and after the restore, run with `core.autocrlf` true and false; "automated test" for the 50 MB per-file and 500 MB per-discard limits using sparse files; an injected copy failure (read-only target folder) asserting the working tree is unchanged.

**QG-3. Responsiveness**
- **When:** the developer undoes or redoes a history, branch, tag or stash operation; or discards "≤ 50 files totalling ≤ 10 MB".
- **Then:** undo or redo p95 "≤ 500 ms" (design intent, from the §1 goal order: measured with the safety checks included, not by skipping them); the discard adds "≤ 300 ms added versus discarding without a copy".
- **How verify:** "release checklist, timed on the 12.9k-commit reference repository" for undo/redo, and "release checklist on the reference repository, Windows and Linux" for the discard overhead.

**QG-4. Privacy of saved discards**
- **When:** a saved discard is deleted now (AC-13), outlives the retention window (AC-12), or the stack grows past its depth.
- **Then:** "saved discards kept 7 days, then removed"; after delete or expiry no file the app wrote for it remains under `<git-dir>/yoru-merge/discards/`, and its undo entry is removed so Undo names the operation before it; the stack keeps the "last 50 undoable operations per repository; the oldest is dropped"; no saved discard appears among refs or in a push.
- **How verify:** "automated test with a moved clock" for retention; an automated test that lists the store folder after delete; "automated test" for the 50-entry depth; an automated test asserting `for-each-ref` lists nothing new after a discard.

## 11. Risks and technical debt

| Risk / debt | Severity | Mitigation | Owner |
|---|---|---|---|
| A write command added later that should be undoable forgets to record into the journal, and is silently not undoable | Medium | `src-tauri/AGENTS.md` gains a "record undoable commands through `undo::`" rule; a test enumerates the 16 operation kinds and asserts each command records exactly one entry | Tech Lead |
| Copying or archiving a repository's `.git` directory carries the last 7 days of saved discards, secrets included | Medium | Named in the security review; "delete now" (AC-13) and the 7-day window bound the exposure; the folder name `yoru-merge/discards` makes it findable | Security Lead |
| Deleted saved discards may stay physically recoverable on SSDs and copy-on-write file systems; the app deletes files, it does not overwrite blocks | Medium | Accepted for a single-user local app; stated in the security review; spec AC-13 is read as "no copy the app can bring back" | Security Lead |
| No cap on the number of saved discards inside the 7-day window: repeated "discard all" over large output can use up to 500 MB each | Medium | Per-file and per-discard limits bound each one (AC-09); the Stashes view shows every saved discard for deletion; revisit with a total cap if a lost-space issue is filed | Jhoan Moreno |
| The per-working-tree lock is the backend's first serialisation of git operations; a recorded command that calls another recorded command would deadlock on a non-reentrant lock | Low | Record only at the command boundary, never inside `_inner` helpers; a test runs the interactive rebase and hard-reset paths, which compose several git steps, under the lock | Tech Lead |
| A `git gc --prune=now` run from a terminal removes an undone commit before its redo | Low | Redo refuses with `ObjectMissing` and points to the Reflog view; default prune grace (2 weeks) plus reflog keep it alive otherwise | Tech Lead |
| A crash between git's discard and the manifest's post-discard fingerprints leaves a saved discard that cannot be verified | Low | Restore refuses those files as changed (AC-10 behaviour), the diff stays viewable and the developer can still delete it; the window is one fingerprint pass | Tech Lead |
| A file name that is not valid UTF-8 (possible on Linux) cannot be written to the JSON manifest | Low | Treated as not recoverable and named in the confirm prompt like an over-limit file (AC-09) | Tech Lead |
| Two app instances on the same repository keep separate journals | Low | Compare-and-swap ref updates and the moved-ref check refuse instead of overwriting (AC-15) | Tech Lead |

**Accepted debt (acceptable in v1, plan to fix later):**
- A hard reset destroys staged-only content — index states that differ from both `HEAD` and the working tree. The saved discard keeps the working tree, so that intermediate index state is not recoverable (ADR-0002).
- The journal is lost when the app closes (spec §3 non-goal); after a restart only saved discards survive and the Reflog view is the path for history operations.

## 12. Glossary

Terms from [CONTEXT.md](../../../CONTEXT.md) are canonical and only summarised here; the terms marked *new* appeared during the design and are candidates for `/sdd:glossary`.

| Term | Meaning |
|---|---|
| developer | The person operating YoruMerge on their own machine; the only human actor (CONTEXT). |
| undoable operation | A change the developer made through YoruMerge that the app can reverse — the 16 types of spec §7 (CONTEXT). |
| undo stack | The ordered undoable operations performed on one repository during the session, with its redo half (CONTEXT); implemented by the operation journal, one per working tree. |
| saved discard | The copy YoruMerge keeps before discarding working-tree content, recoverable for 7 days from the Stashes view (CONTEXT); stored as raw files plus a manifest (ADR-0003). |
| refs panel | The sidebar listing branches, tags and stashes; its Stashes section is the "Stashes view" that gains the "Recent discards" group (CONTEXT). |
| operation journal *(new)* | The Rust module state holding one undo stack per working-tree path, the lock that serialises its undoable operations, and the executors that undo and redo them (ADR-0001). |
| journal entry *(new)* | One undoable operation in the journal: its kind and label, the position of every ref it touched before and after, its saved discard id, the fingerprints it depends on, and whether it is still pending on a stopped operation. |
| safety chain *(new)* | The ordered checks every undo, redo and restore passes before touching the repository; the first refusal wins (§6). |
| refusal *(new)* | The typed reason an undo, redo or restore did not run, mapped by the UI to a notice and its way forward (ADR-0004). NOT a failure, which happens after the checks passed. |
| fingerprint *(new)* | git's blob hash of a file's raw bytes (`git2::Oid::hash_file`), used to tell whether a file changed since a discard, a stash pop or an undo. |
| working-tree mode | How an undo or redo moves the checked-out branch: `--soft` keeps the index and files, `--keep` updates only files that differ between the two commits and aborts if a local change conflicts (ADR-0002). |
| published commit | A commit reachable from the branch's upstream as last fetched; an undo that would remove one is refused (AC-14). |
