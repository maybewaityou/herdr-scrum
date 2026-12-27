//! Whether the Developer Agent reported its work on an item as finished.

use serde::Serialize;

/// What the board knows about the end of an item's current work.
///
/// Only work since the item last entered In Progress counts. An earlier
/// report describes work that was sent back and stays in the history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Completion {
    /// The agent gave a Completion Report.
    Reported {
        /// The `completion_reported` event that holds the report.
        #[serde(skip)]
        event_id: i64,
        at: String,
        summary: String,
    },
    /// The item is in Review only because its agent stopped. The work may be
    /// finished, but the agent may as well be asking a question.
    Missing,
}
