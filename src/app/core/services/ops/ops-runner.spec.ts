// @vitest-environment jsdom
import { provideZonelessChangeDetection } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createTauriGitStub } from '../../../../testing/tauri-git-stub';
import { TauriGitService } from '../tauri-git.service';
import { ToastService } from '../toast.service';
import { OpsRunner } from './ops-runner';

describe('OpsRunner undoable result toast', () => {
  let runner: OpsRunner;
  let toast: ToastService;

  beforeEach(() => {
    vi.useFakeTimers();
    TestBed.configureTestingModule({
      providers: [
        provideZonelessChangeDetection(),
        { provide: TauriGitService, useValue: createTauriGitStub().service },
      ],
    });
    runner = TestBed.inject(OpsRunner);
    toast = TestBed.inject(ToastService);
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it('AC-18: an undoable success toast names the operation and offers Undo', async () => {
    const undo = vi.fn();
    await runner.run(async () => 'ok', 'fallback', {
      success: 'Commit "Fix the parser"',
      undo,
    });

    const [shown] = toast.toasts();
    expect(toast.toasts()).toHaveLength(1);
    expect(shown?.level).toBe('success');
    expect(shown?.message).toBe('Commit "Fix the parser"');
    expect(shown?.action?.label).toBe('Undo');

    await shown?.action?.run();
    expect(undo).toHaveBeenCalledOnce();
  });

  it('AC-18: the Undo toast stays for 10 s and is gone at 10 s', async () => {
    await runner.run(async () => 'ok', 'fallback', {
      success: 'Created branch feature/x',
      undo: vi.fn(),
    });

    vi.advanceTimersByTime(9999);
    expect(toast.toasts()).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(toast.toasts()).toHaveLength(0);
  });

  it('AC-18: a newer undoable result toast replaces the one still showing', async () => {
    await runner.run(async () => 'ok', 'fallback', {
      success: 'Created branch feature/x',
      undo: vi.fn(),
    });
    await runner.run(async () => 'ok', 'fallback', {
      success: 'Deleted tag v1',
      undo: vi.fn(),
    });

    expect(toast.toasts().map((t) => t.message)).toEqual(['Deleted tag v1']);
  });

  it('a success without undo keeps the plain toast: no Undo action', async () => {
    await runner.run(async () => 'ok', 'fallback', { success: 'Fetched' });

    const [shown] = toast.toasts();
    expect(shown?.message).toBe('Fetched');
    expect(shown?.action).toBeUndefined();
  });

  it('a failed operation raises the error toast and no Undo', async () => {
    const result = await runner.run(
      async () => {
        throw new Error('boom');
      },
      'fallback',
      { success: 'Created branch feature/x', failure: 'Create failed', undo: vi.fn() },
    );

    expect(result).toBe('fallback');
    expect(toast.toasts().map((t) => t.level)).toEqual(['error']);
    expect(toast.toasts().some((t) => t.action?.label === 'Undo')).toBe(false);
  });
});
