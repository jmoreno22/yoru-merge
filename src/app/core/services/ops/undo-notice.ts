import type { Refusal, UndoOutcome } from '../../models';

export type UndoCommand = 'undo' | 'redo' | 'restore';

export type UndoNoticeActionKind =
  | 'undo'
  | 'open-reflog'
  | 'open-stashes'
  | 'revert'
  | 'retry';

export interface UndoNoticeAction {
  readonly kind: UndoNoticeActionKind;
  readonly label: string;
  /** Set only on `revert`: the one published commit to revert. */
  readonly sha?: string;
}

export interface UndoNotice {
  readonly level: 'success' | 'warning' | 'error';
  readonly message: string;
  readonly icon?: 'lucideTriangleAlert';
  readonly action?: UndoNoticeAction;
}

export interface UndoNoticeContext {
  readonly command: UndoCommand;
  /** Restore only: how many files the saved discard held. */
  readonly fileCount?: number;
  /** `files_changed` on an undo: a stash pop, not a discard. Defaults to a discard. */
  readonly stashPop?: boolean;
  /** Remote ref (`origin/x`) that an undone delete-both leaves deleted. */
  readonly remoteStaysDeleted?: string;
}

const REFLOG: UndoNoticeAction = { kind: 'open-reflog', label: 'Open Reflog' };
const MAX_LISTED = 3;

export function outcomeToNotice(
  outcome: UndoOutcome,
  context: UndoNoticeContext,
): UndoNotice | null {
  switch (outcome.kind) {
    case 'done':
      return doneNotice(outcome.label, context);
    case 'failed':
      return {
        level: 'error',
        message: `${capitalize(context.command)} failed: ${outcome.message}. Nothing changed.`,
        action: { kind: 'retry', label: 'Retry' },
      };
    case 'refused':
      return refusalNotice(outcome.reason, context);
  }
}

function doneNotice(label: string, context: UndoNoticeContext): UndoNotice {
  switch (context.command) {
    case 'undo':
      return {
        level: 'success',
        message: context.remoteStaysDeleted
          ? `Undone: ${label}. The remote branch ${context.remoteStaysDeleted} stays deleted.`
          : `Undone: ${label}`,
      };
    case 'redo':
      return {
        level: 'success',
        message: `Redone: ${label}`,
        action: { kind: 'undo', label: 'Undo' },
      };
    case 'restore': {
      const count = context.fileCount ?? 0;
      return {
        level: 'success',
        message: `Restored ${count} ${count === 1 ? 'file' : 'files'}`,
      };
    }
  }
}

function refusalNotice(reason: Refusal, context: UndoNoticeContext): UndoNotice | null {
  const verb = context.command === 'redo' ? 'redo' : 'undo';
  const warn = (message: string, action?: UndoNoticeAction): UndoNotice => ({
    level: 'warning',
    message,
    icon: 'lucideTriangleAlert',
    ...(action && { action }),
  });

  switch (reason.kind) {
    case 'nothing_to_undo':
    case 'nothing_to_redo':
      return null;
    case 'stopped_operation':
      return warn(
        `Can't ${context.command} while a ${reason.operation.replace('_', '-')} is in progress. Continue or abort it from the banner.`,
      );
    case 'ref_moved':
      return warn(`Can't ${verb}: ${list(reason.refs)} moved since then.`, REFLOG);
    case 'checked_out_changed':
      return warn(
        `Can't ${verb}: ${reason.actual ?? 'a detached HEAD'} is checked out, not ${reason.expected}.`,
        REFLOG,
      );
    case 'published': {
      const [only] = reason.commits;
      const one = reason.commits.length === 1;
      const message = `Can't ${verb}: ${reason.commits.length} ${one ? 'commit is' : 'commits are'} already published.`;
      return warn(
        message,
        one && only !== undefined && reason.can_revert
          ? { kind: 'revert', label: 'Revert…', sha: only }
          : REFLOG,
      );
    }
    case 'unique_commits':
      return warn(
        `Can't ${verb}: deleting ${reason.branch} would lose commits no other branch or tag reaches.`,
        REFLOG,
      );
    case 'checked_out':
      return warn(`Can't ${verb}: ${reason.branch} is checked out.`);
    case 'name_taken':
      return warn(`Can't ${verb}: the name ${reason.name} is taken.`);
    case 'files_changed':
      return context.stashPop
        ? warn(`Can't undo the pop: ${list(reason.paths)} changed since.`)
        : warn(`Nothing restored: ${list(reason.paths)} changed since the discard.`, {
            kind: 'open-stashes',
            label: 'Open Stashes',
          });
    case 'object_missing':
      return warn(
        `Can't ${verb}: commit ${reason.sha.slice(0, 7)} is no longer in the repository.`,
      );
  }
}

function list(names: readonly string[]): string {
  if (names.length <= MAX_LISTED) return names.join(', ');
  return `${names.slice(0, MAX_LISTED).join(', ')} and ${names.length - MAX_LISTED} more`;
}

function capitalize(word: string): string {
  return word.charAt(0).toUpperCase() + word.slice(1);
}
