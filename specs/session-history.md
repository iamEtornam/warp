# Session history popup (WarpOss)

## Why

The user runs many Claude Code and Codex sessions across projects, in WarpOss tabs, the Claude
desktop app and other terminals. They want one place in WarpOss to see what is still running,
jump back into any session, and tidy up old ones by archiving or deleting them. Prior art is a
menu-bar session list (screenshots from the user): a "Working" group and a "Done" group, one row
per session with the agent icon, title, host, age and a `•••` menu, a filter box, and a view menu
(show idle processes, group by session or priority).

## Goals

- An eye icon in the workspace header toolbar, next to Notifications and Settings, opens a
  popover listing Claude Code and Codex sessions on this Mac.
- Rows are grouped into **Working** (busy now) and **Done** (idle or finished), newest first.
- Click a row to open the session:
  - running in a WarpOss pane: focus that pane's tab;
  - not running anywhere: open a new tab in the session's working directory and resume it
    (`claude --resume <id>`, `codex resume <id>`);
  - running elsewhere (Claude desktop app, another terminal): open a fork instead so two
    processes never write to the same session (`claude --resume <id> --fork-session`,
    `codex fork <id>`).
- `•••` menu per row: Archive / Unarchive, Delete.
- Filter box (matches title and directory) and a view menu: Show archived, Show idle running
  sessions in Working, Group by project.
- The popover opens instantly.

## Non-goals

- Other hosts or remote machines (the screenshots' host picker). This Mac only.
- Agents other than Claude Code and Codex.
- Reading or showing transcript contents beyond what a row needs.
- Syncing archive state back into the Claude desktop app.

## Anti-goals

- Resuming a session that is already running in another process.
- Permanent deletion without a confirm step, or deleting a running session.
- Any background cost when the popover is closed beyond one startup scan and cheap mtime checks.
- Blocking the UI thread on file I/O.

## Constraints

- Gated behind `FeatureFlag::LocalOnlyNoAccount` on macOS, like the iMirror, AI stats and Linear
  header items. With the flag off nothing changes.
- New `HeaderToolbarItemKind::SessionHistory` with an eye icon; old saved header configs must
  still deserialize (see the iMirror test in `header_toolbar_item_tests.rs`).
- Follow the `NotificationMailboxView` popover pattern in `app/src/workspace/view.rs` (open
  state on the workspace, toggle action, keybinding name, Command Palette entry).
- Never read Keychain, auth or token files. `~/.claude/sessions/*.key` files are off limits.
- `std::process::Command` and `std::time::Instant` are banned by clippy; use the project's
  async command wrapper and timers.

## Data sources (verified on the user's Mac, 2026-12-13)

- **Claude, live:** `~/.claude/sessions/<pid>.json` with `pid`, `sessionId`, `cwd`, `status`
  (`busy` | `idle`), `kind`, `entrypoint` (e.g. `cli`, `claude-desktop`), `name`, `updatedAt`.
  A file whose pid is dead is stale and ignored.
- **Claude, history:** `~/.claude/projects/<encoded cwd>/<sessionId>.jsonl` (about 5,600 files
  in 875 folders). Title = first real user prompt (skip tool results, commands, meta lines),
  falling back to a `summary` line; cwd from the first line that carries `cwd`.
- **Codex, history:** `$CODEX_HOME/session_index.jsonl` (`id`, `thread_name`, `updated_at`), plus
  rollout files under `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-*-<id>.jsonl` whose `session_meta`
  gives `cwd`. Archived state comes from `codex archive` / `unarchive` (archived sessions move
  under `archived_sessions/`).
- **Live state from WarpOss itself:** `CLIAgentSessionsModel` knows which panes run Claude or
  Codex, their session ids (Claude via the Warp plugin) and status. This is the only "working"
  signal for Codex.

## Approaches

1. **Scan on open.** Read every transcript each time the popover opens. Simple, but slow with
   thousands of files.
2. **Background index (chosen by the user).** A singleton model scans once in the background
   after launch and caches per-file `(path, mtime, size) -> SessionRecord`. On popover open it
   re-stats files and re-reads only changed ones; live status re-polls every 3 s only while the
   popover is open.
3. **Ask the CLIs.** Claude has no list command, so it can't cover both agents.

## Design

- `SessionHistoryModel` (singleton entity) holds `Vec<SessionRecord>`:
  `agent`, `session_id`, `title`, `cwd`, `updated_at`, `archived`, `live: Option<LiveState>`
  where `LiveState` is `InWarpPane { terminal_view_id, busy }` or `Elsewhere { busy, source }`.
- Parsing lives in pure functions with unit tests (Claude transcript head, Claude live file,
  Codex index line, Codex rollout meta, merge and grouping, staleness by dead pid).
- Scans run off the main thread; results are applied with `ctx.spawn`. The cache is in memory
  only; a persisted cache is left to the builder if the cold scan proves slow.
- Popover view: header (title, filter input, view-menu button), Working and Done sections, rows
  with agent icon, title (one line, ellipsized), project folder name and relative age, hover
  `•••`. Empty state: "No sessions yet".
- Actions:
  - Open: as in Goals. New tabs run the command through the same path the agent switcher uses
    to launch an agent in a pane.
  - Archive (Codex): `codex archive <id>`; Unarchive: `codex unarchive <id>`.
  - Archive (Claude): WarpOss-only hidden list persisted in WarpOss settings or state dir;
    Unarchive removes it.
  - Delete (Codex): `codex delete <id>` after a confirm dialog.
  - Delete (Claude): move the transcript `.jsonl` to the macOS Trash after a confirm dialog.
  - Archive and Delete are disabled while the session is live.
  - Failures show an error toast with the command's last stderr line.

## Resolved details (from the builder check)

- **Matching live panes to history rows.** `CLIAgentSessionContext` already carries Claude's
  `session_id` and `transcript_path` (from the Warp plugin). For Codex panes, reuse
  `agent_handoff::locate::find_codex_rollout_since` (cwd plus pane start time) to get the rollout
  id. A pane that cannot be matched is shown as a separate live row ("Codex in <folder>") whose
  click focuses the pane.
- **Codex running outside WarpOss.** There is no Codex live file. Treat a Codex session as
  "possibly running elsewhere" when its rollout file was modified in the last 2 minutes and it is
  not in a WarpOss pane; clicking it forks (`codex fork <id>`) instead of resuming. Archive and
  Delete are disabled for those rows too.
- **Claude live file staleness.** Live means `kill(pid, 0)` succeeds (or EPERM) and the process
  executable name contains `claude` (pid reuse guard). Otherwise the file is ignored.
- **Commands verified:** `codex fork`, `codex archive`, `codex unarchive`, `codex delete`, and
  `claude --resume <id> --fork-session` all exist in the installed versions.
- **Codex titles and archive scope.** Title = `thread_name` from `session_index.jsonl`; when the
  index lacks the id or the name is empty, fall back to the first user message in the rollout,
  then "Untitled session". Archived rollouts (`archived_sessions/`) are scanned only when "Show
  archived" is on.
- **Claude titles.** Prefer the live file's `name` when present; else the first real user prompt
  from the transcript head; else a `summary` line; else "Untitled session". Read at most the first
  64 KiB of each transcript.
- **Claude delete scope.** Move the transcript `.jsonl` and, if present, its sibling
  `<sessionId>/` folder (subagent transcripts) to the Trash. Nothing else is touched.
- **Claude archive storage.** A JSON list of session ids in WarpOss's state dir
  (`state_dir()/session_history/archived.json`), so it survives upgrades and stays local.
- **Open failures.** Missing working directory: toast "That project folder no longer exists"
  and no tab. Unsafe id (fails `is_safe_session_id`) or missing binary: toast, no tab.
- **Cold open.** If the first scan has not finished, show what is loaded so far with an
  "Indexing sessions…" line at the top. Target: popover renders on the next frame; a full cold
  scan of about 5,600 files finishes in a few seconds in the background.
- **Grouping.** Working = live and busy. Live-but-idle sessions sit at the top of Done with a
  "running" dot unless "Show idle running sessions in Working" is on. View toggles persist in
  WarpOss settings. Rows may move between groups on the 3 s re-poll.
- **Filter** matches title, folder and session id.

## Calls made by Claude (user can override)

- Claude archive is WarpOss-only; Claude delete moves to Trash rather than unlinking.
- Fork instead of resume for sessions running elsewhere.
- Live status polls every 3 s while open; nothing polls while closed.
- No host picker; "Group by priority" from the screenshot is dropped (there is no priority).

## Left to the builder

- Exact eye icon asset (reuse an existing `Icon` if one fits, else add an SVG).
- Popover size and max rows before scrolling.
- Whether to persist the index cache to disk.
- Keybinding default (none is fine).
