// @vitest-environment jsdom
import { provideZonelessChangeDetection } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { provideTestIcons } from '../../../testing/icons';
import {
  gitResponses,
  TEST_REPO,
  workingChanges,
} from '../../../testing/repo-fixtures';
import {
  installResizeObserver,
  type ResizeObserverStub,
} from '../../../testing/resize-observer';
import { createTauriGitStub, type TauriGitStub } from '../../../testing/tauri-git-stub';
import {
  installWebAnimations,
  type WebAnimationsStub,
} from '../../../testing/web-animations';
import type { BranchList, RemoteInfo } from '../../core/models';
import { CurrentRepoService } from '../../core/services/current-repo.service';
import { TauriGitService } from '../../core/services/tauri-git.service';
import { ToastService } from '../../core/services/toast.service';
import { CommitComposer } from './commit-composer';

function flushAsync(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

const REMOTES: RemoteInfo[] = [
  { name: 'origin', fetch_url: 'https://example.com/a.git', push_url: '' },
];

const BRANCHES: BranchList = {
  local: [
    {
      name: 'main',
      sha: 'a'.repeat(40),
      is_remote: false,
      upstream: 'origin/main',
      ahead: 0,
      behind: 0,
    },
  ],
  remote: [],
  current: 'main',
};

interface Bench {
  readonly host: HTMLElement;
  readonly stub: TauriGitStub;
  readonly toasts: ToastService;
  settle(): Promise<void>;
}

async function render(withRemote: boolean): Promise<Bench> {
  const stub = createTauriGitStub(
    gitResponses({
      create_commit: 'ab12cd34',
      get_head_commit_message: 'feat: previous',
      undo: { kind: 'done', label: 'Commit "feat: land"' },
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
  if (withRemote) {
    // The commit triggers a full refresh, which would overwrite state set by hand.
    stub.responses['list_remotes'] = REMOTES;
    stub.responses['list_branches'] = BRANCHES;
    repo.remotes.set(REMOTES);
    repo.branches.set(BRANCHES);
  }

  const fixture = TestBed.createComponent(CommitComposer);
  fixture.detectChanges();
  const settle = async (): Promise<void> => {
    await flushAsync();
    TestBed.tick();
    await flushAsync();
    TestBed.tick();
  };
  await settle();
  return {
    host: fixture.nativeElement,
    stub,
    toasts: TestBed.inject(ToastService),
    settle,
  };
}

function typeSubject(host: HTMLElement, value: string): void {
  const input = host.querySelector<HTMLInputElement>('[aria-label="Commit subject"]');
  if (!input) throw new Error('No subject field.');
  input.value = value;
  input.dispatchEvent(new Event('input', { bubbles: true }));
}

/** The primary button reads "Amend" while the amend switch is on. */
function click(host: HTMLElement, label: 'Commit' | 'Amend' | 'Amend switch'): void {
  const button =
    label === 'Amend switch'
      ? host.querySelector<HTMLElement>('yoru-switch button[role="switch"]')
      : [...host.querySelectorAll<HTMLElement>('yoru-button button')].find(
          (candidate) => candidate.textContent?.trim() === label,
        );
  if (!button) throw new Error(`No ${label} control.`);
  button.click();
}

describe('commit success toast', () => {
  let observer: ResizeObserverStub;
  let animations: WebAnimationsStub;
  beforeEach(() => {
    observer = installResizeObserver();
    animations = installWebAnimations();
  });
  afterEach(() => {
    observer.restore();
    animations.restore();
  });

  it('offers Undo and not Push after a commit, even with an upstream', async () => {
    const bench = await render(true);
    typeSubject(bench.host, 'land');
    await bench.settle();

    click(bench.host, 'Commit');
    await bench.settle();

    const toast = bench.toasts.toasts().find((t) => t.message.startsWith('Committed'));
    expect(toast?.message).toBe('Committed ab12cd3');
    expect(toast?.action?.label).toBe('Undo');
  });

  it('offers Undo after a commit with no remote configured', async () => {
    const bench = await render(false);
    typeSubject(bench.host, 'land');
    await bench.settle();

    click(bench.host, 'Commit');
    await bench.settle();

    const toast = bench.toasts.toasts().find((t) => t.message.startsWith('Committed'));
    expect(toast?.message).toBe('Committed ab12cd3');
    expect(toast?.action?.label).toBe('Undo');
  });

  it('offers Undo after an amend', async () => {
    const bench = await render(true);
    click(bench.host, 'Amend switch');
    await bench.settle();

    click(bench.host, 'Amend');
    await bench.settle();

    expect(bench.stub.calls.map((call) => call.command)).toContain('create_commit');
    const toast = bench.toasts.toasts().find((t) => t.message.startsWith('Committed'));
    expect(toast?.message).toBe('Committed ab12cd3');
    expect(toast?.action?.label).toBe('Undo');
  });

  it('runs the undo command when the toast action is taken', async () => {
    const bench = await render(true);
    typeSubject(bench.host, 'land');
    await bench.settle();
    click(bench.host, 'Commit');
    await bench.settle();

    const toast = bench.toasts.toasts().find((t) => t.message.startsWith('Committed'));
    await toast?.action?.run();
    await bench.settle();

    expect(bench.stub.calls.filter((call) => call.command === 'undo')).toEqual([
      { command: 'undo', args: [TEST_REPO.path] },
    ]);
    expect(bench.stub.calls.map((call) => call.command)).not.toContain('push');
  });

  it('undoes the tab that made the commit, even after another tab is activated', async () => {
    const bench = await render(false);
    const repo = TestBed.inject(CurrentRepoService);
    const openTab = async (path: string): Promise<void> => {
      bench.stub.responses['open_repo'] = { ...TEST_REPO, path };
      await repo.openRepo(path);
      await bench.settle();
    };
    await openTab('/work/a');
    repo.changes.set(workingChanges());
    typeSubject(bench.host, 'land');
    await bench.settle();
    click(bench.host, 'Commit');
    await bench.settle();

    await openTab('/work/b');
    const toast = bench.toasts.toasts().find((t) => t.message.startsWith('Committed'));
    await toast?.action?.run();
    await bench.settle();

    expect(bench.stub.calls.filter((call) => call.command === 'undo')).toEqual([
      { command: 'undo', args: ['/work/a'] },
    ]);
  });
});
