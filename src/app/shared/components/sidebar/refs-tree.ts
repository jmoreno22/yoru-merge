import type {
  BranchInfo,
  BranchList,
  DiscardOperation,
  RefInfo,
  SavedDiscardInfo,
  StashEntry,
  TagInfo,
} from '../../../core/models';
import type { DragPayload } from '../../../core/services/drag-payload.service';
import {
  absoluteTime,
  fuzzyMatch,
  groupByPrefix,
  relativeTime,
} from '../../../core/utils';

export type RefsSectionId = 'local' | 'remote' | 'tags' | 'stashes';

/**
 * Shared by every row: identity, the ARIA a flattened tree has to carry, and
 * everything the template would otherwise recompute per row per change
 * detection cycle.
 */
interface RefsNodeBase {
  readonly id: string;
  /** 0-based depth; the row indents by `level * 18px`. */
  readonly level: number;
  readonly posInSet: number;
  readonly setSize: number;
  /** Sections and folders open and close; every other row is a leaf. */
  readonly expandable: boolean;
  readonly expanded: boolean;
  /** `padding-left` in px, already resolved from `level`. */
  readonly indent: number;
  readonly rowClass: string;
  readonly title: string;
  readonly payload: DragPayload | null;
}

export interface RefsSectionNode extends RefsNodeBase {
  readonly kind: 'section';
  readonly section: RefsSectionId;
  readonly label: string;
  readonly count: number;
}

export interface RefsFolderNode extends RefsNodeBase {
  readonly kind: 'folder';
  readonly section: RefsSectionId;
  /** Key the expanded state persists under. */
  readonly key: string;
  readonly label: string;
  readonly count: number;
  /** Remote whose branches this folder groups, or `null` for a prefix folder. */
  readonly remote: string | null;
}

export interface RefsBranchNode extends RefsNodeBase {
  readonly kind: 'branch';
  readonly branch: BranchInfo;
  /** Leaf name: the folder prefix is already carried by the parent row. */
  readonly label: string;
  readonly current: boolean;
  /** Remote the branch lives on, or `null` when it is local. */
  readonly remote: string | null;
}

export interface RefsTagNode extends RefsNodeBase {
  readonly kind: 'tag';
  readonly tag: TagInfo;
  readonly label: string;
}

export interface RefsStashNode extends RefsNodeBase {
  readonly kind: 'stash';
  readonly stash: StashEntry;
  readonly label: string;
}

/** Heading of the Recent discards group; not interactive. */
export interface RefsGroupNode extends RefsNodeBase {
  readonly kind: 'group';
  readonly label: string;
}

export interface RefsSavedDiscardNode extends RefsNodeBase {
  readonly kind: 'saved-discard';
  readonly discard: SavedDiscardInfo;
  readonly label: string;
  /** Resolved when the tree is built, so it refreshes with the next rebuild. */
  readonly when: string;
}

/** A muted one-line message in place of rows. */
export interface RefsNoteNode extends RefsNodeBase {
  readonly kind: 'note';
  readonly label: string;
}

export type RefsNode =
  | RefsSectionNode
  | RefsFolderNode
  | RefsBranchNode
  | RefsTagNode
  | RefsStashNode
  | RefsGroupNode
  | RefsSavedDiscardNode
  | RefsNoteNode;

export interface RefsTreeInput {
  readonly branches: BranchList | null;
  readonly tags: readonly TagInfo[];
  readonly stashes: readonly StashEntry[];
  /** Fuzzy query; a non-empty filter force-expands everything that survives. */
  readonly filter: string;
  /** `PreferencesService.sidebarSections()` — `true` means collapsed. */
  readonly collapsed: Readonly<Record<string, boolean>>;
  /** Pref `showRemoteBranchesPerRemote`: one folder per remote. */
  readonly perRemoteFolders: boolean;
  readonly savedDiscards?: readonly SavedDiscardInfo[];
  /** `list_saved_discards` failed: the group shows one muted line instead. */
  readonly savedDiscardsFailed?: boolean;
}

const SECTION_LABELS: Readonly<Record<RefsSectionId, string>> = {
  local: 'Local',
  remote: 'Remotes',
  tags: 'Tags',
  stashes: 'Stashes',
};

/** First run shows the local branches and nothing else, per the plan. */
const SECTION_DEFAULT_EXPANDED: Readonly<Record<RefsSectionId, boolean>> = {
  local: true,
  remote: false,
  tags: false,
  stashes: false,
};

/** Tree indent per level, from the density spec. */
const INDENT_PX = 18;

const ROW_BASE = 'yoru-row flex w-full cursor-pointer select-none items-center';

/**
 * Section rows are `--ref-row-h` like every other row: the tree is one
 * fixed-height virtual list, and a taller header would misplace every row
 * below it.
 */
const SECTION_CLASS = `${ROW_BASE} h-[var(--ref-row-h)] gap-2 border-b border-[var(--app-border)] px-3`;

const LEAF_CLASS = `${ROW_BASE} h-[var(--ref-row-h)] gap-1.5 pr-2 font-mono text-y-md text-[var(--app-text)]`;

// Weight, not colour: the marker icon and `aria-current` carry the state too.
const CURRENT_LEAF_CLASS = `${ROW_BASE} is-current h-[var(--ref-row-h)] gap-1.5 pr-2 font-mono text-y-md font-semibold text-accent-ink`;

const SAVED_DISCARDS_LABEL = 'Recent discards';
const SAVED_DISCARDS_ERROR = "Couldn't read saved discards";

const GROUP_CLASS = `${ROW_BASE} h-[var(--ref-row-h)] gap-1.5 pr-2 font-mono text-y-xs font-bold uppercase tracking-[0.12em] text-[var(--app-text-muted)]`;

const DISCARD_WORDS: Readonly<Record<DiscardOperation, string>> = {
  discard_file: 'discard',
  discard_hunk: 'discard',
  discard_lines: 'discard',
  discard_all: 'discard',
  hard_reset: 'hard reset',
  forced_checkout: 'forced checkout',
};

function indentOf(level: number): number {
  return 8 + level * INDENT_PX;
}

/**
 * Drag payloads are memoised per `BranchInfo` so a rebuild caused by something
 * else — a section toggled, tags arriving — hands `[appDragDrop]` the very same
 * object instead of a fresh one. Safe as a key because the backend returns new
 * `BranchInfo` objects on every refresh, so a stale payload cannot outlive the
 * branch it describes.
 */
const branchPayloads = new WeakMap<BranchInfo, DragPayload>();

function branchPayload(
  branch: BranchInfo,
  remote: string | null,
  current: boolean,
): DragPayload {
  const cached = branchPayloads.get(branch);
  if (cached) return cached;
  const payload: DragPayload = {
    type: 'branch',
    name: branch.name,
    isRemote: remote !== null,
    isCurrent: current,
  };
  branchPayloads.set(branch, payload);
  return payload;
}

/** A node plus the children that only exist while it is expanded. */
interface Draft {
  readonly build: (posInSet: number, setSize: number) => RefsNode;
  readonly expanded: boolean;
  readonly children: readonly Draft[];
}

/**
 * Flattens the refs of a repository into the single list the tree renders.
 *
 * Everything the sidebar shows is one `role="tree"`, so grouping, filtering and
 * collapsing all have to resolve here: the template only walks the result and
 * indents by `level`.
 */
export function buildRefsTree(input: RefsTreeInput): RefsNode[] {
  const query = input.filter.trim();
  const filtering = query.length > 0;
  const keep = (text: string): boolean =>
    !filtering || fuzzyMatch(query, text) !== null;

  const sections: Draft[] = [];
  // `extra` rows join the section without counting toward it or keeping it
  // alive while a filter is active: they are not what the filter searches.
  const push = (
    section: RefsSectionId,
    children: readonly Draft[],
    extra: readonly Draft[] = [],
  ): void => {
    // While filtering, a section with nothing left is noise rather than context.
    if (filtering && children.length === 0) return;
    const expanded = sectionExpanded(input, section, filtering);
    const count = countLeaves(children);
    sections.push({
      build: (posInSet, setSize) => ({
        kind: 'section',
        id: `section:${section}`,
        level: 0,
        posInSet,
        setSize,
        expandable: true,
        expanded,
        // Sections carry their own padding through `px-3`.
        indent: 0,
        rowClass: SECTION_CLASS,
        title: SECTION_LABELS[section],
        payload: null,
        section,
        label: SECTION_LABELS[section],
        count,
      }),
      expanded,
      children: [...children, ...extra],
    });
  };

  push('local', localDrafts(input, keep, filtering));
  push('remote', remoteDrafts(input, keep, filtering));
  push('tags', tagDrafts(input, keep));
  push('stashes', stashDrafts(input, keep), savedDiscardDrafts(input));

  const nodes: RefsNode[] = [];
  flatten(sections, nodes);
  return nodes;
}

function flatten(drafts: readonly Draft[], out: RefsNode[]): void {
  drafts.forEach((draft, index) => {
    out.push(draft.build(index + 1, drafts.length));
    if (draft.expanded) flatten(draft.children, out);
  });
}

/** Leaves only: a folder must not inflate the count shown on its section. */
function countLeaves(drafts: readonly Draft[]): number {
  return drafts.reduce(
    (total, draft) =>
      total + (draft.children.length > 0 ? countLeaves(draft.children) : 1),
    0,
  );
}

function sectionExpanded(
  input: RefsTreeInput,
  section: RefsSectionId,
  filtering: boolean,
): boolean {
  if (filtering) return true;
  return section in input.collapsed
    ? !input.collapsed[section]
    : SECTION_DEFAULT_EXPANDED[section];
}

/** Prefix and remote folders default to open — the section already gates them. */
function folderExpanded(
  input: RefsTreeInput,
  key: string,
  filtering: boolean,
): boolean {
  if (filtering) return true;
  return key in input.collapsed ? !input.collapsed[key] : true;
}

function branchNode(
  branch: BranchInfo,
  label: string,
  level: number,
  current: boolean,
  remote: string | null,
  posInSet: number,
  setSize: number,
): RefsBranchNode {
  return {
    kind: 'branch',
    id: `branch:${remote === null ? 'local' : 'remote'}:${branch.name}`,
    level,
    posInSet,
    setSize,
    expandable: false,
    expanded: false,
    indent: indentOf(level),
    rowClass: current ? CURRENT_LEAF_CLASS : LEAF_CLASS,
    title: branch.upstream ? `${branch.name} tracks ${branch.upstream}` : branch.name,
    payload: branchPayload(branch, remote, current),
    branch,
    label,
    current,
    remote,
  };
}

function branchDraft(
  branch: BranchInfo,
  label: string,
  level: number,
  current: boolean,
  remote: string | null,
): Draft {
  return {
    build: (posInSet, setSize) =>
      branchNode(branch, label, level, current, remote, posInSet, setSize),
    expanded: false,
    children: [],
  };
}

function localDrafts(
  input: RefsTreeInput,
  keep: (text: string) => boolean,
  filtering: boolean,
): Draft[] {
  const list = (input.branches?.local ?? []).filter(
    (branch) => !branch.is_remote && keep(branch.name),
  );
  const current = input.branches?.current ?? null;
  const { folders, flat } = groupByPrefix(list, (branch) => branch.name);

  const drafts: Draft[] = [...folders.entries()]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([prefix, branches]) => {
      const key = `folder:local:${prefix}`;
      const expanded = folderExpanded(input, key, filtering);
      const children = [...branches]
        .sort((a, b) => a.name.localeCompare(b.name))
        .map((branch) =>
          branchDraft(
            branch,
            branch.name.slice(prefix.length + 1),
            2,
            branch.name === current,
            null,
          ),
        );
      return {
        build: (posInSet: number, setSize: number): RefsNode => ({
          kind: 'folder',
          id: key,
          level: 1,
          posInSet,
          setSize,
          expandable: true,
          expanded,
          indent: indentOf(1),
          rowClass: LEAF_CLASS,
          title: prefix,
          payload: null,
          section: 'local',
          key,
          label: prefix,
          count: children.length,
          remote: null,
        }),
        expanded,
        children,
      };
    });

  const loose = [...flat]
    .sort((a, b) => a.name.localeCompare(b.name))
    .map((branch) =>
      branchDraft(branch, branch.name, 1, branch.name === current, null),
    );

  return [...drafts, ...loose];
}

function remoteDrafts(
  input: RefsTreeInput,
  keep: (text: string) => boolean,
  filtering: boolean,
): Draft[] {
  const list = (input.branches?.remote ?? []).filter(
    (branch) => branch.is_remote && keep(branch.name),
  );
  if (!input.perRemoteFolders) {
    return [...list]
      .sort((a, b) => a.name.localeCompare(b.name))
      .map((branch) =>
        branchDraft(branch, branch.name, 1, false, remoteOf(branch.name)),
      );
  }

  const { folders, flat } = groupByPrefix(list, (branch) => branch.name);
  // A remote ref without a `/` cannot be attributed to a remote; `origin` is
  // the only sensible home and matches what git prints for such refs.
  if (flat.length > 0) {
    folders.set('origin', [...(folders.get('origin') ?? []), ...flat]);
  }

  return [...folders.entries()]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([remote, branches]) => {
      const key = `folder:remote:${remote}`;
      const expanded = folderExpanded(input, key, filtering);
      const children = [...branches]
        .sort((a, b) => a.name.localeCompare(b.name))
        .map((branch) =>
          branchDraft(branch, shortRemoteName(branch.name), 2, false, remote),
        );
      return {
        build: (posInSet: number, setSize: number): RefsNode => ({
          kind: 'folder',
          id: key,
          level: 1,
          posInSet,
          setSize,
          expandable: true,
          expanded,
          indent: indentOf(1),
          rowClass: LEAF_CLASS,
          title: remote,
          payload: null,
          section: 'remote',
          key,
          label: remote,
          count: children.length,
          remote,
        }),
        expanded,
        children,
      };
    });
}

function tagDrafts(input: RefsTreeInput, keep: (text: string) => boolean): Draft[] {
  return input.tags
    .filter((tag) => keep(tag.name))
    .map((tag) => ({
      build: (posInSet: number, setSize: number): RefsNode =>
        tagNode(tag, posInSet, setSize),
      expanded: false,
      children: [],
    }));
}

function tagNode(tag: TagInfo, posInSet: number, setSize: number): RefsTagNode {
  return {
    kind: 'tag',
    id: `tag:${tag.name}`,
    level: 1,
    posInSet,
    setSize,
    expandable: false,
    expanded: false,
    indent: indentOf(1),
    rowClass: LEAF_CLASS,
    title: tag.is_annotated
      ? `${tag.name} — annotated: ${tag.message ?? ''}`.trim()
      : tag.name,
    payload: null,
    tag,
    label: tag.name,
  };
}

function stashDrafts(input: RefsTreeInput, keep: (text: string) => boolean): Draft[] {
  return input.stashes
    .filter((stash) => keep(stash.message))
    .map((stash) => ({
      build: (posInSet: number, setSize: number): RefsNode => ({
        kind: 'stash',
        id: `stash:${stash.index}`,
        level: 1,
        posInSet,
        setSize,
        expandable: false,
        expanded: false,
        indent: indentOf(1),
        rowClass: LEAF_CLASS,
        title: `${stash.message} · ${stash.date}`,
        payload: null,
        stash,
        label: stashLabel(stash.message),
      }),
      expanded: false,
      children: [],
    }));
}

function savedDiscardDrafts(input: RefsTreeInput): Draft[] {
  const discards = input.savedDiscards ?? [];
  const failed = input.savedDiscardsFailed === true;
  if (discards.length === 0 && !failed) return [];

  const leaf = (node: (posInSet: number, setSize: number) => RefsNode): Draft => ({
    build: node,
    expanded: false,
    children: [],
  });
  const base = {
    level: 1,
    expandable: false,
    expanded: false,
    indent: indentOf(1),
    rowClass: LEAF_CLASS,
    payload: null,
  } as const;

  const drafts: Draft[] = [
    leaf((posInSet, setSize) => ({
      ...base,
      kind: 'group',
      id: 'group:saved-discards',
      posInSet,
      setSize,
      title: SAVED_DISCARDS_LABEL,
      label: SAVED_DISCARDS_LABEL,
      rowClass: GROUP_CLASS,
    })),
  ];
  if (failed) {
    drafts.push(
      leaf((posInSet, setSize) => ({
        ...base,
        kind: 'note',
        id: 'note:saved-discards-error',
        posInSet,
        setSize,
        title: SAVED_DISCARDS_ERROR,
        label: SAVED_DISCARDS_ERROR,
      })),
    );
    return drafts;
  }

  const newestFirst = [...discards].sort(
    (a, b) => Date.parse(b.created_at) - Date.parse(a.created_at),
  );
  for (const discard of newestFirst) {
    const label = savedDiscardLabel(discard);
    drafts.push(
      leaf((posInSet, setSize) => ({
        ...base,
        kind: 'saved-discard',
        id: `saved-discard:${discard.id}`,
        posInSet,
        setSize,
        title: `${label} · ${absoluteTime(discard.created_at)}`,
        discard,
        label,
        when: relativeTime(discard.created_at),
      })),
    );
  }
  return drafts;
}

/**
 * The sidebar node for a ref a commit row shows, so the history opens the very
 * menu the sidebar does. `null` for a ref the listings do not hold: a detached
 * `HEAD`, or a branch the last refresh has not listed yet.
 */
export function nodeForRef(
  ref: RefInfo,
  branches: BranchList | null,
  tags: readonly TagInfo[],
): RefsBranchNode | RefsTagNode | null {
  switch (ref.ref_type) {
    case 'head':
    case 'branch': {
      const branch = branches?.local.find((local) => local.name === ref.name);
      if (!branch) return null;
      const current = branch.name === branches?.current;
      return branchNode(branch, branch.name, 1, current, null, 1, 1);
    }
    case 'remote': {
      const branch = branches?.remote.find((remote) => remote.name === ref.name);
      if (!branch) return null;
      return branchNode(branch, branch.name, 1, false, remoteOf(branch.name), 1, 1);
    }
    case 'tag': {
      const tag = tags.find((candidate) => candidate.name === ref.name);
      return tag ? tagNode(tag, 1, 1) : null;
    }
  }
}

/** `origin/feat/x` → `origin`. */
export function remoteOf(fullName: string): string {
  const slash = fullName.indexOf('/');
  return slash === -1 ? 'origin' : fullName.slice(0, slash);
}

/** `origin/feat/x` → `feat/x`. */
export function shortRemoteName(fullName: string): string {
  const slash = fullName.indexOf('/');
  return slash === -1 ? fullName : fullName.slice(slash + 1);
}

/**
 * Drops the `WIP on <branch>: <sha>` preamble git writes for a stash saved
 * without a message, which would otherwise fill the whole row.
 */
export function stashLabel(message: string): string {
  const colon = message.indexOf(':');
  if (colon === -1 || colon === message.length - 1) return message;
  return message.slice(colon + 1).trim();
}

/** "<n> files · <operation word>", singular for one file. */
export function savedDiscardLabel(info: SavedDiscardInfo): string {
  const noun = info.file_count === 1 ? 'file' : 'files';
  return `${info.file_count} ${noun} · ${DISCARD_WORDS[info.operation]}`;
}
