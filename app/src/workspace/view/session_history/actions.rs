//! What happens when a session row is opened, archived or deleted.

use std::path::{Path, PathBuf};
use std::time::Duration;

use command::r#async::Command;
use futures::{FutureExt as _, select};
use warpui::EntityId;
use warpui::r#async::Timer;

use super::records::{LiveState, SessionAgent, SessionRecord};
use crate::settings_view::cli_agent_versions::resolve_program;
use crate::terminal::agent_handoff::commands::is_safe_session_id;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenPlan {
    FocusPane(EntityId),
    NewTab { cwd: PathBuf, command: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenError {
    MissingFolder,
    UnsafeId,
    NoFolder,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::MissingFolder => write!(f, "That project folder no longer exists"),
            OpenError::UnsafeId => write!(f, "This session id can't be opened safely"),
            OpenError::NoFolder => write!(f, "This session has no project folder"),
        }
    }
}

pub fn plan_open(
    record: &SessionRecord,
    dir_exists: impl Fn(&Path) -> bool,
) -> Result<OpenPlan, OpenError> {
    if let Some(LiveState::InWarpPane {
        terminal_view_id, ..
    }) = &record.live
    {
        return Ok(OpenPlan::FocusPane(*terminal_view_id));
    }
    let cwd = record
        .cwd
        .as_deref()
        .filter(|cwd| !cwd.is_empty())
        .map(PathBuf::from)
        .ok_or(OpenError::NoFolder)?;
    if !is_safe_session_id(&record.session_id) {
        return Err(OpenError::UnsafeId);
    }
    if !dir_exists(&cwd) {
        return Err(OpenError::MissingFolder);
    }
    let id = &record.session_id;
    let fork = record.live.is_some();
    let command = match (record.agent, fork) {
        (SessionAgent::Claude, false) => format!("claude --resume {id}"),
        (SessionAgent::Claude, true) => format!("claude --resume {id} --fork-session"),
        (SessionAgent::Codex, false) => format!("codex resume {id}"),
        (SessionAgent::Codex, true) => format!("codex fork {id}"),
    };
    Ok(OpenPlan::NewTab { cwd, command })
}

pub fn can_archive_or_delete(record: &SessionRecord) -> bool {
    record.live.is_none()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodexVerb {
    Archive,
    Unarchive,
    Delete,
}

impl CodexVerb {
    fn subcommand(self) -> &'static str {
        match self {
            CodexVerb::Archive => "archive",
            CodexVerb::Unarchive => "unarchive",
            CodexVerb::Delete => "delete",
        }
    }
}

/// Runs `codex archive|unarchive|delete <id>`, returning the last stderr line on failure.
pub async fn codex_session_command(
    verb: CodexVerb,
    id: &str,
    interactive_path: Option<String>,
) -> Result<(), String> {
    if !is_safe_session_id(id) {
        return Err(OpenError::UnsafeId.to_string());
    }
    let program = resolve_program("codex", interactive_path.clone())
        .ok_or_else(|| "codex not found on PATH".to_owned())?;
    let mut command = Command::new(program);
    command
        .args([verb.subcommand(), id])
        .stdin(command::Stdio::null())
        .stdout(command::Stdio::null())
        .stderr(command::Stdio::piped())
        .kill_on_drop(true);
    if let Some(path) = interactive_path {
        command.env("PATH", path);
    }
    let output = command.output().fuse();
    let timer = Timer::after(COMMAND_TIMEOUT).fuse();
    futures::pin_mut!(output, timer);
    let output = select! {
        output = output => output.map_err(|error| format!("Couldn't run codex: {error}"))?,
        _ = timer => return Err(format!("codex {} timed out", verb.subcommand())),
    };
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(stderr
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim().to_owned())
        .unwrap_or_else(|| format!("codex {} failed", verb.subcommand())))
}

/// Moves the transcript and its sibling `<stem>/` folder (subagent transcripts) to the Trash.
pub fn trash_claude_session(transcript: &Path) -> Result<(), String> {
    let sibling_dir = transcript.with_extension("");
    trash_path(transcript)?;
    if sibling_dir.is_dir() {
        trash_path(&sibling_dir)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn trash_path(path: &Path) -> Result<(), String> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};

    let path_str = path
        .to_str()
        .ok_or_else(|| format!("Can't trash {}: path is not valid UTF-8", path.display()))?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(path_str));
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|error| {
            format!(
                "Couldn't move {} to the Trash: {}",
                path.display(),
                error.localizedDescription()
            )
        })
}

#[cfg(not(target_os = "macos"))]
fn trash_path(_path: &Path) -> Result<(), String> {
    Err("Moving to the Trash is only supported on macOS".to_owned())
}

#[cfg(test)]
#[path = "actions_tests.rs"]
mod tests;
