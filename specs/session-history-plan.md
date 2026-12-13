# Session History Popup Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** An eye icon in the WarpOss header toolbar opens a popover listing Claude Code and Codex sessions on this Mac (Working / Done), with open, archive and delete.

**Architecture:** Pure parsing and grouping functions in a new `app/src/workspace/view/session_history/` module; a singleton `SessionHistoryModel` that scans in the background with an mtime cache and polls live state only while the popover is open; a `SessionHistoryView` popover wired into the workspace like `NotificationMailboxView`.

**Tech Stack:** Rust, WarpUI, chrono, serde_json, `command::r#async::Command`, objc2-foundation (`NSFileManager trashItemAtURL`).

**Spec:** `specs/session-history.md` (read it first; its "Resolved details" section pins the behaviour).

## Global Constraints

- Gate everything on `FeatureFlag::LocalOnlyNoAccount` and macOS (`cfg!(target_os = "macos")`); flag off = no change.
- Never read `~/.claude/sessions/*.key`, Keychain, auth or token files.
- `std::process::Command` and `std::time::Instant` are banned by clippy.
- Follow AGENTS.md: `ctx` last, no wildcard `_` in matches, inline format args, "why"-only comments, tests in `*_tests.rs` via `#[cfg(test)] #[path = "..."] mod tests;`.
- No em dashes in code, comments or UI strings.
- Do not commit; the coordinator commits.

## Review Focus

- Malformed or truncated JSONL lines (half-written transcript): skip the line, never panic. Pinned in Task 1.
- A huge first line in a transcript: the 64 KiB head bound must hold. Pinned in Task 1.
- A Claude live file whose pid was reused by a non-claude process: treated as not live. Pinned in Task 2.
- Session ids with shell metacharacters reaching a command: rejected before any command is built. Pinned in Task 4.
- Working directory removed since the session ran: toast, no tab. Pinned in Task 4.

---

### Task 1: Parsing

**Files:**
- Create: `app/src/workspace/view/session_history/mod.rs` (module decls only for now), `parse.rs`, `parse_tests.rs`
- Modify: `app/src/workspace/view.rs` module list (add `mod session_history;` next to `mod imirror;`, behind the same cfg as imirror if any)

**Interfaces:**
- Produces:
  - `pub const HEAD_LIMIT: usize = 64 * 1024;`
  - `pub struct ClaudeTranscriptHead { pub title: Option<String>, pub cwd: Option<String> }`
  - `pub fn parse_claude_transcript_head(head: &str) -> ClaudeTranscriptHead`. Title = first `type == "user"` line whose `message.content` is a plain string or the first text part, skipping lines with `isMeta: true`, tool results, and content starting with `<command-` or `<local-command`; fallback to the first `type == "summary"` line's `summary`. Title trimmed, collapsed to one line, max 120 chars. `cwd` = first line carrying a string `cwd`.
  - `pub struct ClaudeLiveFile { pub pid: u32, pub session_id: String, pub cwd: Option<String>, pub busy: bool, pub entrypoint: Option<String>, pub name: Option<String> }`
  - `pub fn parse_claude_live_file(json: &str) -> Option<ClaudeLiveFile>` (`status == "busy"` means busy; anything else idle; missing pid or sessionId = None)
  - `pub struct CodexIndexEntry { pub id: String, pub thread_name: Option<String>, pub updated_at: Option<DateTime<Utc>> }`
  - `pub fn parse_codex_index(contents: &str) -> HashMap<String, CodexIndexEntry>` (later lines for the same id win; empty names become None)
  - `pub fn codex_first_user_message(head: &str) -> Option<String>` (title fallback; same one-line/120-char rule)
  - Codex `session_meta` parsing: reuse `crate::terminal::agent_handoff::locate::parse_codex_session_meta`.

- [ ] **Step 1: Write failing tests** in `parse_tests.rs`: `claude_title_skips_meta_and_commands`, `claude_title_falls_back_to_summary`, `claude_head_tolerates_truncated_last_line` (input cut mid-JSON still yields the title from earlier lines), `claude_title_truncates_to_120_chars`, `claude_cwd_from_first_line_with_cwd`, `live_file_busy_and_idle`, `live_file_missing_pid_is_none`, `codex_index_last_line_wins_and_empty_name_is_none`, `codex_first_user_message_found`.
- [ ] **Step 2:** Run `cargo test -q -p warp --lib --features local_only_no_account -- session_history` and confirm they fail to compile or fail.
- [ ] **Step 3:** Implement the functions above.
- [ ] **Step 4:** Re-run; expect all pass.

### Task 2: Records, liveness and grouping

**Files:**
- Create: `session_history/records.rs`, `records_tests.rs`

**Interfaces:**
- Consumes: Task 1 types.
- Produces:
  - `#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum SessionAgent { Claude, Codex }`
  - `pub enum LiveState { InWarpPane { terminal_view_id: EntityId, busy: bool }, Elsewhere { busy: bool }, PossiblyElsewhere }`
  - `pub struct SessionRecord { pub agent: SessionAgent, pub session_id: String, pub title: String, pub cwd: Option<String>, pub updated_at: DateTime<Utc>, pub archived: bool, pub live: Option<LiveState>, pub transcript_path: Option<PathBuf> }`
  - `pub const CODEX_RECENT_WRITE: chrono::Duration` = 2 minutes.
  - `pub fn claude_live_is_valid(file: &ClaudeLiveFile, is_alive: impl Fn(u32) -> bool, exe_name: impl Fn(u32) -> Option<String>) -> bool` (alive and exe name contains `claude`)
  - `pub fn codex_possibly_elsewhere(modified: DateTime<Utc>, now: DateTime<Utc>) -> bool`
  - `pub struct ViewOptions { pub show_archived: bool, pub idle_in_working: bool, pub group_by_project: bool }`
  - `pub struct Grouped { pub working: Vec<SessionRecord>, pub done: Vec<SessionRecord> }` (when `group_by_project`, each list is sorted by project folder then recency; otherwise by `updated_at` desc)
  - `pub fn group(records: &[SessionRecord], filter: &str, options: &ViewOptions) -> Grouped`. Working = live and busy, plus live idle when `idle_in_working`. Done = the rest, with live-idle rows first. Archived hidden unless `show_archived`. Filter matches title, folder name and session id, case-insensitive.
  - `pub fn untitled() -> &'static str` returning `"Untitled session"`.
  - `pub fn real_exe_name(pid: u32) -> Option<String>` (macOS `libc::proc_pidpath`, file name only) and `pub fn pid_alive(pid: u32) -> bool` (`kill(pid, 0) == 0 || errno == EPERM`).

- [ ] **Step 1: Failing tests:** `pid_reuse_by_other_process_is_not_live`, `dead_pid_is_not_live`, `codex_recent_write_is_possibly_elsewhere` (1 min ago true, 3 min ago false), `busy_goes_to_working_idle_to_done_top`, `idle_in_working_option`, `archived_hidden_unless_option`, `filter_matches_title_folder_and_id`, `done_sorted_newest_first`.
- [ ] **Step 2:** Run the tests and confirm they fail.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Re-run; expect all pass.

### Task 3: SessionHistoryModel (scan, cache, live poll, archive store)

**Files:**
- Create: `session_history/model.rs`, `model_tests.rs`, `session_history/archive_store.rs`, `archive_store_tests.rs`
- Modify: wherever other WarpOss singletons are registered (see how `AgentHandoffModel` is registered from `app/src/lib.rs`) to register `SessionHistoryModel` when the flag is on.

**Interfaces:**
- Consumes: Tasks 1-2; `CLIAgentSessionsModel` (`session(terminal_view_id)`, `CLIAgentSessionContext { session_id, transcript_path, cwd }`); `agent_handoff::locate::{find_codex_rollout_since, find_codex_rollout_by_id, codex_day_dirs}`; `warp_core::paths::state_dir()`.
- Produces:
  - `pub struct ArchiveStore` with `pub fn load(path: &Path) -> Self`, `pub fn contains(&self, id: &str) -> bool`, `pub fn set(&mut self, id: &str, archived: bool)`, `pub fn save(&self, path: &Path) -> io::Result<()>` (JSON array, written atomically via temp file + rename, mode 0600). Path: `state_dir().join("session_history/archived.json")`.
  - `pub fn files_to_reread(cache: &HashMap<PathBuf, (SystemTime, u64)>, current: &[(PathBuf, SystemTime, u64)]) -> Vec<PathBuf>` (new or changed mtime/size).
  - `pub struct SessionHistoryModel` (singleton entity) with `pub fn records(&self) -> &[SessionRecord]`, `pub fn is_indexing(&self) -> bool`, `pub fn refresh(&mut self, ctx)`, `pub fn set_popover_open(&mut self, open: bool, ctx)` (starts or stops a 3 s live poll using `Timer::after`, re-arming only while open), `pub fn set_archived_local(&mut self, id: &str, archived: bool, ctx)`. Emits `SessionHistoryEvent::Changed`.
  - Startup: one background scan (via `ctx.spawn` with the blocking work in the future) of `~/.claude/projects/*/*.jsonl` (read up to `HEAD_LIMIT` bytes each), `$CODEX_HOME/session_index.jsonl`, and Codex rollouts (`sessions/` always, `archived_sessions/` too; mark those archived). Results applied incrementally so `is_indexing` and partial records are visible.
  - In-pane matching on each refresh and poll: for each pane in `CLIAgentSessionsModel` running Claude, use `context.session_id`; for Codex, find the rollout via `find_codex_rollout_since(cwd, pane start)` and use its id; unmatched Codex panes become a record titled `Codex in <folder>` with `InWarpPane`.

- [ ] **Step 1: Failing tests:** `archive_store_round_trip` (tempdir), `archive_store_missing_file_is_empty`, `files_to_reread_detects_new_and_changed`, and a pure `merge_records` test if you factor merging out (claude live overrides history row; in-pane overrides elsewhere).
- [ ] **Step 2:** Run and confirm failure.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Re-run; expect pass.

### Task 4: Actions (open, archive, delete)

**Files:**
- Create: `session_history/actions.rs`, `actions_tests.rs`

**Interfaces:**
- Consumes: `SessionRecord`, `LiveState`; `agent_handoff::commands` (make `is_safe_session_id` `pub(crate)` and reuse it); `settings_view::cli_agent_versions::resolve_program` and `LocalShellState::interactive_path_env_var` (as the remote-control code in `agent_handoff/remote_control.rs` does).
- Produces:
  - `pub enum OpenPlan { FocusPane(EntityId), NewTab { cwd: PathBuf, command: String } }`
  - `pub enum OpenError { MissingFolder, UnsafeId, NoFolder }` with user-facing `Display` text: `"That project folder no longer exists"`, `"This session id can't be opened safely"`, `"This session has no project folder"`.
  - `pub fn plan_open(record: &SessionRecord, dir_exists: impl Fn(&Path) -> bool) -> Result<OpenPlan, OpenError>`. Commands: Claude resume `claude --resume <id>`, Claude fork `claude --resume <id> --fork-session`, Codex resume `codex resume <id>`, Codex fork `codex fork <id>`. Fork when `live` is `Elsewhere` or `PossiblyElsewhere`; focus when `InWarpPane`; resume when `None`.
  - `pub fn can_archive_or_delete(record: &SessionRecord) -> bool` (false when `live.is_some()`).
  - `pub async fn codex_session_command(verb: CodexVerb, id: &str, interactive_path: Option<String>) -> Result<(), String>` with `pub enum CodexVerb { Archive, Unarchive, Delete }` running `codex archive|unarchive|delete <id>`, 60 s timeout, error = last non-empty stderr line.
  - `pub fn trash_claude_session(transcript: &Path) -> Result<(), String>` moving the `.jsonl` and sibling `<stem>/` folder (if present) to the Trash with `NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error` (objc2-foundation; add the needed feature to `app/Cargo.toml` only if missing).

- [ ] **Step 1: Failing tests:** `open_in_pane_focuses`, `open_not_running_resumes_claude_and_codex` (exact command strings), `open_elsewhere_forks_claude_and_codex`, `open_possibly_elsewhere_forks`, `open_missing_folder_errors`, `open_unsafe_id_errors` (id `abc; rm -rf ~`), `live_sessions_cannot_be_archived_or_deleted`, `trash_moves_transcript_and_sibling_dir` (tempdir; `#[cfg(target_os = "macos")]`; assert source paths no longer exist).
- [ ] **Step 2:** Run and confirm failure.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Re-run; expect pass.

### Task 5: Popover view and workspace wiring

**Files:**
- Create: `session_history/view.rs`
- Modify: `app/src/workspace/header_toolbar_item.rs` (+ `_tests.rs`), `app/src/workspace/view.rs`, `app/src/workspace/action.rs`, `app/src/workspace/util.rs` (mouse state), Command Palette registration where the iMirror/Linear toggles are registered, WarpOss settings for the three `ViewOptions` toggles (follow how `show_activity_indicator` was added in `tab_settings.rs`).

**Interfaces:**
- Consumes: Tasks 2-4.
- Produces:
  - `HeaderToolbarItemKind::SessionHistory` (label `"Sessions"`, `Icon::Eye`), `pub fn is_session_history_supported() -> bool` (same gate as iMirror), included in WarpOss defaults next to Notifications; old saved configs still deserialize.
  - `WorkspaceAction::ToggleSessionHistory`, binding name `workspace:toggle_session_history` (no default key), palette entry "Toggle session history".
  - `SessionHistoryView` emits `SessionHistoryViewEvent::{Close, FocusPane(EntityId), OpenInNewTab { cwd: PathBuf, command: String }, Toast(String)}`. The workspace handles `OpenInNewTab` with `open_directory_in_new_tab(cwd)` then `execute_command_or_set_pending(&command)` on the new tab's terminal view, and `FocusPane` with `focus_terminal_view_locally`.
  - Layout, anchored below the eye button with a `SavePosition` id `workspace:session_history`, like the notifications mailbox popover: width 380, max height 520 with scrolling. Header: "Sessions", filter input, view-menu button (checkable items: Show archived, Show idle running sessions in Working, Group by project). Sections "Working" and "Done" (hide a section when empty). Row: agent icon (`CLIAgent::Claude`/`Codex` icons used by the footer), title (one line, ellipsized), folder name and relative age (`1m`, `6m`, `1d`), live-idle dot, hover `•••` menu: Archive or Unarchive, Delete (disabled per `can_archive_or_delete`). Delete opens a confirm dialog: "Delete this session? Claude sessions go to the Trash; Codex sessions are deleted with codex delete." "Indexing sessions…" line while `is_indexing`. Empty state "No sessions yet". Escape and clicking outside close it.
  - Calls `SessionHistoryModel::set_popover_open(true/false)` on open/close.

- [ ] **Step 1: Failing test** in `header_toolbar_item_tests.rs`: `session_history_follows_local_only_flag_on_macos` and `saved_configs_without_session_history_still_deserialize` (mirror the iMirror tests).
- [ ] **Step 2:** Run and confirm failure.
- [ ] **Step 3:** Implement the view and wiring.
- [ ] **Step 4:** Run all checks:
  - `cargo test -q -p warp --lib --features local_only_no_account -- session_history header_toolbar`
  - `cargo clippy -q -p warp --all-targets --tests --features local_only_no_account -- -D warnings`
  - `cargo clippy -q -p warp --all-targets --tests -- -D warnings`
  - then `rustfmt --edition 2024` on changed files only.
