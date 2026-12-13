//! The footer's remote control chip for local-only builds: Claude Code's `/remote-control` and
//! Codex's account-wide remote control daemon.

use std::path::PathBuf;
use std::process::Output;
use std::time::Duration;

use command::r#async::Command;
use futures::{FutureExt as _, select};
use warpui::r#async::Timer;

use crate::settings_view::cli_agent_versions::resolve_program;

pub const CLAUDE_REMOTE_CONTROL_COMMAND: &str = "/remote-control";

/// Lets the command land as typed text before Enter, so Claude doesn't treat the two as one paste.
pub const ENTER_DELAY: Duration = Duration::from_millis(300);

pub const CODEX_POLL_INTERVAL: Duration = Duration::from_secs(10);

const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexRemoteControlAction {
    Start,
    Stop,
}

impl CodexRemoteControlAction {
    fn subcommand(self) -> &'static str {
        match self {
            CodexRemoteControlAction::Start => "start",
            CodexRemoteControlAction::Stop => "stop",
        }
    }
}

fn daemon_pid_path() -> Option<PathBuf> {
    let codex_home = std::env::var_os("CODEX_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".codex")))?;
    Some(codex_home.join("app-server-daemon/daemon.pid"))
}

/// Whether the daemon's pid file names a live process. A missing or malformed file counts as off.
pub fn is_codex_daemon_running() -> bool {
    daemon_pid_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .is_some_and(|contents| daemon_running(&contents, process_is_alive))
}

fn daemon_running(pid_file: &str, is_alive: impl Fn(u32) -> bool) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(pid_file) else {
        return false;
    };
    value
        .get("pid")
        .and_then(serde_json::Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok())
        .is_some_and(|pid| pid > 0 && is_alive(pid))
}

#[cfg(unix)]
fn process_is_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only checks that the process exists and can be signalled.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(unix))]
fn process_is_alive(_pid: u32) -> bool {
    false
}

/// Runs `codex remote-control start` or `stop`, returning the end of its output on failure.
pub async fn run_codex_remote_control(
    action: CodexRemoteControlAction,
    interactive_path: Option<String>,
) -> Result<(), String> {
    let program = resolve_program("codex", interactive_path.clone())
        .ok_or_else(|| "codex not found on PATH".to_owned())?;
    let mut command = Command::new(program);
    command
        .args(["remote-control", action.subcommand()])
        .stdin(command::Stdio::null())
        .stdout(command::Stdio::piped())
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
        _ = timer => return Err("codex remote-control timed out".to_owned()),
    };
    if output.status.success() {
        Ok(())
    } else {
        Err(failure_message(action, &output))
    }
}

fn failure_message(action: CodexRemoteControlAction, output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let source = if stderr.trim().is_empty() {
        &stdout
    } else {
        &stderr
    };
    match source.lines().rev().find(|line| !line.trim().is_empty()) {
        Some(line) => line.trim().to_owned(),
        None => format!("codex remote-control {} failed", action.subcommand()),
    }
}

#[cfg(test)]
#[path = "remote_control_tests.rs"]
mod tests;
