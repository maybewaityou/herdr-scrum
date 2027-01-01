//! The statuses of an item, in the order of the columns of the board.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Backlog,
    Ready,
    InProgress,
    Blocked,
    Review,
    Done,
    Cancelled,
}

impl Status {
    /// The six columns shown on the board.
    pub const BOARD: [Status; 6] = [
        Status::Backlog,
        Status::Ready,
        Status::InProgress,
        Status::Blocked,
        Status::Review,
        Status::Done,
    ];

    /// Board layout with the hidden-by-default Cancelled column appended.
    #[cfg(test)]
    pub const BOARD_WITH_CANCELLED: [Status; 7] = Status::ALL;

    pub const ALL: [Status; 7] = [
        Status::Backlog,
        Status::Ready,
        Status::InProgress,
        Status::Blocked,
        Status::Review,
        Status::Done,
        Status::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Status::Backlog => "backlog",
            Status::Ready => "ready",
            Status::InProgress => "in_progress",
            Status::Blocked => "blocked",
            Status::Review => "review",
            Status::Done => "done",
            Status::Cancelled => "cancelled",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Status::Backlog => "Backlog",
            Status::Ready => "Ready",
            Status::InProgress => "In Progress",
            Status::Blocked => "Blocked",
            Status::Review => "Review",
            Status::Done => "Done",
            Status::Cancelled => "Cancelled",
        }
    }

    /// Work that already entered the flow.
    ///
    /// Archiving such an item removes it from sprint accounting (remaining
    /// points, WIP counts and close carryover), so both the CLI and the TUI
    /// flag it before the action runs.
    pub fn is_in_flight(self) -> bool {
        matches!(
            self,
            Status::Ready | Status::InProgress | Status::Blocked | Status::Review
        )
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Status {
    type Err = ParseStatusError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let normalized = value.trim().to_ascii_lowercase().replace('-', "_");
        match normalized.as_str() {
            "backlog" | "todo" => Ok(Status::Backlog),
            "ready" => Ok(Status::Ready),
            "in_progress" | "progress" | "doing" => Ok(Status::InProgress),
            "blocked" => Ok(Status::Blocked),
            "review" => Ok(Status::Review),
            "done" => Ok(Status::Done),
            "cancelled" | "canceled" => Ok(Status::Cancelled),
            other => Err(ParseStatusError(other.to_string())),
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("unknown status: {0}")]
pub struct ParseStatusError(pub String);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_flight_statuses_cover_work_that_entered_the_flow() {
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Blocked,
            Status::Review,
        ] {
            assert!(status.is_in_flight(), "{status:?}");
        }
        for status in [Status::Backlog, Status::Done, Status::Cancelled] {
            assert!(!status.is_in_flight(), "{status:?}");
        }
    }
}
