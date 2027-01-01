//! A round in which a Finalizer merges an accepted item, from the Merge Queue to its result.

use serde::{Deserialize, Serialize};

use super::{EventKind, ItemEvent, Message, PreparedAhead};

/// Lifecycle of one finalize round (merge + cleanup before Done).
///
/// A queued round waits in the Merge Queue of its board and has no finalizer yet; it
/// becomes the pending one when its turn comes. A pending round belongs to a live
/// finalizer agent, which may have stopped (see [`ItemFinalize::has_stopped`]).
/// `completed` means the merge was verified and the implementation surfaces were cleaned
/// up; the item has moved to Done in the same transaction. `failed` and `cancelled`
/// rounds leave the item in Review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinalizeState {
    Queued,
    Pending,
    Completed,
    Failed,
    Cancelled,
}

impl FinalizeState {
    pub fn as_str(self) -> &'static str {
        match self {
            FinalizeState::Queued => "queued",
            FinalizeState::Pending => "pending",
            FinalizeState::Completed => "completed",
            FinalizeState::Failed => "failed",
            FinalizeState::Cancelled => "cancelled",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FinalizeState::Queued => "queued to be merged",
            FinalizeState::Pending => "finalizing",
            FinalizeState::Completed => "finalized",
            FinalizeState::Failed => "finalize failed",
            FinalizeState::Cancelled => "finalize cancelled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(FinalizeState::Queued),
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

/// The agent that the human chose to merge an item, instead of the one in the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChosenAgent {
    pub kind: String,
    pub args: Vec<String>,
}

/// One merge + cleanup round requested before an item reaches Done.
///
/// `token` is the capability handed to the finalizer agent in its prompt; it
/// is never serialized, so it cannot leak through `--json` or `show`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemFinalize {
    pub id: i64,
    pub item_id: i64,
    /// Empty until the finalizer is started.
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
    /// When the item was queued, or its finalizer was started.
    pub requested_at: String,
    /// When the finalizer had its brief; `None` while it is being started.
    #[serde(default)]
    pub briefed_at: Option<String>,
    pub state: FinalizeState,
    /// How many items of the board are merged before this one. `None` unless it is
    /// queued.
    #[serde(default)]
    pub ahead: Option<u32>,
    /// How far it is Prepared Ahead, while it is queued.
    #[serde(default)]
    pub prepared_ahead: Option<Box<PreparedAhead>>,
    /// When some process set out to start the finalizer: it is the item's turn.
    #[serde(skip)]
    pub opened_at: Option<String>,
    /// Since when it could have been the item's turn, had its Herdr session looked.
    #[serde(skip)]
    pub due_at: Option<String>,
    #[serde(skip)]
    pub chosen_agent: Option<ChosenAgent>,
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
    /// What the checkout of the item was at when it was accepted, by whomever.
    #[serde(skip)]
    pub accepted_commit: Option<String>,
    /// When the agent of the item last reported while it was being merged, as long as nobody has
    /// looked whether that is about anything new.
    #[serde(skip)]
    pub reported_at: Option<String>,
    /// Tip of the base branch after the verified merge.
    #[serde(default)]
    pub merge_commit: Option<String>,
}

impl ItemFinalize {
    /// What the human is told once it has stopped. `{}` stands for the finalizer.
    pub const STOPPED: &str = "{} stopped without a result; answer it in its tab, \
                               accept the item again, or return it";

    /// What the human is told when nobody has got to starting the finalizer.
    pub const NOT_STARTED: &str = "starting its Finalizer was interrupted";

    /// Why an item stays in Review that has commits to merge, and no worktree on its branch: the
    /// item, its branch, its Base Branch and the command that brings the worktree back.
    pub const NOTHING_TO_MERGE_FROM: &str = "{} is not merged: {} has commits that {} lacks, and \
                                             no worktree is on that branch to merge them from; \
                                             bring it back with `{}`, then accept the item again";

    /// The same if its branch is checked out by somebody else: the item, its branch, its Base
    /// Branch, where that is and the command that gets the branch into the item's own worktree.
    pub const CHECKED_OUT_BY_OTHERS: &str = "{} is not merged: {} has commits that {} lacks, and is checked out in {}, which the \
         board has not created and leaves as it is; get the branch back into the worktree of the \
         item with `{}`, then accept the item again";

    /// The same if nothing says that the board has ever started the item: the item, its branch, its
    /// Base Branch and the command that merges the branch.
    pub const NOT_STARTED_BY_BOARD: &str = "{} is not merged: {} has commits that {} lacks, but the board has no record of \
         starting the item, so it does not know whose work that is and neither merges nor removes \
         it; merge it yourself with `{}`, then accept the item again";

    /// Why an item has no Base Branch that it could be merged into: the item, its branch and the
    /// repository.
    pub const OWN_BASE_BRANCH: &str = "the base branch of {} is not known: {} is its own branch, and the main checkout is on \
         that; switch the main checkout to the base branch, or set `[worktree] base_branch`: {}";

    /// Why an item stays in Review whose repository is not there: the item and the directory.
    pub const REPOSITORY_AWAY: &str = "{} stays in Review: its repository {} is not there, so nobody can tell whether its work \
         is merged; bring that directory back, for example by mounting its disk, then accept the \
         item again";

    pub fn is_pending(&self) -> bool {
        self.state == FinalizeState::Pending
    }

    /// Whether the item waits in the Merge Queue, or its finalizer is being started.
    pub fn is_queued(&self) -> bool {
        self.state == FinalizeState::Queued
    }

    /// Whether it is the item's turn, and somebody is starting its finalizer.
    pub fn is_starting(&self) -> bool {
        self.is_queued() && self.opened_at.is_some()
    }

    /// Whether the item is being accepted after its work was merged and its worktree removed.
    pub fn is_of_merged_branch(&self) -> bool {
        self.is_open() && self.head_ref.is_some() && self.worktree_path.is_none()
    }

    /// Whether the item is still to be merged.
    pub fn is_open(&self) -> bool {
        self.is_queued() || self.is_pending()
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
        } else if self.is_starting() {
            "starting a Finalizer"
        } else {
            self.state.label()
        }
    }

    /// How far a queued item is Prepared Ahead, unless it is its turn already.
    pub fn waits_prepared(&self) -> Option<&PreparedAhead> {
        let waits = self.is_queued() && !self.is_starting();
        self.prepared_ahead.as_deref().filter(|_| waits)
    }

    /// The label, and for an item in the Merge Queue how long the queue is before it, or how
    /// far it is Prepared Ahead.
    pub fn standing(&self) -> Message {
        if let Some(prepared) = self.waits_prepared() {
            return prepared.standing();
        }
        match self.ahead {
            Some(0) if !self.is_starting() => Message::new("queued to be merged · next", []),
            Some(ahead) if !self.is_starting() => {
                Message::new("queued to be merged · {} ahead", [ahead.to_string()])
            }
            _ => Message::new(self.label(), []),
        }
    }

    pub fn stopped_because(&self) -> String {
        Self::STOPPED.replace("{}", &self.agent)
    }
}
