# Audit — data-model operation-undo (2026-12-04, depth easy)

## Outcome

- **Staged migrations: none.** The repo has no database and no `migrations/` tree; the feature's two stores (in-memory operation journal, on-disk saved discard folders) are not relational. `docs/features/operation-undo/migrations/` was not created.
- **Promote-time hint:** N/A — `implement` has nothing to promote.
- `data-model.md` documents both aggregates, their fields and constraints, and the `manifest.json` format.

## Convention source

- `docs/architecture-map.md`: absent (no `survey` run). Conventions taken from SAD §2/§4/§5/§8 and ADR-0001..0004, corroborated by `src-tauri/src/models/` (serde structs, `snake_case` both sides).
- No divergence between architecture and repo.

## Self-check (4 mandatory)

| Check | Result |
|---|---|
| Naming matches repo | PASS — Rust/TS `snake_case` fields, per AGENTS.md |
| Down reversibility | N/A — no migrations; the on-disk store is removed by deleting `<git-dir>/yoru-merge/` (SAD §7: a downgrade leaves it inert) |
| FK indexes | N/A — no SQL; the only cross-reference (`saved_discard_id`) is a folder-name lookup |
| Convention adherence | PASS — one addition flagged below |

Mermaid: `mmdc` unavailable; structural lint passed (cardinality glyphs `||--o{`, `||--|{`, `|o--o|`; `type name [PK|FK]` attribute lines).

## Drift

None possible yet: `src-tauri/src/undo/` and `models/undo.rs` do not exist. Re-run `/sdd:data-model operation-undo --drift-only` after `implement`.

## Deviations / TBD

- `manifest.json.version` field — not in ADR-0003. Added so a format change can still read folders inside the 7-day window. `<!-- TBD: confirm -->` in `data-model.md`.
- Fixture identities: the repo uses `example.com` (`git.rs`, `repo-fixtures.ts`), not `example.test`; the new fixtures carry no identity, so nothing changes.

## Next

`/sdd:api operation-undo` — the feature adds Tauri commands and the `undo-stack-changed` event, so the contract stage applies.
