//! Pure parsers for Claude Code and Codex session files.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde_json::Value;

/// Only this much of a transcript is read to find its title and working directory.
pub const HEAD_LIMIT: usize = 64 * 1024;
const MAX_TITLE_CHARS: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClaudeTranscriptHead {
    pub title: Option<String>,
    pub cwd: Option<String>,
}

/// Reads the title and working directory from the start of a Claude transcript. Lines that fail
/// to parse (such as a half-written last line) are skipped.
pub fn parse_claude_transcript_head(head: &str) -> ClaudeTranscriptHead {
    let head = truncate_to_boundary(head, HEAD_LIMIT);
    let mut title = None;
    let mut summary = None;
    let mut cwd = None;
    for value in head
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
    {
        if cwd.is_none() {
            cwd = value.get("cwd").and_then(Value::as_str).map(str::to_owned);
        }
        match value.get("type").and_then(Value::as_str) {
            Some("user") if title.is_none() => title = claude_user_prompt(&value),
            Some("summary") if summary.is_none() => {
                summary = value
                    .get("summary")
                    .and_then(Value::as_str)
                    .and_then(one_line_title);
            }
            _ => {}
        }
        if title.is_some() && cwd.is_some() {
            break;
        }
    }
    ClaudeTranscriptHead {
        title: title.or(summary),
        cwd,
    }
}

fn claude_user_prompt(line: &Value) -> Option<String> {
    if line.get("isMeta").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let content = line.get("message")?.get("content")?;
    let text = match content {
        Value::String(text) => text.as_str(),
        Value::Array(parts) => parts
            .iter()
            .find(|part| part.get("type").and_then(Value::as_str) == Some("text"))?
            .get("text")?
            .as_str()?,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => return None,
    };
    let trimmed = text.trim_start();
    if trimmed.starts_with("<command-") || trimmed.starts_with("<local-command") {
        return None;
    }
    one_line_title(text)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeLiveFile {
    pub pid: u32,
    pub session_id: String,
    pub cwd: Option<String>,
    pub busy: bool,
    pub entrypoint: Option<String>,
    pub name: Option<String>,
}

pub fn parse_claude_live_file(json: &str) -> Option<ClaudeLiveFile> {
    let value: Value = serde_json::from_str(json).ok()?;
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    Some(ClaudeLiveFile {
        pid: u32::try_from(value.get("pid")?.as_u64()?).ok()?,
        session_id: text("sessionId")?,
        cwd: text("cwd"),
        busy: value.get("status").and_then(Value::as_str) == Some("busy"),
        entrypoint: text("entrypoint"),
        name: text("name"),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexIndexEntry {
    pub id: String,
    pub thread_name: Option<String>,
    pub updated_at: Option<DateTime<Utc>>,
}

/// Parses `session_index.jsonl`; a later line for the same id replaces an earlier one.
pub fn parse_codex_index(contents: &str) -> HashMap<String, CodexIndexEntry> {
    contents
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|value| {
            let id = value.get("id")?.as_str()?.to_owned();
            let thread_name = value
                .get("thread_name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned);
            let updated_at = value
                .get("updated_at")
                .and_then(Value::as_str)
                .and_then(|timestamp| DateTime::parse_from_rfc3339(timestamp).ok())
                .map(|timestamp| timestamp.with_timezone(&Utc));
            Some((
                id.clone(),
                CodexIndexEntry {
                    id,
                    thread_name,
                    updated_at,
                },
            ))
        })
        .collect()
}

/// The first user message of a Codex rollout, used when the index has no name for the session.
/// Rollouts record it either as a `user_message` event or as a `user` response item; injected
/// context (environment blocks, `AGENTS.md`) also arrives as user items and is skipped.
pub fn codex_first_user_message(head: &str) -> Option<String> {
    let head = truncate_to_boundary(head, HEAD_LIMIT);
    head.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find_map(|value| {
            let payload = value.get("payload")?;
            let text = match value.get("type").and_then(Value::as_str)? {
                "event_msg" => {
                    if payload.get("type").and_then(Value::as_str) != Some("user_message") {
                        return None;
                    }
                    payload.get("message")?.as_str()?
                }
                "response_item" => {
                    if payload.get("type").and_then(Value::as_str) != Some("message")
                        || payload.get("role").and_then(Value::as_str) != Some("user")
                    {
                        return None;
                    }
                    payload
                        .get("content")?
                        .as_array()?
                        .iter()
                        .find(|part| {
                            part.get("type").and_then(Value::as_str) == Some("input_text")
                        })?
                        .get("text")?
                        .as_str()?
                }
                _ => return None,
            };
            let trimmed = text.trim_start();
            if trimmed.starts_with('<') || trimmed.starts_with("# AGENTS.md") {
                return None;
            }
            one_line_title(text)
        })
}

/// Collapses whitespace to single spaces and caps the length; `None` when nothing is left.
fn one_line_title(text: &str) -> Option<String> {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    Some(collapsed.chars().take(MAX_TITLE_CHARS).collect())
}

fn truncate_to_boundary(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;
