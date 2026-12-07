import { Injectable, inject } from '@angular/core';
import type { OperationKind, SavedDiscardInfo, UndoOutcome } from '../../models';
import { messageFromUnknown } from '../git-auth-error';
import { PreferencesService } from '../preferences.service';
import { TauriGitService } from '../tauri-git.service';
import { ToastService } from '../toast.service';
import type { RepoState } from '../workspace.store';
import { UNDOABLE_TOAST_KEY } from './ops-runner';
import {
  outcomeToNotice,
  type UndoNoticeAction,
  type UndoNoticeContext,
} from './undo-notice';

interface DeletedBoth {
  readonly label: string;
  readonly remoteRef: string;
}

/** Undo, redo and saved-discard commands, and the toast each outcome raises. */
@Injectable({ providedIn: 'root' })
export class UndoOps {
  private readonly git = inject(TauriGitService);
  private readonly toast = inject(ToastService);
  private readonly prefs = inject(PreferencesService);

  private revertHandler: ((sha: string) => Promise<void>) | undefined;
  private readonly deletedBoth = new WeakMap<RepoState, DeletedBoth>();
  private readonly discardReads = new WeakMap<RepoState, number>();

  /** CommitActions registers the existing revert confirm; core never imports features. */
  setRevertHandler(handler: (sha: string) => Promise<void>): void {
    this.revertHandler = handler;
  }

  /** In-memory only: the journal records the local delete, not the remote one. */
  noteDeletedBoth(state: RepoState, branch: string, remote: string): void {
    this.deletedBoth.set(state, {
      label: `Delete branch ${branch}`,
      remoteRef: `${remote}/${branch}`,
    });
  }

  undo(state: RepoState): Promise<void> {
    return this.run(state, { command: 'undo' }, (path) => this.git.undo(path));
  }

  redo(state: RepoState): Promise<void> {
    return this.run(state, { command: 'redo' }, (path) => this.git.redo(path));
  }

  async restore(state: RepoState, id: string, fileCount: number): Promise<void> {
    await this.run(state, { command: 'restore', fileCount }, (path) =>
      this.git.restoreSavedDiscard(path, id),
    );
    // Restoring a discard that is no longer on the stack emits no stack event.
    await this.loadSavedDiscards(state);
  }

  async deleteSavedDiscard(state: RepoState, id: string): Promise<boolean> {
    try {
      await this.git.deleteSavedDiscard(this.pathOf(state), id);
      await this.loadSavedDiscards(state);
      return true;
    } catch (error: unknown) {
      this.toast.error(
        `Could not delete the saved discard: ${messageFromUnknown(error)}`,
      );
      return false;
    }
  }

  /** Reads the tab's saved discards into it; overlapping reads keep the newest. */
  async loadSavedDiscards(state: RepoState): Promise<void> {
    if (!state.repo()) return;
    const read = (this.discardReads.get(state) ?? 0) + 1;
    this.discardReads.set(state, read);
    let discards: SavedDiscardInfo[];
    try {
      discards = await this.git.listSavedDiscards(this.pathOf(state));
    } catch {
      if (this.discardReads.get(state) === read) state.savedDiscardsFailed.set(true);
      return;
    }
    if (this.discardReads.get(state) !== read) return;
    state.savedDiscardsFailed.set(false);
    state.savedDiscards.set(discards);
  }

  private async run(
    state: RepoState,
    base: UndoNoticeContext,
    call: (path: string) => Promise<UndoOutcome>,
  ): Promise<void> {
    // Read before the call: the backend emits undo-stack-changed before it returns.
    const kind = state.undoKind();
    let outcome: UndoOutcome;
    try {
      outcome = await call(this.pathOf(state));
    } catch (error: unknown) {
      outcome = { kind: 'failed', message: messageFromUnknown(error) };
    }

    const context: UndoNoticeContext = {
      ...base,
      stashPop: base.command === 'undo' && kind === 'stash_pop',
      remoteStaysDeleted:
        base.command === 'undo'
          ? this.pendingRemoteNote(state, outcome, kind)
          : undefined,
    };
    const notice = outcomeToNotice(outcome, context);
    if (!notice) return;

    const action = notice.action;
    this.toast.show({
      kind: notice.level,
      message: notice.message,
      // A done undo, redo or restore moves the stack, so any older Undo offer is stale.
      ...(outcome.kind === 'done' && { key: UNDOABLE_TOAST_KEY }),
      action: action && {
        label: action.label,
        run: () => this.perform(action, state, () => this.run(state, base, call)),
      },
    });
  }

  /** Spends the delete-both note when the undone entry is that very delete. */
  private pendingRemoteNote(
    state: RepoState,
    outcome: UndoOutcome,
    kind: OperationKind | null,
  ): string | undefined {
    const note = this.deletedBoth.get(state);
    if (!note || outcome.kind !== 'done' || outcome.label !== note.label)
      return undefined;
    // An unknown kind (labels not read yet) falls back to the label match.
    if (kind !== null && kind !== 'branch_delete') return undefined;
    this.deletedBoth.delete(state);
    return note.remoteRef;
  }

  private async perform(
    action: UndoNoticeAction,
    state: RepoState,
    again: () => Promise<void>,
  ): Promise<void> {
    switch (action.kind) {
      case 'undo':
        return this.undo(state);
      case 'retry':
        return again();
      case 'open-reflog':
        this.prefs.setRailView('reflog');
        return;
      case 'open-stashes':
        this.prefs.setSidebarSectionCollapsed('stashes', false);
        return;
      case 'revert':
        if (action.sha) await this.revertHandler?.(action.sha);
        return;
    }
  }

  private pathOf(state: RepoState): string {
    return state.repo()?.path ?? state.path;
  }
}
