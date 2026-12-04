import { describe, expect, it } from 'vitest';
import {
  DISCARD_OPERATIONS,
  type DiscardPreview,
  NOT_RECOVERABLE_REASONS,
  OPERATION_KINDS,
  REFUSAL_KINDS,
  type SavedDiscardInfo,
  STOPPED_KINDS,
  type UndoOutcome,
  type UndoStackChanged,
} from './undo.model';

// The JSON below is copied from contracts/public-api.md and contracts/events.md; the
// Rust side pins the same literals, so a drift on either side fails a spec.
const OUTCOME_EXAMPLES = [
  '{ "kind": "done", "label": "Commit \\"Fix the parser\\"" }',
  '{ "kind": "refused", "reason": { "kind": "published", "commits": ["3f2a9c1"], "can_revert": true } }',
  '{ "kind": "refused", "reason": { "kind": "stopped_operation", "operation": "rebase" } }',
  '{ "kind": "failed", "message": "Unable to create \'C:/work/demo/.git/index.lock\': File exists." }',
  '{ "kind": "refused", "reason": { "kind": "files_changed", "paths": ["src/a.ts"] } }',
];

describe('undo models against the contract examples', () => {
  it('parses every outcome example into the UndoOutcome union', () => {
    const outcomes = OUTCOME_EXAMPLES.map((json) => JSON.parse(json) as UndoOutcome);

    const kinds = outcomes.map((outcome) => outcome.kind);
    expect(kinds).toEqual(['done', 'refused', 'refused', 'failed', 'refused']);

    for (const outcome of outcomes) {
      if (outcome.kind !== 'refused') continue;
      expect(REFUSAL_KINDS).toContain(outcome.reason.kind);
      if (outcome.reason.kind === 'stopped_operation') {
        expect(STOPPED_KINDS).toContain(outcome.reason.operation);
      }
    }
  });

  it('narrows a published refusal to its commits and can_revert flag', () => {
    const outcome = JSON.parse(OUTCOME_EXAMPLES[1] ?? '') as UndoOutcome;

    expect(outcome.kind === 'refused' && outcome.reason.kind === 'published').toBe(
      true,
    );
    if (outcome.kind === 'refused' && outcome.reason.kind === 'published') {
      expect(outcome.reason.commits).toEqual(['3f2a9c1']);
      expect(outcome.reason.can_revert).toBe(true);
    }
  });

  it('parses the preview example with a not-recoverable reason it knows', () => {
    const preview = JSON.parse(
      '{ "not_recoverable": [{ "path": "assets/video.mp4", "size": 73400320, "reason": "file_too_large" }] }',
    ) as DiscardPreview;

    const [file] = preview.not_recoverable;
    expect(file?.size).toBe(73_400_320);
    expect(NOT_RECOVERABLE_REASONS).toContain(file?.reason);
  });

  it('parses the saved-discard list example with an operation it knows', () => {
    const [info] = JSON.parse(
      '[{ "id": "20261204T101530Z-01", "created_at": "2026-12-04T10:15:30Z", "operation": "discard_all", "file_count": 3 }]',
    ) as SavedDiscardInfo[];

    expect(info?.file_count).toBe(3);
    expect(DISCARD_OPERATIONS).toContain(info?.operation);
  });

  it('parses the undo-stack-changed payload with a null redo side', () => {
    const payload = JSON.parse(
      '{ "path": "C:/work/demo", "undo_label": "Delete branch feature/x", "redo_label": null, "undo_kind": "branch_delete", "redo_kind": null }',
    ) as UndoStackChanged;

    expect(payload.undo_label).toBe('Delete branch feature/x');
    expect(payload.redo_label).toBeNull();
    expect(payload.undo_kind).toBe('branch_delete');
    expect(payload.redo_kind).toBeNull();
    expect(OPERATION_KINDS).toContain(payload.undo_kind);
  });

  it('lists every operation kind of the Rust enum', () => {
    expect([...OPERATION_KINDS].sort()).toEqual([
      'amend',
      'branch_create',
      'branch_delete',
      'branch_rename',
      'cherry_pick',
      'commit',
      'discard_all',
      'discard_file',
      'discard_hunk',
      'discard_lines',
      'interactive_rebase',
      'merge',
      'rebase',
      'reset_hard',
      'reset_mixed',
      'reset_soft',
      'revert',
      'stash_drop',
      'stash_pop',
      'tag_delete',
    ]);
  });

  it('lists the four not-recoverable reasons the Rust enum carries', () => {
    expect([...NOT_RECOVERABLE_REASONS].sort()).toEqual([
      'discard_too_large',
      'file_too_large',
      'not_regular_file',
      'unsupported_name',
    ]);
  });

  it('lists every discard operation, stopped kind and refusal kind of the Rust enums', () => {
    expect([...DISCARD_OPERATIONS].sort()).toEqual([
      'discard_all',
      'discard_file',
      'discard_hunk',
      'discard_lines',
      'forced_checkout',
      'hard_reset',
    ]);
    expect([...STOPPED_KINDS].sort()).toEqual([
      'cherry_pick',
      'merge',
      'rebase',
      'revert',
    ]);
    expect([...REFUSAL_KINDS].sort()).toEqual([
      'checked_out',
      'checked_out_changed',
      'files_changed',
      'name_taken',
      'nothing_to_redo',
      'nothing_to_undo',
      'object_missing',
      'published',
      'ref_moved',
      'stopped_operation',
      'unique_commits',
    ]);
  });
});
