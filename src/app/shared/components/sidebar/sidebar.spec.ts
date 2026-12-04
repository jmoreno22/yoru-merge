// @vitest-environment jsdom
import { CdkVirtualScrollViewport } from '@angular/cdk/scrolling';
import { provideZonelessChangeDetection } from '@angular/core';
import { type ComponentFixture, TestBed } from '@angular/core/testing';
import { By } from '@angular/platform-browser';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { provideTestIcons } from '../../../../testing/icons';
import { gitResponses, TEST_REPO } from '../../../../testing/repo-fixtures';
import { installResizeObserver } from '../../../../testing/resize-observer';
import {
  createTauriGitStub,
  type TauriGitStub,
} from '../../../../testing/tauri-git-stub';
import { sizeVirtualViewport } from '../../../../testing/virtual-scroll';
import type { SavedDiscardInfo } from '../../../core/models';
import { AppearanceService } from '../../../core/services/appearance.service';
import { CurrentRepoService } from '../../../core/services/current-repo.service';
import { PreferencesService } from '../../../core/services/preferences.service';
import { TauriGitService } from '../../../core/services/tauri-git.service';
import { DialogsService } from '../../../features/dialogs/dialogs.service';
import { ContextMenuService } from '../../ui';
import { RefsActions } from './refs-actions.service';
import { Sidebar } from './sidebar';

const HOUR = 3_600_000;

function ago(ms: number): string {
  return new Date(Date.now() - ms).toISOString();
}

function discard(
  id: string,
  createdAt: string,
  overrides: Partial<SavedDiscardInfo> = {},
): SavedDiscardInfo {
  return {
    id,
    created_at: createdAt,
    operation: 'discard_all',
    file_count: 3,
    ...overrides,
  };
}

const NEWEST = discard('disc-new', ago(2 * HOUR), { file_count: 3 });
const OLDEST = discard('disc-old', ago(30 * HOUR), {
  file_count: 1,
  operation: 'hard_reset',
});
const LISTING = [OLDEST, NEWEST];

interface Bench {
  readonly fixture: ComponentFixture<Sidebar>;
  readonly host: HTMLElement;
  readonly git: TauriGitStub;
  readonly repo: CurrentRepoService;
  settle(): Promise<void>;
}

async function render(listing: SavedDiscardInfo[] | 'error'): Promise<Bench> {
  const git = createTauriGitStub(
    gitResponses({
      restore_saved_discard: { kind: 'done', label: 'Restored 3 files' },
      delete_saved_discard: undefined,
    }),
  );
  // An unanswered command rejects in the stub, which is how a read error is played.
  if (listing !== 'error') git.responses['list_saved_discards'] = listing;

  TestBed.configureTestingModule({
    providers: [
      provideZonelessChangeDetection(),
      ...provideTestIcons(),
      { provide: TauriGitService, useValue: git.service },
    ],
  });
  TestBed.inject(PreferencesService).setSidebarSectionCollapsed('stashes', false);

  const repo = TestBed.inject(CurrentRepoService);
  repo.repo.set(TEST_REPO);
  repo.stashes.set([
    {
      index: 0,
      message: 'WIP on main: abc1234 subject',
      sha: 'c'.repeat(40),
      date: '2026-12-01',
    },
  ]);

  const fixture = TestBed.createComponent(Sidebar);
  fixture.detectChanges();

  const settle = async (): Promise<void> => {
    await new Promise((resolve) => setTimeout(resolve, 32));
    TestBed.tick();
    await new Promise((resolve) => setTimeout(resolve, 0));
    TestBed.tick();
  };

  const viewport = fixture.debugElement.query(By.directive(CdkVirtualScrollViewport))
    .componentInstance as CdkVirtualScrollViewport;
  sizeVirtualViewport(viewport, 20 * TestBed.inject(AppearanceService).refRowHeight());
  await settle();

  return { fixture, host: fixture.nativeElement, git, repo, settle };
}

function rowIds(host: HTMLElement): string[] {
  return [...host.querySelectorAll<HTMLElement>('[data-node-id]')].map(
    (row) => row.dataset['nodeId'] ?? '',
  );
}

function row(host: HTMLElement, id: string): HTMLElement {
  const found = host.querySelector<HTMLElement>(`[data-node-id="${id}"]`);
  if (!found) throw new Error(`No row ${id}.`);
  return found;
}

function text(element: Element): string {
  return element.textContent?.replace(/\s+/g, ' ').trim() ?? '';
}

function dispatch(element: Element, type: string): void {
  element.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true }));
}

function menuButtons(): HTMLElement[] {
  return [
    ...(document.body
      .querySelector('yoru-context-menu')
      ?.querySelectorAll<HTMLElement>('button') ?? []),
  ];
}

function menuLabels(): string[] {
  return menuButtons().map(text);
}

async function pick(bench: Bench, label: string): Promise<void> {
  dispatch(row(bench.host, 'saved-discard:disc-new'), 'contextmenu');
  await bench.settle();
  const button = menuButtons().find((candidate) => text(candidate) === label);
  if (!button) throw new Error(`No menu item ${label}.`);
  button.click();
  await bench.settle();
}

function commands(git: TauriGitStub, ...names: string[]): [string, unknown[]][] {
  return git.calls
    .filter((call) => names.includes(call.command))
    .map((call) => [call.command, [...call.args]]);
}

describe('Recent discards group in the refs panel (SCR-07)', () => {
  let observer: ReturnType<typeof installResizeObserver>;

  beforeEach(() => {
    observer = installResizeObserver();
    Object.defineProperty(Element.prototype, 'scrollTo', {
      configurable: true,
      writable: true,
      value: () => undefined,
    });
  });

  afterEach(() => {
    TestBed.inject(ContextMenuService).close();
    TestBed.inject(DialogsService).settleConfirm(false);
    observer.restore();
  });

  it('default: loads with the panel and lists newest first below the stashes (AC-11)', async () => {
    const bench = await render(LISTING);

    expect(commands(bench.git, 'list_saved_discards')).toEqual([
      ['list_saved_discards', [TEST_REPO.path]],
    ]);
    const ids = rowIds(bench.host);
    expect(ids.slice(ids.indexOf('stash:0'))).toEqual([
      'stash:0',
      'group:saved-discards',
      'saved-discard:disc-new',
      'saved-discard:disc-old',
    ]);
    expect(text(row(bench.host, 'group:saved-discards'))).toContain('Recent discards');
  });

  it('default: a row reads count, operation word and relative date, with an icon and the exact date as tooltip', async () => {
    const bench = await render(LISTING);

    const newest = row(bench.host, 'saved-discard:disc-new');
    expect(text(newest)).toContain('3 files');
    expect(text(newest)).toContain('discard');
    expect(text(newest)).toContain('2 hours ago');
    expect(newest.querySelector('ng-icon svg')).not.toBeNull();
    expect(newest.title).not.toBe('');

    const oldest = row(bench.host, 'saved-discard:disc-old');
    expect(text(oldest)).toContain('1 file');
    expect(text(oldest)).not.toContain('1 files');
    expect(text(oldest)).toContain('hard reset');
    expect(text(oldest)).toContain('1 day ago');
  });

  it('empty: the group is hidden', async () => {
    const bench = await render([]);

    expect(rowIds(bench.host)).toContain('stash:0');
    expect(rowIds(bench.host)).not.toContain('group:saved-discards');
    expect(text(bench.host)).not.toContain('Recent discards');
  });

  it('error: one muted line says the list could not be read', async () => {
    const bench = await render('error');

    const note = row(bench.host, 'note:saved-discards-error');
    expect(text(note)).toBe("Couldn't read saved discards");
    expect(note.innerHTML).toMatch(/app-text-(muted|faint)/);
    expect(rowIds(bench.host).filter((id) => id.startsWith('saved-discard:'))).toEqual(
      [],
    );
  });

  it('row menu: right-click offers Show diff, Restore and Delete now…', async () => {
    const bench = await render(LISTING);

    dispatch(row(bench.host, 'saved-discard:disc-new'), 'contextmenu');
    await bench.settle();

    expect(menuLabels()).toEqual(['Show diff', 'Restore', 'Delete now…']);
  });

  it('Show diff: the menu entry and a double-click both hand the id to the diff hook', async () => {
    const bench = await render(LISTING);
    const show = vi.spyOn(TestBed.inject(RefsActions), 'showSavedDiscard');

    await pick(bench, 'Show diff');
    dispatch(row(bench.host, 'saved-discard:disc-old'), 'dblclick');
    await bench.settle();

    expect(show.mock.calls).toEqual([['disc-new'], ['disc-old']]);
  });

  it('success: Restore goes through the facade with the id and file count, and the row disappears (AC-11)', async () => {
    const bench = await render(LISTING);
    const restore = vi.spyOn(bench.repo, 'restoreSavedDiscardAction');
    bench.git.responses['list_saved_discards'] = [OLDEST];

    await pick(bench, 'Restore');

    expect(restore).toHaveBeenCalledWith('disc-new', 3);
    expect(commands(bench.git, 'restore_saved_discard')).toEqual([
      ['restore_saved_discard', [TEST_REPO.path, 'disc-new']],
    ]);
    expect(rowIds(bench.host)).not.toContain('saved-discard:disc-new');
    expect(rowIds(bench.host)).toContain('saved-discard:disc-old');
  });

  it('success: Delete now… asks a danger confirmation, then deletes and the row disappears (AC-13)', async () => {
    const bench = await render(LISTING);
    const dialogs = TestBed.inject(DialogsService);
    bench.git.responses['list_saved_discards'] = [OLDEST];

    await pick(bench, 'Delete now…');

    const request = dialogs.confirmRequest();
    expect(request).toMatchObject({ tone: 'danger', confirmLabel: 'Delete now' });
    expect(`${request?.title} ${request?.body}`).toContain(
      "Delete this saved discard? Its 3 files are removed from disk and can't be restored.",
    );
    expect(commands(bench.git, 'delete_saved_discard')).toEqual([]);

    dialogs.settleConfirm(true);
    await bench.settle();

    expect(commands(bench.git, 'delete_saved_discard')).toEqual([
      ['delete_saved_discard', [TEST_REPO.path, 'disc-new']],
    ]);
    expect(rowIds(bench.host)).not.toContain('saved-discard:disc-new');
  });

  it('Delete now…: cancelling the confirmation deletes nothing and keeps the row', async () => {
    const bench = await render(LISTING);
    const dialogs = TestBed.inject(DialogsService);

    await pick(bench, 'Delete now…');
    dialogs.settleConfirm(false);
    await bench.settle();

    expect(commands(bench.git, 'delete_saved_discard')).toEqual([]);
    expect(rowIds(bench.host)).toContain('saved-discard:disc-new');
  });
});
