use serde::{Deserialize, Serialize};

use super::{EventKind, ItemEvent};

/// Lifecycle of one finalize round (merge + cleanup before Done).
///
/// A pending round belongs to a live finalizer agent, which may have stopped (see
/// [`ItemFinalize::has_stopped`]). `completed` means the merge was verified and
/// the implementation surfaces were cleaned up; the item has moved to Done in the
/// same transaction. `failed` and `cancelled` rounds leave the item in Review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinalizeState {
    Pending,
    Completed,
    Failed,
    Cancelled,
}

impl FinalizeState {
    pub fn as_str(self) -> &'static str {
        match self {
            FinalizeState::Pending => "pending",
            FinalizeState::Completed => "completed",
            FinalizeState::Failed => "failed",
            FinalizeState::Cancelled => "cancelled",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FinalizeState::Pending => "finalizing",
            FinalizeState::Completed => "finalized",
            FinalizeState::Failed => "finalize failed",
            FinalizeState::Cancelled => "finalize cancelled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(FinalizeState::Pending),
            "completed" => Some(FinalizeState::Completed),
            "failed" => Some(FinalizeState::Failed),
            "cancelled" => Some(FinalizeState::Cancelled),
            _ => None,
        }
    }
}

impl std::fmt::Display for FinalizeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One merge + cleanup round requested before an item reaches Done.
///
/// `token` is the capability handed to the finalizer agent in its prompt; it
/// is never serialized, so it cannot leak through `--json` or `show`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemFinalize {
    pub id: i64,
    pub item_id: i64,
    pub agent: String,
    #[serde(default)]
    pub pane_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub tab_id: Option<String>,
    #[serde(skip)]
    pub token: String,
    #[serde(default)]
    pub base_ref: Option<String>,
    #[serde(default)]
    pub head_ref: Option<String>,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub source_checkout: Option<String>,
    pub requested_at: String,
    /// When the finalizer had its brief; `None` while it is being started.
    #[serde(default)]
    pub briefed_at: Option<String>,
    pub state: FinalizeState,
    /// When a pending round came to need the human, see [`Self::has_stopped`].
    #[serde(default)]
    pub stopped_at: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub finished_at: Option<String>,
    /// For a round that no human asked for: the commit that a Reviewer approved,
    /// and the only work that may be merged.
    #[serde(default)]
    pub reviewed_commit: Option<String>,
    /// Tip of the base branch after the verified merge.
    #[serde(default)]
    pub merge_commit: Option<String>,
}

impl ItemFinalize {
    /// What the human is told once it has stopped. `{}` stands for the finalizer.
    pub const STOPPED: &str = "{} stopped without a result; answer it in its tab, \
                               accept the item again, or return it";

    pub fn is_pending(&self) -> bool {
        self.state == FinalizeState::Pending
    }

    /// Whether the finalizer has ended its turn without a result. That can still
    /// come until a human goes on without it.
    pub fn has_stopped(&self) -> bool {
        self.is_pending() && self.stopped_at.is_some()
    }

    /// Whether `event` is the entry in the history for the failure of this round.
    /// It repeats the note.
    pub fn is_recorded_in(&self, event: &ItemEvent) -> bool {
        // Both get the same timestamp, see `record_failure` in the store.
        self.state == FinalizeState::Failed
            && event.is(EventKind::FinalizeFailed)
            && self.finished_at.as_ref() == Some(&event.at)
    }

    /// Label for the CLI and the details.
    pub fn label(&self) -> &'static str {
        if self.has_stopped() {
            "needs you"
        } else {
            self.state.label()
        }
    }

    pub fn stopped_because(&self) -> String {
        Self::STOPPED.replace("{}", &self.agent)
    }
}
