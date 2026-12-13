use std::fs;
use std::time::Duration;

use chrono::TimeZone as _;

use super::*;

fn t(secs: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(1_800_000_000 + secs, 0).unwrap()
}

fn record(agent: SessionAgent, id: &str, updated_at: DateTime<Utc>) -> SessionRecord {
    SessionRecord {
        agent,
        session_id: id.to_owned(),
        title: format!("title {id}"),
        cwd: Some("/work/proj".to_owned()),
        updated_at,
        archived: false,
        live: None,
        transcript_path: None,
    }
}

fn live_file(id: &str, busy: bool, name: Option<&str>) -> ClaudeLiveFile {
    ClaudeLiveFile {
        pid: 1,
        session_id: id.to_owned(),
        cwd: Some("/work/proj".to_owned()),
        busy,
        entrypoint: Some("cli".to_owned()),
        name: name.map(str::to_owned),
    }
}

#[test]
fn files_to_reread_detects_new_and_changed() {
    let base = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
    let cache = HashMap::from([
        (PathBuf::from("same"), (base, 10)),
        (PathBuf::from("touched"), (base, 10)),
        (PathBuf::from("grown"), (base, 10)),
    ]);
    let current = vec![
        (PathBuf::from("same"), base, 10),
        (PathBuf::from("touched"), base + Duration::from_secs(1), 10),
        (PathBuf::from("grown"), base, 11),
        (PathBuf::from("new"), base, 1),
    ];
    assert_eq!(
        files_to_reread(&cache, &current),
        vec![
            PathBuf::from("touched"),
            PathBuf::from("grown"),
            PathBuf::from("new")
        ]
    );
}

#[test]
fn merge_claude_live_file_overrides_history_row() {
    let base = vec![record(SessionAgent::Claude, "a", t(0))];
    let live = LiveSnapshot {
        claude_files: vec![live_file("a", true, Some("Named run"))],
        panes: vec![],
    };
    let merged = merge_records(&base, &live, t(10));
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].title, "Named run");
    assert_eq!(merged[0].live, Some(LiveState::Elsewhere { busy: true }));
}

#[test]
fn merge_in_pane_overrides_elsewhere() {
    let base = vec![record(SessionAgent::Claude, "a", t(0))];
    let pane = PaneSession {
        terminal_view_id: EntityId::new(),
        agent: SessionAgent::Claude,
        session_id: Some("a".to_owned()),
        cwd: None,
        busy: false,
    };
    let live = LiveSnapshot {
        claude_files: vec![live_file("a", true, None)],
        panes: vec![pane.clone()],
    };
    let merged = merge_records(&base, &live, t(10));
    assert_eq!(
        merged[0].live,
        Some(LiveState::InWarpPane {
            terminal_view_id: pane.terminal_view_id,
            busy: false
        })
    );
}

#[test]
fn merge_codex_recent_write_is_possibly_elsewhere_unless_in_pane() {
    let base = vec![
        record(SessionAgent::Codex, "recent", t(0)),
        record(SessionAgent::Codex, "old", t(-3600)),
    ];
    let merged = merge_records(&base, &LiveSnapshot::default(), t(30));
    let by_id = |id: &str| merged.iter().find(|r| r.session_id == id).unwrap();
    assert_eq!(by_id("recent").live, Some(LiveState::PossiblyElsewhere));
    assert_eq!(by_id("old").live, None);
}

#[test]
fn merge_unmatched_pane_becomes_its_own_row() {
    let pane = PaneSession {
        terminal_view_id: EntityId::new(),
        agent: SessionAgent::Codex,
        session_id: None,
        cwd: Some("/work/proj".to_owned()),
        busy: true,
    };
    let live = LiveSnapshot {
        claude_files: vec![],
        panes: vec![pane],
    };
    let merged = merge_records(&[], &live, t(0));
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].title, "Codex in proj");
    assert!(matches!(
        merged[0].live,
        Some(LiveState::InWarpPane { busy: true, .. })
    ));
}

#[test]
fn merge_live_claude_file_without_history_gets_a_row() {
    let live = LiveSnapshot {
        claude_files: vec![live_file("fresh", false, None)],
        panes: vec![],
    };
    let merged = merge_records(&[], &live, t(0));
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].title, untitled());
}

#[test]
fn merge_sorts_newest_first() {
    let base = vec![
        record(SessionAgent::Claude, "old", t(0)),
        record(SessionAgent::Claude, "new", t(100)),
    ];
    let merged = merge_records(&base, &LiveSnapshot::default(), t(200));
    assert_eq!(merged[0].session_id, "new");
}

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

#[test]
fn scan_reads_claude_and_codex_files() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let roots = Roots {
        home: home.to_owned(),
        claude_projects: home.join(".claude/projects"),
        claude_sessions: home.join(".claude/sessions"),
        codex_home: home.join(".codex"),
    };
    write(
        &roots.claude_projects.join("-work-proj/abc.jsonl"),
        concat!(
            r#"{"type":"user","cwd":"/work/proj","message":{"role":"user","content":"Fix the bug"}}"#,
            "\n{\"type\":\"user\",\"message\":{\"content\":\"trunc"
        ),
    );
    write(
        &roots.claude_projects.join("-work-proj/notes.txt"),
        "ignored",
    );
    let uuid = "019a0000-0000-7000-8000-000000000001";
    write(
        &roots.codex_home.join(format!(
            "sessions/2026/12/13/rollout-2026-12-13T10-00-00-{uuid}.jsonl"
        )),
        &format!(
            "{}\n{}\n",
            format_args!(
                r#"{{"type":"session_meta","payload":{{"id":"{uuid}","cwd":"/work/codex","timestamp":"2026-12-13T10:00:00Z"}}}}"#
            ),
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"Add tests"}}"#
        ),
    );
    let archived_uuid = "019a0000-0000-7000-8000-000000000002";
    write(
        &roots.codex_home.join(format!(
            "archived_sessions/rollout-2026-12-01T10-00-00-{archived_uuid}.jsonl"
        )),
        "not json\n",
    );

    let files = enumerate_files(&roots);
    assert_eq!(files.len(), 3);
    let items: Vec<_> = files.iter().filter_map(read_item).collect();
    assert_eq!(items.len(), 3);

    let claude = items
        .iter()
        .find(|i| i.agent == SessionAgent::Claude)
        .unwrap();
    assert_eq!(claude.session_id, "abc");
    assert_eq!(claude.title.as_deref(), Some("Fix the bug"));
    assert_eq!(claude.cwd.as_deref(), Some("/work/proj"));

    let codex = items.iter().find(|i| i.session_id == uuid).unwrap();
    assert_eq!(codex.cwd.as_deref(), Some("/work/codex"));
    assert_eq!(codex.title.as_deref(), Some("Add tests"));
    assert!(!codex.archived);

    let archived = items
        .iter()
        .find(|i| i.session_id == archived_uuid)
        .unwrap();
    assert!(archived.archived);
    assert_eq!(archived.cwd, None);
}

#[test]
fn build_base_prefers_codex_index_name_and_marks_archived_claude() {
    let items = vec![
        HistoryItem {
            agent: SessionAgent::Codex,
            session_id: "c1".to_owned(),
            cwd: None,
            title: Some("first message".to_owned()),
            archived: false,
            path: PathBuf::from("c1"),
            updated_at: t(0),
        },
        HistoryItem {
            agent: SessionAgent::Claude,
            session_id: "k1".to_owned(),
            cwd: None,
            title: None,
            archived: false,
            path: PathBuf::from("k1"),
            updated_at: t(0),
        },
    ];
    let index = parse_codex_index(r#"{"id":"c1","thread_name":"Indexed name"}"#);
    let mut archive = ArchiveStore::default();
    archive.set("k1", true);
    let rows = build_base(items, &index, &archive);
    let codex = rows.iter().find(|r| r.session_id == "c1").unwrap();
    assert_eq!(codex.title, "Indexed name");
    let claude = rows.iter().find(|r| r.session_id == "k1").unwrap();
    assert!(claude.archived);
    assert_eq!(claude.title, untitled());
}

#[test]
fn live_files_skip_dead_pids_pid_reuse_and_key_files() {
    let dir = tempfile::tempdir().unwrap();
    let live = |pid: u32, id: &str| {
        format!(r#"{{"pid":{pid},"sessionId":"{id}","status":"busy","cwd":"/x"}}"#)
    };
    write(&dir.path().join("1.json"), &live(1, "alive-claude"));
    write(&dir.path().join("2.json"), &live(2, "dead"));
    write(&dir.path().join("3.json"), &live(3, "reused"));
    write(&dir.path().join("4.key"), &live(1, "key-file"));
    write(&dir.path().join("5.json"), "{broken");

    let files = read_claude_live_files(
        dir.path(),
        |pid| pid != 2,
        |pid| Some(if pid == 3 { "zsh" } else { "claude" }.to_owned()),
    );
    let ids: Vec<_> = files.iter().map(|f| f.session_id.as_str()).collect();
    assert_eq!(ids, vec!["alive-claude"]);
}
