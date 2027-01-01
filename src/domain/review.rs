//! A round in which a Reviewer judges an item, and its result.

use serde::{Deserialize, Serialize};

use super::{EventKind, ItemEvent, Shortage};

/// Lifecycle of one agent review round.
///
/// A pending review belongs to a live reviewer agent. Finishing it records a
/// verdict but does not, by itself, move the item: `approved` keeps the item
/// in Review until it is accepted, by a human or with `review.auto_done` by
/// Automatic Review, and `rejected` leaves the item in Review with the
/// reviewer's note until it is sent back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewState {
    Pending,
    Approved,
    Rejected,
    Cancelled,
}

impl ReviewState {
    pub fn as_str(self) -> &'static str {
        match self {
            ReviewState::Pending => "pending",
            ReviewState::Approved => "approved",
            ReviewState::Rejected => "rejected",
            ReviewState::Cancelled => "cancelled",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ReviewState::Pending => "reviewing",
            ReviewState::Approved => "agent approved",
            ReviewState::Rejected => "agent rejected",
            ReviewState::Cancelled => "review cancelled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(ReviewState::Pending),
            "approved" => Some(ReviewState::Approved),
            "rejected" => Some(ReviewState::Rejected),
            "cancelled" => Some(ReviewState::Cancelled),
            _ => None,
        }
    }
}

impl std::fmt::Display for ReviewState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One review round requested for an item.
///
/// `token` is the capability handed to the reviewer agent in its prompt. It is
/// never serialized, so `--json` and `item review show` cannot leak the key
/// the implementing agent would need to forge a verdict.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemReview {
    pub id: i64,
    pub item_id: i64,
    pub reviewer_agent: String,
    /// Such as `codex`. `None` if nobody has recorded it.
    #[serde(default)]
    pub agent_kind: Option<String>,
    /// Why this one reviews and not the agent of the settings, if it is the fallback.
    #[serde(default)]
    pub instead_of: Option<Shortage>,
    #[serde(default)]
    pub reviewer_pane: Option<String>,
    #[serde(default)]
    pub reviewer_workspace: Option<String>,
    #[serde(default)]
    pub reviewer_tab: Option<String>,
    #[serde(skip)]
    pub token: String,
    #[serde(default)]
    pub base_ref: Option<String>,
    #[serde(default)]
    pub head_ref: Option<String>,
    /// The commit in the checkout when the Reviewer was started; `None` without
    /// Git.
    #[serde(default)]
    pub commit: Option<String>,
    pub requested_at: String,
    pub state: ReviewState,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub finished_at: Option<String>,
    /// Per-entry Definition of Done verdicts reported with the verdict. While the round
    /// is pending, those that the checks have settled already.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dod: Vec<super::EntryVerdict>,
    /// Verdicts on the single acceptance criteria.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub criteria: Vec<super::EntryVerdict>,
}

impl ItemReview {
    /// The note of a round whose Reviewer has exited without a verdict.
    pub const EXITED: &str = "reviewer exited";

    pub fn is_pending(&self) -> bool {
        self.state == ReviewState::Pending
    }

    /// The Reviewer, with its kind if that is known.
    pub fn reviewer(&self) -> String {
        match &self.agent_kind {
            Some(kind) => format!("{} ({kind})", self.reviewer_agent),
            None => self.reviewer_agent.clone(),
        }
    }

    /// Whether the Reviewer was cancelled because it is not there any more.
    pub fn has_exited(&self) -> bool {
        self.state == ReviewState::Cancelled && self.note.as_deref() == Some(Self::EXITED)
    }

    /// Whether `event` is the entry in the history for the verdict of this round.
    /// It repeats the note.
    pub fn is_recorded_in(&self, event: &ItemEvent) -> bool {
        let kind = match self.state {
            ReviewState::Approved => EventKind::ReviewApproved,
            ReviewState::Rejected => EventKind::ReviewRejected,
            ReviewState::Pending | ReviewState::Cancelled => return false,
        };
        // Both get the same timestamp, see `Store::finish_review`.
        event.is(kind) && self.finished_at.as_ref() == Some(&event.at)
    }
}

/// A reviewer's final verdict, as accepted by `item review finish`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewVerdict {
    Approved,
    Rejected,
}

impl ReviewVerdict {
    pub fn state(self) -> ReviewState {
        match self {
            ReviewVerdict::Approved => ReviewState::Approved,
            ReviewVerdict::Rejected => ReviewState::Rejected,
        }
    }
}
