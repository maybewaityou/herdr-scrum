//! The events in the history of an item, and of which kinds they are.

use serde::{Deserialize, Serialize};

use super::edit::EditDetail;
use super::extra_changes::ExtraChanges;
use super::rework::ReworkDetail;
use super::status::Status;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemEvent {
    pub id: i64,
    pub item_id: i64,
    pub at: String,
    pub kind: String,
    pub from_status: Option<Status>,
    pub to_status: Option<Status>,
    pub note: Option<String>,
    /// What a Rework record keeps in `payload_json` beside its reason: how it came
    /// back, for a review the kind of the Reviewer, and the commit that was not
    /// accepted. `None` for other events and for records from before this was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rework: Option<ReworkDetail>,
    /// What an edit has replaced in the description or the acceptance criteria, kept in
    /// `payload_json` as well. `None` for other edits and those from before this was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<EditDetail>,
    /// What a merge commit changes beyond the merge, kept in `payload_json` as well. `None` for all
    /// but [`EventKind::ExtraChanges`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_changes: Option<ExtraChanges>,
    /// The name of the Machine whose human has asked for it. `None` if it was done here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_machine: Option<String>,
}

impl ItemEvent {
    /// The typed kind, or `None` for a kind this version does not know
    /// (for example one written by a newer build).
    pub fn event_kind(&self) -> Option<EventKind> {
        EventKind::parse(&self.kind)
    }

    pub fn is(&self, kind: EventKind) -> bool {
        self.kind == kind.as_str()
    }
}

/// Every event kind written to `item_event.kind`.
///
/// The column stays a string so older databases and backups keep working;
/// code writes and compares kinds through this enum. A store test checks that
/// every kind literal in the store's SQL is listed here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventKind {
    Created,
    Edited,
    Moved,
    /// The human took back their last move.
    MoveUndone,
    /// Legacy sprint membership change (before `added_to_sprint`).
    Planned,
    AddedToSprint,
    RemovedFromSprint,
    SprintClosed,
    SprintCancelled,
    Started,
    /// An item's worktree could not be prepared, so no agent was started; the
    /// note says why.
    PreparationFailed,
    /// No Developer Agent has begun with the item, although its worktree was ready;
    /// the note says why.
    StartFailed,
    /// A human wants the item started once that is possible; the note says what it waits
    /// for. An item whose turn it is at once has no such event.
    StartQueued,
    /// A human took the item out of the Start Queue.
    StartUnqueued,
    /// The item left the Start Queue because its agent did not start, or because an item
    /// that it waited for will not be Done; the note says why.
    QueuedStartFailed,
    /// A human has given the item to another Machine; the note says to which. It stays Ready
    /// until its agent has started there.
    Dispatched,
    /// No agent has started at the Machine that the item was dispatched to; the note says why.
    DispatchFailed,
    /// The Main Machine has sent Earlier Work, and this computer had other work on the item.
    /// The note says where that is kept.
    OwnWorkKept,
    Linked,
    Unlinked,
    Ranked,
    Archived,
    Unarchived,
    MovedToBoard,
    ParentChanged,
    DependencyAdded,
    DependencyRemoved,
    /// The item was assigned to a Machine, to another one or to none any more, or work has begun
    /// on one without a Machine; the note says which.
    MachineChanged,
    /// The item does not stay at the Machine that it was dispatched to, and is not assigned
    /// any more. The note says which Machine that was.
    TakenBack,
    /// The item was taken back, and what the other Machine has done until then is here; the
    /// note says where.
    ProgressSaved,
    /// The item goes on at another Machine because the one that had it is not there; the note
    /// says from which to which, and with what.
    HandedOver,
    Blocked,
    Unblocked,
    AgentSync,
    /// An agent is Waiting for Approval while the item is in Review, whose status stays; the
    /// note says which agent.
    AgentWaiting,
    /// It does not wait any more. A wait can also end with its result or with the visit to
    /// Review, which this event does not repeat.
    AgentWaitOver,
    AgentOutput,
    /// A Developer Agent's Completion Report; the note is its summary.
    CompletionReported,
    Prompted,
    /// The agent is on another Machine and did not get what the human has written; the note
    /// says why, and what that was.
    PromptNotDelivered,
    ReviewRequested,
    ReviewApproved,
    ReviewRejected,
    ReviewCancelled,
    ReviewAborted,
    /// The item was accepted without a human, `review.auto_done`; the note says
    /// what its Reviewer approved. With a Finalizer, this follows its request.
    AutoAccepted,
    /// An approval should have accepted the item, `review.auto_done`, and could
    /// not; the note says why.
    AutoDoneFailed,
    /// The human returned the item from Review; the note is the reason.
    ReworkRequested,
    /// The same, by Automatic Review.
    AutoReworkRequested,
    /// The item was accepted and waits in the Merge Queue until it is merged.
    FinalizeQueued,
    /// While the item before it is still being merged, a Finalizer began to merge and test the
    /// queued item on top of that one; the note says which it is.
    PreparingAhead,
    /// The tests have passed there, and the item only waits for the one before it.
    PreparedAhead,
    /// The Finalizer could not prepare it; the note says why. That only counts once the item
    /// before it is merged, and then a `FinalizeFailed` follows.
    PrepareAheadFailed,
    /// What was prepared does not count; the note says why.
    PreparedAheadVoid,
    FinalizeRequested,
    /// The Finalizer ended its turn without a result; the note names it.
    FinalizeStopped,
    FinalizeCancelled,
    FinalizeAborted,
    FinalizeFailed,
    Finalized,
    /// A merge commit that came to the item after it was accepted changes files that Git merges
    /// without a conflict; the note says which, and how to look at them.
    ExtraChanges,
    /// The human has had the merged work pushed to the remote; the note says who did it, to
    /// which branch and up to which commit.
    Pushed,
    DodChecked,
    /// Checks that Automatic Review had asked for ended without a result; the
    /// note says why.
    DodCheckInterrupted,
    /// Automatic Review needs the human; the note says why.
    AutoReviewStopped,
    /// Automatic Review went on with the item in this Herdr session and left its tab
    /// in another one open; the note says in which.
    TabLeftOpen,
    /// An agent has left programs running, and they were ended with it; the note says which.
    LeftoversEnded,
    /// Some of them still run; the note says which, and why.
    LeftoversKept,
    /// The Completion Report of another Machine had no effect; the note says why, and where
    /// its commits are.
    ReportNotUsed,
    DodBypassed,
    DorBypassed,
    Refined,
    /// The Facilitator brought a long Impediment or Waiting for Approval
    /// to the human.
    Escalated,
    /// What another Machine has asked for had begun, and has not worked out; the note says why.
    /// Whoever asked has an answer already, so the history is where they hear of it.
    ChangeFailed,
}

impl EventKind {
    /// Without its length: two branches that both add a kind would merge without a
    /// conflict and leave a wrong one behind.
    pub const ALL: &[EventKind] = &[
        EventKind::Created,
        EventKind::Edited,
        EventKind::Moved,
        EventKind::MoveUndone,
        EventKind::Planned,
        EventKind::AddedToSprint,
        EventKind::RemovedFromSprint,
        EventKind::SprintClosed,
        EventKind::SprintCancelled,
        EventKind::Started,
        EventKind::PreparationFailed,
        EventKind::StartFailed,
        EventKind::StartQueued,
        EventKind::StartUnqueued,
        EventKind::QueuedStartFailed,
        EventKind::Dispatched,
        EventKind::DispatchFailed,
        EventKind::OwnWorkKept,
        EventKind::Linked,
        EventKind::Unlinked,
        EventKind::Ranked,
        EventKind::Archived,
        EventKind::Unarchived,
        EventKind::MovedToBoard,
        EventKind::ParentChanged,
        EventKind::DependencyAdded,
        EventKind::DependencyRemoved,
        EventKind::MachineChanged,
        EventKind::TakenBack,
        EventKind::ProgressSaved,
        EventKind::HandedOver,
        EventKind::Blocked,
        EventKind::Unblocked,
        EventKind::AgentSync,
        EventKind::AgentWaiting,
        EventKind::AgentWaitOver,
        EventKind::AgentOutput,
        EventKind::CompletionReported,
        EventKind::Prompted,
        EventKind::PromptNotDelivered,
        EventKind::ReviewRequested,
        EventKind::ReviewApproved,
        EventKind::ReviewRejected,
        EventKind::ReviewCancelled,
        EventKind::ReviewAborted,
        EventKind::AutoAccepted,
        EventKind::AutoDoneFailed,
        EventKind::ReworkRequested,
        EventKind::AutoReworkRequested,
        EventKind::FinalizeQueued,
        EventKind::PreparingAhead,
        EventKind::PreparedAhead,
        EventKind::PrepareAheadFailed,
        EventKind::PreparedAheadVoid,
        EventKind::FinalizeRequested,
        EventKind::FinalizeStopped,
        EventKind::FinalizeCancelled,
        EventKind::FinalizeAborted,
        EventKind::FinalizeFailed,
        EventKind::Finalized,
        EventKind::ExtraChanges,
        EventKind::Pushed,
        EventKind::DodChecked,
        EventKind::DodCheckInterrupted,
        EventKind::AutoReviewStopped,
        EventKind::TabLeftOpen,
        EventKind::LeftoversEnded,
        EventKind::LeftoversKept,
        EventKind::ReportNotUsed,
        EventKind::DodBypassed,
        EventKind::DorBypassed,
        EventKind::Refined,
        EventKind::Escalated,
        EventKind::ChangeFailed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::Created => "created",
            EventKind::Edited => "edited",
            EventKind::Moved => "moved",
            EventKind::MoveUndone => "move_undone",
            EventKind::Planned => "planned",
            EventKind::AddedToSprint => "added_to_sprint",
            EventKind::RemovedFromSprint => "removed_from_sprint",
            EventKind::SprintClosed => "sprint_closed",
            EventKind::SprintCancelled => "sprint_cancelled",
            EventKind::Started => "started",
            EventKind::PreparationFailed => "preparation_failed",
            EventKind::StartFailed => "start_failed",
            EventKind::StartQueued => "start_queued",
            EventKind::StartUnqueued => "start_unqueued",
            EventKind::QueuedStartFailed => "queued_start_failed",
            EventKind::Dispatched => "dispatched",
            EventKind::DispatchFailed => "dispatch_failed",
            EventKind::OwnWorkKept => "own_work_kept",
            EventKind::Linked => "linked",
            EventKind::Unlinked => "unlinked",
            EventKind::Ranked => "ranked",
            EventKind::Archived => "archived",
            EventKind::Unarchived => "unarchived",
            EventKind::MovedToBoard => "moved_to_board",
            EventKind::ParentChanged => "parent_changed",
            EventKind::DependencyAdded => "dependency_added",
            EventKind::DependencyRemoved => "dependency_removed",
            EventKind::MachineChanged => "machine_changed",
            EventKind::TakenBack => "taken_back",
            EventKind::ProgressSaved => "progress_saved",
            EventKind::HandedOver => "handed_over",
            EventKind::Blocked => "blocked",
            EventKind::Unblocked => "unblocked",
            EventKind::AgentSync => "agent_sync",
            EventKind::AgentWaiting => "agent_waiting",
            EventKind::AgentWaitOver => "agent_wait_over",
            EventKind::AgentOutput => "agent_output",
            EventKind::CompletionReported => "completion_reported",
            EventKind::Prompted => "prompted",
            EventKind::PromptNotDelivered => "prompt_not_delivered",
            EventKind::ReviewRequested => "review_requested",
            EventKind::ReviewApproved => "review_approved",
            EventKind::ReviewRejected => "review_rejected",
            EventKind::ReviewCancelled => "review_cancelled",
            EventKind::ReviewAborted => "review_aborted",
            EventKind::AutoAccepted => "auto_accepted",
            EventKind::AutoDoneFailed => "auto_done_failed",
            EventKind::ReworkRequested => "rework_requested",
            EventKind::AutoReworkRequested => "auto_rework_requested",
            EventKind::FinalizeQueued => "finalize_queued",
            EventKind::PreparingAhead => "preparing_ahead",
            EventKind::PreparedAhead => "prepared_ahead",
            EventKind::PrepareAheadFailed => "prepare_ahead_failed",
            EventKind::PreparedAheadVoid => "prepared_ahead_void",
            EventKind::FinalizeRequested => "finalize_requested",
            EventKind::FinalizeStopped => "finalize_stopped",
            EventKind::FinalizeCancelled => "finalize_cancelled",
            EventKind::FinalizeAborted => "finalize_aborted",
            EventKind::FinalizeFailed => "finalize_failed",
            EventKind::Finalized => "finalized",
            EventKind::ExtraChanges => "extra_changes",
            EventKind::Pushed => "pushed",
            EventKind::DodChecked => "dod_checked",
            EventKind::DodCheckInterrupted => "dod_check_interrupted",
            EventKind::AutoReviewStopped => "auto_review_stopped",
            EventKind::TabLeftOpen => "tab_left_open",
            EventKind::LeftoversEnded => "leftovers_ended",
            EventKind::LeftoversKept => "leftovers_kept",
            EventKind::ReportNotUsed => "report_not_used",
            EventKind::DodBypassed => "dod_bypassed",
            EventKind::DorBypassed => "dor_bypassed",
            EventKind::Refined => "refined",
            EventKind::Escalated => "escalated",
            EventKind::ChangeFailed => "change_failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        EventKind::ALL
            .iter()
            .copied()
            .find(|kind| kind.as_str() == value)
    }
}

impl std::fmt::Display for EventKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_round_trip() {
        for kind in EventKind::ALL {
            assert_eq!(EventKind::parse(kind.as_str()), Some(*kind));
        }
        assert_eq!(EventKind::parse("nope"), None);
    }
}
