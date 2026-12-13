//! Session records, liveness checks and the Working / Done grouping.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use warpui::EntityId;

use super::parse::ClaudeLiveFile;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SessionAgent {
    Claude,
    Codex,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveState {
    InWarpPane {
        terminal_view_id: EntityId,
        busy: bool,
    },
    Elsewhere {
        busy: bool,
    },
    /// Codex has no live file, so a recently written rollout outside WarpOss is only a guess.
    PossiblyElsewhere,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRecord {
    pub agent: SessionAgent,
    pub session_id: String,
    pub title: String,
    pub cwd: Option<String>,
    pub updated_at: DateTime<Utc>,
    pub archived: bool,
    pub live: Option<LiveState>,
    pub transcript_path: Option<PathBuf>,
}

impl SessionRecord {
    fn is_busy(&self) -> bool {
        match self.live {
            Some(LiveState::InWarpPane { busy, .. }) | Some(LiveState::Elsewhere { busy }) => busy,
            Some(LiveState::PossiblyElsewhere) | None => false,
        }
    }

    fn folder_name(&self) -> String {
        self.cwd
            .as_deref()
            .and_then(|cwd| Path::new(cwd).file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

pub const CODEX_RECENT_WRITE: chrono::Duration = chrono::Duration::minutes(2);

pub fn untitled() -> &'static str {
    "Untitled session"
}

/// A live file counts only while its process is running and is still a `claude` executable,
/// which guards against the pid having been reused.
pub fn claude_live_is_valid(
    file: &ClaudeLiveFile,
    is_alive: impl Fn(u32) -> bool,
    exe_name: impl Fn(u32) -> Option<String>,
) -> bool {
    is_alive(file.pid)
        && exe_name(file.pid).is_some_and(|name| name.to_lowercase().contains("claude"))
}

pub fn codex_possibly_elsewhere(modified: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    now.signed_duration_since(modified) <= CODEX_RECENT_WRITE
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ViewOptions {
    pub show_archived: bool,
    pub idle_in_working: bool,
    pub group_by_project: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Grouped {
    pub working: Vec<SessionRecord>,
    pub done: Vec<SessionRecord>,
}

pub fn group(records: &[SessionRecord], filter: &str, options: &ViewOptions) -> Grouped {
    let filter = filter.trim().to_lowercase();
    let mut grouped = Grouped::default();
    for record in records {
        if record.archived && !options.show_archived {
            continue;
        }
        if !filter.is_empty()
            && ![
                record.title.to_lowercase(),
                record.folder_name().to_lowercase(),
                record.session_id.to_lowercase(),
            ]
            .iter()
            .any(|field| field.contains(&filter))
        {
            continue;
        }
        let in_working = record.is_busy()
            || (options.idle_in_working
                && matches!(
                    record.live,
                    Some(LiveState::InWarpPane { .. } | LiveState::Elsewhere { .. })
                ));
        if in_working {
            grouped.working.push(record.clone());
        } else {
            grouped.done.push(record.clone());
        }
    }
    sort_records(&mut grouped.working, options);
    sort_records(&mut grouped.done, options);
    // Live rows lead Done; the sort is stable so each half keeps its own order.
    grouped.done.sort_by_key(|record| record.live.is_none());
    grouped
}

fn sort_records(records: &mut [SessionRecord], options: &ViewOptions) {
    if options.group_by_project {
        records.sort_by(|a, b| {
            a.folder_name()
                .to_lowercase()
                .cmp(&b.folder_name().to_lowercase())
                .then(b.updated_at.cmp(&a.updated_at))
        });
    } else {
        records.sort_by_key(|record| std::cmp::Reverse(record.updated_at));
    }
}

/// The file name of the executable running as `pid`.
#[cfg(target_os = "macos")]
pub fn real_exe_name(pid: u32) -> Option<String> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let pid = libc::c_int::try_from(pid).ok()?;
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `buffer` is valid for `buffer.len()` bytes, which is the size passed.
    let written =
        unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    let written = usize::try_from(written).ok().filter(|&len| len > 0)?;
    let path = Path::new(OsStr::from_bytes(&buffer[..written]));
    Some(path.file_name()?.to_string_lossy().into_owned())
}

#[cfg(not(target_os = "macos"))]
pub fn real_exe_name(pid: u32) -> Option<String> {
    let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    Some(path.file_name()?.to_string_lossy().into_owned())
}

/// Whether a process with this pid exists. `EPERM` means it exists but belongs to someone else.
pub fn pid_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only checks that the process exists; nothing is delivered.
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(test)]
#[path = "records_tests.rs"]
mod tests;
