// @vitest-environment jsdom
import { provideZonelessChangeDetection } from '@angular/core';
import { type ComponentFixture, TestBed } from '@angular/core/testing';
import { beforeEach, describe, expect, it } from 'vitest';
import { provideTestIcons } from '../../../testing/icons';
import { gitResponses, TEST_REPO } from '../../../testing/repo-fixtures';
import { createTauriGitStub, type TauriGitStub } from '../../../testing/tauri-git-stub';
import type { DiscardPreview } from '../../core/models';
import { CurrentRepoService } from '../../core/services/current-repo.service';
import { TauriGitService } from '../../core/services/tauri-git.service';
import { ToastService } from '../../core/services/toast.service';
import { DiscardConfirmModal } from './discard-confirm-modal';

const FILES = ['src/a.ts', 'notes.txt', 'assets/video.mp4'];
const MiB = 1_048_576;
const KEPT_COPY = 'A copy is kept in Stashes → Recent discards for 7 days.';

const CLEAN: DiscardPreview = { not_recoverable: [] };

/** A rejection the spec has already "handled", so only the code under test sees it. */
function failing(message: string): Promise<never> {
  const failure = Promise.reject(new Error(message));
  failure.catch(() => undefined);
  return failure;
}

function flush(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

interface Bench {
  readonly fixture: ComponentFixture<DiscardConfirmModal>;
  readonly stub: TauriGitStub;
  readonly confirmed: number[];
  readonly cancelled: number[];
  settle(): Promise<void>;
}

function render(preview: unknown | Promise<unknown>): Bench {
  const stub = createTauriGitStub(gitResponses({ preview_discard: preview }));
  TestBed.configureTestingModule({
    providers: [
      provideZonelessChangeDetection(),
      ...provideTestIcons(),
      { provide: TauriGitService, useValue: stub.service },
    ],
  });
  TestBed.inject(CurrentRepoService).repo.set(TEST_REPO);

  const fixture = TestBed.createComponent(DiscardConfirmModal);
  const confirmed: number[] = [];
  const cancelled: number[] = [];
  fixture.componentInstance.confirm.subscribe(() => confirmed.push(1));
  fixture.componentInstance.cancel.subscribe(() => cancelled.push(1));
  fixture.componentRef.setInput('files', FILES);
  fixture.componentRef.setInput('untracked', new Set(['notes.txt']));
  fixture.componentRef.setInput('open', true);

  const settle = async (): Promise<void> => {
    fixture.detectChanges();
    await flush();
    fixture.detectChanges();
    await flush();
    fixture.detectChanges();
  };
  return { fixture, stub, confirmed, cancelled, settle };
}

function host(bench: Bench): HTMLElement {
  return bench.fixture.nativeElement;
}

function confirmButton(bench: Bench): HTMLButtonElement {
  const button = host(bench).querySelector<HTMLButtonElement>(
    '[data-testid="discard-confirm"] button',
  );
  if (!button) throw new Error('No confirm button.');
  return button;
}

function notRecoverableRows(bench: Bench): string[] {
  return [...host(bench).querySelectorAll('[data-testid="not-recoverable-row"]')].map(
    (row) => row.textContent?.replace(/\s+/g, ' ').trim() ?? '',
  );
}

describe('DiscardConfirmModal recoverability', () => {
  beforeEach(() => {
    TestBed.resetTestingModule();
  });

  it('asks preview_discard first, for exactly the files being discarded', async () => {
    const bench = render(CLEAN);
    await bench.settle();

    expect(bench.stub.calls[0]).toEqual({
      command: 'preview_discard',
      args: [TEST_REPO.path, { kind: 'files', files: FILES }],
    });
  });

  it('default: says a copy is kept for 7 days and lists nothing as not recoverable', async () => {
    const bench = render(CLEAN);
    await bench.settle();

    expect(host(bench).textContent).toContain(KEPT_COPY);
    expect(host(bench).querySelector('[data-testid="not-recoverable"]')).toBeNull();
    expect(confirmButton(bench).disabled).toBe(false);
  });

  it('says the 7-day sentence once, for a mixed and an untracked-only discard', async () => {
    const mixed = render(CLEAN);
    await mixed.settle();
    expect(host(mixed).textContent?.match(/copy is kept/gi)).toHaveLength(1);

    TestBed.resetTestingModule();
    const untrackedOnly = render(CLEAN);
    untrackedOnly.fixture.componentRef.setInput('files', ['notes.txt']);
    await untrackedOnly.settle();
    expect(host(untrackedOnly).textContent?.match(/copy is kept/gi)).toHaveLength(1);
  });

  it('not recoverable: one row per file with its size and the reason in words', async () => {
    const bench = render({
      not_recoverable: [
        { path: 'assets/video.mp4', size: 70 * MiB, reason: 'file_too_large' },
        { path: 'dist/bundle.js', size: 40 * MiB, reason: 'discard_too_large' },
        { path: 'bad\\name.txt', size: 2 * MiB, reason: 'unsupported_name' },
        { path: 'link-to-dir', size: 1 * MiB, reason: 'not_regular_file' },
      ],
    } satisfies DiscardPreview);
    await bench.settle();

    const section = host(bench).querySelector('[data-testid="not-recoverable"]');
    expect(section?.textContent).toContain('Not recoverable');

    const rows = notRecoverableRows(bench);
    expect(rows).toHaveLength(4);
    expect(rows[0]).toContain('assets/video.mp4');
    expect(rows[0]).toContain('70 MB');
    expect(rows[0]).toContain('over 50 MB');
    expect(rows[1]).toContain('dist/bundle.js');
    expect(rows[1]).toContain('40 MB');
    expect(rows[1]).toContain('over the 500 MB total');
    expect(rows[2]).toContain('2 MB');
    expect(rows[2]).toContain('unsupported name');
    expect(rows[3]).toContain('1 MB');
    expect(rows[3]).toContain('not a regular file');
  });

  it('loading: the confirm button is disabled with a spinner until the preview lands', async () => {
    let release!: (preview: DiscardPreview) => void;
    const bench = render(
      new Promise<DiscardPreview>((resolve) => {
        release = resolve;
      }),
    );
    await bench.settle();

    expect(confirmButton(bench).disabled).toBe(true);
    expect(confirmButton(bench).querySelector('yoru-spinner')).not.toBeNull();
    confirmButton(bench).click();
    expect(bench.confirmed).toHaveLength(0);

    release(CLEAN);
    await bench.settle();

    expect(confirmButton(bench).disabled).toBe(false);
    expect(confirmButton(bench).querySelector('yoru-spinner')).toBeNull();
  });

  it('error: closes the prompt, discards nothing and toasts the message', async () => {
    const bench = render(failing('git exploded'));
    await bench.settle();

    expect(bench.cancelled).toHaveLength(1);
    expect(bench.confirmed).toHaveLength(0);
    expect(bench.stub.calls.map((call) => call.command)).not.toContain(
      'discard_changes',
    );
    const toast = TestBed.inject(ToastService)
      .toasts()
      .find((t) => t.level === 'error');
    expect(toast?.message).toContain('git exploded');
  });

  it('keeps the danger tone on the title and the confirm button', async () => {
    const bench = render(CLEAN);
    await bench.settle();

    expect(host(bench).querySelector('h2')?.className).toContain(
      'text-git-deleted-ink',
    );
    expect(confirmButton(bench).className).toContain('border-git-deleted');
  });
});
