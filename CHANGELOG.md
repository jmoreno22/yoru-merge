# Changelog

All notable changes to this project are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- **Undo and redo for what the app does to a repository.** `Ctrl+Z` undoes the
  last operation and `Ctrl+Y` redoes it, up to the last 50 operations per
  repository in the current session. Commit, amend, reset, rebase, merge,
  cherry-pick, revert, creating, deleting or renaming a branch, deleting a tag,
  dropping or popping a stash and discarding changes are covered; pushes and
  remote branch or tag deletions are not. Undo refuses, and says why, when it
  would overwrite later work, diverge from a published branch or act while an
  operation is stopped in conflict. In a text field or with a dialog open the
  shortcuts leave the repository alone; the command palette lists "Undo: …" and
  "Redo: …" with the operation's name.
- **Discarded changes are kept for 7 days.** Discarding a file, hunk, lines or
  all changes — and a hard reset or forced checkout over uncommitted changes —
  first saves a copy, untracked files included. Stashes → Recent discards lists
  them, shows what each holds, restores or deletes it, and it survives a
  restart. A discard is all-or-nothing: if the copy cannot be saved, nothing is
  discarded. Files over 50 MB, and the largest files past 500 MB per discard,
  are not kept and are named in the prompt.
- **Prompts say what is recoverable.** The discard, hard reset and checkout
  prompts state that a copy is kept in Stashes → Recent discards and list any
  file that is not.

### Changed

- **The commit toast offers Undo instead of Push.** Push stays in the toolbar,
  the command palette and `Ctrl+Shift+U`. Other undoable results offer Undo for
  10 s too, and a newer one replaces the one still showing.
- **Discard prompts no longer say "This cannot be undone".** They say a copy is
  kept for 7 days.

## [1.2.0] - 2026-11-13

### Added

- **A startup splash covers the first second.** The window used to open on
  the welcome screen and then jump to the restored repository while its panels
  sized themselves. It now opens on the drawn merge mark, in your accent, which
  fades out once that first view is final — at most 2.5 s, and without
  movement when reduced motion or the animations preference asks for it.
- **The titlebar wordmark is a neon sign in your accent.** It strikes letter
  by letter as the splash leaves, then two tired tubes flicker now and then;
  between flickers nothing moves, and it holds still while the window is not
  focused or when motion is off. A fetch, pull or push you start surges
  through it when it goes through and browns it out when it fails.
- **The welcome screen hangs a real sign.** With no repository open, the name
  is a full-size neon sign: accent letters inside a frame tube of a second
  colour, ヨル・マージ under them and light pooling on wet asphalt below. It
  strikes when the screen appears and flickers like the titlebar's.
- **A commit lands where you are.** A band of accent light sweeps the composer
  as the commit is made and the History item on the rail ripples; the next time
  History opens, the new row slides in and its graph node pulses, once.
- **Empty states ink in.** The kanji watermark behind an empty panel spreads
  from its centre like ink on paper and settles out of a slight blur, once,
  when the state appears.
- **Three more colour palettes:** Yugure (twilight plum), Matcha (deep green
  tea) and Sumi (neutral ink, washi in light mode), held to the same AA
  contrast as the other five.
- **Branches work from the history.** Double-click a branch or tag pill on a
  commit row to check it out, or right-click it for the menu the sidebar gives
  that ref — so a branch you are not on can be pushed or fast-forwarded without
  leaving the one you are on. The commit menu lists the refs on the commit
  first, those hidden behind "+N" too, and right-clicking a node in the graph
  opens it like right-clicking its row.
- **Checking out a remote branch catches its local branch up.** When `develop`
  tracks `origin/develop` and is only behind it, a double-click on
  `origin/develop` (or *Checkout develop and fast-forward*) moves `develop` up
  first and then switches to it, so the working tree changes once.
- **Context menus say what they act on.** A menu opened on a commit, a branch,
  a tag, a stash, a file, a tab or a remote starts with a header naming it —
  short sha and subject, ref name, file name and folder. The option in effect
  is checked (the current branch, the default pull mode) and items show the
  shortcut bound to them.

### Changed

- **Settings reads at a glance.** Every setting is one row — label and hint on
  the left, control on the right — in small titled groups, and Appearance is
  split into Appearance, Layout and Diff & code: the longest section went from
  about three screens to one. The navigation carries icons and no longer
  scrolls away, the dialog keeps one height across sections, and the palettes
  are a grid of tiles.
- **The diff workspace has one header.** Four strips sat above the code and
  three of them named the same patch. A single strip now carries the source,
  the file's status, its path and line counts, a file-actions menu, previous /
  next and Close, and the options bar wraps in a narrow column instead of
  scrolling sideways.

- **Menus behave like part of the list they came from.** Closing one returns
  the focus to the row or button it was opened from, which stays highlighted
  while the menu is open. Toolbar dropdowns open against their button, above it
  when there is no room below; a submenu survives the pointer crossing other
  items on its way to it; and items follow the density setting.

- **One look for every list.** Commits, files, refs, reflog entries and file
  history share the same hover, selection, "current" edge and keyboard focus.

- **Said once.** The branch, its upstream and the ahead / behind counts live in
  the toolbar and no longer repeat in the status bar, and Settings has one
  button. With the toolbar hidden, the status bar and the rail take them over.

- **The rail tells the view on screen from an open refs panel**; the two used
  to look identical.

- **A shorter commit composer.** Scope, subject and the length counter share a
  line, and the switches share one with the Commit button, which leaves more
  room for the file lists.

- **Buttons and fields read as controls.** Secondary buttons and the toolbar
  groups sit on a raised surface instead of matching what is behind them.

- **Faster and quieter.** Reading files in the repository no longer triggers a
  refresh on Linux, and a refresh that finds nothing new sends no history or
  status. Opening a repository, checking out and clicking a commit's files
  start fewer git processes, large diffs and images travel as raw bytes, and
  in a big diff a click only redraws the hunk it lands in. Settings, the
  command palette and the less used dialogs and panels load when first opened.
  A change made outside the app right after a refresh is no longer missed.

- **File history shows the newest 1000 commits** and says so when there are
  more.

### Fixed

- **Settings › Git can be edited again.** With the dialog open the git config
  was re-read some thirty times a second, which kept every git control
  disabled; it is now read once per opening. The Global scope also shows your
  global name and email instead of two empty fields.
- **Compact density no longer clips the chrome.** Buttons, fields and rail
  items kept a fixed height while the bars around them shrank; they now scale
  with the density and the type size together.

- **Git colours are readable in the light theme.** Added, modified, deleted and
  renamed text was close to invisible on light surfaces (about 1.1:1); it now
  clears WCAG AA on every palette.

- **Every label follows the type-size setting**; some stayed at 12 px whatever
  the preference.

- **Glows follow the accent colour** instead of staying cyan under another
  accent.

- **Refs panel**: section labels line up with the panel header, and a long ref
  name ends in an ellipsis instead of making the tree scroll sideways.

- **Keyboard focus no longer reshapes a control**: the focus ring follows the
  control's own corners.

- **"Stage hunk" no longer wraps onto two lines** beside a long hunk header.

- **File history works from the keyboard.** The list is one Tab stop instead of
  one per commit: the arrows, Home and End move through it and Enter or Space
  shows that commit's change to the file.

- **Home and End** jump to the first and last item in the Settings sections,
  the repository tabs and the segmented toggles (diff layout, context lines).

- **Picking quickly no longer shows the wrong content.** In file history and in
  the conflict resolver, a slower answer for an earlier choice could replace
  the one asked for last.

## [1.1.0] - 2026-11-09

### Added

- **A file's diff now opens at full width.** The diff workspace turns the
  centre view into one file's diff, with its path and source in the header,
  previous and next file (`Shift+N` / `Shift+P`) in the list's own order, and
  Close (`Esc`) back to where you were, with the list's scroll and focus
  restored. In Staged / Unstaged, double-click a file, use its open-large
  control or press `Ctrl+D`; staging and discarding work there exactly as in
  the Changes view.

- **In History, one click opens a commit's file.** A single click on a file in
  the commit inspector opens it in the diff workspace. The toggle in the file
  list's header switches that off, and the row then only selects; double-click,
  the open-large control or `Ctrl+D` open it instead.

### Changed

- **The commit inspector is about the commit, not one diff.** It no longer
  hosts a diff viewer in History: the commit header and the file list share the
  column, the file list gets the height, and a long message is clamped to four
  lines until you expand it. The header collapses to a one-line summary with
  its actions inline, moving whatever does not fit into a More menu; the file
  list collapses to its header. Both states are remembered across restarts.

- **`Esc` closes one thing at a time**, in a fixed order: a dialog, the command
  palette, a text field you are typing in, a line selection, a blame or file
  history panel, and only then the diff workspace.

### Security

- The TLS stack behind update checks and downloads (`rustls`, `rustls-webpki`,
  `webpki-root-certs`) and `libz-sys` are updated past advisories published
  since 1.0.6.

## [1.0.6] - 2026-09-13

### Fixed

- **Updating and installing no longer go through the GitHub API.** The release
  bundles were reachable only through `api.github.com`, which allows 60
  unauthenticated requests an hour per IP and answers 403 once that runs out —
  so an update or an install could fail for everyone behind a shared NAT
  without anyone having done anything unusual. The updater and `install.sh` now
  read from `github.com`, the host the files already came from. The `latest.json`
  published for 1.0.5 was corrected in place, so updating from an earlier
  version no longer depends on the API either.

## [1.0.5] - 2026-09-02

### Changed

- **Nothing changes in the app itself.** This is the same YoruMerge, rebuilt on
  Angular 22 and TypeScript 6 with the rest of its dependencies brought up to
  date. It closes every security advisory the build toolchain was carrying that
  could be closed from here, the critical one included; none of them ever
  reached the binary you install. It also moves the app off an Angular version
  whose active support ends in November 2026.

- **Building from source now expects Node 24.** Angular 22 refuses anything
  below 22.22.3, so an older Node 22 no longer builds the app. pnpm 11 and a
  stable Rust toolchain remain the other two requirements.

- **CI and releases run on GitHub Actions' Node 24 runtime**, with the release
  bundles built by `tauri-action` 1.0. It writes `github.com` download URLs into
  `latest.json` rather than the browser download URLs — the same files, and the
  endpoint the updater checks is unchanged.

## [1.0.4] - 2026-09-02

### Changed

- **Git 2.31 or newer is now required**, up from 2.25. Resolving a merge's diff
  in a single call needs `--diff-merges`, which git gained in March 2021.

- **Opening a repository no longer walks the whole worktree.** On Windows the
  file watcher built a map of every file in the tree before it could report a
  single change — `node_modules`, `target` and `.git/objects` included. On this
  repository that took 17.7 s; it now takes under a millisecond, and a map of
  52 000 entries is gone from memory.

- Everyday gestures spawn far less git. Repository state and the conflict list
  no longer shell out at all, opening a repository makes half the calls it did,
  listing branches makes one instead of two, and a diff costs one instead of
  two. Saving a file, committing, fetching and clicking a commit all got
  shorter for the same reason.

- The window stays hidden until its saved geometry is restored, instead of
  appearing at a default size and then jumping to where you left it.

- The first frame uses the appearance you configured. Type size, density,
  palette, accent and layout rendered at their defaults for one frame, because
  preferences load asynchronously, and then every token was rewritten at once.

- A large history keeps its place. A commit made in a terminal — or any refresh
  — replaced the list with its first page: at row 4000 you lost both your
  position and every page you had scrolled through.

- Preferences are stored as one record rather than one call per key. A change
  cost 39 sequential round-trips to the backend; it now costs two.

- Without an editor configured, **open in editor reveals the file in its folder**
  instead of handing it to the operating system's default. For a `.exe`, `.lnk`,
  `.bat` or `.desktop` that meant running it.

- The commit inspector's header scrolls on its own, capped at half the panel, so
  a long commit message no longer pushes the file list off screen.

- Diffs, the refs sidebar and a commit's file list stay responsive on large
  inputs: highlighting happens on the row being drawn rather than for every line
  of every expanded file, and the sidebar and file list only build the rows they
  show. The graph draws the current branch's glow without re-blurring the canvas
  on every frame of a scroll.

- The app starts with 192 kB instead of 228 kB over the wire: syntax
  highlighting and the interactive rebase dialog load when they are first
  needed. libgit2 is built without ssh and OpenSSL support, which it never
  used — every remote operation goes through your own git.

### Fixed

- **Moving quickly through commits could show the wrong diff.** Two requests
  went out per row and nothing checked, on arrival, that the selection had not
  moved on, so a slow answer could overwrite a fast one.

- Scrolling for more commits while a refresh was in flight could leave the list
  as its first page followed by page N, which also misaligned the graph beside
  it.

- Opening the interactive rebase dialog twice left the first one attached to the
  document for the rest of the session.

### Security

- **The AI provider no longer runs with the repository as its working
  directory.** Several CLIs read configuration from there on startup, and that
  configuration travels inside a clone: opening someone else's repository and
  pressing the button ran code they chose.

- The commands that launch programs — editor, terminal, AI provider — are read
  from your settings in the backend instead of being passed in from the web
  layer, so a scripting flaw in the interface can no longer decide what runs.

- **Showing a diff no longer runs a program the repository picked.** A
  repository can declare a converter or an external diff tool in its own
  config, and both ran while a diff was being read — the converter as soon as
  a commit was opened. Neither runs now. The cost is that a repository which
  configured a converter to make PDFs or documents readable will show those
  files as binary; `README.md` says what this covers and what it still does
  not.

- The Linux installer verifies the AppImage's minisign signature before making
  it executable, and stops with instructions if minisign is missing rather than
  continuing unverified. `docs/packaging.md` now says exactly what is signed,
  what is verified at install time and what is not.

- Angular's sanitizer advisories are patched, four unused Tauri plugins are out
  of the bundle, and RUSTSEC-2026-0194 and RUSTSEC-2026-0195 are out of the
  dependency tree.

- Every workflow declares `contents: read` and elevates per job, every action is
  pinned to a full commit SHA, and CI now fails on a new advisory in what ships.

- The interactive rebase's scratch directory has a random name and is created
  exclusively, instead of a predictable name in the system temp directory.

## [1.0.3] - 2026-09-01

### Added

- **AI commit messages** — a button (and `Ctrl+Shift+Enter`) in the commit
  composer drafts a message from the staged diff, then fills the composer's
  fields so it can be edited like anything typed by hand.

  YoruMerge talks to no AI service of its own. It runs the CLI already
  installed and signed in on the machine — Claude Code, Codex, Gemini, Copilot,
  Cursor, a local Ollama model or anything else that reads a prompt and prints
  an answer — on the user's own subscription. A provider is a command string in
  Settings › AI, in the same spirit as the editor and terminal commands: there
  is no API key to enter and none is stored.

  What is sent, only when the button is pressed: the staged diff (capped, whole
  files dropped rather than half a hunk), the current branch, and the last ten
  commit subjects, which is what makes a drafted message match the repository's
  own style and language. Conventional Commits are detected from that history
  rather than configured. A repository can refuse the whole thing with
  `git config yoru.ai false`, enforced in the backend and not just hidden in
  the UI.

  The prompt has two layers. Ours carries the format rules the composer has to
  read back, and is not editable. Yours — **House rules** in Settings — is
  appended after it and takes precedence, so "write in Spanish", "never use a
  scope" or a ticket convention work without being able to break the format.
  **Show the prompt** displays the exact text that would be sent for what is
  staged right now.

  The diff itself is fenced and announced as content, because a staged diff can
  carry anyone's text — a vendored dependency, a patch off a pull request — and
  a line in it that reads like an instruction is not one.

  The answer is never trusted either: ANSI, code fences, preambles and any
  co-author or "generated with" trailer are stripped, and the subject and body
  are capped, before it reaches the composer.

  Presets ship for Claude Code, Codex, Gemini, Qwen Code, GitHub Copilot,
  Cursor, Kiro (Amazon), opencode, a local Ollama model and `llm` — each with
  the flags its own documentation specifies for one-shot use, with agent tools
  off where the CLI allows it. Aider and Goose are deliberately absent: both act
  on the repository by default, and a preset that might commit while writing a
  commit message is not one to ship.

  Setup is meant to take one choice: picking a provider fills in a working
  command *and* a starting set of house rules — English by default, read the
  whole diff before choosing a type, lead with the change that carries the most
  weight, and never invent a motive the diff does not show. Where the vendor
  publishes names that will outlive the next release there are **Model** and
  **Thinking** pickers — both of which simply edit that command, so the field
  stays the one place the truth lives. They appear only where they are known to
  work: `copilot --effort` is refused by Copilot's own default model, and opencode
  only lists the providers each user has logged into, so neither gets a picker.

  The composer's button is there even before anything is configured; pressing
  it then opens Settings › AI, since a feature that ships turned off is a
  feature nobody finds. A repository that opted out hides it outright.

- **Linux installs in one command** —
  `curl -fsSL https://jmoreno22.github.io/yoru-merge/install.sh | sh` picks the
  package that matches the distribution (`.deb` on Debian and Ubuntu, `.rpm` on
  Fedora and openSUSE, the AppImage anywhere else), installs it from the latest
  release, and updates it when run again. The script is published from this
  repository, so what is piped into `sh` is the file in the tree.

### Changed

- The commit composer prints the header it is about to write — `feat(ai)!: …` —
  under the fields. The type chips and the scope field sit above the subject
  input and their effect appeared nowhere; now the line git will store is
  visible while it is being typed.

- The refs panel no longer prints a local branch's tracking branch beside its
  name. It duplicated the Remotes section and cost the branch name the room it
  needs to be read; the branch name now takes the full width, and the upstream
  is still in the row's tooltip.

### Fixed

- The `.deb` and `.rpm` packages did not declare git. YoruMerge drives the
  system git, so both package managers would happily install an application
  that could not do anything; they now pull git in as a dependency.

## [1.0.2] - 2026-09-01

### Added

- **Appearance** — deep customization from Settings: UI and code type scales,
  accent colours, colour and graph palettes, code tab width and ligatures, an
  animations toggle, inspector placement, sidebar side, and visibility of the
  toolbar, status bar and graph. Every density-coupled surface (virtual lists,
  the branch graph, panel chrome) follows the chosen scale through shared
  tokens.
- **Zen mode** (`Ctrl+Shift+Z`) — hides the window chrome for a bare
  history+diff view, and always announces the way back out, including when a
  session starts in zen.

- The application has a logo — the neon merge "Y" over the night city. Master
  artwork in `docs/logo.png`; the whole platform icon set (window, taskbar,
  installers) is generated from it, and the webview gets a favicon.
- README installation guide per platform, with CI/release badges.

### Fixed

- AppImage only: pushing (or any operation reaching the system
  `git-remote-https`) failed with a libcurl/nghttp2 symbol lookup error. The
  AppImage's bundled library paths leaked into child processes through
  `LD_LIBRARY_PATH`; they are now stripped before spawning git, editors,
  terminals and URL handlers.
- "Check for updates" in Settings/About only reported that a new version
  exists; it now opens the update dialog so the update can actually be
  accepted or declined.
- Field captions no longer press against the first control of their group.

## [1.0.1] - 2026-09-01

### Fixed

- The window close button (and every other close path) did nothing: the
  preferences close hook reroutes closing through `destroy()`, which was
  missing its capability. Preferences are now also flushed to disk before the
  window is destroyed instead of racing process exit.

## [1.0.0] - 2026-08-31

First release. YoruMerge is a Git GUI for Windows and Linux built on Tauri 2,
Angular 20 and Rust.

### Added

- **Repositories** — open, clone (with depth and branch options and streaming
  progress) and initialise; several repositories open as tabs, each with its own
  file-system watcher; recent repositories with remove and reveal.
- **History** — virtualised commit list over repositories of any size, a canvas
  branch graph with an edge index, ref pills, author avatars, dimming for
  commits the current branch cannot reach, multi-select, and a commit search
  that leaves the graph aligned.
- **Commit inspector** — full message, parents, signature, per-file diff, rename
  detection and "open on remote" for recognised hosts.
- **Working tree** — staging by file, hunk or line selection; discard, ignore
  and assume-unchanged; a commit composer with conventional-commit chips, the
  50/72 ruler, amend, sign-off, skip-hooks, and a split button for commit,
  commit & push, commit & tag and `fixup!`.
- **Refs panel** — local and remote branches grouped into collapsible prefix
  folders, tags and stashes, a fuzzy filter, full context menus, and
  drag-and-drop with a context-aware drop menu (merge, rebase, cherry-pick,
  reset).
- **Remotes** — fetch, fetch all with prune, pull (merge / rebase /
  fast-forward-only, with autostash), push including set-upstream, tags and
  `--force-with-lease`, with progress in the status bar and actionable toasts.
- **Rewriting history** — merge, rebase, interactive rebase (reorder, reword,
  squash, fixup, drop, edit), cherry-pick, revert and reset, each with continue,
  skip and abort surfaced by a repository-state banner.
- **Conflicts** — a resolver with per-file and per-block counters, take
  ours/theirs/both, keyboard navigation, and mark-resolved.
- **Diff** — unified and split layouts, whitespace and context controls, word
  wrap, syntax highlighting, collapsing for very large hunks, and a guard for
  files over 1.5 MB; plus blame and file history.
- **Reflog** view, with reset to a previous state.
- **Command palette** — commands, branches, files, commits and settings, with
  fuzzy matching and the real key bindings shown next to each entry.
- **Settings** — interface density, theme, external editor and terminal, and
  global and per-repository git configuration.
- **Design system** — two deliberate themes (Yoru Night and Moonlit Workbench),
  self-hosted fonts, a Lucide icon set, and a shared `yoru-*` UI kit.
- **Diff extras** — side-by-side image preview (old/new, lazy-loaded), a
  "Git LFS pointer" badge, and a submodule badge in the changes list.
- **Blame at a revision** — blaming a file from the commit inspector blames it
  as of that commit; the viewer names the revision it shows.
- **Commit search by path** — a `path:` token filters results to commits
  touching a path, alongside message, author and SHA.
- **Reflog actions** — checkout (detached) and create-branch from any entry,
  next to reset.
- **Remote management** — edit a remote's URL in place, fetch including tags,
  and the remote cluster disables itself when no remotes are configured.
- **Stash with options** — include-untracked and keep-index from the stash
  menu; clones can be cancelled mid-transfer.
- **Sequencer** — skip is available for conflicted cherry-picks and reverts,
  not only rebases.
- The commit composer warns before amending a commit that is already on the
  upstream branch.
- **Auto-update** — the app checks GitHub Releases on launch and every six
  hours; an "Update available" pill in the toolbar opens a dialog with the
  release notes, downloads with progress and restarts on confirmation. Update
  packages are signed and verified against the bundled public key.

### Security

- Every git invocation goes through a builder that validates the repository
  path and never spawns a shell.
- Content-Security-Policy without `unsafe-eval`; Angular's component styles are
  matched to the nonce Tauri injects.
- Clone and remote URLs are restricted to an allowlist of schemes, rejecting
  `ext::` and other transport helpers outright.
- Hardened CSP (`object-src 'none'`, `base-uri 'self'`,
  `frame-ancestors 'none'`) and the clipboard-read permission was dropped —
  the app only ever writes to the clipboard.
