// @vitest-environment jsdom
import { provideZonelessChangeDetection } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { beforeEach, describe, expect, it } from 'vitest';
import { gitResponses, TEST_REPO } from '../../../../testing/repo-fixtures';
import {
  createTauriGitStub,
  type TauriGitStub,
} from '../../../../testing/tauri-git-stub';
import { CLEAN_REPO_STATE, type SequencerResult } from '../../models';
import { TauriGitService } from '../tauri-git.service';
import { ToastService } from '../toast.service';
import { RepoState } from '../workspace.store';
import { MergeOps } from './merge-ops';
import { SequencerOps } from './sequencer-ops';

const COMPLETED: SequencerResult = { kind: 'completed' };

/** AC-18: a Continue or Skip that completes the operation makes it undoable. */
describe('finishing a stopped operation', () => {
  let stub: TauriGitStub;
  let state: RepoState;
  let toast: ToastService;

  const last = () => toast.toasts().at(-1);

  beforeEach(() => {
    stub = createTauriGitStub(gitResponses({ undo: { kind: 'done', label: 'X' } }));
    TestBed.configureTestingModule({
      providers: [
        provideZonelessChangeDetection(),
        { provide: TauriGitService, useValue: stub.service },
      ],
    });
    toast = TestBed.inject(ToastService);
    state = new RepoState('repo-1', TEST_REPO.path);
    state.repo.set(TEST_REPO);
  });

  const steps = [
    ['rebase continue', 'rebase_continue', 'rebaseContinue'],
    ['rebase skip', 'rebase_skip', 'rebaseSkip'],
    ['cherry-pick continue', 'cherry_pick_continue', 'cherryPickContinue'],
    ['cherry-pick skip', 'cherry_pick_skip', 'cherryPickSkip'],
    ['revert continue', 'revert_continue', 'revertContinue'],
    ['revert skip', 'revert_skip', 'revertSkip'],
  ] as const;

  for (const [name, command, method] of steps) {
    it(`${name}: the completed toast offers Undo, which undoes this tab`, async () => {
      stub.responses[command] = COMPLETED;
      await TestBed.inject(SequencerOps)[method](state);

      expect(last()?.action?.label).toBe('Undo');
      await last()?.action?.run();
      expect(stub.calls.filter((call) => call.command === 'undo')).toEqual([
        { command: 'undo', args: [TEST_REPO.path] },
      ]);
    });
  }

  it('a rebase continue that stops again at an edit step offers no Undo', async () => {
    stub.responses['rebase_continue'] = COMPLETED;
    stub.responses['get_repo_state'] = {
      ...CLEAN_REPO_STATE,
      state: 'rebasing',
      rebase_step: 2,
      rebase_total: 3,
    };
    await TestBed.inject(SequencerOps).rebaseContinue(state);

    expect(last()?.action).toBeUndefined();
  });

  it('merge continue: the "Merge committed." toast offers Undo', async () => {
    stub.responses['merge_continue'] = COMPLETED;
    await TestBed.inject(MergeOps).continueMerge(state);

    expect(last()?.message).toBe('Merge committed.');
    expect(last()?.action?.label).toBe('Undo');
  });

  it('an abort offers no Undo', async () => {
    stub.responses['rebase_abort'] = COMPLETED;
    await TestBed.inject(SequencerOps).rebaseAbort(state);

    expect(last()?.message).toBe('Rebase aborted.');
    expect(last()?.action).toBeUndefined();
  });
});
