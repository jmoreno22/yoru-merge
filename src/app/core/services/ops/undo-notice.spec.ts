import { describe, expect, it } from 'vitest';
import type { Refusal, UndoOutcome } from '../../models';
import {
  outcomeToNotice,
  type UndoCommand,
  type UndoNoticeContext,
} from './undo-notice';

const refused = (reason: Refusal): UndoOutcome => ({ kind: 'refused', reason });
const ctx = (command: UndoCommand, rest: Partial<UndoNoticeContext> = {}) => ({
  command,
  ...rest,
});

describe('outcomeToNotice: SCR-04 result toasts', () => {
  it('undone: success, no action', () => {
    const notice = outcomeToNotice(
      { kind: 'done', label: 'Delete branch feature/x' },
      ctx('undo'),
    );
    expect(notice).toEqual({
      level: 'success',
      message: 'Undone: Delete branch feature/x',
    });
  });

  it('redone: success with the Undo action', () => {
    const notice = outcomeToNotice(
      { kind: 'done', label: 'Delete branch feature/x' },
      ctx('redo'),
    );
    expect(notice).toEqual({
      level: 'success',
      message: 'Redone: Delete branch feature/x',
      action: { kind: 'undo', label: 'Undo' },
    });
  });

  it('restored: success naming the file count', () => {
    const notice = outcomeToNotice(
      { kind: 'done', label: 'Restore discard' },
      ctx('restore', { fileCount: 3 }),
    );
    expect(notice).toEqual({ level: 'success', message: 'Restored 3 files' });
  });

  it('undo of a delete-both says the remote branch stays deleted (AC-03)', () => {
    const notice = outcomeToNotice(
      { kind: 'done', label: 'Delete branch feature/x' },
      ctx('undo', { remoteStaysDeleted: 'origin/feature/x' }),
    );
    expect(notice?.level).toBe('success');
    expect(notice?.message).toBe(
      'Undone: Delete branch feature/x. The remote branch origin/feature/x stays deleted.',
    );
  });
});

describe('outcomeToNotice: SCR-06 refusal rows', () => {
  it('stopped operation: warning, no action', () => {
    const notice = outcomeToNotice(
      refused({ kind: 'stopped_operation', operation: 'rebase' }),
      ctx('undo'),
    );
    expect(notice?.level).toBe('warning');
    expect(notice?.message).toBe(
      "Can't undo while a rebase is in progress. Continue or abort it from the banner.",
    );
    expect(notice?.action).toBeUndefined();
  });

  it('stopped operation names the cherry-pick as words', () => {
    const notice = outcomeToNotice(
      refused({ kind: 'stopped_operation', operation: 'cherry_pick' }),
      ctx('redo'),
    );
    expect(notice?.message).toBe(
      "Can't redo while a cherry-pick is in progress. Continue or abort it from the banner.",
    );
  });

  it('stopped operation names the restore it refused', () => {
    const notice = outcomeToNotice(
      refused({ kind: 'stopped_operation', operation: 'merge' }),
      ctx('restore', { fileCount: 2 }),
    );
    expect(notice?.message).toBe(
      "Can't restore while a merge is in progress. Continue or abort it from the banner.",
    );
  });

  it('ref moved (undo): refs listed, Open Reflog', () => {
    const notice = outcomeToNotice(
      refused({ kind: 'ref_moved', refs: ['main', 'dev'] }),
      ctx('undo'),
    );
    expect(notice?.message).toBe("Can't undo: main, dev moved since then.");
    expect(notice?.action).toEqual({ kind: 'open-reflog', label: 'Open Reflog' });
  });

  it('ref moved (redo) uses the redo verb', () => {
    const notice = outcomeToNotice(
      refused({ kind: 'ref_moved', refs: ['main'] }),
      ctx('redo'),
    );
    expect(notice?.message).toBe("Can't redo: main moved since then.");
  });

  it('cuts a list of refs to 3 names and "and N more"', () => {
    const notice = outcomeToNotice(
      refused({ kind: 'ref_moved', refs: ['a', 'b', 'c', 'd', 'e'] }),
      ctx('undo'),
    );
    expect(notice?.message).toBe("Can't undo: a, b, c and 2 more moved since then.");
  });

  it('checked-out changed: names the actual branch, Open Reflog', () => {
    const notice = outcomeToNotice(
      refused({ kind: 'checked_out_changed', expected: 'main', actual: 'dev' }),
      ctx('undo'),
    );
    expect(notice?.message).toBe("Can't undo: dev is checked out, not main.");
    expect(notice?.action).toEqual({ kind: 'open-reflog', label: 'Open Reflog' });
  });

  it('checked-out changed: null actual reads "a detached HEAD"', () => {
    const notice = outcomeToNotice(
      refused({ kind: 'checked_out_changed', expected: 'main', actual: null }),
      ctx('redo'),
    );
    expect(notice?.message).toBe(
      "Can't redo: a detached HEAD is checked out, not main.",
    );
  });

  it('published, revertible, one commit: Revert… carrying that sha (AC-14)', () => {
    const sha = 'c0ffee1babe2cafe3dead4beef5f00d6ba7ba71c';
    const notice = outcomeToNotice(
      refused({ kind: 'published', commits: [sha], can_revert: true }),
      ctx('undo'),
    );
    expect(notice?.message).toBe("Can't undo: 1 commit is already published.");
    expect(notice?.action).toEqual({ kind: 'revert', label: 'Revert…', sha });
  });

  it('published, revertible, several commits: Open Reflog instead (AC-14, L1)', () => {
    const notice = outcomeToNotice(
      refused({ kind: 'published', commits: ['a1', 'b2'], can_revert: true }),
      ctx('undo'),
    );
    expect(notice?.message).toBe("Can't undo: 2 commits are already published.");
    expect(notice?.action).toEqual({ kind: 'open-reflog', label: 'Open Reflog' });
  });

  it('published, not revertible: Open Reflog even for one commit', () => {
    const notice = outcomeToNotice(
      refused({ kind: 'published', commits: ['a1'], can_revert: false }),
      ctx('undo'),
    );
    expect(notice?.action).toEqual({ kind: 'open-reflog', label: 'Open Reflog' });
  });

  it('unique commits: Open Reflog', () => {
    const notice = outcomeToNotice(
      refused({ kind: 'unique_commits', branch: 'feature/x' }),
      ctx('undo'),
    );
    expect(notice?.message).toBe(
      "Can't undo: deleting feature/x would lose commits no other branch or tag reaches.",
    );
    expect(notice?.action).toEqual({ kind: 'open-reflog', label: 'Open Reflog' });
  });

  it('checked out: no action', () => {
    const notice = outcomeToNotice(
      refused({ kind: 'checked_out', branch: 'main' }),
      ctx('undo'),
    );
    expect(notice?.message).toBe("Can't undo: main is checked out.");
    expect(notice?.action).toBeUndefined();
  });

  it('name taken: no action', () => {
    const notice = outcomeToNotice(
      refused({ kind: 'name_taken', name: 'feature/x' }),
      ctx('undo'),
    );
    expect(notice?.message).toBe("Can't undo: the name feature/x is taken.");
    expect(notice?.action).toBeUndefined();
  });

  it('files changed on a discard or restore: Open Stashes', () => {
    for (const command of ['undo', 'restore'] as const) {
      const notice = outcomeToNotice(
        refused({ kind: 'files_changed', paths: ['src/a.ts'] }),
        ctx(command),
      );
      expect(notice?.message).toBe(
        'Nothing restored: src/a.ts changed since the discard.',
      );
      expect(notice?.action).toEqual({ kind: 'open-stashes', label: 'Open Stashes' });
    }
  });

  it('files changed cuts the path list to 3 and "and N more"', () => {
    const notice = outcomeToNotice(
      refused({ kind: 'files_changed', paths: ['a', 'b', 'c', 'd'] }),
      ctx('restore'),
    );
    expect(notice?.message).toBe(
      'Nothing restored: a, b, c and 1 more changed since the discard.',
    );
  });

  it('files changed on a stash pop: its own wording, no action', () => {
    const notice = outcomeToNotice(
      refused({ kind: 'files_changed', paths: ['src/a.ts'] }),
      ctx('undo', { stashPop: true }),
    );
    expect(notice?.message).toBe("Can't undo the pop: src/a.ts changed since.");
    expect(notice?.action).toBeUndefined();
  });

  it('object missing: no action, short sha', () => {
    const notice = outcomeToNotice(
      refused({
        kind: 'object_missing',
        sha: 'c0ffee1babe2cafe3dead4beef5f00d6ba7ba71c',
      }),
      ctx('redo'),
    );
    expect(notice?.message).toBe(
      "Can't redo: commit c0ffee1 is no longer in the repository.",
    );
    expect(notice?.action).toBeUndefined();
  });

  it('failed: error level, Retry', () => {
    const notice = outcomeToNotice(
      { kind: 'failed', message: 'disk full' },
      ctx('undo'),
    );
    expect(notice?.level).toBe('error');
    expect(notice?.message).toBe('Undo failed: disk full. Nothing changed.');
    expect(notice?.action).toEqual({ kind: 'retry', label: 'Retry' });
  });

  it('failed redo says Redo failed', () => {
    const notice = outcomeToNotice({ kind: 'failed', message: 'x' }, ctx('redo'));
    expect(notice?.message).toBe('Redo failed: x. Nothing changed.');
  });

  it('nothing to undo / redo: no notice', () => {
    expect(
      outcomeToNotice(refused({ kind: 'nothing_to_undo' }), ctx('undo')),
    ).toBeNull();
    expect(
      outcomeToNotice(refused({ kind: 'nothing_to_redo' }), ctx('redo')),
    ).toBeNull();
  });

  it('every other refusal pairs the warning icon with words', () => {
    const reasons: Refusal[] = [
      { kind: 'stopped_operation', operation: 'merge' },
      { kind: 'ref_moved', refs: ['main'] },
      { kind: 'checked_out_changed', expected: 'a', actual: null },
      { kind: 'published', commits: ['a1'], can_revert: true },
      { kind: 'unique_commits', branch: 'b' },
      { kind: 'checked_out', branch: 'b' },
      { kind: 'name_taken', name: 'b' },
      { kind: 'files_changed', paths: ['p'] },
      { kind: 'object_missing', sha: 'abc1234' },
    ];
    for (const reason of reasons) {
      const notice = outcomeToNotice(refused(reason), ctx('undo'));
      expect(notice?.level, reason.kind).toBe('warning');
      expect(notice?.icon, reason.kind).toBe('lucideTriangleAlert');
      expect(notice?.message.length, reason.kind).toBeGreaterThan(10);
    }
  });
});
