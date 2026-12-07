// @vitest-environment jsdom
import { provideZonelessChangeDetection } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { By } from '@angular/platform-browser';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { provideTestIcons } from '../../../testing/icons';
import { gitResponses, TEST_REPO, textDiff } from '../../../testing/repo-fixtures';
import {
  installResizeObserver,
  type ResizeObserverStub,
} from '../../../testing/resize-observer';
import { createTauriGitStub, type TauriGitStub } from '../../../testing/tauri-git-stub';
import {
  installWebAnimations,
  type WebAnimationsStub,
} from '../../../testing/web-animations';
import type { DiscardPreview, SavedDiscardInfo } from '../../core/models';
import { CurrentRepoService } from '../../core/services/current-repo.service';
import { TauriGitService } from '../../core/services/tauri-git.service';
import { ToastService } from '../../core/services/toast.service';
import { absoluteTime } from '../../core/utils/relative-time';
import { DialogsService } from '../dialogs/dialogs.service';
import { DiffView } from './diff-view';
import { DiffViewer } from './diff-viewer';

const ENTRY: SavedDiscardInfo = {
  id: '20261204T101530Z-01',
  created_at: '2026-12-04T10:15:30Z',
  operation: 'discard_all',
  file_count: 3,
};

function flushAsync(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

interface Bench {
  readonly host: HTMLElement;
  readonly stub: TauriGitStub;
  readonly repo: CurrentRepoService;
  readonly toasts: ToastService;
  settle(): Promise<void>;
}

async function renderSavedDiscard(): Promise<Bench> {
  const stub = createTauriGitStub(
    gitResponses({
      list_saved_discards: [ENTRY],
      restore_saved_discard: { kind: 'done', label: 'Restored 3 files' },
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
  repo.savedDiscards.set([ENTRY]);
  repo.diffText.set(textDiff('src/a.ts'));
  repo.diffSource.set({
    kind: 'savedDiscard',
    id: ENTRY.id,
    createdAt: ENTRY.created_at,
    fileCount: ENTRY.file_count,
  });

  const fixture = TestBed.createComponent(DiffViewer);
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
    repo,
    toasts: TestBed.inject(ToastService),
    settle,
  };
}

function restoreButton(host: HTMLElement): HTMLElement | null {
  return (
    [...host.querySelectorAll<HTMLElement>('yoru-button button')].find(
      (button) => button.textContent?.trim() === 'Restore',
    ) ?? null
  );
}

describe('DiffViewer with a saved discard', () => {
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

  it('heads the patch "Saved discard" with its date and a Restore button', async () => {
    const bench = await renderSavedDiscard();

    const chip = bench.host.querySelector('[data-testid="diff-source-chip"]');
    expect(chip?.textContent?.trim()).toBe('Saved discard');
    const label = bench.host.querySelector('[data-testid="diff-source-label"]');
    expect(label?.textContent).toContain(absoluteTime(ENTRY.created_at));
    expect(restoreButton(bench.host)).not.toBeNull();
  });

  it('offers no Restore for a commit patch', async () => {
    const bench = await renderSavedDiscard();
    bench.repo.diffSource.set({ kind: 'commit', sha: 'c'.repeat(40) });
    await bench.settle();

    expect(restoreButton(bench.host)).toBeNull();
  });

  it('restores the saved discard, reloads the list and closes the view', async () => {
    const bench = await renderSavedDiscard();
    bench.stub.responses['list_saved_discards'] = [];

    restoreButton(bench.host)?.click();
    await bench.settle();

    expect(bench.stub.calls).toContainEqual({
      command: 'restore_saved_discard',
      args: [TEST_REPO.path, ENTRY.id],
    });
    expect(bench.toasts.toasts().map((toast) => toast.message)).toContain(
      'Restored 3 files',
    );
    expect(bench.repo.savedDiscards()).toEqual([]);
    expect(bench.repo.diffSource()).toEqual({ kind: 'none' });
    expect(bench.repo.diffText()).toBe('');
  });

  it('keeps the view open when the restore fails, so the patch can be read again', async () => {
    const bench = await renderSavedDiscard();
    bench.stub.responses['restore_saved_discard'] = {
      kind: 'failed',
      message: 'index.lock exists',
    };

    restoreButton(bench.host)?.click();
    await bench.settle();

    expect(bench.toasts.toasts().map((toast) => toast.level)).toContain('error');
    expect(bench.repo.diffSource().kind).toBe('savedDiscard');
    expect(restoreButton(bench.host)).not.toBeNull();
  });
});

const WORKING_FILE = 'src/a.ts';
const MiB = 1_048_576;

async function renderWorkingFile(preview: DiscardPreview): Promise<{
  readonly stub: TauriGitStub;
  readonly view: DiffView;
  readonly dialogs: DialogsService;
  settle(): Promise<void>;
}> {
  const stub = createTauriGitStub(gitResponses({ preview_discard: preview }));
  TestBed.configureTestingModule({
    providers: [
      provideZonelessChangeDetection(),
      ...provideTestIcons(),
      { provide: TauriGitService, useValue: stub.service },
    ],
  });
  const repo = TestBed.inject(CurrentRepoService);
  repo.repo.set(TEST_REPO);
  repo.diffText.set(textDiff(WORKING_FILE));
  repo.diffSource.set({ kind: 'workingFile', file: WORKING_FILE, staged: false });

  const fixture = TestBed.createComponent(DiffViewer);
  fixture.detectChanges();
  const settle = async (): Promise<void> => {
    await flushAsync();
    TestBed.tick();
    await flushAsync();
    TestBed.tick();
  };
  await settle();
  const found = fixture.debugElement.query(By.directive(DiffView));
  const view: DiffView | undefined = found?.componentInstance;
  if (!view) throw new Error('No diff view.');
  return { stub, view, dialogs: TestBed.inject(DialogsService), settle };
}

describe('DiffViewer hunk and lines discard prompt (AC-09)', () => {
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

  const action = {
    kind: 'discard',
    file: WORKING_FILE,
    hunkIndex: 0,
    fileDiff: textDiff(WORKING_FILE),
  } as const;

  it('previews the whole file and says the copy is kept in Recent discards', async () => {
    const bench = await renderWorkingFile({ not_recoverable: [] });

    bench.view.hunkAction.emit(action);
    await bench.settle();

    expect(bench.stub.calls).toContainEqual({
      command: 'preview_discard',
      args: [TEST_REPO.path, { kind: 'files', files: [WORKING_FILE] }],
    });
    const body = bench.dialogs.confirmRequest()?.body ?? '';
    expect(body).toContain('A copy is kept in Stashes → Recent discards for 7 days.');
    expect(body).not.toContain('cannot be undone');
  });

  it('names a file over 50 MB as not recoverable in a lines discard', async () => {
    const bench = await renderWorkingFile({
      not_recoverable: [
        { path: WORKING_FILE, size: 70 * MiB, reason: 'file_too_large' },
      ],
    });

    bench.view.lineAction.emit({ ...action, lines: [1] });
    await bench.settle();

    expect(bench.dialogs.confirmRequest()?.body).toContain(
      `Not recoverable: ${WORKING_FILE}.`,
    );
  });

  it('tells the backend how many lines a lines discard reverts, and none for a hunk', async () => {
    const bench = await renderWorkingFile({ not_recoverable: [] });
    const applied = () =>
      bench.stub.calls.filter((call) => call.command === 'apply_patch');

    bench.view.lineAction.emit({ ...action, lines: [1] });
    await bench.settle();
    bench.dialogs.settleConfirm(true);
    await bench.settle();
    bench.view.hunkAction.emit(action);
    await bench.settle();
    bench.dialogs.settleConfirm(true);
    await bench.settle();

    expect(applied().map((call) => call.args[4])).toEqual([1, null]);
  });
});
