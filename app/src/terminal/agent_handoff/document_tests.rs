use std::path::Path;

use chrono::TimeZone as _;

use super::*;

fn created_at() -> DateTime<Local> {
    Local.with_ymd_and_hms(2026, 12, 12, 14, 30, 5).unwrap()
}

#[test]
fn names_the_file_by_time_and_agents() {
    assert_eq!(
        file_name(created_at(), HandoffAgent::Claude, HandoffAgent::Codex),
        "20261212-143005-claude-to-codex.md"
    );
}

#[test]
fn renders_every_section() {
    let digest = TranscriptDigest {
        user_prompts: vec!["Fix the bug".to_owned(), "Line one\n\nLine two".to_owned()],
        last_assistant_text: Some("Done. Tests pass.".to_owned()),
        edited_files: vec![
            "/work/app/src/lib.rs".to_owned(),
            "/elsewhere/x.rs".to_owned(),
        ],
        shell_commands: vec!["cargo test".to_owned(), "echo ```".to_owned()],
        truncated: true,
    };
    let status: String = (0..45)
        .map(|index| format!(" M file{index}.rs\n"))
        .collect();
    let rendered = render(&HandoffDocument {
        from: HandoffAgent::Claude,
        to: HandoffAgent::Codex,
        project_path: "/work/app",
        branch: Some("main"),
        git_status: Some(&status),
        digest: &digest,
        transcript_path: Some(Path::new("/home/.claude/projects/-work-app/abc.jsonl")),
        covers_since: Some(created_at()),
        created_at: created_at(),
    });

    assert!(rendered.starts_with("# Handoff from Claude Code to Codex\n"));
    assert!(rendered.contains("It covers only what Claude Code did since it was resumed"));
    assert!(rendered.contains("- Path: `/work/app`\n- Branch: `main`"));
    assert!(rendered.contains(" M file39.rs\n"));
    assert!(!rendered.contains(" M file40.rs"));
    assert!(rendered.contains("…and 5 more."));
    assert!(rendered.contains("1.\n> Fix the bug\n\n2.\n> Line one\n>\n> Line two\n"));
    assert!(rendered.contains("## Claude Code's last reply\n\n> Done. Tests pass.\n"));
    assert!(rendered.contains("- `src/lib.rs`\n- `/elsewhere/x.rs`\n"));
    assert!(rendered.contains("````\ncargo test\necho ```\n````"));
    assert!(rendered.contains("`/home/.claude/projects/-work-app/abc.jsonl`"));
    assert!(rendered.contains("built from the end of the transcript only"));
}

#[test]
fn renders_empty_digest() {
    let rendered = render(&HandoffDocument {
        from: HandoffAgent::Codex,
        to: HandoffAgent::Claude,
        project_path: "/work/app",
        branch: None,
        git_status: Some(""),
        digest: &TranscriptDigest::default(),
        transcript_path: None,
        covers_since: None,
        created_at: created_at(),
    });
    assert!(rendered.contains("Clean working tree."));
    assert!(!rendered.contains("Branch"));
    assert!(!rendered.contains("resumed"));
    assert_eq!(rendered.matches("None found.").count(), 4);
    assert!(rendered.contains("## Full transcript\n\nNot found."));
}
