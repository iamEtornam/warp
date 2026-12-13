//! Finds the transcript of the agent session running in a pane when its hooks didn't report it.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Local, NaiveDate, Utc};
use serde_json::Value;

/// Allows for the rollout being stamped slightly before Warp saw the command start.
const CODEX_START_SLACK: Duration = Duration::from_secs(5);
/// Rollout day folders are searched at most this far back.
const CODEX_MAX_DAYS: i64 = 14;
/// `session_meta` carries the base instructions, so the first line can be long.
const MAX_META_LINE_BYTES: u64 = 1024 * 1024;

/// The folder name Claude Code uses for a project under `~/.claude/projects`.
pub fn claude_project_dir_name(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The newest `*.jsonl` in `cwd`'s Claude project folder modified at or after `started_at`.
pub fn newest_claude_transcript(home: &Path, cwd: &str, started_at: SystemTime) -> Option<PathBuf> {
    let dir = home
        .join(".claude/projects")
        .join(claude_project_dir_name(cwd));
    let candidates = fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "jsonl"))
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((entry.path(), modified))
        });
    newest_modified_since(candidates, started_at)
}

pub fn newest_modified_since(
    candidates: impl IntoIterator<Item = (PathBuf, SystemTime)>,
    started_at: SystemTime,
) -> Option<PathBuf> {
    candidates
        .into_iter()
        .filter(|(_, modified)| *modified >= started_at)
        .max_by_key(|(_, modified)| *modified)
        .map(|(path, _)| path)
}

/// What a rollout's first line says about its session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexSessionMeta {
    pub id: String,
    pub cwd: String,
    pub started_at: DateTime<Utc>,
}

pub fn parse_codex_session_meta(first_line: &str) -> Option<CodexSessionMeta> {
    let value: Value = serde_json::from_str(first_line).ok()?;
    if value.get("type").and_then(Value::as_str) != Some("session_meta") {
        return None;
    }
    let payload = value.get("payload")?;
    let field = |key: &str| payload.get(key).and_then(Value::as_str);
    let timestamp = field("timestamp").or_else(|| value.get("timestamp")?.as_str())?;
    Some(CodexSessionMeta {
        id: field("id").or_else(|| field("session_id"))?.to_owned(),
        cwd: field("cwd")?.to_owned(),
        started_at: DateTime::parse_from_rfc3339(timestamp)
            .ok()?
            .with_timezone(&Utc),
    })
}

/// The newest session in `cwd` that started no earlier than `started_at`.
pub fn pick_codex_rollout(
    candidates: impl IntoIterator<Item = (PathBuf, CodexSessionMeta)>,
    cwd: &str,
    started_at: SystemTime,
) -> Option<(PathBuf, CodexSessionMeta)> {
    let earliest = DateTime::<Utc>::from(started_at.checked_sub(CODEX_START_SLACK)?);
    candidates
        .into_iter()
        .filter(|(_, meta)| same_dir(&meta.cwd, cwd) && meta.started_at >= earliest)
        .max_by_key(|(_, meta)| meta.started_at)
}

fn same_dir(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// The rollout of the Codex session in `cwd` that started after `started_at`.
pub fn find_codex_rollout_since(
    home: &Path,
    cwd: &str,
    started_at: SystemTime,
) -> Option<(PathBuf, CodexSessionMeta)> {
    let sessions = home.join(".codex/sessions");
    let candidates = codex_day_dirs(&sessions, started_at, SystemTime::now())
        .into_iter()
        .filter_map(|dir| fs::read_dir(dir).ok())
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| is_rollout_file(path))
        .filter_map(|path| {
            let meta = parse_codex_session_meta(&read_first_line(&path).ok()?)?;
            Some((path, meta))
        });
    pick_codex_rollout(candidates, cwd, started_at)
}

/// The day folders (`YYYY/MM/DD`) from the day before `from` through `to`, in local time.
pub fn codex_day_dirs(sessions: &Path, from: SystemTime, to: SystemTime) -> Vec<PathBuf> {
    let to_date = DateTime::<Local>::from(to).date_naive();
    let from_date = (DateTime::<Local>::from(from).date_naive() - chrono::Days::new(1))
        .max(to_date - chrono::Days::new(CODEX_MAX_DAYS as u64));
    let mut dirs = Vec::new();
    let mut date: NaiveDate = from_date;
    while date <= to_date {
        dirs.push(sessions.join(date.format("%Y/%m/%d").to_string()));
        let Some(next) = date.succ_opt() else {
            break;
        };
        date = next;
    }
    dirs
}

/// The rollout whose file name ends with `session_id`, searching every day folder.
pub fn find_codex_rollout_by_id(home: &Path, session_id: &str) -> Option<PathBuf> {
    let suffix = format!("-{session_id}.jsonl");
    let mut stack = vec![home.join(".codex/sessions")];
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
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(&suffix))
            {
                return Some(path);
            }
        }
    }
    None
}

fn is_rollout_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(".jsonl"))
}

/// Reads the first line of `path`, giving up past [`MAX_META_LINE_BYTES`].
pub fn read_first_line(path: &Path) -> io::Result<String> {
    let mut line = String::new();
    BufReader::new(File::open(path)?.take(MAX_META_LINE_BYTES)).read_line(&mut line)?;
    Ok(line)
}

#[cfg(test)]
#[path = "locate_tests.rs"]
mod tests;
