// @vitest-environment jsdom
import { provideZonelessChangeDetection } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { gitResponses, TEST_REPO } from '../../../../testing/repo-fixtures';
import {
  createTauriGitStub,
  type TauriGitStub,
} from '../../../../testing/tauri-git-stub';
import type { Refusal, UndoOutcome } from '../../models';
import { PreferencesService } from '../preferences.service';
import { TauriGitService } from '../tauri-git.service';
import { ToastService } from '../toast.service';
import { RepoState } from '../workspace.store';
import { OpsRunner } from './ops-runner';
import { UndoOps } from './undo-ops';

const SHA = 'c0ffee1babe2cafe3dead4beef5f00d6ba7ba71c';
const refused = (reason: Refusal): UndoOutcome => ({ kind: 'refused', reason });
const count = (stub: TauriGitStub, command: string) =>
  stub.calls.filter((c) => c.command === command).length;

describe('UndoOps', () => {
  let stub: TauriGitStub;
  let state: RepoState;
  let ops: UndoOps;
  let toast: ToastService;
  let prefs: PreferencesService;

  const shown = () => toast.toasts();
  const last = () => shown().at(-1);

  beforeEach(() => {
    stub = createTauriGitStub(gitResponses());
    TestBed.configureTestingModule({
      providers: [
        provideZonelessChangeDetection(),
        { provide: TauriGitService, useValue: stub.service },
      ],
    });
    ops = TestBed.inject(UndoOps);
    toast = TestBed.inject(ToastService);
    prefs = TestBed.inject(PreferencesService);
    state = new RepoState('repo-1', TEST_REPO.path);
    state.repo.set(TEST_REPO);
  });

  it('undo calls the backend for the tab path and toasts "Undone: <label>"', async () => {
    stub.responses['undo'] = { kind: 'done', label: 'Commit "Fix"' };
    await ops.undo(state);
    expect(stub.calls.find((c) => c.command === 'undo')?.args).toEqual([
      TEST_REPO.path,
    ]);
    expect(last()?.level).toBe('success');
    expect(last()?.message).toBe('Undone: Commit "Fix"');
    expect(last()?.action).toBeUndefined();
  });

  it('redo toasts "Redone: <label>" whose Undo action undoes again', async () => {
    stub.responses['redo'] = { kind: 'done', label: 'Commit "Fix"' };
    stub.responses['undo'] = { kind: 'done', label: 'Commit "Fix"' };
    await ops.redo(state);
    expect(last()?.message).toBe('Redone: Commit "Fix"');
    expect(last()?.action?.label).toBe('Undo');
    await last()?.action?.run();
    expect(count(stub, 'undo')).toBe(1);
  });

  it('restore calls restore_saved_discard and toasts the file count', async () => {
    stub.responses['restore_saved_discard'] = { kind: 'done', label: 'Restore' };
    await ops.restore(state, 'd-1', 3);
    expect(stub.calls.find((c) => c.command === 'restore_saved_discard')?.args).toEqual(
      [TEST_REPO.path, 'd-1'],
    );
    expect(last()?.message).toBe('Restored 3 files');
  });

  it('a refused restore keeps the discard wording and offers Open Stashes', async () => {
    stub.responses['restore_saved_discard'] = refused({
      kind: 'files_changed',
      paths: ['src/a.ts'],
    });
    await ops.restore(state, 'd-1', 1);
    expect(last()?.level).toBe('warning');
    expect(last()?.message).toBe(
      'Nothing restored: src/a.ts changed since the discard.',
    );
  });

  it('deleteSavedDiscard calls delete_saved_discard with the id', async () => {
    stub.responses['delete_saved_discard'] = undefined;
    expect(await ops.deleteSavedDiscard(state, 'd-1')).toBe(true);
    expect(stub.calls.find((c) => c.command === 'delete_saved_discard')?.args).toEqual([
      TEST_REPO.path,
      'd-1',
    ]);
  });

  it('nothing to undo shows no toast', async () => {
    stub.responses['undo'] = refused({ kind: 'nothing_to_undo' });
    await ops.undo(state);
    expect(shown()).toHaveLength(0);
  });

  it('a thrown IPC error becomes the Failed notice, not an unhandled rejection', async () => {
    delete stub.responses['undo'];
    await ops.undo(state);
    expect(last()?.level).toBe('error');
    expect(last()?.message).toMatch(/^Undo failed: .+\. Nothing changed\.$/);
  });

  it('Failed: Retry runs the same command again', async () => {
    stub.responses['redo'] = { kind: 'failed', message: 'boom' };
    await ops.redo(state);
    expect(last()?.action?.label).toBe('Retry');
    stub.responses['redo'] = { kind: 'done', label: 'X' };
    await last()?.action?.run();
    expect(count(stub, 'redo')).toBe(2);
    expect(count(stub, 'undo')).toBe(0);
    expect(last()?.message).toBe('Redone: X');
  });

  it('Open Reflog switches the centre view to the reflog', async () => {
    prefs.setRailView('history');
    stub.responses['undo'] = refused({ kind: 'ref_moved', refs: ['main'] });
    await ops.undo(state);
    await last()?.action?.run();
    expect(prefs.railView()).toBe('reflog');
  });

  it('Open Stashes expands the Stashes section of the refs panel', async () => {
    prefs.setSidebarSectionCollapsed('stashes', true);
    stub.responses['undo'] = refused({ kind: 'files_changed', paths: ['a.ts'] });
    await ops.undo(state);
    await last()?.action?.run();
    expect(prefs.sidebarSections()['stashes']).toBe(false);
  });

  it('Revert… hands the one published commit to the existing revert confirm', async () => {
    const revert = vi.fn(async (_sha: string) => {});
    ops.setRevertHandler(revert);
    stub.responses['undo'] = refused({
      kind: 'published',
      commits: [SHA],
      can_revert: true,
    });
    await ops.undo(state);
    expect(last()?.action?.label).toBe('Revert…');
    await last()?.action?.run();
    expect(revert).toHaveBeenCalledExactlyOnceWith(SHA);
  });

  it('published with two commits offers Open Reflog and never the revert confirm', async () => {
    const revert = vi.fn(async (_sha: string) => {});
    ops.setRevertHandler(revert);
    prefs.setRailView('history');
    stub.responses['undo'] = refused({
      kind: 'published',
      commits: [SHA, 'a1b2c3d'],
      can_revert: true,
    });
    await ops.undo(state);
    expect(last()?.action?.label).toBe('Open Reflog');
    await last()?.action?.run();
    expect(revert).not.toHaveBeenCalled();
    expect(prefs.railView()).toBe('reflog');
  });

  it('an undo result replaces a stale Undo offer instead of stacking beside it', async () => {
    TestBed.inject(OpsRunner).succeed('Committed abc1234', () => ops.undo(state));
    stub.responses['undo'] = { kind: 'done', label: 'Commit "Fix"' };
    await ops.undo(state);
    expect(shown()).toHaveLength(1);
    expect(last()?.message).toBe('Undone: Commit "Fix"');
    expect(last()?.action).toBeUndefined();
  });

  it('a redo result replaces a stale Undo offer, keeping only its own Undo', async () => {
    TestBed.inject(OpsRunner).succeed('Committed abc1234', () => ops.undo(state));
    stub.responses['redo'] = { kind: 'done', label: 'Commit "Fix"' };
    await ops.redo(state);
    expect(shown()).toHaveLength(1);
    expect(last()?.message).toBe('Redone: Commit "Fix"');
  });

  describe('delete-both (AC-03)', () => {
    const deleteBoth = () => {
      stub.responses['undo'] = { kind: 'done', label: 'Delete branch feature/x' };
      ops.noteDeletedBoth(state, 'feature/x', 'origin');
    };

    it('the undo toast says the remote branch stays deleted', async () => {
      deleteBoth();
      await ops.undo(state);
      expect(last()?.message).toBe(
        'Undone: Delete branch feature/x. The remote branch origin/feature/x stays deleted.',
      );
    });

    it('the note is spent by that undo; a later undo of the same label has none', async () => {
      deleteBoth();
      await ops.undo(state);
      await ops.undo(state);
      expect(last()?.message).toBe('Undone: Delete branch feature/x');
    });

    it('a local-only delete of another branch gets no note', async () => {
      deleteBoth();
      stub.responses['undo'] = { kind: 'done', label: 'Delete branch other' };
      await ops.undo(state);
      expect(last()?.message).toBe('Undone: Delete branch other');
    });

    it('keeps the note when the stack event already moved to the commit below', async () => {
      deleteBoth();
      state.undoKind.set('branch_delete');
      // The backend emits undo-stack-changed before the command returns.
      Object.defineProperty(stub.responses, 'undo', {
        configurable: true,
        enumerable: true,
        get: () => {
          state.undoKind.set('commit');
          return { kind: 'done', label: 'Delete branch feature/x' };
        },
      });
      await ops.undo(state);
      expect(last()?.message).toBe(
        'Undone: Delete branch feature/x. The remote branch origin/feature/x stays deleted.',
      );
    });

    it('a refused undo keeps the note for the retry that succeeds', async () => {
      deleteBoth();
      stub.responses['undo'] = refused({ kind: 'name_taken', name: 'feature/x' });
      await ops.undo(state);
      deleteBoth();
      await ops.undo(state);
      expect(last()?.message).toContain('stays deleted');
    });
  });
});
