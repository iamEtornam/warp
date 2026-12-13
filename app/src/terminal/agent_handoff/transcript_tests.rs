use std::io::Write as _;
use std::time::{Duration, SystemTime};

use serde_json::json;

use super::*;

fn write_log(lines: &[serde_json::Value]) -> tempfile::NamedTempFile {
    let mut file = tempfile::NamedTempFile::new().expect("temp file");
    for line in lines {
        writeln!(file, "{line}").expect("write fixture");
    }
    file
}

fn digest(agent: HandoffAgent, lines: &[serde_json::Value]) -> TranscriptDigest {
    let file = write_log(lines);
    digest_file(agent, file.path(), None).expect("digest")
}

fn claude_user(text: &str) -> serde_json::Value {
    json!({
        "type": "user",
        "timestamp": "2026-12-12T10:00:00Z",
        "message": { "role": "user", "content": text },
    })
}

fn claude_assistant(content: serde_json::Value) -> serde_json::Value {
    json!({
        "type": "assistant",
        "timestamp": "2026-12-12T10:00:01Z",
        "message": { "role": "assistant", "content": content },
    })
}

fn claude_tool_result(output: &str) -> serde_json::Value {
    json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": [{ "type": "tool_result", "tool_use_id": "t1", "content": output }],
        },
    })
}

#[test]
fn claude_keeps_user_prompts_and_skips_tool_noise() {
    let digest = digest(
        HandoffAgent::Claude,
        &[
            json!({ "type": "summary", "summary": "Earlier work" }),
            claude_user("Fix the login bug"),
            claude_tool_result("10,000 lines of build output"),
            claude_user("<command-name>/clear</command-name>"),
            claude_user("<system-reminder>Injected context</system-reminder>"),
            json!({
                "type": "user",
                "isMeta": true,
                "message": { "role": "user", "content": "Meta caveat" },
            }),
            json!({
                "type": "user",
                "isSidechain": true,
                "message": { "role": "user", "content": "Subagent prompt" },
            }),
            json!({
                "type": "user",
                "message": {
                    "role": "user",
                    "content": [{ "type": "text", "text": "Now add a test" }],
                },
            }),
            "not json".into(),
        ],
    );
    assert_eq!(
        digest.user_prompts,
        vec!["Fix the login bug".to_owned(), "Now add a test".to_owned()]
    );
    assert!(!digest.truncated);
}

#[test]
fn claude_last_assistant_text_edits_and_commands() {
    let digest = digest(
        HandoffAgent::Claude,
        &[
            claude_user("Do it"),
            claude_assistant(json!([{ "type": "text", "text": "First reply" }])),
            claude_assistant(json!([
                { "type": "thinking", "thinking": "private" },
                { "type": "tool_use", "name": "Edit", "input": { "file_path": "/p/src/a.rs" } },
                { "type": "tool_use", "name": "Write", "input": { "file_path": "/p/src/b.rs" } },
                { "type": "tool_use", "name": "NotebookEdit", "input": { "notebook_path": "/p/n.ipynb" } },
                { "type": "tool_use", "name": "Read", "input": { "file_path": "/p/src/c.rs" } },
                { "type": "tool_use", "name": "Bash", "input": { "command": "cargo test" } },
            ])),
            claude_assistant(json!([
                { "type": "tool_use", "name": "Edit", "input": { "file_path": "/p/src/a.rs" } },
            ])),
            claude_assistant(json!([{ "type": "text", "text": "All tests pass." }])),
        ],
    );
    assert_eq!(
        digest.last_assistant_text.as_deref(),
        Some("All tests pass.")
    );
    assert_eq!(
        digest.edited_files,
        vec!["/p/src/a.rs", "/p/n.ipynb", "/p/src/b.rs"]
    );
    assert_eq!(digest.shell_commands, vec!["cargo test"]);
}

#[test]
fn caps_prompts_replies_and_counts() {
    let mut lines: Vec<serde_json::Value> = (0..8)
        .map(|index| claude_user(&format!("prompt {index}")))
        .collect();
    lines.push(claude_user(&"x".repeat(PROMPT_CHAR_CAP + 50)));
    for index in 0..15 {
        lines.push(claude_assistant(json!([
            { "type": "tool_use", "name": "Bash", "input": { "command": format!("echo {index}") } },
        ])));
    }
    lines.push(claude_assistant(json!([
        { "type": "text", "text": "é".repeat(ASSISTANT_CHAR_CAP + 10) },
    ])));

    let digest = digest(HandoffAgent::Claude, &lines);

    assert_eq!(digest.user_prompts.len(), MAX_PROMPTS);
    assert_eq!(digest.user_prompts[0], "prompt 4");
    let long_prompt = digest.user_prompts.last().expect("long prompt");
    assert!(long_prompt.ends_with("… [truncated]"));
    assert_eq!(
        long_prompt.chars().count(),
        PROMPT_CHAR_CAP + "… [truncated]".chars().count()
    );
    assert_eq!(digest.shell_commands.len(), MAX_COMMANDS);
    assert_eq!(digest.shell_commands[0], "echo 5");
    assert_eq!(digest.shell_commands[9], "echo 14");
    let reply = digest.last_assistant_text.expect("reply");
    assert!(reply.starts_with(&"é".repeat(ASSISTANT_CHAR_CAP)));
    assert!(reply.ends_with("… [truncated]"));
}

#[test]
fn masks_secrets_in_commands_and_prompts() {
    let token = format!("ghp_{}", "a1".repeat(18));
    let digest = digest(
        HandoffAgent::Claude,
        &[
            claude_user(&format!("Use {token} to push")),
            claude_assistant(json!([
                { "type": "tool_use", "name": "Bash", "input": {
                    "command": "API_TOKEN=hunter2 ./deploy --password 's3cret' && curl -H 'Authorization: Bearer abc.def' x"
                } },
                { "type": "tool_use", "name": "Bash", "input": {
                    "command": format!("git push https://{token}@github.com/o/r")
                } },
            ])),
        ],
    );
    assert!(!digest.user_prompts[0].contains(&token));
    let joined = digest.shell_commands.join("\n");
    for secret in ["hunter2", "s3cret", "abc.def", token.as_str()] {
        assert!(!joined.contains(secret), "{secret} leaked: {joined}");
    }
    assert!(joined.contains("API_TOKEN=****"));
    assert!(joined.contains("./deploy --password ****"));
}

#[test]
fn codex_prompts_reply_patch_files_and_commands() {
    let digest = digest(
        HandoffAgent::Codex,
        &[
            json!({
                "timestamp": "2026-12-12T10:00:00Z",
                "type": "session_meta",
                "payload": { "id": "abc", "cwd": "/p", "timestamp": "2026-12-12T10:00:00Z" },
            }),
            json!({
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "user",
                    "content": [{ "type": "input_text", "text": "<environment_context>cwd</environment_context>" }],
                },
            }),
            json!({
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "user",
                    "content": [{ "type": "input_text", "text": "Rename the module" }],
                },
            }),
            json!({
                "type": "event_msg",
                "payload": { "type": "user_message", "message": "Rename the module" },
            }),
            json!({
                "type": "response_item",
                "payload": {
                    "type": "function_call",
                    "name": "shell",
                    "arguments": json!({ "command": ["bash", "-lc", "rg old_name"] }).to_string(),
                },
            }),
            json!({
                "type": "response_item",
                "payload": {
                    "type": "function_call_output",
                    "output": "huge output that must not appear",
                },
            }),
            json!({
                "type": "response_item",
                "payload": {
                    "type": "custom_tool_call",
                    "name": "apply_patch",
                    "input": "*** Begin Patch\n*** Update File: src/lib.rs\n@@\n-old\n+new\n*** Add File: src/new.rs\n+x\n*** End Patch",
                },
            }),
            json!({
                "type": "response_item",
                "payload": {
                    "type": "function_call",
                    "name": "exec_command",
                    "arguments": json!({ "cmd": "cargo check" }).to_string(),
                },
            }),
            json!({
                "type": "response_item",
                "payload": {
                    "type": "function_call",
                    "name": "shell",
                    "arguments": json!({ "command": ["git", "status", "--short"] }).to_string(),
                },
            }),
            json!({
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "assistant",
                    "content": [{ "type": "output_text", "text": "Renamed and checked." }],
                },
            }),
        ],
    );
    assert_eq!(digest.user_prompts, vec!["Rename the module"]);
    assert_eq!(
        digest.last_assistant_text.as_deref(),
        Some("Renamed and checked.")
    );
    assert_eq!(digest.edited_files, vec!["src/new.rs", "src/lib.rs"]);
    assert_eq!(
        digest.shell_commands,
        vec!["rg old_name", "cargo check", "git status --short"]
    );
}

#[test]
fn codex_reads_bare_items_from_older_rollouts() {
    let digest = digest(
        HandoffAgent::Codex,
        &[json!({
            "type": "message",
            "role": "user",
            "content": [{ "type": "input_text", "text": "Old format prompt" }],
        })],
    );
    assert_eq!(digest.user_prompts, vec!["Old format prompt"]);
}

#[test]
fn stops_at_entries_before_the_cutoff() {
    let since = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let before = chrono::DateTime::<Utc>::from(since - Duration::from_secs(60)).to_rfc3339();
    let after = chrono::DateTime::<Utc>::from(since + Duration::from_secs(60)).to_rfc3339();
    let file = write_log(&[
        json!({ "type": "user", "timestamp": before, "message": { "content": "Earlier prompt" } }),
        json!({ "type": "user", "timestamp": after, "message": { "content": "Later prompt" } }),
    ]);
    let digest = digest_file(HandoffAgent::Claude, file.path(), Some(since)).expect("digest");
    assert_eq!(digest.user_prompts, vec!["Later prompt"]);
    assert!(digest.truncated);
}

#[test]
fn reverse_lines_cross_chunk_boundaries_and_skip_oversized_lines() {
    let mut file = tempfile::NamedTempFile::new().expect("temp file");
    write!(file, "first\nsecond line\n\nthird").expect("write");
    let mut lines = ReverseLines::new(file.reopen().expect("reopen"), 3, u64::MAX).expect("reader");
    let mut read = Vec::new();
    while let Some(line) = lines.next_line().expect("line") {
        read.push(String::from_utf8(line).expect("utf8"));
    }
    assert_eq!(read, vec!["third", "second line", "first"]);

    let mut big = tempfile::NamedTempFile::new().expect("temp file");
    writeln!(big, "kept").expect("write");
    writeln!(big, "{}", "z".repeat(MAX_LINE_BYTES + 1)).expect("write");
    writeln!(big, "last").expect("write");
    let mut lines =
        ReverseLines::new(big.reopen().expect("reopen"), 64 * 1024, u64::MAX).expect("reader");
    let mut read = Vec::new();
    while let Some(line) = lines.next_line().expect("line") {
        read.push(String::from_utf8(line).expect("utf8"));
    }
    assert_eq!(read, vec!["last", "kept"]);
}

#[test]
fn reverse_lines_stop_at_the_budget() {
    let mut file = tempfile::NamedTempFile::new().expect("temp file");
    write!(file, "aaaa\nbbbb\ncccc\n").expect("write");
    let mut lines = ReverseLines::new(file.reopen().expect("reopen"), 5, 10).expect("reader");
    assert_eq!(lines.next_line().expect("line"), Some(b"cccc".to_vec()));
    assert_eq!(lines.next_line().expect("line"), None);
    assert!(lines.stopped_early());
}
