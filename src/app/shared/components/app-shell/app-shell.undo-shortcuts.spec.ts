// @vitest-environment jsdom
import { provideZonelessChangeDetection } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { provideTestIcons } from '../../../../testing/icons';
import { gitResponses, TEST_REPO } from '../../../../testing/repo-fixtures';
import {
  createTauriGitStub,
  type TauriGitStub,
} from '../../../../testing/tauri-git-stub';
import { AppearanceService } from '../../../core/services/appearance.service';
import { CurrentRepoService } from '../../../core/services/current-repo.service';
import { TauriGitService } from '../../../core/services/tauri-git.service';
import { DialogHost } from '../../../features/dialogs/dialog-host';
import { DialogsService } from '../../../features/dialogs/dialogs.service';
import { CommitComposer } from '../../../features/working-changes/commit-composer';
import { DiscardConfirmModal } from '../../../features/working-changes/discard-confirm-modal';
import { AppShell } from './app-shell';

/**
 * AC-19. The shell owns the global bindings, so it is the host: its template is
 * swapped for the dialog host plus the real commit composer, which keeps every
 * registration in the constructor and drops the Tauri-bound chrome.
 */
function press(
  target: Element,
  key: string,
  init: KeyboardEventInit = {},
): KeyboardEvent {
  const event = new KeyboardEvent('keydown', {
    key,
    ctrlKey: true,
    bubbles: true,
    cancelable: true,
    ...init,
  });
  target.dispatchEvent(event);
  return event;
}

describe('undo and redo shortcuts', () => {
  let stub: TauriGitStub;
  let repo: CurrentRepoService;
  let undo: ReturnType<typeof vi.spyOn>;
  let redo: ReturnType<typeof vi.spyOn>;
  let host: HTMLElement;

  beforeEach(() => {
    stub = createTauriGitStub(gitResponses());
    TestBed.configureTestingModule({
      providers: [
        provideZonelessChangeDetection(),
        ...provideTestIcons(),
        { provide: TauriGitService, useValue: stub.service },
      ],
    });
    TestBed.overrideComponent(AppShell, {
      set: {
        imports: [DialogHost, CommitComposer],
        template: '<app-dialog-host /><app-commit-composer />',
      },
    });

    repo = TestBed.inject(CurrentRepoService);
    repo.repo.set(TEST_REPO);
    undo = vi.spyOn(repo, 'undoAction').mockResolvedValue();
    redo = vi.spyOn(repo, 'redoAction').mockResolvedValue();

    const fixture = TestBed.createComponent(AppShell);
    fixture.detectChanges();
    TestBed.tick();
    host = fixture.nativeElement;
    document.body.append(host);
  });

  afterEach(() => {
    host.remove();
  });

  it('AC-18: Ctrl+Z and Ctrl+Y outside a text field undo and redo', () => {
    press(document.body, 'z');
    expect(undo).toHaveBeenCalledOnce();
    press(document.body, 'y');
    expect(redo).toHaveBeenCalledOnce();
  });

  it('AC-19: Ctrl+Z and Ctrl+Y in the commit message edit the text, not the repository', () => {
    const message = host.querySelector('textarea');
    if (!message) throw new Error('The commit composer has no message field.');
    message.focus();

    const z = press(message, 'z');
    const y = press(message, 'y');

    expect(undo).not.toHaveBeenCalled();
    expect(redo).not.toHaveBeenCalled();
    expect(stub.calls.some((c) => c.command === 'undo' || c.command === 'redo')).toBe(
      false,
    );
    // The field keeps its native undo only if the shell did not swallow the key.
    expect(z.defaultPrevented).toBe(false);
    expect(y.defaultPrevented).toBe(false);
  });

  it('AC-19: Ctrl+Z and Ctrl+Y do nothing while a dialog is open', () => {
    TestBed.inject(DialogsService).openAbout();
    TestBed.tick();

    press(document.body, 'z');
    press(document.body, 'y');

    expect(undo).not.toHaveBeenCalled();
    expect(redo).not.toHaveBeenCalled();
  });

  it('AC-19: Ctrl+Z and Ctrl+Y do nothing while the discard confirm is open', async () => {
    stub.responses['preview_discard'] = { not_recoverable: [] };
    const modal = TestBed.createComponent(DiscardConfirmModal);
    modal.componentRef.setInput('files', ['src/a.ts']);
    modal.componentRef.setInput('open', true);
    modal.detectChanges();
    TestBed.tick();
    await modal.whenStable();

    press(document.body, 'z');
    press(document.body, 'y');

    expect(undo).not.toHaveBeenCalled();
    expect(redo).not.toHaveBeenCalled();
  });

  it('AC-19: Ctrl+Shift+Z still toggles zen mode and is not an undo', () => {
    const zen = vi.spyOn(TestBed.inject(AppearanceService), 'toggleZen');

    press(document.body, 'Z', { shiftKey: true });

    expect(zen).toHaveBeenCalledOnce();
    expect(undo).not.toHaveBeenCalled();
  });
});
