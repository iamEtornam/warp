//! Background index of Claude Code and Codex sessions on this Mac, with a live overlay that is
//! polled only while the popover is open.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use warpui::r#async::{SpawnedFutureHandle, Timer};
use warpui::{Entity, EntityId, ModelContext, ModelSpawner, SingletonEntity};

use super::archive_store::{ArchiveStore, archive_store_path};
use super::parse::{
    ClaudeLiveFile, CodexIndexEntry, HEAD_LIMIT, codex_first_user_message, parse_claude_live_file,
    parse_claude_transcript_head, parse_codex_index,
};
use super::records::{
    LiveState, SessionAgent, SessionRecord, claude_live_is_valid, codex_possibly_elsewhere,
    pid_alive, real_exe_name, untitled,
};
use crate::terminal::CLIAgent;
use crate::terminal::agent_handoff::locate::{
    find_codex_rollout_since, newest_claude_transcript, parse_codex_session_meta, read_first_line,
};
use crate::terminal::cli_agent_sessions::{
    CLIAgentSessionStatus, CLIAgentSessionsModel, CLIAgentSessionsModelEvent,
};

const LIVE_POLL_INTERVAL: Duration = Duration::from_secs(3);
/// Files parsed per hop to the main thread, so partial results appear while the scan runs.
const BATCH_SIZE: usize = 200;
const UUID_LEN: usize = 36;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionHistoryEvent {
    Changed,
}

/// Files whose mtime or size differs from the cache, or that the cache has not seen.
pub fn files_to_reread(
    cache: &HashMap<PathBuf, (SystemTime, u64)>,
    current: &[(PathBuf, SystemTime, u64)],
) -> Vec<PathBuf> {
    current
        .iter()
        .filter(|(path, mtime, size)| cache.get(path) != Some(&(*mtime, *size)))
        .map(|(path, _, _)| path.clone())
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneSession {
    pub terminal_view_id: EntityId,
    pub agent: SessionAgent,
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    pub busy: bool,
}

#[derive(Clone, Debug, Default)]
pub struct LiveSnapshot {
    pub claude_files: Vec<ClaudeLiveFile>,
    pub panes: Vec<PaneSession>,
}

/// Overlays live state on the history rows. A pane beats a Claude live file, which beats the
/// Codex recent-write guess. Live sessions with no history row yet get a row of their own.
pub fn merge_records(
    base: &[SessionRecord],
    live: &LiveSnapshot,
    now: DateTime<Utc>,
) -> Vec<SessionRecord> {
    let pane_for = |agent: SessionAgent, id: &str| {
        live.panes
            .iter()
            .find(|pane| pane.agent == agent && pane.session_id.as_deref() == Some(id))
    };
    let claude_file_for = |id: &str| live.claude_files.iter().find(|file| file.session_id == id);

    let mut merged: Vec<SessionRecord> = base
        .iter()
        .map(|record| {
            let mut record = record.clone();
            let claude_file = match record.agent {
                SessionAgent::Claude => claude_file_for(&record.session_id),
                SessionAgent::Codex => None,
            };
            if let Some(name) = claude_file.and_then(|file| file.name.as_deref())
                && !name.trim().is_empty()
            {
                record.title = name.trim().to_owned();
            }
            record.live = if let Some(pane) = pane_for(record.agent, &record.session_id) {
                Some(LiveState::InWarpPane {
                    terminal_view_id: pane.terminal_view_id,
                    busy: pane.busy,
                })
            } else if let Some(file) = claude_file {
                Some(LiveState::Elsewhere { busy: file.busy })
            } else if record.agent == SessionAgent::Codex
                && codex_possibly_elsewhere(record.updated_at, now)
            {
                Some(LiveState::PossiblyElsewhere)
            } else {
                None
            };
            record
        })
        .collect();

    let known: HashSet<(SessionAgent, &str)> = base
        .iter()
        .map(|record| (record.agent, record.session_id.as_str()))
        .collect();

    for pane in &live.panes {
        if pane
            .session_id
            .as_deref()
            .is_some_and(|id| known.contains(&(pane.agent, id)))
        {
            continue;
        }
        let folder = pane
            .cwd
            .as_deref()
            .and_then(|cwd| Path::new(cwd).file_name())
            .map_or_else(
                || "terminal".to_owned(),
                |n| n.to_string_lossy().into_owned(),
            );
        let agent_name = match pane.agent {
            SessionAgent::Claude => "Claude",
            SessionAgent::Codex => "Codex",
        };
        merged.push(SessionRecord {
            agent: pane.agent,
            session_id: pane
                .session_id
                .clone()
                .unwrap_or_else(|| format!("pane:{}", pane.terminal_view_id)),
            title: format!("{agent_name} in {folder}"),
            cwd: pane.cwd.clone(),
            updated_at: now,
            archived: false,
            live: Some(LiveState::InWarpPane {
                terminal_view_id: pane.terminal_view_id,
                busy: pane.busy,
            }),
            transcript_path: None,
        });
    }

    for file in &live.claude_files {
        let covered = known.contains(&(SessionAgent::Claude, file.session_id.as_str()))
            || pane_for(SessionAgent::Claude, &file.session_id).is_some();
        if covered {
            continue;
        }
        merged.push(SessionRecord {
            agent: SessionAgent::Claude,
            session_id: file.session_id.clone(),
            title: file
                .name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| untitled().to_owned()),
            cwd: file.cwd.clone(),
            updated_at: now,
            archived: false,
            live: Some(LiveState::Elsewhere { busy: file.busy }),
            transcript_path: None,
        });
    }

    merged.sort_by_key(|record| std::cmp::Reverse(record.updated_at));
    merged
}

#[derive(Clone, Debug)]
pub struct Roots {
    pub home: PathBuf,
    pub claude_projects: PathBuf,
    pub claude_sessions: PathBuf,
    pub codex_home: PathBuf,
}

impl Roots {
    pub fn from_env() -> Option<Self> {
        let home = dirs::home_dir()?;
        let codex_home = std::env::var_os("CODEX_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".codex"));
        Some(Self {
            claude_projects: home.join(".claude/projects"),
            claude_sessions: home.join(".claude/sessions"),
            codex_home,
            home,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Claude,
    Codex { archived: bool },
}

#[derive(Clone, Debug)]
pub struct SourceFile {
    pub path: PathBuf,
    pub mtime: SystemTime,
    pub size: u64,
    pub kind: FileKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryItem {
    pub agent: SessionAgent,
    pub session_id: String,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub archived: bool,
    pub path: PathBuf,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug)]
struct CachedFile {
    mtime: SystemTime,
    size: u64,
    item: Option<HistoryItem>,
}

fn is_rollout_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(".jsonl"))
}

fn source_file(path: PathBuf, kind: FileKind) -> Option<SourceFile> {
    let metadata = fs::metadata(&path).ok()?;
    Some(SourceFile {
        mtime: metadata.modified().ok()?,
        size: metadata.len(),
        path,
        kind,
    })
}

fn claude_files(projects: &Path) -> Vec<SourceFile> {
    let Ok(project_dirs) = fs::read_dir(projects) else {
        return Vec::new();
    };
    project_dirs
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| fs::read_dir(entry.path()).ok())
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .filter_map(|path| source_file(path, FileKind::Claude))
        .collect()
}

fn codex_files(root: &Path, archived: bool) -> Vec<SourceFile> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                stack.push(path);
            } else if is_rollout_file(&path)
                && let Some(file) = source_file(path, FileKind::Codex { archived })
            {
                files.push(file);
            }
        }
    }
    files
}

pub fn enumerate_files(roots: &Roots) -> Vec<SourceFile> {
    let mut files = claude_files(&roots.claude_projects);
    files.extend(codex_files(&roots.codex_home.join("sessions"), false));
    files.extend(codex_files(
        &roots.codex_home.join("archived_sessions"),
        true,
    ));
    files
}

fn read_head(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(HEAD_LIMIT as u64).read_to_end(&mut bytes))
        .map_err(|error| log::debug!("Couldn't read {}: {error}", path.display()))
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The id from a `rollout-<timestamp>-<uuid>.jsonl` file name.
fn codex_id_from_file_name(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let start = stem.len().checked_sub(UUID_LEN)?;
    stem.get(start..).map(str::to_owned)
}

pub fn read_item(file: &SourceFile) -> Option<HistoryItem> {
    let updated_at = DateTime::<Utc>::from(file.mtime);
    let head = read_head(&file.path)?;
    match file.kind {
        FileKind::Claude => {
            let parsed = parse_claude_transcript_head(&head);
            Some(HistoryItem {
                agent: SessionAgent::Claude,
                session_id: file.path.file_stem()?.to_str()?.to_owned(),
                cwd: parsed.cwd,
                title: parsed.title,
                archived: false,
                path: file.path.clone(),
                updated_at,
            })
        }
        FileKind::Codex { archived } => {
            let meta = read_first_line(&file.path)
                .ok()
                .and_then(|line| parse_codex_session_meta(&line));
            let (session_id, cwd) = match meta {
                Some(meta) => (meta.id, Some(meta.cwd)),
                None => (codex_id_from_file_name(&file.path)?, None),
            };
            Some(HistoryItem {
                agent: SessionAgent::Codex,
                session_id,
                cwd,
                title: codex_first_user_message(&head),
                archived,
                path: file.path.clone(),
                updated_at,
            })
        }
    }
}

fn read_codex_index(codex_home: &Path) -> HashMap<String, CodexIndexEntry> {
    fs::read_to_string(codex_home.join("session_index.jsonl"))
        .map(|contents| parse_codex_index(&contents))
        .unwrap_or_default()
}

/// Rows for every cached history file. A session seen in two files keeps its newest one.
pub fn build_base(
    items: impl IntoIterator<Item = HistoryItem>,
    codex_index: &HashMap<String, CodexIndexEntry>,
    archive: &ArchiveStore,
) -> Vec<SessionRecord> {
    let mut rows: HashMap<(SessionAgent, String), SessionRecord> = HashMap::new();
    for item in items {
        let (title, archived) = match item.agent {
            SessionAgent::Claude => (item.title, archive.contains(&item.session_id)),
            SessionAgent::Codex => (
                codex_index
                    .get(&item.session_id)
                    .and_then(|entry| entry.thread_name.clone())
                    .or(item.title),
                item.archived,
            ),
        };
        let record = SessionRecord {
            agent: item.agent,
            session_id: item.session_id.clone(),
            title: title.unwrap_or_else(|| untitled().to_owned()),
            cwd: item.cwd,
            updated_at: item.updated_at,
            archived,
            live: None,
            transcript_path: Some(item.path),
        };
        let key = (item.agent, item.session_id);
        match rows.get(&key) {
            Some(existing) if existing.updated_at >= record.updated_at => {}
            Some(_) | None => {
                rows.insert(key, record);
            }
        }
    }
    rows.into_values().collect()
}

/// Live files whose process is still a running `claude`. Only `*.json` files are opened; the
/// folder also holds key files that are never read.
pub fn read_claude_live_files(
    sessions_dir: &Path,
    is_alive: impl Fn(u32) -> bool,
    exe_name: impl Fn(u32) -> Option<String>,
) -> Vec<ClaudeLiveFile> {
    let Ok(entries) = fs::read_dir(sessions_dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|path| fs::read_to_string(path).ok())
        .filter_map(|contents| parse_claude_live_file(&contents))
        .filter(|file| claude_live_is_valid(file, &is_alive, &exe_name))
        .collect()
}

fn resolve_pane_session(home: &Path, pane: &PaneSession, started_at: SystemTime) -> Option<String> {
    let cwd = pane.cwd.as_deref()?;
    match pane.agent {
        SessionAgent::Claude => newest_claude_transcript(home, cwd, started_at)?
            .file_stem()?
            .to_str()
            .map(str::to_owned),
        SessionAgent::Codex => {
            find_codex_rollout_since(home, cwd, started_at).map(|(_, meta)| meta.id)
        }
    }
}

struct ScanOutcome {
    present: HashSet<PathBuf>,
    codex_index: HashMap<String, CodexIndexEntry>,
    archive: Option<ArchiveStore>,
}

async fn run_scan(
    roots: Roots,
    known: HashMap<PathBuf, (SystemTime, u64)>,
    load_archive: bool,
    spawner: ModelSpawner<SessionHistoryModel>,
) -> ScanOutcome {
    let files = enumerate_files(&roots);
    let current: Vec<_> = files
        .iter()
        .map(|file| (file.path.clone(), file.mtime, file.size))
        .collect();
    let stale: HashSet<PathBuf> = files_to_reread(&known, &current).into_iter().collect();
    let changed: Vec<&SourceFile> = files
        .iter()
        .filter(|file| stale.contains(&file.path))
        .collect();
    for chunk in changed.chunks(BATCH_SIZE) {
        let batch: Vec<(PathBuf, CachedFile)> = chunk
            .iter()
            .map(|file| {
                let cached = CachedFile {
                    mtime: file.mtime,
                    size: file.size,
                    item: read_item(file),
                };
                (file.path.clone(), cached)
            })
            .collect();
        if spawner
            .spawn(move |me, ctx| me.apply_batch(batch, ctx))
            .await
            .is_err()
        {
            break;
        }
    }
    ScanOutcome {
        present: files.into_iter().map(|file| file.path).collect(),
        codex_index: read_codex_index(&roots.codex_home),
        archive: load_archive.then(|| ArchiveStore::load(&archive_store_path())),
    }
}

struct LivePoll {
    claude_files: Vec<ClaudeLiveFile>,
    panes: Vec<(PaneSession, SystemTime)>,
}

fn poll_live_blocking(roots: Option<Roots>, panes: Vec<(PaneSession, SystemTime)>) -> LivePoll {
    let Some(roots) = roots else {
        return LivePoll {
            claude_files: Vec::new(),
            panes,
        };
    };
    let panes = panes
        .into_iter()
        .map(|(mut pane, started_at)| {
            if pane.session_id.is_none() {
                pane.session_id = resolve_pane_session(&roots.home, &pane, started_at);
            }
            (pane, started_at)
        })
        .collect();
    LivePoll {
        claude_files: read_claude_live_files(&roots.claude_sessions, pid_alive, real_exe_name),
        panes,
    }
}

/// Every Claude Code and Codex session on this Mac, newest first.
pub struct SessionHistoryModel {
    cache: HashMap<PathBuf, CachedFile>,
    codex_index: HashMap<String, CodexIndexEntry>,
    archive: ArchiveStore,
    archive_loaded: bool,
    base: Vec<SessionRecord>,
    live: LiveSnapshot,
    records: Vec<SessionRecord>,
    scanning: bool,
    rescan_queued: bool,
    popover_open: bool,
    poll_generation: u64,
    poll_timer: Option<SpawnedFutureHandle>,
    /// When each pane's agent was first seen, standing in for the agent's start time.
    pane_started: HashMap<EntityId, SystemTime>,
    pane_sessions: HashMap<EntityId, String>,
}

impl Entity for SessionHistoryModel {
    type Event = SessionHistoryEvent;
}

impl SingletonEntity for SessionHistoryModel {}

impl SessionHistoryModel {
    pub fn new(ctx: &mut ModelContext<Self>) -> Self {
        ctx.subscribe_to_model(&CLIAgentSessionsModel::handle(ctx), |me, _, event, ctx| {
            me.handle_agent_event(event, ctx);
        });
        let mut model = Self {
            cache: HashMap::new(),
            codex_index: HashMap::new(),
            archive: ArchiveStore::default(),
            archive_loaded: false,
            base: Vec::new(),
            live: LiveSnapshot::default(),
            records: Vec::new(),
            scanning: false,
            rescan_queued: false,
            popover_open: false,
            poll_generation: 0,
            poll_timer: None,
            pane_started: HashMap::new(),
            pane_sessions: HashMap::new(),
        };
        model.refresh(ctx);
        model
    }

    pub fn records(&self) -> &[SessionRecord] {
        &self.records
    }

    pub fn is_indexing(&self) -> bool {
        self.scanning
    }

    /// Re-stats every transcript and re-reads only the ones that changed.
    pub fn refresh(&mut self, ctx: &mut ModelContext<Self>) {
        if self.scanning {
            self.rescan_queued = true;
            return;
        }
        let Some(roots) = Roots::from_env() else {
            log::warn!("No home directory, so session history is empty");
            return;
        };
        self.scanning = true;
        let known = self
            .cache
            .iter()
            .map(|(path, cached)| (path.clone(), (cached.mtime, cached.size)))
            .collect();
        let load_archive = !self.archive_loaded;
        let spawner = ctx.spawner();
        ctx.spawn(
            run_scan(roots, known, load_archive, spawner),
            |me, outcome, ctx| me.finish_scan(outcome, ctx),
        );
        ctx.emit(SessionHistoryEvent::Changed);
    }

    /// Live status is polled every 3 seconds, and only while the popover is open.
    pub fn set_popover_open(&mut self, open: bool, ctx: &mut ModelContext<Self>) {
        if open == self.popover_open {
            return;
        }
        self.popover_open = open;
        self.poll_generation += 1;
        if open {
            self.refresh(ctx);
            self.poll_live(ctx);
        } else if let Some(timer) = self.poll_timer.take() {
            timer.abort();
        }
    }

    pub fn set_archived_local(&mut self, id: &str, archived: bool, ctx: &mut ModelContext<Self>) {
        self.archive.set(id, archived);
        self.rebuild(true, ctx);
        let store = self.archive.clone();
        ctx.spawn(
            async move { store.save(&archive_store_path()) },
            |_, result, _| {
                if let Err(error) = result {
                    log::warn!("Couldn't save the archived sessions list: {error}");
                }
            },
        );
    }

    fn handle_agent_event(
        &mut self,
        event: &CLIAgentSessionsModelEvent,
        ctx: &mut ModelContext<Self>,
    ) {
        match event {
            CLIAgentSessionsModelEvent::Started {
                terminal_view_id, ..
            } => {
                self.pane_started
                    .insert(*terminal_view_id, SystemTime::now());
                self.pane_sessions.remove(terminal_view_id);
            }
            CLIAgentSessionsModelEvent::Ended {
                terminal_view_id, ..
            } => {
                self.pane_started.remove(terminal_view_id);
                self.pane_sessions.remove(terminal_view_id);
                if self.popover_open {
                    self.poll_live_now(ctx);
                }
            }
            CLIAgentSessionsModelEvent::StatusChanged { .. }
            | CLIAgentSessionsModelEvent::InputSessionChanged { .. }
            | CLIAgentSessionsModelEvent::SessionUpdated { .. } => {}
        }
    }

    fn apply_batch(&mut self, batch: Vec<(PathBuf, CachedFile)>, ctx: &mut ModelContext<Self>) {
        self.cache.extend(batch);
        self.rebuild(true, ctx);
    }

    fn finish_scan(&mut self, outcome: ScanOutcome, ctx: &mut ModelContext<Self>) {
        self.scanning = false;
        self.cache.retain(|path, _| outcome.present.contains(path));
        self.codex_index = outcome.codex_index;
        if let Some(mut loaded) = outcome.archive {
            for id in self.archive.ids() {
                loaded.set(id, true);
            }
            self.archive = loaded;
            self.archive_loaded = true;
        }
        self.rebuild(true, ctx);
        if std::mem::take(&mut self.rescan_queued) {
            self.refresh(ctx);
        }
    }

    /// Reads live files and matches panes in the background, then re-arms the 3 second timer if
    /// the popover is still open.
    fn poll_live(&mut self, ctx: &mut ModelContext<Self>) {
        let generation = self.poll_generation;
        let panes = self.pane_inputs(ctx);
        let roots = Roots::from_env();
        ctx.spawn(
            async move { poll_live_blocking(roots, panes) },
            move |me, poll, ctx| {
                me.apply_live_poll(poll, ctx);
                if me.popover_open && me.poll_generation == generation {
                    me.arm_poll_timer(generation, ctx);
                }
            },
        );
    }

    /// An out-of-cycle poll that leaves the running timer alone.
    fn poll_live_now(&mut self, ctx: &mut ModelContext<Self>) {
        let panes = self.pane_inputs(ctx);
        let roots = Roots::from_env();
        ctx.spawn(
            async move { poll_live_blocking(roots, panes) },
            |me, poll, ctx| me.apply_live_poll(poll, ctx),
        );
    }

    fn arm_poll_timer(&mut self, generation: u64, ctx: &mut ModelContext<Self>) {
        self.poll_timer = Some(ctx.spawn(
            async {
                Timer::after(LIVE_POLL_INTERVAL).await;
            },
            move |me, _, ctx| {
                if me.popover_open && me.poll_generation == generation {
                    me.poll_live(ctx);
                }
            },
        ));
    }

    fn pane_inputs(&mut self, ctx: &ModelContext<Self>) -> Vec<(PaneSession, SystemTime)> {
        let mut panes = Vec::new();
        let mut open_panes = HashSet::new();
        for (terminal_view_id, session) in CLIAgentSessionsModel::as_ref(ctx).sessions() {
            if session.is_remote() {
                continue;
            }
            let agent = match session.agent {
                CLIAgent::Claude => SessionAgent::Claude,
                CLIAgent::Codex => SessionAgent::Codex,
                CLIAgent::Gemini
                | CLIAgent::Amp
                | CLIAgent::Droid
                | CLIAgent::OpenCode
                | CLIAgent::Copilot
                | CLIAgent::Pi
                | CLIAgent::OhMyPi
                | CLIAgent::Auggie
                | CLIAgent::CursorCli
                | CLIAgent::Goose
                | CLIAgent::Hermes
                | CLIAgent::Vibe
                | CLIAgent::Antigravity
                | CLIAgent::Grok
                | CLIAgent::Kiro
                | CLIAgent::Muse
                | CLIAgent::WarpTui
                | CLIAgent::Unknown => continue,
            };
            open_panes.insert(terminal_view_id);
            let session_id = session
                .session_context
                .session_id
                .clone()
                .or_else(|| self.pane_sessions.get(&terminal_view_id).cloned());
            let started_at = *self
                .pane_started
                .entry(terminal_view_id)
                .or_insert(SystemTime::UNIX_EPOCH);
            panes.push((
                PaneSession {
                    terminal_view_id,
                    agent,
                    session_id,
                    cwd: session.session_context.cwd.clone(),
                    busy: matches!(session.status, CLIAgentSessionStatus::InProgress),
                },
                started_at,
            ));
        }
        self.pane_sessions.retain(|id, _| open_panes.contains(id));
        panes
    }

    fn apply_live_poll(&mut self, poll: LivePoll, ctx: &mut ModelContext<Self>) {
        for (pane, _) in &poll.panes {
            if let Some(id) = &pane.session_id {
                self.pane_sessions
                    .entry(pane.terminal_view_id)
                    .or_insert_with(|| id.clone());
            }
        }
        self.live = LiveSnapshot {
            claude_files: poll.claude_files,
            panes: poll.panes.into_iter().map(|(pane, _)| pane).collect(),
        };
        self.rebuild(false, ctx);
    }

    fn rebuild(&mut self, base_changed: bool, ctx: &mut ModelContext<Self>) {
        if base_changed {
            self.base = build_base(
                self.cache.values().filter_map(|cached| cached.item.clone()),
                &self.codex_index,
                &self.archive,
            );
        }
        self.records = merge_records(&self.base, &self.live, Utc::now());
        ctx.emit(SessionHistoryEvent::Changed);
        ctx.notify();
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
