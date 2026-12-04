// @vitest-environment jsdom
import { provideZonelessChangeDetection } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { beforeEach, describe, expect, it } from 'vitest';
import { gitResponses, TEST_REPO } from '../../../../testing/repo-fixtures';
import {
  createTauriGitStub,
  type TauriGitStub,
} from '../../../../testing/tauri-git-stub';
import type { SavedDiscardInfo } from '../../../core/models';
import { CurrentRepoService } from '../../../core/services/current-repo.service';
import { TauriGitService } from '../../../core/services/tauri-git.service';
import { ToastService } from '../../../core/services/toast.service';
import { RefsActions } from './refs-actions.service';

const ENTRY: SavedDiscardInfo = {
  id: '20261204T101530Z-01',
  created_at: '2026-12-04T10:15:30Z',
  operation: 'discard_all',
  file_count: 3,
};

const PATCH = [
  'diff --git a/src/a.ts b/src/a.ts',
  '--- a/src/a.ts',
  '+++ b/src/a.ts',
  '@@ -1 +1 @@',
  '-old line',
  '+discarded line',
  '',
].join('\n');

interface Bench {
  readonly actions: RefsActions;
  readonly repo: CurrentRepoService;
  readonly git: TauriGitStub;
  readonly toasts: ToastService;
}

function setup(diff: string | 'error'): Bench {
  const git = createTauriGitStub(gitResponses({ list_saved_discards: [ENTRY] }));
  // An unanswered command rejects in the stub, which is how a read error is played.
  if (diff !== 'error') git.responses['saved_discard_diff'] = diff;
  TestBed.configureTestingModule({
    providers: [
      provideZonelessChangeDetection(),
      { provide: TauriGitService, useValue: git.service },
    ],
  });
  const repo = TestBed.inject(CurrentRepoService);
  repo.repo.set(TEST_REPO);
  repo.savedDiscards.set([ENTRY]);
  return {
    actions: TestBed.inject(RefsActions),
    repo,
    git,
    toasts: TestBed.inject(ToastService),
  };
}

describe('RefsActions.showSavedDiscard', () => {
  beforeEach(() => TestBed.resetTestingModule());

  it('opens the unified diff of the saved copy in the diff viewer', async () => {
    const bench = setup(PATCH);

    await bench.actions.showSavedDiscard(ENTRY.id);

    expect(bench.git.calls).toContainEqual({
      command: 'saved_discard_diff',
      args: [TEST_REPO.path, ENTRY.id],
    });
    expect(bench.repo.diffText()).toBe(PATCH);
    expect(bench.repo.diffSource()).toEqual({
      kind: 'savedDiscard',
      id: ENTRY.id,
      createdAt: ENTRY.created_at,
      fileCount: ENTRY.file_count,
    });
  });

  it('tells the user an empty diff has nothing to show and opens nothing', async () => {
    const bench = setup('');

    await bench.actions.showSavedDiscard(ENTRY.id);

    expect(bench.toasts.toasts().map((toast) => [toast.level, toast.message])).toEqual([
      ['info', expect.stringContaining('nothing to show')],
    ]);
    expect(bench.repo.diffSource()).toEqual({ kind: 'none' });
    expect(bench.repo.diffText()).toBe('');
  });

  it('raises an error toast when the diff cannot be read, leaving the viewer alone', async () => {
    const bench = setup('error');

    await bench.actions.showSavedDiscard(ENTRY.id);

    expect(bench.toasts.toasts().map((toast) => [toast.level, toast.message])).toEqual([
      ['error', expect.stringContaining("No canned response for 'saved_discard_diff'")],
    ]);
    expect(bench.repo.diffSource()).toEqual({ kind: 'none' });
    expect(bench.repo.diffText()).toBe('');
  });
});
