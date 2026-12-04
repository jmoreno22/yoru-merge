---
status: Draft
owner: "Jhoan Moreno"
reviewers: ["Tech Lead", "Security Lead"]
updated_at: "2026-12-04"
feature_size: "M"
---

# Data model — operation-undo

YoruMerge has no database and no `migrations/` tree: state lives in git, in the
`tauri-plugin-store` preferences file, and in process memory. This feature adds
two stores and neither is relational, so this document records their shapes and
**stages zero migrations** (a valid outcome — `api` would also accept the fast-lane
skip for a feature with no schema change).

| Store | Medium | Lifetime | Decided in |
|---|---|---|---|
| Operation journal | Tauri managed state (`UndoJournals`), in memory | the app session; lost on restart | ADR-0001, SAD §4.1, flow 3 |
| Saved discard store | `<git-dir>/yoru-merge/discards/<id>/` — raw file copies + `manifest.json` | 7 days, pruned when the repository opens | ADR-0003, SAD §4.3, §8 |

Types below are Rust; the TS mirrors in `core/models/undo.model.ts` use the same
`snake_case` field names (AGENTS.md: kept in sync by hand via serde).

## ER diagram

```mermaid
erDiagram
    UNDO_JOURNAL ||--o{ JOURNAL_ENTRY : stacks
    JOURNAL_ENTRY ||--|{ REF_POSITION : records
    JOURNAL_ENTRY ||--o{ FILE_FINGERPRINT : guards
    JOURNAL_ENTRY |o--o| SAVED_DISCARD : references
    SAVED_DISCARD ||--o{ MANIFEST_FILE : lists
    UNDO_JOURNAL {
        string worktree_path PK
        int cursor
    }
    JOURNAL_ENTRY {
        string kind
        string label
        bool pending
        string saved_discard_id FK
    }
    REF_POSITION {
        string ref_name
        string before
        string after
    }
    FILE_FINGERPRINT {
        string path
        string oid
    }
    SAVED_DISCARD {
        string id PK
        datetime created_at
        string operation
    }
    MANIFEST_FILE {
        string path
        bool tracked
        bool executable
        int size
        string post_fingerprint
        bool kept
    }
```

## Entities

### Aggregate 1 — `UndoJournal` (in memory, root)

One per working-tree path (ADR-0001); a linked worktree has its own. Guarded by
its own lock, held from observation to the end of a step (SAD §8 Concurrency).

| Field | Type | Constraints | Notes |
|---|---|---|---|
| `worktree_path` | `PathBuf` | map key, unique | `WorkspaceStore` reuses the tab for a path opened twice, so one journal per tab |
| `entries` | `Vec<JournalEntry>` | ≤ 50; oldest dropped | spec §6 "last 50 undoable operations per repository" |
| `cursor` | `usize` | `0..=entries.len()` | entries at `cursor..` are the redo half; a new record truncates them |

#### `JournalEntry` (owned by `UndoJournal`)

| Field | Type | Constraints | Notes |
|---|---|---|---|
| `kind` | enum `OperationKind` | one of the 16 undoable types | fixes the working-tree mode per ADR-0002's rules table |
| `label` | `String` | non-empty | shown as "Undo: <label>" in toast, palette and summary event |
| `refs` | `Vec<RefPosition>` | ≥ 1 for history/branch/tag/stash kinds; empty for a pure discard | |
| `touched_files` | `Vec<FileFingerprint>` | — | files a redo would remove or overwrite (flow 4) |
| `saved_discard_id` | `Option<DiscardId>` | must name an existing folder when set | discards and hard resets; the mirror link for AC-13 |
| `pending` | `bool` | — | operation stopped on conflicts; undoable only once completed, dropped on abort (AC-16) |

No persisted id: entries are addressed by stack position (SAD §8 ID strategy).

#### `RefPosition` (value object)

| Field | Type | Constraints | Notes |
|---|---|---|---|
| `name` | `String` | passes the existing ref validators | branch, `HEAD`, tag, `refs/stash` entry, or upstream config key |
| `before` | `Option<Oid>` / `Option<String>` | `None` = did not exist | compare-and-swap expected value on undo |
| `after` | `Option<Oid>` / `Option<String>` | `None` = deleted | compare-and-swap expected value on redo; moved-ref check (AC-15) |

#### `FileFingerprint` (value object)

| Field | Type | Constraints | Notes |
|---|---|---|---|
| `path` | `String` | repo-relative, forward slashes, `validate_pathspec` | |
| `oid` | `Option<Oid>` | `None` = absent | `git2::Oid::hash_file`, no filters (SAD §2) |

### Aggregate 2 — `SavedDiscard` (on disk, root)

Folder `<git-dir>/yoru-merge/discards/<id>/` = one raw copy per kept file at
`files/<repo-relative path>` + `manifest.json` (copies live under `files/` so a
repository file named `manifest.json` cannot collide with the manifest). Written as `<id>.partial`, flushed, renamed
to `<id>` before git touches the working tree (AC-08).

`manifest.json`:

| Field | JSON type | Constraints | Notes |
|---|---|---|---|
| `version` | number | `1` | not in ADR-0003; lets a later format change read old folders inside the 7-day window <!-- TBD: confirm --> |
| `id` | string | `validate_discard_id`; equals the folder name | `YYYYMMDDTHHMMSSZ-NN`, UTC + per-second counter (SAD §8) |
| `created_at` | string (RFC 3339, UTC) | — | retention: removed when `now - created_at > 7 days` on repository open (AC-12) |
| `operation` | string enum | `discard_file` \| `discard_hunk` \| `discard_lines` \| `discard_all` \| `hard_reset` \| `forced_checkout` | forced checkout is kept but not journaled (AC-02b) |
| `files` | array of `ManifestFile` | ≥ 1 | |

#### `ManifestFile` (value object)

| Field | JSON type | Constraints | Notes |
|---|---|---|---|
| `path` | string | repo-relative, forward slashes; re-validated and must resolve inside the worktree before any write (SAD §8 Validation) | the copy lives at `files/<path>` inside the folder |
| `tracked` | bool | — | |
| `executable` | bool | — | reapplied on restore where the file system carries it |
| `size` | number (bytes) | `0` when `deleted` | drives the limits below |
| `deleted` | bool | — | a tracked file the working tree had deleted: no copy; restore deletes it again so the tree ends as before the discard (AC-07) |
| `post_fingerprint` | string \| null | `null` = the discard removed the file | restore/undo refuse unless every file still matches (AC-10) |
| `kept` | bool | `false` when `size > 50 MB`, the 500 MB per-discard total is exceeded (largest first), the name is not valid UTF-8, or the entry is not a regular file (symlink, directory) | not-kept files have no copy and are named in the confirm prompt with their `NotRecoverableReason` (AC-09) |

Privacy (spec §6.1): the manifest holds paths, sizes and fingerprints, never
content. Delete and expiry remove the whole folder recursively (AC-13).

## Indexes

None. Every lookup is by key in memory (`worktree_path` → journal, stack
position → entry) or by folder name on disk (`id`). Listing saved discards
(flow 7) reads the `discards/` directory and sorts by `id`, which is
chronological by construction — no separate index is justified.

## Test fixtures

Following the repo's existing form — Rust test helpers in `commands/git.rs` over
temporary repositories, and `src/testing/repo-fixtures.ts` on the TS side:

- `journal_entry(kind, refs)` — a `JournalEntry` with constructed `RefPosition`s, for the pure safety-chain tests over `undo/checks.rs`.
- `saved_discard_on_disk(repo, files)` — writes a complete `<id>/` folder + manifest into a temp repo's git dir; a `created_at` parameter feeds the moved-clock retention test.
- `savedDiscardInfo(...)` / `undoSummary(...)` in `repo-fixtures.ts` — TS fixtures for the Stashes "Recent discards" list and the undo/redo labels.

No new identities: these fixtures carry no author data, and commit fixtures reuse the existing test identities (`t@example.com` in `git.rs`, the `repo-fixtures.ts` defaults).
