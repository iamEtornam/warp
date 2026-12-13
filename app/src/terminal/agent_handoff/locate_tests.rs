use std::fs;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, TimeZone as _, Utc};
use serde_json::json;

use super::*;

fn at(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + seconds)
}

fn meta(id: &str, cwd: &str, started: SystemTime) -> CodexSessionMeta {
    CodexSessionMeta {
        id: id.to_owned(),
        cwd: cwd.to_owned(),
        started_at: DateTime::<Utc>::from(started),
    }
}

#[test]
fn encodes_claude_project_dirs() {
    assert_eq!(
        claude_project_dir_name("/Volumes/Untitled/Project/warp"),
        "-Volumes-Untitled-Project-warp"
    );
    assert_eq!(
        claude_project_dir_name("/Users/me/.claude-mem/observer sessions"),
        "-Users-me--claude-mem-observer-sessions"
    );
    assert_eq!(claude_project_dir_name("/tmp/a_b"), "-tmp-a-b");
}

#[test]
fn picks_the_newest_claude_transcript_since_start() {
    let picked = newest_modified_since(
        [
            ("old.jsonl".into(), at(0)),
            ("newer.jsonl".into(), at(200)),
            ("new.jsonl".into(), at(150)),
        ],
        at(100),
    );
    assert_eq!(picked, Some("newer.jsonl".into()));
    assert_eq!(
        newest_modified_since([("old.jsonl".into(), at(0))], at(100)),
        None
    );
}

#[test]
fn finds_claude_transcript_on_disk() {
    let home = tempfile::tempdir().expect("temp dir");
    let dir = home.path().join(".claude/projects/-work-app");
    fs::create_dir_all(&dir).expect("dirs");
    fs::write(dir.join("abc.jsonl"), "{}\n").expect("write");
    fs::write(dir.join("notes.txt"), "x").expect("write");

    let found = newest_claude_transcript(home.path(), "/work/app", SystemTime::UNIX_EPOCH);
    assert_eq!(found, Some(dir.join("abc.jsonl")));
    assert_eq!(
        newest_claude_transcript(home.path(), "/work/other", SystemTime::UNIX_EPOCH),
        None
    );
}

#[test]
fn parses_codex_session_meta() {
    let line = json!({
        "timestamp": "2026-12-12T10:00:01.500Z",
        "type": "session_meta",
        "payload": {
            "id": "0199-abc",
            "timestamp": "2026-12-12T10:00:00.000Z",
            "cwd": "/work/app",
            "base_instructions": { "text": "long" },
        },
    })
    .to_string();
    assert_eq!(
        parse_codex_session_meta(&line),
        Some(CodexSessionMeta {
            id: "0199-abc".to_owned(),
            cwd: "/work/app".to_owned(),
            started_at: Utc.with_ymd_and_hms(2026, 12, 12, 10, 0, 0).unwrap(),
        })
    );
    assert_eq!(
        parse_codex_session_meta(&json!({ "type": "response_item", "payload": {} }).to_string()),
        None
    );
}

#[test]
fn picks_codex_rollout_by_cwd_and_start_time() {
    let picked = pick_codex_rollout(
        [
            ("other-cwd".into(), meta("a", "/work/other", at(120))),
            ("too-old".into(), meta("b", "/work/app", at(50))),
            ("slack".into(), meta("c", "/work/app/", at(97))),
            ("newest".into(), meta("d", "/work/app", at(130))),
        ],
        "/work/app",
        at(100),
    );
    assert_eq!(picked.map(|(_, meta)| meta.id), Some("d".to_owned()));

    let within_slack = pick_codex_rollout(
        [("slack".into(), meta("c", "/work/app/", at(97)))],
        "/work/app",
        at(100),
    );
    assert_eq!(within_slack.map(|(_, meta)| meta.id), Some("c".to_owned()));
}

#[test]
fn finds_codex_rollouts_on_disk() {
    let home = tempfile::tempdir().expect("temp dir");
    let now = SystemTime::now();
    let day = DateTime::<chrono::Local>::from(now)
        .format("%Y/%m/%d")
        .to_string();
    let dir = home.path().join(".codex/sessions").join(day);
    fs::create_dir_all(&dir).expect("dirs");
    let started = DateTime::<Utc>::from(now).to_rfc3339();
    let rollout = dir.join("rollout-2026-12-12T10-00-00-0199-abc.jsonl");
    let first_line = json!({
        "type": "session_meta",
        "payload": { "id": "0199-abc", "timestamp": started, "cwd": "/work/app" },
    });
    fs::write(&rollout, format!("{first_line}\n")).expect("write");

    let (path, meta) =
        find_codex_rollout_since(home.path(), "/work/app", now - Duration::from_secs(1))
            .expect("rollout");
    assert_eq!(path, rollout);
    assert_eq!(meta.id, "0199-abc");
    assert_eq!(
        find_codex_rollout_by_id(home.path(), "0199-abc"),
        Some(rollout)
    );
    assert_eq!(find_codex_rollout_by_id(home.path(), "missing"), None);
}

#[test]
fn lists_day_dirs_from_the_day_before_start() {
    let sessions = std::path::Path::new("/s");
    let to = SystemTime::now();
    let dirs = codex_day_dirs(sessions, to - Duration::from_secs(24 * 60 * 60), to);
    assert!((2..=4).contains(&dirs.len()), "{dirs:?}");
    let capped = codex_day_dirs(sessions, SystemTime::UNIX_EPOCH, to);
    assert_eq!(capped.len(), 15);
}
