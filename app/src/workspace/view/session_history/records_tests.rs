use chrono::{Duration, TimeZone as _};
use warpui::EntityId;

use super::*;

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 13, 12, 0, 0).unwrap()
}

fn record(id: &str, age_minutes: i64, live: Option<LiveState>) -> SessionRecord {
    SessionRecord {
        agent: SessionAgent::Claude,
        session_id: id.into(),
        title: format!("title {id}"),
        cwd: Some(format!("/work/project-{id}")),
        updated_at: now() - Duration::minutes(age_minutes),
        archived: false,
        live,
        transcript_path: None,
    }
}

fn pane(busy: bool) -> Option<LiveState> {
    Some(LiveState::InWarpPane {
        terminal_view_id: EntityId::new(),
        busy,
    })
}

fn ids(records: &[SessionRecord]) -> Vec<&str> {
    records.iter().map(|r| r.session_id.as_str()).collect()
}

fn live_file(pid: u32) -> ClaudeLiveFile {
    ClaudeLiveFile {
        pid,
        session_id: "s".into(),
        cwd: None,
        busy: false,
        entrypoint: None,
        name: None,
    }
}

#[test]
fn pid_reuse_by_other_process_is_not_live() {
    let file = live_file(7);
    assert!(!claude_live_is_valid(
        &file,
        |_| true,
        |_| Some("zsh".into())
    ));
    assert!(!claude_live_is_valid(&file, |_| true, |_| None));
    assert!(claude_live_is_valid(
        &file,
        |_| true,
        |_| Some("claude".into())
    ));
}

#[test]
fn dead_pid_is_not_live() {
    let file = live_file(7);
    assert!(!claude_live_is_valid(
        &file,
        |_| false,
        |_| Some("claude".into())
    ));
}

#[test]
fn own_process_is_alive_and_unused_pid_is_not() {
    assert!(pid_alive(std::process::id()));
    assert!(!pid_alive(u32::MAX));
    #[cfg(target_os = "macos")]
    assert!(real_exe_name(std::process::id()).is_some());
}

#[test]
fn codex_recent_write_is_possibly_elsewhere() {
    assert!(codex_possibly_elsewhere(
        now() - Duration::minutes(1),
        now()
    ));
    assert!(!codex_possibly_elsewhere(
        now() - Duration::minutes(3),
        now()
    ));
}

#[test]
fn busy_goes_to_working_idle_to_done_top() {
    let records = [
        record("old", 50, None),
        record("idle", 40, pane(false)),
        record("new", 5, None),
        record("busy", 30, Some(LiveState::Elsewhere { busy: true })),
        record("maybe", 20, Some(LiveState::PossiblyElsewhere)),
    ];
    let grouped = group(&records, "", &ViewOptions::default());
    assert_eq!(ids(&grouped.working), ["busy"]);
    assert_eq!(ids(&grouped.done), ["maybe", "idle", "new", "old"]);
}

#[test]
fn idle_in_working_option() {
    let records = [
        record("idle", 40, pane(false)),
        record("maybe", 20, Some(LiveState::PossiblyElsewhere)),
        record("plain", 5, None),
    ];
    let options = ViewOptions {
        idle_in_working: true,
        ..ViewOptions::default()
    };
    let grouped = group(&records, "", &options);
    assert_eq!(ids(&grouped.working), ["idle"]);
    assert_eq!(ids(&grouped.done), ["maybe", "plain"]);
}

#[test]
fn archived_hidden_unless_option() {
    let mut archived = record("a", 1, None);
    archived.archived = true;
    let records = [archived, record("b", 2, None)];
    assert_eq!(
        ids(&group(&records, "", &ViewOptions::default()).done),
        ["b"]
    );
    let options = ViewOptions {
        show_archived: true,
        ..ViewOptions::default()
    };
    assert_eq!(ids(&group(&records, "", &options).done), ["a", "b"]);
}

#[test]
fn filter_matches_title_folder_and_id() {
    let mut titled = record("one", 1, None);
    titled.title = "Fix Login".into();
    let mut foldered = record("two", 2, None);
    foldered.cwd = Some("/work/Billing".into());
    let by_id = record("zz-9", 3, None);
    let records = [titled, foldered, by_id];
    let done = |filter: &str| {
        ids(&group(&records, filter, &ViewOptions::default()).done)
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(done("login"), ["one"]);
    assert_eq!(done("BILLING"), ["two"]);
    assert_eq!(done("zz-9"), ["zz-9"]);
    assert!(done("nothing").is_empty());
}

#[test]
fn done_sorted_newest_first() {
    let records = [
        record("a", 30, None),
        record("b", 10, None),
        record("c", 20, None),
    ];
    assert_eq!(
        ids(&group(&records, "", &ViewOptions::default()).done),
        ["b", "c", "a"]
    );
}

#[test]
fn group_by_project_sorts_by_folder_then_recency() {
    let mut x_old = record("x1", 30, None);
    x_old.cwd = Some("/w/x".into());
    let mut x_new = record("x2", 10, None);
    x_new.cwd = Some("/w/x".into());
    let mut a = record("a", 50, None);
    a.cwd = Some("/w/a".into());
    let options = ViewOptions {
        group_by_project: true,
        ..ViewOptions::default()
    };
    assert_eq!(
        ids(&group(&[x_old, x_new, a], "", &options).done),
        ["a", "x2", "x1"]
    );
}
