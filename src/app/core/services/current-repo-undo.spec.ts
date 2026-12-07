// @vitest-environment jsdom
import { provideZonelessChangeDetection } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { emit } from '@tauri-apps/api/event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { gitResponses, TEST_REPO } from '../../../testing/repo-fixtures';
import {
  installTauriEventBridge,
  restoreTauriEventBridge,
} from '../../../testing/tauri-events';
import { createTauriGitStub, type TauriGitStub } from '../../../testing/tauri-git-stub';
import type {
  OperationKind,
  SavedDiscardInfo,
  UndoStackChanged,
  UndoSummary,
} from '../models';
import { CurrentRepoService } from './current-repo.service';
import { TauriGitService } from './tauri-git.service';
import { WorkspaceStore } from './workspace.store';

const PATH_A = '/work/a';
const PATH_B = '/work/b';

const DISCARD: SavedDiscardInfo = {
  id: '20261204T101530Z-01',
  created_at: '2026-12-04T10:15:30Z',
  operation: 'discard_file',
  file_count: 1,
};

const summary = (
  undo: string | null,
  redo: string | null,
  undoKind: OperationKind | null = null,
  redoKind: OperationKind | null = null,
): UndoSummary => ({
  undo_label: undo,
  redo_label: redo,
  undo_kind: undoKind,
  redo_kind: redoKind,
});

const stackChanged = (
  path: string,
  undo: string | null,
  redo: string | null,
  undoKind: OperationKind | null = null,
  redoKind: OperationKind | null = null,
): Promise<void> =>
  emit('undo-stack-changed', {
    path,
    ...summary(undo, redo, undoKind, redoKind),
  } satisfies UndoStackChanged);

describe('undo state of the open tabs', () => {
  let stub: TauriGitStub;
  let repo: CurrentRepoService;
  let workspace: WorkspaceStore;

  const summaryCalls = () =>
    stub.calls.filter((call) => call.command === 'undo_summary');
  const tab = (path: string) => {
    const state = workspace.findByPath(path);
    if (!state) throw new Error(`tab ${path} is not open`);
    return state;
  };
  const open = async (path: string) => {
    stub.responses['open_repo'] = { ...TEST_REPO, path };
    await repo.openRepo(path);
    TestBed.tick();
  };

  beforeEach(async () => {
    stub = createTauriGitStub(gitResponses({ undo_summary: summary(null, null) }));
    TestBed.configureTestingModule({
      providers: [
        provideZonelessChangeDetection(),
        { provide: TauriGitService, useValue: stub.service },
      ],
    });
    installTauriEventBridge();
    repo = TestBed.inject(CurrentRepoService);
    workspace = TestBed.inject(WorkspaceStore);
  });

  const openBoth = async () => {
    await open(PATH_A);
    await open(PATH_B);
  };

  afterEach(() => {
    restoreTauriEventBridge();
  });

  it('reads undo_summary for a tab when it opens and seeds its labels', async () => {
    stub.responses['undo_summary'] = summary('Commit "Seed"', null, 'commit');
    await openBoth();
    await vi.waitFor(() => expect(tab(PATH_A).undoLabel()).toBe('Commit "Seed"'));
    expect(tab(PATH_A).undoKind()).toBe('commit');
    expect(tab(PATH_A).redoKind()).toBeNull();

    expect(summaryCalls().map((call) => call.args)).toContainEqual([PATH_A]);
    expect(tab(PATH_A).redoLabel()).toBeNull();
  });

  it('reads undo_summary again when an open tab is activated', async () => {
    await openBoth();
    await vi.waitFor(() => expect(summaryCalls().length).toBeGreaterThanOrEqual(2));
    const before = summaryCalls().length;
    stub.responses['undo_summary'] = summary(null, 'Reset to "abc"');

    workspace.setActive(tab(PATH_A).tabId);
    TestBed.tick();

    await vi.waitFor(() => expect(summaryCalls().length).toBe(before + 1));
    expect(summaryCalls().at(-1)?.args).toEqual([PATH_A]);
    await vi.waitFor(() => expect(tab(PATH_A).redoLabel()).toBe('Reset to "abc"'));
    expect(tab(PATH_A).undoLabel()).toBeNull();
  });

  it('updates only the matching tab when undo-stack-changed arrives', async () => {
    await openBoth();

    await stackChanged(
      PATH_B,
      'Delete branch feature/x',
      'Commit "Seed"',
      'branch_delete',
      'commit',
    );

    await vi.waitFor(() =>
      expect(tab(PATH_B).undoLabel()).toBe('Delete branch feature/x'),
    );
    expect(tab(PATH_B).redoLabel()).toBe('Commit "Seed"');
    expect(tab(PATH_B).undoKind()).toBe('branch_delete');
    expect(tab(PATH_B).redoKind()).toBe('commit');
    expect(tab(PATH_A).undoKind()).toBeNull();
    expect(tab(PATH_A).undoLabel()).toBeNull();
    expect(tab(PATH_A).redoLabel()).toBeNull();
  });

  it('clears a label when the event carries null for that side', async () => {
    await openBoth();
    await stackChanged(
      PATH_A,
      'Commit "Seed"',
      'Reset to "abc"',
      'commit',
      'reset_hard',
    );
    await vi.waitFor(() => expect(tab(PATH_A).undoLabel()).toBe('Commit "Seed"'));
    expect(tab(PATH_A).redoKind()).toBe('reset_hard');

    await stackChanged(PATH_A, 'Commit "Seed"', null, 'commit', null);

    await vi.waitFor(() => expect(tab(PATH_A).redoLabel()).toBeNull());
    expect(tab(PATH_A).redoKind()).toBeNull();
    expect(tab(PATH_A).undoKind()).toBe('commit');
    expect(tab(PATH_A).undoLabel()).toBe('Commit "Seed"');
  });

  it('reloads the saved discards of the tab whose undo stack changed', async () => {
    await openBoth();
    stub.responses['list_saved_discards'] = [DISCARD];

    // A discard, or a redo of one, keeps a new saved discard.
    await stackChanged(PATH_B, 'Discard a.ts', null, 'discard_file');
    await vi.waitFor(() => expect(tab(PATH_B).savedDiscards()).toEqual([DISCARD]));

    // Its undo uses that saved discard up.
    stub.responses['list_saved_discards'] = [];
    await stackChanged(PATH_B, null, 'Discard a.ts', null, 'discard_file');
    await vi.waitFor(() => expect(tab(PATH_B).savedDiscards()).toEqual([]));

    expect(
      stub.calls
        .filter((call) => call.command === 'list_saved_discards')
        .map((call) => call.args),
    ).not.toContainEqual([PATH_A]);
  });

  it('reloads the saved discards after a forced checkout, which moves no stack', async () => {
    await open(PATH_A);
    stub.responses['checkout_branch'] = { kind: 'success' };
    stub.responses['list_saved_discards'] = [DISCARD];

    await repo.checkoutBranchAction('main', false, true);

    await vi.waitFor(() => expect(tab(PATH_A).savedDiscards()).toEqual([DISCARD]));
  });

  // A failed git step or a hard reset on a detached HEAD keeps a saved discard
  // but records nothing, so no stack event announces it.
  const keptWithoutEvent: ReadonlyArray<{
    readonly name: string;
    readonly command: string;
    readonly response?: unknown;
    readonly run: () => Promise<unknown>;
  }> = [
    {
      name: 'a discard that failed part way',
      command: 'discard_changes',
      run: () => repo.discardChanges(['a.txt']),
    },
    {
      name: 'a hunk discard that failed',
      command: 'apply_patch',
      run: () => repo.applyPatchAction('patch', { reverse: true, cached: false }),
    },
    {
      name: 'a hard reset that recorded nothing',
      command: 'reset_to_commit',
      response: { kind: 'reset', mode: 'hard' },
      run: () => repo.resetToCommitAction('abc1234', 'hard'),
    },
    {
      name: 'a forced checkout that failed part way',
      command: 'checkout_branch',
      run: () => repo.checkoutBranchAction('main', false, true),
    },
  ];

  for (const path of keptWithoutEvent) {
    it(`reloads the saved discards after ${path.name}`, async () => {
      await open(PATH_A);
      if (path.response === undefined) delete stub.responses[path.command];
      else stub.responses[path.command] = path.response;
      stub.responses['list_saved_discards'] = [DISCARD];

      await path.run();

      await vi.waitFor(() => expect(tab(PATH_A).savedDiscards()).toEqual([DISCARD]));
    });
  }

  it('leaves every tab untouched when the event names a path nobody has open', async () => {
    await openBoth();

    await stackChanged('/work/elsewhere', 'Delete branch feature/x', 'Other');
    // A positive event afterwards proves the listener was alive, so the silence above counts.
    await stackChanged(PATH_A, 'Marker', null);
    await vi.waitFor(() => expect(tab(PATH_A).undoLabel()).toBe('Marker'));

    expect(tab(PATH_B).undoLabel()).toBeNull();
    expect(tab(PATH_B).redoLabel()).toBeNull();
  });
});
