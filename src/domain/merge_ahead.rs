//! How far the next item of the Merge Queue is Prepared Ahead (ADR 0003).

use serde::{Deserialize, Serialize};

use super::Message;

/// How far the next item of the Merge Queue is Prepared Ahead (ADR 0003).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AheadState {
    /// Its checkout is made, and its Finalizer is being started there.
    Starting,
    /// The Finalizer is at work.
    Preparing,
    /// The tests have passed. The item is merged once the one before it is.
    Ready,
    /// It could not be merged, or its tests failed. That only counts if the item before it is
    /// merged.
    Failed,
    /// It was the item's turn, and what was prepared counts.
    Used,
    /// It does not count: the Base Branch did not become what was tested, or the item is not
    /// to be merged any more.
    Void,
}

impl AheadState {
    pub fn as_str(self) -> &'static str {
        match self {
            AheadState::Starting => "starting",
            AheadState::Preparing => "preparing",
            AheadState::Ready => "ready",
            AheadState::Failed => "failed",
            AheadState::Used => "used",
            AheadState::Void => "void",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "starting" => Some(AheadState::Starting),
            "preparing" => Some(AheadState::Preparing),
            "ready" => Some(AheadState::Ready),
            "failed" => Some(AheadState::Failed),
            "used" => Some(AheadState::Used),
            "void" => Some(AheadState::Void),
            _ => None,
        }
    }

    /// Whether it still waits for what becomes of the item before it.
    pub fn is_open(self) -> bool {
        !matches!(self, AheadState::Used | AheadState::Void)
    }
}

/// What a queued item shows while it is Prepared Ahead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedAhead {
    pub state: AheadState,
    /// The key of the item that is merged before it.
    pub after: String,
    pub started_at: String,
    /// The Finalizer that prepares it, once it is started.
    #[serde(default)]
    pub agent: Option<String>,
    /// What that said at the end.
    #[serde(default)]
    pub note: Option<String>,
}

impl PreparedAhead {
    pub const PREPARING: &str = "preparing ahead · {} is merged first";
    pub const READY: &str = "prepared ahead · waits until {} is merged";
    pub const FAILED: &str = "could not be prepared ahead · counts once {} is merged";

    /// How it stands. The UI translates it.
    pub fn standing(&self) -> Message {
        let template = match self.state {
            AheadState::Ready => Self::READY,
            AheadState::Failed => Self::FAILED,
            _ => Self::PREPARING,
        };
        Message::new(template, [self.after.clone()])
    }
}

/// A checkout in which the next item of the Merge Queue is merged and tested together with the
/// one before it, while that is still being merged.
#[derive(Debug, Clone)]
pub struct MergeAhead {
    pub id: i64,
    pub item_id: i64,
    /// The round of the item in the Merge Queue.
    pub finalize_id: i64,
    /// The round of the item before it, and the key of that.
    pub after_id: i64,
    pub after: String,
    /// Where the branch of the item is, and stays until it is merged.
    pub started_from: String,
    /// The commit of the item before it, which the Base Branch has yet to get.
    pub built_on: String,
    /// The path of the checkout. No branch is checked out there.
    pub checkout: String,
    pub state: AheadState,
    pub started_at: String,
    /// When its Finalizer had its brief.
    pub briefed_at: Option<String>,
    pub agent: Option<String>,
    pub pane_id: Option<String>,
    pub workspace_id: Option<String>,
    pub tab_id: Option<String>,
    /// As for [`super::ItemFinalize::token`].
    pub token: Option<String>,
    pub note: Option<String>,
    /// Whether the item has to change before it can be merged, for one that has failed.
    pub needs_rework: bool,
    /// The tab that starts it.
    pub start_tab_id: Option<String>,
}
