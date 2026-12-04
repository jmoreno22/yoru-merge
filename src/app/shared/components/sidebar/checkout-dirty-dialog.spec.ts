// @vitest-environment jsdom
import { provideZonelessChangeDetection } from '@angular/core';
import { type ComponentFixture, TestBed } from '@angular/core/testing';
import { beforeEach, describe, expect, it } from 'vitest';
import { provideTestIcons } from '../../../../testing/icons';
import { gitResponses, TEST_REPO } from '../../../../testing/repo-fixtures';
import {
  createTauriGitStub,
  type TauriGitStub,
} from '../../../../testing/tauri-git-stub';
import type { DiscardPreview } from '../../../core/models';
import { CurrentRepoService } from '../../../core/services/current-repo.service';
import { TauriGitService } from '../../../core/services/tauri-git.service';
import { ToastService } from '../../../core/services/toast.service';
import { type CheckoutChoice, CheckoutDirtyDialog } from './checkout-dirty-dialog';

const FILES = ['src/a.ts', 'assets/video.mp4'];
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

interface Bench {
  readonly fixture: ComponentFixture<CheckoutDirtyDialog>;
  readonly stub: TauriGitStub;
  readonly choices: CheckoutChoice[];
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

  const fixture = TestBed.createComponent(CheckoutDirtyDialog);
  const choices: CheckoutChoice[] = [];
  fixture.componentInstance.chose.subscribe((choice) => choices.push(choice));
  fixture.componentRef.setInput('branch', 'feature/x');
  fixture.componentRef.setInput('files', FILES);

  const settle = async (): Promise<void> => {
    fixture.detectChanges();
    await flush();
    fixture.detectChanges();
    await flush();
    fixture.detectChanges();
  };
  return { fixture, stub, choices, settle };
}

function host(bench: Bench): HTMLElement {
  return bench.fixture.nativeElement;
}

function forceButton(bench: Bench): HTMLButtonElement {
  const button = host(bench).querySelector<HTMLButtonElement>(
    '[data-testid="checkout-force"] button',
  );
  if (!button) throw new Error('No force button.');
  return button;
}

describe('CheckoutDirtyDialog recoverability', () => {
  beforeEach(() => {
    TestBed.resetTestingModule();
  });

  it('asks preview_discard first, for the tracked changes', async () => {
    const bench = render({ not_recoverable: [] } satisfies DiscardPreview);
    await bench.settle();

    expect(bench.stub.calls[0]).toEqual({
      command: 'preview_discard',
      args: [TEST_REPO.path, { kind: 'tracked_changes' }],
    });
  });

  it('says forcing keeps a copy for 7 days instead of discarding for good', async () => {
    const bench = render({ not_recoverable: [] } satisfies DiscardPreview);
    await bench.settle();

    const text = host(bench).textContent ?? '';
    expect(text).toContain(
      'Forcing keeps a copy in Stashes → Recent discards for 7 days',
    );
    expect(text).not.toContain('for good');
  });

  it('lists the not recoverable files with size and reason', async () => {
    const bench = render({
      not_recoverable: [
        { path: 'assets/video.mp4', size: 70 * MiB, reason: 'file_too_large' },
        { path: 'dist/bundle.js', size: 40 * MiB, reason: 'discard_too_large' },
      ],
    } satisfies DiscardPreview);
    await bench.settle();

    const rows = [
      ...host(bench).querySelectorAll('[data-testid="not-recoverable-row"]'),
    ].map((row) => row.textContent?.replace(/\s+/g, ' ') ?? '');
    expect(rows).toHaveLength(2);
    expect(rows[0]).toContain('assets/video.mp4');
    expect(rows[0]).toContain('70 MB');
    expect(rows[0]).toContain('over 50 MB');
    expect(rows[1]).toContain('40 MB');
    expect(rows[1]).toContain('over the 500 MB total');
  });

  it('disables Force with a spinner while the preview loads', async () => {
    let release!: (preview: DiscardPreview) => void;
    const bench = render(
      new Promise<DiscardPreview>((resolve) => {
        release = resolve;
      }),
    );
    await bench.settle();

    expect(forceButton(bench).disabled).toBe(true);
    expect(forceButton(bench).querySelector('yoru-spinner')).not.toBeNull();
    forceButton(bench).click();
    expect(bench.choices).toEqual([]);

    release({ not_recoverable: [] });
    await bench.settle();
    expect(forceButton(bench).disabled).toBe(false);
  });

  it('on a preview error cancels the checkout and toasts the message', async () => {
    const bench = render(failing('git exploded'));
    await bench.settle();

    expect(bench.choices).toEqual(['cancel']);
    const toast = TestBed.inject(ToastService)
      .toasts()
      .find((t) => t.level === 'error');
    expect(toast?.message).toContain('git exploded');
  });
});
