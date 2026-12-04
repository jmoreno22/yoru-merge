// @vitest-environment jsdom
import { provideZonelessChangeDetection } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { beforeEach, describe, expect, it } from 'vitest';
import { provideTestIcons } from '../../../testing/icons';
import {
  COMMIT_SHA,
  gitResponses,
  TEST_REPO,
  workingChanges,
} from '../../../testing/repo-fixtures';
import { createTauriGitStub, type TauriGitStub } from '../../../testing/tauri-git-stub';
import { CurrentRepoService } from '../../core/services/current-repo.service';
import { TauriGitService } from '../../core/services/tauri-git.service';
import { ToastService } from '../../core/services/toast.service';
import { DialogsService } from '../dialogs/dialogs.service';
import { CommitActions } from './commit-actions.service';

const MiB = 1_048_576;

/** A rejection the spec has already "handled", so only the code under test sees it. */
function failing(message: string): Promise<never> {
  const failure = Promise.reject(new Error(message));
  failure.catch(() => undefined);
  return failure;
}

function flush(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

function setup(preview: unknown | Promise<unknown>): {
  actions: CommitActions;
  dialogs: DialogsService;
  stub: TauriGitStub;
} {
  const stub = createTauriGitStub(
    gitResponses({
      preview_discard: preview,
      reset_to_commit: { kind: 'reset', mode: 'hard' },
    }),
  );
  TestBed.configureTestingModule({
    providers: [
      provideZonelessChangeDetection(),
      ...provideTestIcons(),
      { provide: TauriGitService, useValue: stub.service },
    ],
  });
  const repo = TestBed.inject(CurrentRepoService);
  repo.repo.set(TEST_REPO);
  repo.changes.set(workingChanges());
  return {
    actions: TestBed.inject(CommitActions),
    dialogs: TestBed.inject(DialogsService),
    stub,
  };
}

describe('CommitActions hard reset recoverability', () => {
  beforeEach(() => {
    TestBed.resetTestingModule();
  });

  it('previews the tracked changes before it asks, then keeps the double confirm', async () => {
    const { actions, dialogs, stub } = setup({ not_recoverable: [] });

    const done = actions.reset(COMMIT_SHA, 'hard');
    await flush();

    expect(stub.calls[0]).toEqual({
      command: 'preview_discard',
      args: [TEST_REPO.path, { kind: 'tracked_changes' }],
    });
    const request = dialogs.confirmRequest();
    expect(request?.body).toContain('kept in Stashes → Recent discards for 7 days');
    expect(request?.body).not.toContain('thrown away');
    expect(request?.doubleConfirm).toBe(true);
    expect(request?.tone).toBe('danger');
    expect(stub.calls.map((call) => call.command)).not.toContain('reset_to_commit');

    dialogs.settleConfirm(false);
    await done;
  });

  it('names the files that are not recoverable in the body', async () => {
    const { actions, dialogs } = setup({
      not_recoverable: [
        { path: 'assets/video.mp4', size: 70 * MiB, reason: 'file_too_large' },
      ],
    });

    const done = actions.reset(COMMIT_SHA, 'hard');
    await flush();

    expect(dialogs.confirmRequest()?.body).toContain('assets/video.mp4');
    dialogs.settleConfirm(false);
    await done;
  });

  it('on a preview error shows no prompt, resets nothing and toasts the message', async () => {
    const { actions, dialogs, stub } = setup(failing('git exploded'));

    const done = actions.reset(COMMIT_SHA, 'hard');
    await flush();

    const prompted = dialogs.confirmRequest() !== null;
    dialogs.settleConfirm(false);
    await done;

    expect(prompted).toBe(false);
    expect(stub.calls.map((call) => call.command)).not.toContain('reset_to_commit');
    const toast = TestBed.inject(ToastService)
      .toasts()
      .find((t) => t.level === 'error');
    expect(toast?.message).toContain('git exploded');
  });
});
