---
status: Draft
owner: "Jhoan Moreno"
updated_at: "2026-12-04"
feature_size: "M"
---

# IPC contract — operation-undo

The feature's interface is the Tauri IPC between the Angular UI and the Rust core
(`target_surfaces: [desktop-app]`, in-process, no HTTP), so the contract is the set
of `#[tauri::command]` signatures plus the serde models they exchange — not an
OpenAPI document. Event: [events.md](events.md).

Conventions (existing, unchanged): every command takes the working-tree `path`
first; fields are `snake_case` on both sides (`models/undo.rs` ↔
`core/models/undo.model.ts`); tagged enums use `#[serde(tag = "kind", rename_all =
"snake_case")]` like `SequencerResult`; plain commands return `Result<T, String>`
with a user-readable message; a command the UI branches on returns a tagged enum
(ADR-0004). Every argument is validated before any fs/git access (`validate_repo_path`,
`validate_pathspec`, ref/sha validators, new `validate_discard_id`). There are no
error codes in this repo — the `Refusal` variant name is the machine-readable reason.

## New commands (`commands/undo.rs`)

| Command | Signature | Story / AC | Flow |
|---|---|---|---|
| `undo` | `(path: String) -> UndoOutcome` | US-01, US-07; AC-01..04, 06, 07, 14..17 | critical 1, 5 |
| `redo` | `(path: String) -> UndoOutcome` | US-02; AC-05, AC-05b | 4 |
| `undo_summary` | `(path: String) -> Result<UndoSummary, String>` | US-06; AC-06, AC-18 | 9 |
| `preview_discard` | `(path: String, target: DiscardTarget) -> Result<DiscardPreview, String>` | US-03; AC-09, AC-02b | critical 2, 6 |
| `list_saved_discards` | `(path: String) -> Result<Vec<SavedDiscardInfo>, String>` | US-04; AC-11, AC-12 | 7 |
| `saved_discard_diff` | `(path: String, id: String) -> Result<String, String>` | US-04; AC-11 | 7 |
| `restore_saved_discard` | `(path: String, id: String) -> UndoOutcome` | US-04; AC-10, AC-11 | 7 |
| `delete_saved_discard` | `(path: String, id: String) -> Result<(), String>` | US-05; AC-13 | 8 |

Behaviour notes:

- `undo` / `redo` never return `Err`: an invalid `path` or an unexpected git error is `Failed { message }`, as `reset_to_commit` already does with `ResetResult::Error`. An empty side is `Refused { reason: nothing_to_undo | nothing_to_redo }` (AC-06), the repository untouched.
- `undo_summary` is called only when a tab opens or activates; afterwards the event is the only source (ADR-0004). Both labels `null` = empty stack.
- `preview_discard` reads sizes only — it writes nothing and takes no lock. The UI calls it before every discard confirm prompt and before a hard reset or forced checkout over uncommitted changes.
- `saved_discard_diff` returns a unified diff (copy vs current working tree) as `stash_show` does; content crosses the IPC only here (SAD §8 Privacy).
- `restore_saved_discard` → `Done { label }` removes the folder **and** drops the matching journal entry if it is still on the stack, emitting `undo-stack-changed` (owner decision 2026-12-04, mirror of AC-13). `FilesChanged` → nothing restored, folder kept (AC-10); `StoppedOperation` → the same, while a merge, rebase, cherry-pick or revert is stopped (AC-16). Unknown `id` → `Failed`.
- `delete_saved_discard` removes the folder recursively; if its entry is still on the stack it is removed and `undo-stack-changed` is emitted (AC-13). Unknown `id` → `Err` with a readable message.
- Expiry (AC-12) runs inside the existing `open_repo`; no new command.

## Changed commands — signatures unchanged, behaviour extended

Recording (flow 3): on success each pushes a journal entry, clears the redo half and
emits `undo-stack-changed`; on failure nothing is recorded.

| Command (module) | Undoable operation | Extra behaviour |
|---|---|---|
| `create_commit` (staging) | commit, amend | — |
| `reset_to_commit` (advanced) | reset soft / mixed / hard | `mode = "hard"` with uncommitted changes keeps a saved discard first (AC-02b); a copy failure returns `ResetResult::Error` naming the file, nothing reset |
| `rebase_branch`, `apply_rebase` (advanced) | rebase, interactive rebase | stop on conflicts → pending entry (AC-16) |
| `merge_branch` (merge) | merge | stop on conflicts → pending entry |
| `cherry_pick`, `revert_commit` (advanced) | cherry-pick, revert | stop on conflicts → pending entry |
| sequencer `continue_*` / `abort_*` (sequencer), `abort_merge` (merge) | — | continue to completion finalises the pending entry and emits; abort drops it, no event |
| `create_branch`, `delete_branch`, `rename_branch` (branch_ops) | branch create / delete / rename | — |
| `delete_tag` (tags) | tag delete | — |
| `stash_drop`, `stash_apply` with `pop = true` (stash) | stash drop, pop | a pop stopped on conflicts is not recorded (AC-04) |
| `discard_changes` (staging) | discard file(s), discard all | saved discard first (AC-07, AC-08) |
| `apply_patch` with `reverse && !cached` (hunks) | discard hunk / lines | saved discard of every file the patch touches, first |
| `checkout_branch` with `force = true` (branches) | — (not undoable, AC-02b) | saved discard first; no journal entry, no event |

A saved-discard copy failure (AC-08) keeps each command's existing error channel —
`Err(String)` or the enum's `Error { message }` — with the message naming the file
and the reason; nothing is discarded.

## Models (`models/undo.rs` ↔ `core/models/undo.model.ts`)

```rust
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UndoOutcome {
    Done { label: String },          // label of the operation undone / redone / restored
    Refused { reason: Refusal },
    Failed { message: String },      // AC-17: repository left as before; entry stays
}

// Variants in safety-chain order (SAD §6 critical flow 1).
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Refusal {
    StoppedOperation { operation: StoppedKind },               // AC-16
    RefMoved { refs: Vec<String> },                             // AC-15, AC-05b
    CheckedOutChanged { expected: String, actual: Option<String> }, // AC-15, AC-05b; None = detached
    Published { commits: Vec<String>, can_revert: bool },      // AC-14
    UniqueCommits { branch: String },                           // AC-03b
    CheckedOut { branch: String },                              // AC-03b
    NameTaken { name: String },                                 // AC-03b
    FilesChanged { paths: Vec<String> },                        // AC-04, AC-05b, AC-10, AC-15c
    ObjectMissing { sha: String },                              // redo, SAD §11
    NothingToUndo,                                              // AC-06
    NothingToRedo,
}

#[serde(rename_all = "snake_case")]
pub enum StoppedKind { Merge, Rebase, CherryPick, Revert }

pub struct UndoSummary {
    pub undo_label: Option<String>,
    pub redo_label: Option<String>,
    pub undo_kind: Option<OperationKind>,   // snake_case; lets the UI branch on a type, not on the label (ADR-0004)
    pub redo_kind: Option<OperationKind>,
}
// `undo-stack-changed` carries the same four fields plus `path`.
//
// Labels are display text owned by the backend, never parsed by the UI except the one
// documented match below. Format: `Commit "<summary>"`, `Amend "<summary>"`,
// `Reset <branch> to <short sha>`, `Rebase <branch>`, `Interactive rebase <branch>`,
// `Merge <source> into <branch>`, `Cherry-pick <short sha>`, `Revert <short sha>`,
// `Create branch <name>`, `Delete branch <name>`, `Rename branch <old> to <new>`,
// `Delete tag <name>`, `Drop stash "<message>"`, `Pop stash "<message>"`,
// `Discard <path>` / `Discard <n> files`, `Discard hunk in <path>`,
// `Discard lines in <path>`, `Discard all changes`.
// The UI matches `Delete branch <name>` only to attach the AC-03 remote note to the
// branch it deleted on both sides.

#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiscardTarget {
    Files { files: Vec<String> },   // discard file(s), all, hunk, lines (the patch's file)
    TrackedChanges,                 // hard reset, forced checkout: every tracked change
}

pub struct DiscardPreview {
    pub not_recoverable: Vec<NotRecoverableFile>,  // empty = everything will be kept
}

pub struct NotRecoverableFile {
    pub path: String,
    pub size: u64,
    pub reason: NotRecoverableReason,
}

#[serde(rename_all = "snake_case")]
pub enum NotRecoverableReason { FileTooLarge, DiscardTooLarge, UnsupportedName, NotRegularFile }  // > 50 MB / beyond 500 MB total / name not valid UTF-8 (SAD §11) / symlink or other non-regular file

pub struct SavedDiscardInfo {
    pub id: String,                       // "20261204T101530Z-01"
    pub created_at: String,               // RFC 3339 UTC
    pub operation: DiscardOperation,
    pub file_count: u32,                  // kept files only
}

#[serde(rename_all = "snake_case")]
pub enum DiscardOperation {
    DiscardFile, DiscardHunk, DiscardLines, DiscardAll, HardReset, ForcedCheckout,
}
```

## Examples

```jsonc
// invoke('undo', { path: 'C:/work/demo' })
{ "kind": "done", "label": "Commit \"Fix the parser\"" }
{ "kind": "refused", "reason": { "kind": "published", "commits": ["3f2a9c1"], "can_revert": true } }
{ "kind": "refused", "reason": { "kind": "stopped_operation", "operation": "rebase" } }
{ "kind": "failed", "message": "Unable to create 'C:/work/demo/.git/index.lock': File exists." }

// invoke('preview_discard', { path: 'C:/work/demo', target: { kind: 'files', files: ['assets/video.mp4', 'src/a.ts'] } })
{ "not_recoverable": [{ "path": "assets/video.mp4", "size": 73400320, "reason": "file_too_large" }] }

// invoke('list_saved_discards', { path: 'C:/work/demo' })
[{ "id": "20261204T101530Z-01", "created_at": "2026-12-04T10:15:30Z", "operation": "discard_all", "file_count": 3 }]

// invoke('restore_saved_discard', { path: 'C:/work/demo', id: '20261204T101530Z-01' })
{ "kind": "refused", "reason": { "kind": "files_changed", "paths": ["src/a.ts"] } }
```
