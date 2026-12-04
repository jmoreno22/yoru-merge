// @vitest-environment jsdom
import { provideZonelessChangeDetection } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { beforeEach, describe, expect, it } from 'vitest';
import { gitResponses, TEST_REPO } from '../../../../testing/repo-fixtures';
import { createTauriGitStub } from '../../../../testing/tauri-git-stub';
import { CurrentRepoService } from '../current-repo.service';
import { TauriGitService } from '../tauri-git.service';
import { ToastService } from '../toast.service';

const COPY_FAILED = "Nothing discarded: couldn't keep a copy of src/a.ts (disk full).";

// The backend names the file and the reason; the UI must show that text as
// it arrives, not behind a generic "<action> failed:" prefix.
const CASES = [
  {
    name: 'discard',
    command: 'discard_changes',
    answer: () => Promise.reject(COPY_FAILED),
    run: (repo: CurrentRepoService) => repo.discardChanges(['src/a.ts']),
  },
  {
    name: 'hard reset',
    command: 'reset_to_commit',
    answer: () => ({ kind: 'error', message: COPY_FAILED }),
    run: (repo: CurrentRepoService) => repo.resetToCommitAction('abc1234', 'hard'),
  },
  {
    name: 'forced checkout',
    command: 'checkout_branch',
    answer: () => ({ kind: 'error', message: COPY_FAILED }),
    run: (repo: CurrentRepoService) => repo.checkoutBranchAction('main', false, true),
  },
] as const;

describe('copy failed', () => {
  beforeEach(() => {
    TestBed.resetTestingModule();
  });

  for (const scenario of CASES) {
    it(`${scenario.name}: toasts the copy-failed text as an error`, async () => {
      const stub = createTauriGitStub(
        gitResponses({ [scenario.command]: scenario.answer() }),
      );
      TestBed.configureTestingModule({
        providers: [
          provideZonelessChangeDetection(),
          { provide: TauriGitService, useValue: stub.service },
        ],
      });
      const repo = TestBed.inject(CurrentRepoService);
      repo.repo.set(TEST_REPO);

      await scenario.run(repo);

      const errors = TestBed.inject(ToastService)
        .toasts()
        .filter((t) => t.level === 'error');
      expect(errors.map((t) => t.message)).toEqual([COPY_FAILED]);
    });
  }
});
