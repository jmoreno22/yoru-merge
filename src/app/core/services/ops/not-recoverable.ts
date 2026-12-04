import type { NotRecoverableFile, NotRecoverableReason } from '../../models';

const MIB = 1_048_576;

const REASON_WORDS: Readonly<Record<NotRecoverableReason, string>> = {
  file_too_large: 'over 50 MB',
  discard_too_large: 'over the 500 MB total',
  unsupported_name: 'unsupported name',
  not_regular_file: 'not a regular file',
};

export interface NotRecoverableRow {
  readonly path: string;
  readonly size: string;
  readonly reason: string;
}

export function notRecoverableRow(file: NotRecoverableFile): NotRecoverableRow {
  return {
    path: file.path,
    size: `${Math.max(1, Math.round(file.size / MIB))} MB`,
    reason: REASON_WORDS[file.reason],
  };
}

const NAMED_LIMIT = 3;

/** A sentence for plain-text prompts, naming at most three files. */
export function notRecoverableSentence(files: readonly NotRecoverableFile[]): string {
  if (files.length === 0) return '';
  const names = files.slice(0, NAMED_LIMIT).map((file) => file.path);
  const rest = files.length - names.length;
  const list = rest > 0 ? `${names.join(', ')} and ${rest} more` : names.join(', ');
  return ` Not recoverable: ${list}.`;
}
