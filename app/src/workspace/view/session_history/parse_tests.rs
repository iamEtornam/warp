use chrono::{TimeZone as _, Utc};
use serde_json::json;

use super::*;

fn lines(values: &[serde_json::Value]) -> String {
    values
        .iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn user(content: serde_json::Value) -> serde_json::Value {
    json!({"type": "user", "message": {"role": "user", "content": content}})
}

#[test]
fn claude_title_skips_meta_and_commands() {
    let head = lines(&[
        json!({"type": "user", "isMeta": true, "message": {"content": "meta caveat"}}),
        user(json!("<command-name>/clear</command-name>")),
        user(json!("<local-command-stdout>ok</local-command-stdout>")),
        user(json!([{"type": "tool_result", "content": "output"}])),
        user(json!([{"type": "text", "text": "  Fix the\nlogin   bug "}])),
        user(json!("later prompt")),
    ]);
    assert_eq!(
        parse_claude_transcript_head(&head).title.as_deref(),
        Some("Fix the login bug")
    );
}

#[test]
fn claude_title_falls_back_to_summary() {
    let head = lines(&[
        json!({"type": "summary", "summary": "Refactor billing"}),
        user(json!("<command-name>/clear</command-name>")),
    ]);
    assert_eq!(
        parse_claude_transcript_head(&head).title.as_deref(),
        Some("Refactor billing")
    );
}

#[test]
fn claude_head_tolerates_truncated_last_line() {
    let mut head = lines(&[user(json!("first prompt"))]);
    head.push_str("\n{\"type\":\"user\",\"message\":{\"content\":\"cut off mid");
    assert_eq!(
        parse_claude_transcript_head(&head).title.as_deref(),
        Some("first prompt")
    );
}

#[test]
fn claude_title_truncates_to_120_chars() {
    let head = lines(&[user(json!("x".repeat(500)))]);
    let title = parse_claude_transcript_head(&head).title.unwrap();
    assert_eq!(title.chars().count(), 120);
}

#[test]
fn claude_cwd_from_first_line_with_cwd() {
    let head = lines(&[
        json!({"type": "file-history-snapshot"}),
        json!({"type": "user", "cwd": "/work/a", "message": {"content": "hi"}}),
        json!({"type": "user", "cwd": "/work/b", "message": {"content": "again"}}),
    ]);
    assert_eq!(
        parse_claude_transcript_head(&head).cwd.as_deref(),
        Some("/work/a")
    );
}

#[test]
fn claude_head_ignores_content_past_the_limit() {
    let mut head = "a".repeat(HEAD_LIMIT);
    head.push('\n');
    head.push_str(&user(json!("too late")).to_string());
    assert_eq!(parse_claude_transcript_head(&head).title, None);
}

#[test]
fn live_file_busy_and_idle() {
    let busy = parse_claude_live_file(
        r#"{"pid":42,"sessionId":"abc","cwd":"/w","status":"busy","entrypoint":"cli","name":"n"}"#,
    )
    .unwrap();
    assert_eq!(
        busy,
        ClaudeLiveFile {
            pid: 42,
            session_id: "abc".into(),
            cwd: Some("/w".into()),
            busy: true,
            entrypoint: Some("cli".into()),
            name: Some("n".into()),
        }
    );
    let idle = parse_claude_live_file(r#"{"pid":42,"sessionId":"abc","status":"idle"}"#).unwrap();
    assert!(!idle.busy);
    assert_eq!(idle.cwd, None);
}

#[test]
fn live_file_missing_pid_is_none() {
    assert_eq!(parse_claude_live_file(r#"{"sessionId":"abc"}"#), None);
    assert_eq!(parse_claude_live_file(r#"{"pid":1}"#), None);
    assert_eq!(parse_claude_live_file("not json"), None);
}

#[test]
fn codex_index_last_line_wins_and_empty_name_is_none() {
    let index = [
        r#"{"id":"a","thread_name":"First","updated_at":"2026-01-01T00:00:00Z"}"#,
        "garbage",
        r#"{"id":"a","thread_name":"Second","updated_at":"2026-01-02T00:00:00Z"}"#,
        r#"{"id":"b","thread_name":"  "}"#,
    ]
    .join("\n");
    let parsed = parse_codex_index(&index);
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed["a"].thread_name.as_deref(), Some("Second"));
    assert_eq!(
        parsed["a"].updated_at,
        Some(Utc.with_ymd_and_hms(2026, 1, 2, 0, 0, 0).unwrap())
    );
    assert_eq!(parsed["b"].thread_name, None);
    assert_eq!(parsed["b"].updated_at, None);
}

#[test]
fn codex_first_user_message_found() {
    let head = lines(&[
        json!({"type": "session_meta", "payload": {"id": "a"}}),
        json!({"type": "response_item", "payload": {"type": "message", "role": "user",
            "content": [{"type": "input_text", "text": "<environment_context>x</environment_context>"}]}}),
        json!({"type": "response_item", "payload": {"type": "message", "role": "user",
            "content": [{"type": "input_text", "text": "# AGENTS.md instructions"}]}}),
        json!({"type": "response_item", "payload": {"type": "message", "role": "user",
            "content": [{"type": "input_text", "text": "Add a\nretry loop"}]}}),
    ]);
    assert_eq!(
        codex_first_user_message(&head).as_deref(),
        Some("Add a retry loop")
    );
    let event = lines(&[json!({"type": "event_msg",
        "payload": {"type": "user_message", "message": "From event"}})]);
    assert_eq!(
        codex_first_user_message(&event).as_deref(),
        Some("From event")
    );
    assert_eq!(codex_first_user_message("{}"), None);
}
