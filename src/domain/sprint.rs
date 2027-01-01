//! A sprint with its dates, its Sprint Goal and its outcome, and the numbers of each day for its
//! charts.

use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use super::status::Status;

/// Longest sprint in days. The Scrum Guide caps a Sprint at one month or
/// less; 31 days covers the longest calendar month.
pub const MAX_SPRINT_DAYS: u32 = 31;

/// Whether `days` is a valid sprint length (1 to [`MAX_SPRINT_DAYS`]).
pub fn is_valid_sprint_length(days: u32) -> bool {
    (1..=MAX_SPRINT_DAYS).contains(&days)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SprintState {
    Planned,
    Active,
    Closed,
    /// Ended early because its goal became obsolete; not counted in velocity.
    Cancelled,
}

impl SprintState {
    pub fn as_str(self) -> &'static str {
        match self {
            SprintState::Planned => "planned",
            SprintState::Active => "active",
            SprintState::Closed => "closed",
            SprintState::Cancelled => "cancelled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "planned" => Some(SprintState::Planned),
            "active" => Some(SprintState::Active),
            "closed" => Some(SprintState::Closed),
            "cancelled" => Some(SprintState::Cancelled),
            _ => None,
        }
    }

    /// Closed or cancelled: the sprint is over and read-only.
    pub fn is_finished(self) -> bool {
        matches!(self, SprintState::Closed | SprintState::Cancelled)
    }
}

impl std::fmt::Display for SprintState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Whether a closed sprint met its Sprint Goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalOutcome {
    Yes,
    Partial,
    No,
}

impl GoalOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            GoalOutcome::Yes => "yes",
            GoalOutcome::Partial => "partial",
            GoalOutcome::No => "no",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "yes" | "met" | "y" => Some(GoalOutcome::Yes),
            "partial" | "partly" | "p" => Some(GoalOutcome::Partial),
            "no" | "missed" | "n" => Some(GoalOutcome::No),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            GoalOutcome::Yes => "met",
            GoalOutcome::Partial => "partially met",
            GoalOutcome::No => "not met",
        }
    }
}

/// Progress of a sprint's goal items: how many are Done out of how many.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GoalProgress {
    pub done: u32,
    pub total: u32,
}

impl GoalProgress {
    /// Count goal items among `items` (archived and cancelled work excluded).
    pub fn of(items: &[super::Item]) -> Self {
        let mut progress = GoalProgress::default();
        for item in items.iter().filter(|item| {
            item.goal_item && item.archived_at.is_none() && item.status != super::Status::Cancelled
        }) {
            progress.total += 1;
            if item.status == super::Status::Done {
                progress.done += 1;
            }
        }
        progress
    }

    /// The outcome these numbers suggest; `None` without goal items.
    pub fn suggested_outcome(self) -> Option<GoalOutcome> {
        match (self.done, self.total) {
            (_, 0) => None,
            (done, total) if done >= total => Some(GoalOutcome::Yes),
            (0, _) => Some(GoalOutcome::No),
            _ => Some(GoalOutcome::Partial),
        }
    }
}

/// How much of a sprint's work is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "unit", rename_all = "snake_case")]
pub enum SprintProgress {
    Points {
        done: u32,
        total: u32,
    },
    /// Number of items, for a sprint without any points.
    Items {
        done: u32,
        total: u32,
    },
}

impl std::fmt::Display for GoalOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sprint {
    pub id: i64,
    pub board_id: i64,
    pub name: String,
    pub goal: Option<String>,
    pub starts_on: String,
    pub ends_on: String,
    pub state: SprintState,
    pub velocity_points: Option<u32>,
    pub created_at: String,
    pub closed_at: Option<String>,
    /// Repository-relative path of the requirements document for this sprint.
    #[serde(default)]
    pub requirements_path: Option<String>,
    /// Optional capacity in story points.
    #[serde(default)]
    pub capacity_points: Option<u32>,
    /// Points committed when the sprint closed.
    #[serde(default)]
    pub committed_points: Option<u32>,
    /// Sprint Goal outcome recorded at close.
    #[serde(default)]
    pub goal_met: Option<GoalOutcome>,
    #[serde(default)]
    pub goal_note: Option<String>,
    /// Goal-item progress frozen when the sprint closed.
    #[serde(default)]
    pub goal_progress: Option<GoalProgress>,
    /// Why the sprint was cancelled.
    #[serde(default)]
    pub cancel_reason: Option<String>,
    /// Points added to / removed from the sprint after its first day, frozen
    /// at close.
    #[serde(default)]
    pub scope_added_points: Option<u32>,
    #[serde(default)]
    pub scope_removed_points: Option<u32>,
    /// When the Sprint Review was last held (`sprint review`).
    #[serde(default)]
    pub review_held_at: Option<String>,
    /// When the Sprint Retrospective was last held (`retro write`).
    #[serde(default)]
    pub retro_held_at: Option<String>,
}

/// The Scrum events whose holding is recorded on a sprint, so the
/// Facilitator can remind about the ones still missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrumEvent {
    SprintReview,
    Retrospective,
}

/// One day's burndown point for a sprint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SprintSnapshot {
    pub sprint_id: i64,
    /// `YYYY-MM-DD`
    pub day: String,
    pub remaining_points: u32,
    pub done_points: u32,
}

/// One day's status distribution for a sprint's cumulative flow diagram.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CfdPoint {
    /// `YYYY-MM-DD`
    pub day: String,
    /// Item counts in `Status::BOARD` order (Backlog through Done).
    pub counts: Vec<(Status, u32)>,
}

impl Sprint {
    pub fn date_range(&self) -> Option<(Date, Date)> {
        let start: Date = self.starts_on.parse().ok()?;
        let end: Date = self.ends_on.parse().ok()?;
        Some((start, end))
    }

    /// Days the sprint has run past its last day (`None` while within its
    /// timebox or when it is not active).
    pub fn days_overdue(&self, today: Date) -> Option<i64> {
        if self.state != SprintState::Active {
            return None;
        }
        let (_, end) = self.date_range()?;
        let days = i64::from((today - end).get_days());
        (days > 0).then_some(days)
    }

    /// The sprint's local days as UTC timestamps (`%Y-%m-%dT%H:%M:%SZ`, the
    /// stored format): from the start of its first day to the last second of
    /// its last day in `tz`. Sprint days are local dates while event times
    /// are UTC, so appending `T00:00:00Z` to a date would be off by the
    /// zone's offset.
    pub fn utc_bounds(&self, tz: &jiff::tz::TimeZone) -> Option<(String, String)> {
        let (start, end) = self.date_range()?;
        let first = start.to_zoned_datetime(tz.clone()).ok()?.timestamp();
        let after = end
            .tomorrow()
            .ok()?
            .to_zoned_datetime(tz.clone())
            .ok()?
            .timestamp();
        let last = after.checked_sub(jiff::SignedDuration::from_secs(1)).ok()?;
        let format = |at: jiff::Timestamp| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
        Some((format(first), format(last)))
    }

    pub fn total_days(&self) -> Option<i64> {
        let (start, end) = self.date_range()?;
        Some(i64::from((end - start).get_days()) + 1)
    }

    pub fn days_left(&self, today: Date) -> Option<i64> {
        let (_, end) = self.date_range()?;
        Some((i64::from((end - today).get_days()) + 1).max(0))
    }

    /// Starting point for the ideal burndown line: capacity when known,
    /// otherwise the first recorded snapshot's remaining points.
    pub fn ideal_burndown_total(&self, snapshots: &[SprintSnapshot]) -> Option<u32> {
        self.capacity_points
            .or_else(|| snapshots.first().map(|snapshot| snapshot.remaining_points))
    }

    /// Ideal remaining points on `day` for a straight line from `total` on
    /// the sprint's first day to zero on its last day.
    pub fn ideal_remaining(&self, day: &str, total: u32) -> Option<f64> {
        let (start, end) = self.date_range()?;
        let date: Date = day.parse().ok()?;
        let span_days = i64::from((end - start).get_days());
        if span_days <= 0 {
            return Some(0.0);
        }
        let offset = i64::from((date - start).get_days());
        let ratio = (span_days - offset).max(0) as f64 / span_days as f64;
        Some(f64::from(total) * ratio)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_bounds_cover_the_local_days() {
        let sprint: Sprint = serde_json::from_value(serde_json::json!({
            "id": 1, "board_id": 1, "name": "s1", "goal": null,
            "starts_on": "2026-12-01", "ends_on": "2026-12-11", "state": "active",
            "velocity_points": null, "created_at": "2026-12-01T00:00:00Z", "closed_at": null
        }))
        .expect("sprint");
        let utc_minus_5 = jiff::tz::TimeZone::fixed(jiff::tz::offset(-5));
        assert_eq!(
            sprint.utc_bounds(&utc_minus_5),
            Some((
                "2026-12-01T05:00:00Z".to_string(),
                "2026-12-12T04:59:59Z".to_string()
            ))
        );
        assert_eq!(
            sprint.utc_bounds(&jiff::tz::TimeZone::UTC),
            Some((
                "2026-12-01T00:00:00Z".to_string(),
                "2026-12-11T23:59:59Z".to_string()
            ))
        );
    }
}
