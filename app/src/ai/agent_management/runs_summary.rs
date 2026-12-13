use std::collections::HashMap;

use chrono::{DateTime, Duration, FixedOffset, NaiveDate, Utc};

use crate::ai::agent_conversations_model::AgentRunDisplayStatus;
use crate::ai::agent_conversations_model::entry::AgentConversationDisplayData;

/// Number of days shown in the runs-per-day chart, ending with today.
pub const DAILY_WINDOW_DAYS: usize = 14;
const RECENT_WINDOW_DAYS: i64 = 7;
const TOP_DIRECTORY_COUNT: usize = 5;

/// Coarse status groups used by the summary's stacked bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusBucket {
    Active,
    Done,
    Failed,
    Blocked,
    Cancelled,
}

impl StatusBucket {
    /// Display order of the legend and stacked bar.
    pub const ALL: [StatusBucket; 5] = [
        StatusBucket::Done,
        StatusBucket::Active,
        StatusBucket::Blocked,
        StatusBucket::Failed,
        StatusBucket::Cancelled,
    ];

    pub fn from_status(status: &AgentRunDisplayStatus) -> Self {
        match status {
            AgentRunDisplayStatus::TaskQueued
            | AgentRunDisplayStatus::TaskPending
            | AgentRunDisplayStatus::TaskClaimed
            | AgentRunDisplayStatus::TaskInProgress
            | AgentRunDisplayStatus::ConversationInProgress => StatusBucket::Active,
            AgentRunDisplayStatus::TaskSucceeded | AgentRunDisplayStatus::ConversationSucceeded => {
                StatusBucket::Done
            }
            AgentRunDisplayStatus::TaskFailed
            | AgentRunDisplayStatus::TaskError
            | AgentRunDisplayStatus::TaskUnknown
            | AgentRunDisplayStatus::ConversationError => StatusBucket::Failed,
            AgentRunDisplayStatus::TaskBlocked { .. }
            | AgentRunDisplayStatus::ConversationBlocked { .. } => StatusBucket::Blocked,
            AgentRunDisplayStatus::TaskCancelled | AgentRunDisplayStatus::ConversationCancelled => {
                StatusBucket::Cancelled
            }
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            StatusBucket::Active => "In progress",
            StatusBucket::Done => "Done",
            StatusBucket::Failed => "Failed",
            StatusBucket::Blocked => "Blocked",
            StatusBucket::Cancelled => "Cancelled",
        }
    }

    /// A status whose icon color represents the whole bucket.
    pub fn representative_status(self) -> AgentRunDisplayStatus {
        match self {
            StatusBucket::Active => AgentRunDisplayStatus::ConversationInProgress,
            StatusBucket::Done => AgentRunDisplayStatus::ConversationSucceeded,
            StatusBucket::Failed => AgentRunDisplayStatus::ConversationError,
            StatusBucket::Blocked => AgentRunDisplayStatus::TaskBlocked {
                blocked_action: String::new(),
            },
            StatusBucket::Cancelled => AgentRunDisplayStatus::ConversationCancelled,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayCount {
    pub date: NaiveDate,
    pub count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectoryCount {
    pub path: String,
    pub count: usize,
}

/// Aggregates over the runs currently shown on the Runs page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunsSummary {
    pub total: usize,
    pub last_7_days: usize,
    /// Oldest first, always [`DAILY_WINDOW_DAYS`] entries once computed.
    pub daily: Vec<DayCount>,
    /// Non-empty buckets only, in [`StatusBucket::ALL`] order.
    pub statuses: Vec<(StatusBucket, usize)>,
    /// Most runs first, ties broken by path.
    pub top_directories: Vec<DirectoryCount>,
}

impl RunsSummary {
    /// Buckets days using `offset` so the chart follows the user's local calendar.
    pub fn compute<'a>(
        runs: impl IntoIterator<Item = &'a AgentConversationDisplayData>,
        now: DateTime<Utc>,
        offset: FixedOffset,
    ) -> Self {
        let today = now.with_timezone(&offset).date_naive();
        let mut daily: Vec<DayCount> = (0..DAILY_WINDOW_DAYS as i64)
            .rev()
            .map(|days_ago| DayCount {
                date: today - Duration::days(days_ago),
                count: 0,
            })
            .collect();
        let recent_cutoff = now - Duration::days(RECENT_WINDOW_DAYS);
        let mut status_counts: HashMap<StatusBucket, usize> = HashMap::new();
        let mut directory_counts: HashMap<&str, usize> = HashMap::new();
        let mut total = 0;
        let mut last_7_days = 0;

        for run in runs {
            total += 1;
            if run.created_at >= recent_cutoff && run.created_at <= now {
                last_7_days += 1;
            }
            let run_date = run.created_at.with_timezone(&offset).date_naive();
            if let Some(day) = daily.iter_mut().find(|day| day.date == run_date) {
                day.count += 1;
            }
            *status_counts
                .entry(StatusBucket::from_status(&run.status))
                .or_default() += 1;
            if let Some(directory) = run
                .working_directory
                .as_deref()
                .map(str::trim)
                .filter(|directory| !directory.is_empty())
            {
                *directory_counts.entry(directory).or_default() += 1;
            }
        }

        let statuses = StatusBucket::ALL
            .into_iter()
            .filter_map(|bucket| {
                let count = status_counts.get(&bucket).copied().unwrap_or(0);
                (count > 0).then_some((bucket, count))
            })
            .collect();

        let mut top_directories: Vec<DirectoryCount> = directory_counts
            .into_iter()
            .map(|(path, count)| DirectoryCount {
                path: path.to_string(),
                count,
            })
            .collect();
        top_directories.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.path.cmp(&b.path)));
        top_directories.truncate(TOP_DIRECTORY_COUNT);

        Self {
            total,
            last_7_days,
            daily,
            statuses,
            top_directories,
        }
    }
}

/// Last path component, falling back to the full path for roots like `/`.
pub fn directory_label(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}

#[cfg(test)]
#[path = "runs_summary_tests.rs"]
mod tests;
