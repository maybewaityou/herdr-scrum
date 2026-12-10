use jiff::civil::Date;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SprintState {
    Planned,
    Active,
    Closed,
}

impl SprintState {
    pub fn as_str(self) -> &'static str {
        match self {
            SprintState::Planned => "planned",
            SprintState::Active => "active",
            SprintState::Closed => "closed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "planned" => Some(SprintState::Planned),
            "active" => Some(SprintState::Active),
            "closed" => Some(SprintState::Closed),
            _ => None,
        }
    }
}

impl std::fmt::Display for SprintState {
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

impl Sprint {
    pub fn date_range(&self) -> Option<(Date, Date)> {
        let start: Date = self.starts_on.parse().ok()?;
        let end: Date = self.ends_on.parse().ok()?;
        Some((start, end))
    }

    pub fn total_days(&self) -> Option<i64> {
        let (start, end) = self.date_range()?;
        Some(i64::from((end - start).get_days()) + 1)
    }

    pub fn days_left(&self, today: Date) -> Option<i64> {
        let (_, end) = self.date_range()?;
        Some((i64::from((end - today).get_days()) + 1).max(0))
    }
}
