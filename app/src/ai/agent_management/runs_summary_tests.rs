use chrono::{TimeZone, Utc};

use super::*;
use crate::ai::agent_conversations_model::entry::AgentConversationPrincipal;

fn run(
    created_at: DateTime<Utc>,
    status: AgentRunDisplayStatus,
    directory: Option<&str>,
) -> AgentConversationDisplayData {
    AgentConversationDisplayData {
        title: "run".to_string(),
        initial_query: None,
        created_at,
        last_updated: created_at,
        status,
        creator: AgentConversationPrincipal {
            name: None,
            uid: None,
            principal_type: None,
        },
        executor: None,
        request_usage: None,
        cost_in_cents: None,
        run_time: None,
        session_status: None,
        source: None,
        working_directory: directory.map(str::to_string),
        environment_id: None,
        harness: None,
        artifacts: Vec::new(),
    }
}

fn utc(day: u32, hour: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, day, hour, 0, 0).unwrap()
}

#[test]
fn empty_input_is_zero_filled() {
    let summary = RunsSummary::compute([], utc(13, 12), FixedOffset::east_opt(0).unwrap());
    assert_eq!(summary.total, 0);
    assert_eq!(summary.last_7_days, 0);
    assert_eq!(summary.daily.len(), DAILY_WINDOW_DAYS);
    assert!(summary.daily.iter().all(|day| day.count == 0));
    assert!(summary.statuses.is_empty());
    assert!(summary.top_directories.is_empty());
    assert_eq!(
        summary.daily.last().unwrap().date,
        NaiveDate::from_ymd_opt(2026, 12, 13).unwrap()
    );
    assert_eq!(
        summary.daily.first().unwrap().date,
        NaiveDate::from_ymd_opt(2026, 11, 30).unwrap()
    );
}

#[test]
fn counts_totals_recent_and_daily() {
    let runs = [
        run(utc(13, 9), AgentRunDisplayStatus::TaskSucceeded, None),
        run(utc(13, 1), AgentRunDisplayStatus::TaskSucceeded, None),
        run(utc(6, 12), AgentRunDisplayStatus::TaskSucceeded, None),
        run(utc(5, 12), AgentRunDisplayStatus::TaskSucceeded, None),
        run(utc(1, 12), AgentRunDisplayStatus::TaskSucceeded, None),
        run(
            utc(11, 1) - Duration::days(40),
            AgentRunDisplayStatus::TaskSucceeded,
            None,
        ),
    ];
    let summary = RunsSummary::compute(&runs, utc(13, 12), FixedOffset::east_opt(0).unwrap());
    assert_eq!(summary.total, 6);
    assert_eq!(summary.last_7_days, 3);
    assert_eq!(summary.daily.last().unwrap().count, 2);
    let in_window: usize = summary.daily.iter().map(|day| day.count).sum();
    assert_eq!(in_window, 5);
}

#[test]
fn daily_buckets_follow_the_local_offset() {
    let runs = [run(utc(13, 1), AgentRunDisplayStatus::TaskSucceeded, None)];
    let now = utc(13, 3);
    let west = FixedOffset::west_opt(5 * 3600).unwrap();
    let summary = RunsSummary::compute(&runs, now, west);
    // 03:00 UTC is still Dec 12 at UTC-5, and so is the run.
    assert_eq!(
        summary.daily.last().unwrap().date,
        NaiveDate::from_ymd_opt(2026, 12, 12).unwrap()
    );
    assert_eq!(summary.daily.last().unwrap().count, 1);
}

#[test]
fn groups_statuses_in_legend_order() {
    let runs = [
        run(utc(13, 1), AgentRunDisplayStatus::TaskError, None),
        run(utc(13, 1), AgentRunDisplayStatus::ConversationError, None),
        run(utc(13, 1), AgentRunDisplayStatus::TaskQueued, None),
        run(
            utc(13, 1),
            AgentRunDisplayStatus::ConversationSucceeded,
            None,
        ),
        run(utc(13, 1), AgentRunDisplayStatus::TaskCancelled, None),
        run(
            utc(13, 1),
            AgentRunDisplayStatus::TaskBlocked {
                blocked_action: "x".to_string(),
            },
            None,
        ),
    ];
    let summary = RunsSummary::compute(&runs, utc(13, 12), FixedOffset::east_opt(0).unwrap());
    assert_eq!(
        summary.statuses,
        vec![
            (StatusBucket::Done, 1),
            (StatusBucket::Active, 1),
            (StatusBucket::Blocked, 1),
            (StatusBucket::Failed, 2),
            (StatusBucket::Cancelled, 1),
        ]
    );
}

#[test]
fn top_directories_are_ranked_capped_and_skip_empty() {
    let mut runs = Vec::new();
    for (path, count) in [
        ("/a", 1),
        ("/b", 4),
        ("/c", 2),
        ("/d", 2),
        ("/e", 3),
        ("/f", 5),
    ] {
        for _ in 0..count {
            runs.push(run(
                utc(13, 1),
                AgentRunDisplayStatus::TaskSucceeded,
                Some(path),
            ));
        }
    }
    runs.push(run(utc(13, 1), AgentRunDisplayStatus::TaskSucceeded, None));
    runs.push(run(
        utc(13, 1),
        AgentRunDisplayStatus::TaskSucceeded,
        Some("  "),
    ));
    let summary = RunsSummary::compute(&runs, utc(13, 12), FixedOffset::east_opt(0).unwrap());
    let ranked: Vec<_> = summary
        .top_directories
        .iter()
        .map(|dir| (dir.path.as_str(), dir.count))
        .collect();
    assert_eq!(
        ranked,
        vec![("/f", 5), ("/b", 4), ("/e", 3), ("/c", 2), ("/d", 2)]
    );
}

#[test]
fn directory_label_uses_last_component() {
    assert_eq!(directory_label("/Users/me/project"), "project");
    assert_eq!(directory_label("/Users/me/project/"), "project");
    assert_eq!(directory_label("C:\\code\\warp"), "warp");
    assert_eq!(directory_label("/"), "/");
    assert_eq!(directory_label("repo"), "repo");
}
