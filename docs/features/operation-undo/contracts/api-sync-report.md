# API sync report — operation-undo (2026-12-04, depth easy)

Contract form: **Tauri IPC** (`public-api.md`) + **event** (`events.md`). No OpenAPI:
`target_surfaces: [desktop-app]`, the backend is in-process. `.size` absent → M
(SAD frontmatter `feature_size: M`).

## Field origins

| Path | Origin | Confidence |
|---|---|---|
| `*.path` (all commands, event) | existing commands' first argument (`stash_drop`, `open_repo`…) | high |
| `UndoOutcome.{done,refused,failed}` | ADR-0004 decision outcome | high |
| `Done.label` | data-model `JournalEntry.label` | high |
| `Refusal.*` variants | ADR-0004 variant list; data-model `RefPosition.name`, `FileFingerprint.path` | high |
| `Refusal.stopped_operation.operation` | ADR-0004 `StoppedOperation { kind }` — **renamed**, see F1 | high |
| `Refusal.checked_out_changed.actual` → `Option` | AC-15 + detached HEAD possible | medium |
| `UndoSummary.{undo_label,redo_label}` | ADR-0004, SAD §8 Events | high |
| `DiscardTarget` | SAD flows 2 and 6 (files vs overwritten tracked changes) | medium |
| `NotRecoverableFile.{path,size}` | data-model `ManifestFile.path`, `.size`, `.kept` | high |
| `NotRecoverableFile.reason` | AC-09's two cases (per-file / per-discard limit) | high |
| `SavedDiscardInfo.{id,created_at,operation}` | data-model manifest `id`, `created_at`, `operation` | high |
| `SavedDiscardInfo.file_count` | AC-11 "number of files"; count of `kept` manifest files | high |
| `UndoStackChanged.*` | ADR-0004, SAD §8 Events | high |

## Drift checklist

| # | Check | Result |
|---|---|---|
| 1 | Endpoint ↔ model: every field traces to data-model / ADR | ✓ |
| 2 | Error code ↔ repo: repo has no error codes; `Result<_, String>` and tagged enums match `SequencerResult` / `ResetResult` | ✓ |
| 3 | Validation ↔ constraint: path / id / ref validators named; limits 50 MB / 500 MB in `NotRecoverableReason` | ✓ |
| 4 | Contract ↔ sequence: every `alt` branch of flows 1–9 maps to a variant or an `Err` | ✓ |

Back-feed: every §4 story maps to ≥1 command (US-08 is UI-only, flow 9, no IPC);
every §5 AC maps to a command or variant (AC-19 UI-only).

## Findings

- **F1 — Accepted (contract fix).** ADR-0004's `StoppedOperation { kind }` collides with the `kind` serde tag the repo uses for tagged enums; the field is `operation` in the contract. ADR text unchanged; `tasks` should implement the contract name.
- **F2 — Resolved by owner (2026-12-04).** Restoring a saved discard from Stashes drops its undo entry if still on the stack and emits the event (SAD flow 7). **Save-as-OQ → `specify`:** add the sentence to AC-11, due before `sdd:tasks`.
- **F3 — Save-as-OQ → `specify`.** `Refusal::ObjectMissing` (redo of a commit pruned since, SAD flow 4 / §11) has no AC; AC-05b should list it. Due before `sdd:tasks`.
- **F4 — Accepted.** `DiscardTarget::TrackedChanges` serves both hard reset and forced checkout: both overwrite every tracked change and leave untracked files, so one preview suffices.

## Lint

`spectral` N/A (no OpenAPI). The serde round-trip test (SAD §8 Testing) is the contract's guard for Rust ↔ TS drift.
