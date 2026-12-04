/** Mirrors `src-tauri/src/models/undo.rs`; fields stay snake_case as serde emits them. */

/** Runtime lists of the union members, so a spec can pin them to the Rust enums. */
export const STOPPED_KINDS = ['merge', 'rebase', 'cherry_pick', 'revert'] as const;
export type StoppedKind = (typeof STOPPED_KINDS)[number];

export const REFUSAL_KINDS = [
  'stopped_operation',
  'ref_moved',
  'checked_out_changed',
  'published',
  'unique_commits',
  'checked_out',
  'name_taken',
  'files_changed',
  'object_missing',
  'nothing_to_undo',
  'nothing_to_redo',
] as const satisfies readonly Refusal['kind'][];

export type Refusal =
  | { kind: 'stopped_operation'; operation: StoppedKind }
  | { kind: 'ref_moved'; refs: string[] }
  | { kind: 'checked_out_changed'; expected: string; actual: string | null }
  | { kind: 'published'; commits: string[]; can_revert: boolean }
  | { kind: 'unique_commits'; branch: string }
  | { kind: 'checked_out'; branch: string }
  | { kind: 'name_taken'; name: string }
  | { kind: 'files_changed'; paths: string[] }
  | { kind: 'object_missing'; sha: string }
  | { kind: 'nothing_to_undo' }
  | { kind: 'nothing_to_redo' };

export type UndoOutcome =
  | { kind: 'done'; label: string }
  | { kind: 'refused'; reason: Refusal }
  | { kind: 'failed'; message: string };

/** Pinned to `OperationKind` in `src-tauri/src/undo/entry.rs`. */
export const OPERATION_KINDS = [
  'commit',
  'amend',
  'reset_soft',
  'reset_mixed',
  'reset_hard',
  'rebase',
  'interactive_rebase',
  'merge',
  'cherry_pick',
  'revert',
  'branch_create',
  'branch_delete',
  'branch_rename',
  'tag_delete',
  'stash_drop',
  'stash_pop',
  'discard_file',
  'discard_hunk',
  'discard_lines',
  'discard_all',
] as const;
export type OperationKind = (typeof OPERATION_KINDS)[number];

export interface UndoSummary {
  undo_label: string | null;
  redo_label: string | null;
  undo_kind: OperationKind | null;
  redo_kind: OperationKind | null;
}

/** Payload of the backend `undo-stack-changed` event. */
export interface UndoStackChanged extends UndoSummary {
  path: string;
}

export type DiscardTarget =
  | { kind: 'files'; files: string[] }
  | { kind: 'tracked_changes' };

export const NOT_RECOVERABLE_REASONS = [
  'file_too_large',
  'discard_too_large',
  'unsupported_name',
  'not_regular_file',
] as const;
export type NotRecoverableReason = (typeof NOT_RECOVERABLE_REASONS)[number];

export interface NotRecoverableFile {
  path: string;
  size: number;
  reason: NotRecoverableReason;
}

export interface DiscardPreview {
  not_recoverable: NotRecoverableFile[];
}

export const DISCARD_OPERATIONS = [
  'discard_file',
  'discard_hunk',
  'discard_lines',
  'discard_all',
  'hard_reset',
  'forced_checkout',
] as const;
export type DiscardOperation = (typeof DISCARD_OPERATIONS)[number];

export interface SavedDiscardInfo {
  id: string;
  created_at: string;
  operation: DiscardOperation;
  file_count: number;
}
