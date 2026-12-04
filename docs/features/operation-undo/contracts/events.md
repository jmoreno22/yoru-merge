# Events — operation-undo

## `undo-stack-changed`

In-process Tauri event (`AppHandle::emit`), the same mechanism as `repo-changed`.
Not a message bus: no persistence, no retry, no dead-letter.

| Item | Value |
|---|---|
| Name | `undo-stack-changed` (kebab-case, as `repo-changed`; the `module.action.vN` form does not apply to Tauri events) |
| Producer | Rust `undo/` journal — after every change to one working tree's stack |
| Consumer | `current-repo.service.ts`: one `listen` subscription, routes by `path` to the matching `RepoState` (undo/redo label signals); a tab on another path ignores it |
| Delivery | Fire-and-forget, synchronous with the command that changed the stack; emitted **before** the command returns, so the UI already has the labels when it shows the result toast (SAD critical flow 1) |
| Loss handling | A missed event is corrected by `undo_summary` on the next tab activation |

Payload (`models/undo.rs` `UndoStackChanged` ↔ `undo.model.ts`):

```rust
pub struct UndoStackChanged {
    pub path: String,                 // working-tree path, forward slashes as everywhere else
    pub undo_label: Option<String>,   // null = nothing to undo
    pub redo_label: Option<String>,   // null = nothing to redo
    pub undo_kind: Option<OperationKind>, // snake_case; the UI branches on this, not on the label
    pub redo_kind: Option<OperationKind>,
}
```

```json
{ "path": "C:/work/demo", "undo_label": "Delete branch feature/x", "redo_label": null, "undo_kind": "branch_delete", "redo_kind": null }
```

Emitted after: a recorded operation completes; a pending entry is finalised by
continue; `undo` / `redo` → `Done`; `restore_saved_discard` → `Done` when it drops an
entry; `delete_saved_discard` when it drops an entry. **Not** emitted for: a failed
or refused step, a stop on conflicts, an abort, a forced checkout.
