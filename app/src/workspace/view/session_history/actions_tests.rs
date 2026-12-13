use std::fs;

use chrono::{TimeZone as _, Utc};
use warpui::EntityId;

use super::*;

fn record(agent: SessionAgent, id: &str, live: Option<LiveState>) -> SessionRecord {
    SessionRecord {
        agent,
        session_id: id.into(),
        title: "title".into(),
        cwd: Some("/work/project".into()),
        updated_at: Utc.with_ymd_and_hms(2026, 12, 13, 12, 0, 0).unwrap(),
        archived: false,
        live,
        transcript_path: None,
    }
}

fn exists(_: &Path) -> bool {
    true
}

fn command_of(plan: Result<OpenPlan, OpenError>) -> String {
    match plan {
        Ok(OpenPlan::NewTab { command, .. }) => command,
        other => panic!("expected a new tab, got {other:?}"),
    }
}

#[test]
fn open_in_pane_focuses() {
    let id = EntityId::new();
    let live = Some(LiveState::InWarpPane {
        terminal_view_id: id,
        busy: false,
    });
    let plan = plan_open(&record(SessionAgent::Claude, "abc", live), |_| false);
    assert_eq!(plan, Ok(OpenPlan::FocusPane(id)));
}

#[test]
fn open_not_running_resumes_claude_and_codex() {
    let claude = plan_open(&record(SessionAgent::Claude, "abc-1", None), exists);
    assert_eq!(
        claude,
        Ok(OpenPlan::NewTab {
            cwd: PathBuf::from("/work/project"),
            command: "claude --resume abc-1".into(),
        })
    );
    let codex = plan_open(&record(SessionAgent::Codex, "abc-1", None), exists);
    assert_eq!(command_of(codex), "codex resume abc-1");
}

#[test]
fn open_elsewhere_forks_claude_and_codex() {
    let live = Some(LiveState::Elsewhere { busy: true });
    let claude = plan_open(&record(SessionAgent::Claude, "abc", live.clone()), exists);
    assert_eq!(command_of(claude), "claude --resume abc --fork-session");
    let codex = plan_open(&record(SessionAgent::Codex, "abc", live), exists);
    assert_eq!(command_of(codex), "codex fork abc");
}

#[test]
fn open_possibly_elsewhere_forks() {
    let live = Some(LiveState::PossiblyElsewhere);
    let codex = plan_open(&record(SessionAgent::Codex, "abc", live), exists);
    assert_eq!(command_of(codex), "codex fork abc");
}

#[test]
fn open_missing_folder_errors() {
    let plan = plan_open(&record(SessionAgent::Claude, "abc", None), |_| false);
    assert_eq!(plan, Err(OpenError::MissingFolder));
    assert_eq!(
        OpenError::MissingFolder.to_string(),
        "That project folder no longer exists"
    );
}

#[test]
fn open_without_folder_errors() {
    let mut no_cwd = record(SessionAgent::Claude, "abc", None);
    no_cwd.cwd = None;
    assert_eq!(plan_open(&no_cwd, exists), Err(OpenError::NoFolder));
    assert_eq!(
        OpenError::NoFolder.to_string(),
        "This session has no project folder"
    );
}

#[test]
fn open_unsafe_id_errors() {
    let plan = plan_open(&record(SessionAgent::Claude, "abc; rm -rf ~", None), exists);
    assert_eq!(plan, Err(OpenError::UnsafeId));
    assert_eq!(
        OpenError::UnsafeId.to_string(),
        "This session id can't be opened safely"
    );
}

#[test]
fn live_sessions_cannot_be_archived_or_deleted() {
    assert!(can_archive_or_delete(&record(
        SessionAgent::Claude,
        "a",
        None
    )));
    for live in [
        LiveState::Elsewhere { busy: false },
        LiveState::PossiblyElsewhere,
        LiveState::InWarpPane {
            terminal_view_id: EntityId::new(),
            busy: false,
        },
    ] {
        assert!(!can_archive_or_delete(&record(
            SessionAgent::Codex,
            "a",
            Some(live)
        )));
    }
}

#[test]
fn codex_command_rejects_unsafe_id_before_running() {
    let result = futures::executor::block_on(codex_session_command(
        CodexVerb::Delete,
        "x; rm -rf ~",
        None,
    ));
    assert_eq!(result, Err("This session id can't be opened safely".into()));
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "moves files into the real macOS Trash; run with --ignored"]
fn trash_moves_transcript_and_sibling_dir() {
    let dir = tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap();
    let transcript = dir.path().join("sess-1.jsonl");
    let sibling = dir.path().join("sess-1");
    fs::write(&transcript, "{}\n").unwrap();
    fs::create_dir(&sibling).unwrap();
    fs::write(sibling.join("agent.jsonl"), "{}\n").unwrap();

    trash_claude_session(&transcript).unwrap();

    assert!(!transcript.exists());
    assert!(!sibling.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn trash_missing_file_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    assert!(trash_claude_session(&dir.path().join("nope.jsonl")).is_err());
}
