import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { DiscardTarget } from '../models';
import { TauriGitService } from './tauri-git.service';

const tauri = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: tauri.invoke,
  Channel: class {},
}));

const PATH = 'C:/work/demo';
const ID = '20261204T101530Z-01';
const TARGET: DiscardTarget = {
  kind: 'files',
  files: ['assets/video.mp4', 'src/a.ts'],
};

describe('TauriGitService undo commands', () => {
  let git: TauriGitService;

  beforeEach(() => {
    tauri.invoke.mockReset();
    tauri.invoke.mockResolvedValue(undefined);
    git = new TauriGitService();
  });

  const cases: [string, string, () => Promise<unknown>, Record<string, unknown>][] = [
    ['undo', 'undo', () => git.undo(PATH), { path: PATH }],
    ['redo', 'redo', () => git.redo(PATH), { path: PATH }],
    ['undoSummary', 'undo_summary', () => git.undoSummary(PATH), { path: PATH }],
    [
      'previewDiscard',
      'preview_discard',
      () => git.previewDiscard(PATH, TARGET),
      { path: PATH, target: TARGET },
    ],
    [
      'listSavedDiscards',
      'list_saved_discards',
      () => git.listSavedDiscards(PATH),
      { path: PATH },
    ],
    [
      'savedDiscardDiff',
      'saved_discard_diff',
      () => git.savedDiscardDiff(PATH, ID),
      { path: PATH, id: ID },
    ],
    [
      'restoreSavedDiscard',
      'restore_saved_discard',
      () => git.restoreSavedDiscard(PATH, ID),
      { path: PATH, id: ID },
    ],
    [
      'deleteSavedDiscard',
      'delete_saved_discard',
      () => git.deleteSavedDiscard(PATH, ID),
      { path: PATH, id: ID },
    ],
  ];

  it.each(cases)(
    '%s invokes %s with its arguments',
    async (_name, command, call, args) => {
      await call();

      expect(tauri.invoke).toHaveBeenCalledExactlyOnceWith(command, args);
    },
  );

  it('hands the command result back untouched', async () => {
    const outcome = { kind: 'done', label: 'Commit "Fix the parser"' };
    tauri.invoke.mockResolvedValue(outcome);

    await expect(git.undo(PATH)).resolves.toBe(outcome);
  });
});
