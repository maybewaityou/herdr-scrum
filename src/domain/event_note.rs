//! Notes in the history that the program writes itself, as templates for [`Message`].
//! The history keeps them in English; the TUI finds the template again and shows the note
//! in its own language.

use super::auto_review::values_in;
use super::facilitator::parse_lasted;
use super::{
    AgentRole, Assignment, AutoReview, CheckRound, Difficulty, EventKind, ItemFinalize, Message,
    QueuedStart, Shortage, StopCause, Undeliverable, Value, agent_sync,
};

/// An edit that has changed nothing, and every edit from before the next two were written.
pub const FIELDS_UPDATED: &str = "fields updated";
/// The [`EditedField`](super::EditedField)s that an edit has changed, with a comma between them.
pub const CHANGED: &str = "changed: {}";
/// The same if it came from an agent that works for a board.
pub const CHANGED_BY_AGENT: &str = "changed by an agent: {}";
pub const VERDICT: &str = "reviewer {}";
pub const VERDICT_WITH_NOTE: &str = "reviewer {}: {}";
pub const REVIEWER_EXITED: &str = "reviewer {} exited without a verdict";
pub const REVIEW_CANCELLED: &str = "review cancelled";
/// Why a Reviewer is cancelled for the fallback: the kind of its agent.
pub const QUOTA_USED_UP: &str = "{} had used up its quota before a verdict";
pub const REPORTED_AGAIN: &str = "the item was reported again";
pub const TAKEN_OVER: &str = "a human went on without its verdict";
pub const APPROVED: &str = "reviewer {} approved it";
pub const APPROVED_COMMIT: &str = "reviewer {} approved commit {}";
pub const CHECKED: &str = "{}/{} DoD checks passed";
pub const CHECKED_WITH_FAILURES: &str = "{}/{} DoD checks passed; failed: {}";
pub const CHECKED_COMMIT: &str = "{}/{} DoD checks passed on {}";
pub const CHECKED_COMMIT_WITH_FAILURES: &str = "{}/{} DoD checks passed on {}; failed: {}";
/// The same when the run stopped at a failure: how many checks did not run.
pub const CHECKED_WITH_FAILURES_NOT_RUN: &str = "{}/{} DoD checks passed; failed: {}; not run: {}";
pub const CHECKED_COMMIT_WITH_FAILURES_NOT_RUN: &str =
    "{}/{} DoD checks passed on {}; failed: {}; not run: {}";
/// The same when no check failed, but some did not run.
pub const CHECKED_NOT_RUN: &str = "{}/{} DoD checks passed; not run: {}";
pub const CHECKED_COMMIT_NOT_RUN: &str = "{}/{} DoD checks passed on {}; not run: {}";
/// The Extra Changes of a merge commit: which one, the files, and the command that shows them.
pub const EXTRA_CHANGES: &str =
    "merge commit {} also changes files that had no conflict: {}; see `{}`";
/// The same if only some of the files are named: how many others there are.
pub const EXTRA_CHANGES_MORE: &str =
    "merge commit {} also changes files that had no conflict: {} and {} more; see `{}`";
/// Who has pushed the work, the branch of the remote, and the commit that this is at.
pub const PUSHED: &str = "{} pushed it to {} at {}";
/// The same if the command came from an agent that works for a board: whose agent that was.
pub const PUSHED_BY_AGENT: &str = "an agent of {} pushed it to {} at {}";
pub const QUEUED: &str = "{} ahead";
pub const UNQUEUED: &str = "taken out of the Merge Queue";
pub const UNQUEUED_BY_HUMAN: &str = "a human went on with it before its turn";
pub const UNQUEUED_BY_SETTINGS: &str = "it is not accepted automatically any more";
/// The Finalizer, the item that is merged first, and the commit of that.
pub const PREPARES_AHEAD: &str = "{} tests it on top of {}, at {}";
/// The item that is merged first.
pub const PREPARED_AHEAD: &str = "its tests have passed on top of {}";
/// Why what was prepared ahead does not count. The values are the item that was to be merged
/// first, or the branch that has changed.
pub const AHEAD_NOT_MERGED: &str = "{} was not merged";
pub const AHEAD_MOVED_ON: &str = "{} has new commits";
pub const AHEAD_NOT_THE_SAME: &str = "{} is not what it was tested with";
pub const AHEAD_NOT_QUEUED: &str = "it does not wait to be merged any more";
pub const AHEAD_AGENT_GONE: &str = "its finalizer is gone";
pub const AHEAD_INTERRUPTED: &str = "starting its finalizer was interrupted";
pub const AHEAD_TOO_SLOW: &str = "its finalizer had not started when its turn came";
pub const AHEAD_CHECKOUT_GONE: &str = "its checkout is gone";
/// It was given back before anything was prepared, because `config.toml` could not be read.
pub const AHEAD_CONFIG_UNREADABLE: &str = "config.toml cannot be read";
pub const WAITS_FOR_ITEMS: &str = "waits for {}";
/// The items that are Done, and the Base Branch that lacks their work.
pub const WAITS_FOR_MERGE: &str = "waits until {} is merged into {}";
pub const WAITS_FOR_ROOM: &str = "waits until In Progress has room";
/// An item in the Start Queue for another Machine: that is Offline, or takes it as soon as it
/// has room.
pub const WAITS_FOR_MACHINE: &str = "waits until {} is online";
pub const QUEUED_FOR: &str = "for {}";
/// An item in the Start Queue that this chooses a Machine for, unless it also waits for others.
pub const QUEUED_FOR_ANY: &str = "for a machine that the queue chooses";
/// Why an item cannot be dispatched to its Machine any more.
pub const HAS_LEFT: &str = "{} has left the board";
pub const NOT_REGISTERED: &str = "the hub does not know {} any more";
pub const NOT_SHARED: &str = "the board is not shared with {} any more";
/// Why an item does not wait for its Machine any more: the human has excluded that one, whose
/// name is in the setting once more.
pub const EXCLUDED: &str = "{} gets no new items: `[machines.{}] assign = false` in config.toml";
/// The same if the item is too hard for its Machine, whose name and Difficulty Limit are in the
/// setting. No Machine refuses the easy ones.
pub const TAKES_NO_HARD: &str =
    "{} takes no hard items: `[machines.{}] max_difficulty = \"{}\"` in config.toml";
pub const TAKES_NO_MEDIUM: &str =
    "{} takes no medium items: `[machines.{}] max_difficulty = \"{}\"` in config.toml";
/// Nobody has said how hard the item is.
pub const TAKES_NO_UNRATED: &str = "{} takes no medium items, which this one is by default: \
                                    `[machines.{}] max_difficulty = \"{}\"` in config.toml";
/// Why an item does not wait any more until the Start Queue chooses a Machine for it.
pub const NONE_TAKES_HARD: &str = "no machine of the board takes hard items, see \
                                   `[machines.NAME] max_difficulty` in config.toml";
pub const NONE_TAKES_MEDIUM: &str = "no machine of the board takes medium items, see \
                                     `[machines.NAME] max_difficulty` in config.toml";
pub const NONE_TAKES_UNRATED: &str = "no machine of the board takes medium items, which this one \
                                      is by default, see `[machines.NAME] max_difficulty` in \
                                      config.toml";
pub const STARTED_BY_HUMAN: &str = "a human started it before its turn";
/// The Machine, and the Base Branch with the commit that it is at.
pub const DISPATCHED: &str = "to {} from {} at {}";
/// The same with the commit that the branch of the item is at, where the agent goes on.
pub const DISPATCHED_WITH_WORK: &str = "to {} from {} at {}, with the earlier work up to {}";
pub const DISPATCHED_WITH_CHANGES: &str =
    "to {} from {} at {}, with the earlier work up to {} and its uncommitted changes";
/// Where work on the item is kept, because the Main Machine has sent other work.
pub const OWN_WORK_KEPT: &str = "what was only on this computer is kept at {}";
pub const DISPATCHED_ONCE_MORE: &str = "to {} once more, with the commits that it lacked";
/// The agent, and the Machine that it works on.
pub const STARTED_ON: &str = "{} on {}";
/// Why no agent has started at a Machine. The second value is what that has said.
pub const NOT_STARTED: &str = "on {}: {}";
pub const NOT_PICKED_UP: &str = "{} did not pick it up within two minutes";
pub const NOT_SENT: &str = "it could not be sent to {} in time";
pub const STILL_LACKS_COMMITS: &str = "{} still lacks commits after it got them once more";
pub const NOT_PACKED: &str = "the commits that {} lacks could not be packed: {}";
pub const NOT_UNDERSTOOD: &str = "{} does not understand it; update `herdr-scrum` there";
pub const ASSIGNED: &str = "assigned to {}";
pub const REASSIGNED: &str = "reassigned from {} to {}";
pub const UNASSIGNED: &str = "no longer assigned to {}";
/// The item is assigned to it with that. If it is the Main Machine itself, the item only has it once
/// its agent has started, and then the history does not say that a second time. Another start, after
/// one that failed, does.
pub const CHOSEN: &str = "the start queue chose {}";
/// The same for an item without a Machine that is worked on at the Main Machine from now on. No
/// human has assigned it.
pub const STARTED_HERE: &str = "started on {}";
pub const DISPATCHED_AGAIN: &str = "dispatched again by the main machine of its board";
pub const TAKEN_BACK: &str = "taken back from {}";
/// The same because that Machine is not there: the human has said so, or it has been Offline for
/// that long.
pub const TAKEN_FROM_AWAY: &str = "taken back from {}, which is away; it goes on elsewhere";
pub const TAKEN_FROM_OFFLINE: &str =
    "taken back from {}, which has been offline for {}; it goes on elsewhere";
/// The same on the Machine that has had the item.
pub const TAKEN_BACK_BY: &str = "the main machine of the board took it back";
/// Where the work of another Machine is once its item was taken back: the Machine, the branch of
/// the item, and the commit that it is at. With what was not committed, the ref that keeps it.
pub const PROGRESS_ON_BRANCH: &str = "the work from {} is on the branch {}, at {}";
pub const PROGRESS_WITH_CHANGES: &str =
    "the work from {} is on the branch {}, at {}; what was not committed is kept at {}";
/// The branch stays as it is, and the work is only at the ref of the item: the Machine, the ref
/// and the branch. The other one also says what went wrong.
pub const PROGRESS_APART: &str = "the work from {} is kept at {}; the branch {} stays as it is, because it has commits that are \
     not part of that work";
pub const PROGRESS_NOT_ON_BRANCH: &str =
    "the work from {} is kept at {}; the branch {} stays as it is: {}";
/// From which Machine to which an item was handed over, and from when the work is that it goes on
/// with.
pub const HANDED_OVER: &str = "from {} to {}, with the work as of {}";
/// The last value is the first Machine again.
pub const HANDED_OVER_LEFT_OUT: &str = "from {} to {}, with what was committed by {}; what was not committed was too large to send \
     and is only on {}";
pub const HANDED_OVER_UNSAVED: &str =
    "from {} to {}; nothing of what was done on {} is saved, so that is begun anew";
pub const HANDED_OVER_UNSTARTED: &str = "from {} to {}; no agent had started on {}";
/// Why an item is Done or cancelled on the Machine that has had it.
pub const ENDED_BY: &str = "the main machine of the board says so";
/// The same if something of it stays there: what, and why.
pub const ENDED_BUT_KEPT: &str = "the main machine of the board says so; {} stays here: {}";
/// A Completion Report for an earlier Dispatch: the Machine, the commit, where that is kept,
/// and the summary.
pub const LATE_REPORT: &str = "{} has reported {} for an earlier dispatch; it is kept at {}: {}";
pub const UNUSABLE_REPORT: &str = "the report from {} cannot be used: {}";
pub const LEFT_OPEN: &str = "the tab of {} stays open in the Herdr session {}";
/// The Leftover Programs that were ended with an agent: how many, and of which name.
pub const LEFTOVERS_ENDED: &str = "ended what an agent had left running: {}";
/// Those that still run, with their process ids.
pub const LEFTOVERS_STUCK: &str = "an agent has left programs running that cannot be ended: {}";
pub const LEFTOVERS_UNSURE: &str =
    "still running, because it is not certain that an agent of the item has started them: {}";
/// An aging reminder: how long the item has been In Progress or in Review.
pub const AGING_IN_PROGRESS: &str = "aging: in progress for {}";
pub const AGING_IN_REVIEW: &str = "aging: in review for {}";
pub const AGING: &str = "aging for {}";
/// An Impediment, and how long it has lasted.
pub const IMPEDIMENT: &str = "impediment for {}";
/// An agent that has been Waiting for Approval for so long.
pub const WAITING_FOR_APPROVAL: &str = "waiting for approval for {}";
pub const AGENT_WAITING_FOR_APPROVAL: &str = "agent {} waiting for approval for {}";
pub const REVIEWER_WAITING_FOR_APPROVAL: &str = "reviewer {} waiting for approval for {}";
pub const FINALIZER_WAITING_FOR_APPROVAL: &str = "finalizer {} waiting for approval for {}";

/// Why `machine` with this `limit` does not take an item of that difficulty, or without any.
pub fn takes_none(machine: &str, limit: Difficulty, difficulty: Option<Difficulty>) -> Message {
    let template = match difficulty {
        Some(Difficulty::Hard) => TAKES_NO_HARD,
        Some(Difficulty::Easy | Difficulty::Medium) => TAKES_NO_MEDIUM,
        None => TAKES_NO_UNRATED,
    };
    Message::new(
        template,
        [machine, machine, limit.as_str()].map(str::to_string),
    )
}

/// Why no Machine takes an item of that difficulty, or without any.
pub fn none_takes(difficulty: Option<Difficulty>) -> Message {
    let template = match difficulty {
        Some(Difficulty::Hard) => NONE_TAKES_HARD,
        Some(Difficulty::Easy | Difficulty::Medium) => NONE_TAKES_MEDIUM,
        None => NONE_TAKES_UNRATED,
    };
    Message::new(template, [])
}

impl EventKind {
    /// The notes that the program writes for such an event and the TUI shows. One that
    /// begins like another comes before it.
    pub fn note_templates(self) -> Vec<&'static str> {
        match self {
            Self::Edited => vec![CHANGED_BY_AGENT, CHANGED],
            Self::AgentSync => agent_sync::NOTES.to_vec(),
            Self::AgentWaiting => AgentRole::ALL.map(AgentRole::waiting).to_vec(),
            Self::AgentWaitOver => AgentRole::ALL.map(AgentRole::wait_over).to_vec(),
            Self::ReviewApproved | Self::ReviewRejected => vec![VERDICT_WITH_NOTE, VERDICT],
            Self::ReviewRequested => {
                let mut notes = Shortage::FALLBACK.to_vec();
                notes.push(VERDICT);
                notes
            }
            Self::ReviewCancelled => vec![
                QUOTA_USED_UP,
                Assignment::Review.waiting(),
                REVIEW_CANCELLED,
                REPORTED_AGAIN,
                TAKEN_OVER,
            ],
            Self::ReviewAborted => vec![REVIEWER_EXITED],
            Self::AutoAccepted => vec![APPROVED_COMMIT, APPROVED],
            Self::AutoDoneFailed => AutoReview::NOTES.to_vec(),
            Self::AutoReviewStopped => {
                let causes = StopCause::ALL.map(StopCause::template);
                // That of `Failed` is the note alone.
                let causes = causes.into_iter().filter(|template| *template != "{}");
                causes.chain(AutoReview::NOTES.iter().copied()).collect()
            }
            Self::StartFailed => vec![Assignment::Rework.waiting(), Assignment::Start.waiting()],
            Self::StartQueued => vec![
                WAITS_FOR_ITEMS,
                WAITS_FOR_MERGE,
                WAITS_FOR_ROOM,
                WAITS_FOR_MACHINE,
                QUEUED_FOR_ANY,
                QUEUED_FOR,
            ],
            Self::StartUnqueued => vec![STARTED_BY_HUMAN],
            Self::QueuedStartFailed => vec![
                Assignment::Start.waiting(),
                QueuedStart::INTERRUPTED,
                QueuedStart::CANCELLED,
                QueuedStart::ARCHIVED,
                QueuedStart::TRANSFERRED,
                HAS_LEFT,
                NOT_REGISTERED,
                NOT_SHARED,
                EXCLUDED,
                TAKES_NO_HARD,
                TAKES_NO_MEDIUM,
                TAKES_NO_UNRATED,
                NONE_TAKES_HARD,
                NONE_TAKES_MEDIUM,
                NONE_TAKES_UNRATED,
            ],
            Self::Started => vec![STARTED_ON],
            Self::Dispatched => vec![
                DISPATCHED_WITH_CHANGES,
                DISPATCHED_WITH_WORK,
                DISPATCHED,
                DISPATCHED_ONCE_MORE,
            ],
            Self::OwnWorkKept => vec![OWN_WORK_KEPT],
            Self::DispatchFailed => vec![
                NOT_STARTED,
                NOT_PACKED,
                NOT_PICKED_UP,
                NOT_SENT,
                HAS_LEFT,
                STILL_LACKS_COMMITS,
                NOT_UNDERSTOOD,
            ],
            Self::FinalizeQueued => vec![QUEUED],
            Self::PreparingAhead => vec![PREPARES_AHEAD],
            Self::PreparedAhead => vec![PREPARED_AHEAD],
            Self::PreparedAheadVoid => vec![
                AHEAD_NOT_QUEUED,
                AHEAD_AGENT_GONE,
                AHEAD_INTERRUPTED,
                AHEAD_TOO_SLOW,
                AHEAD_CHECKOUT_GONE,
                AHEAD_CONFIG_UNREADABLE,
                AHEAD_NOT_MERGED,
                AHEAD_MOVED_ON,
                AHEAD_NOT_THE_SAME,
            ],
            Self::FinalizeStopped => vec![ItemFinalize::STOPPED],
            Self::FinalizeCancelled => vec![
                Assignment::Finalize.waiting(),
                UNQUEUED,
                UNQUEUED_BY_HUMAN,
                UNQUEUED_BY_SETTINGS,
                REPORTED_AGAIN,
            ],
            Self::FinalizeFailed => vec![
                Assignment::Finalize.waiting(),
                ItemFinalize::NOT_STARTED,
                ItemFinalize::NOTHING_TO_MERGE_FROM,
                ItemFinalize::CHECKED_OUT_BY_OTHERS,
                ItemFinalize::NOT_STARTED_BY_BOARD,
                ItemFinalize::OWN_BASE_BRANCH,
                ItemFinalize::REPOSITORY_AWAY,
            ],
            Self::ExtraChanges => vec![EXTRA_CHANGES_MORE, EXTRA_CHANGES],
            Self::Pushed => vec![PUSHED_BY_AGENT, PUSHED],
            Self::DodChecked => vec![
                CHECKED_COMMIT_WITH_FAILURES_NOT_RUN,
                CHECKED_COMMIT_WITH_FAILURES,
                CHECKED_COMMIT_NOT_RUN,
                CHECKED_COMMIT,
                CHECKED_WITH_FAILURES_NOT_RUN,
                CHECKED_WITH_FAILURES,
                CHECKED_NOT_RUN,
                CHECKED,
            ],
            Self::DodCheckInterrupted => vec![
                CheckRound::STOPPED,
                CheckRound::NEVER_RAN,
                CheckRound::WORKTREE_GONE,
                CheckRound::WORKTREE_ELSEWHERE,
                CheckRound::IN_CHECKOUT_OF_OTHERS,
                CheckRound::WORKTREE_LOCKED,
                CheckRound::WORKTREE_LOCKED_NO_REASON,
            ],
            Self::Moved => vec![DISPATCHED_AGAIN, ENDED_BUT_KEPT, ENDED_BY],
            Self::MachineChanged => {
                vec![ASSIGNED, REASSIGNED, UNASSIGNED, CHOSEN, STARTED_HERE]
            }
            Self::TakenBack => vec![
                TAKEN_FROM_AWAY,
                TAKEN_FROM_OFFLINE,
                TAKEN_BACK,
                TAKEN_BACK_BY,
            ],
            Self::HandedOver => vec![
                HANDED_OVER_LEFT_OUT,
                HANDED_OVER,
                HANDED_OVER_UNSAVED,
                HANDED_OVER_UNSTARTED,
            ],
            Self::ProgressSaved => vec![
                PROGRESS_WITH_CHANGES,
                PROGRESS_ON_BRANCH,
                PROGRESS_APART,
                PROGRESS_NOT_ON_BRANCH,
            ],
            Self::TabLeftOpen => vec![LEFT_OPEN],
            Self::LeftoversEnded => vec![LEFTOVERS_ENDED],
            Self::LeftoversKept => vec![LEFTOVERS_STUCK, LEFTOVERS_UNSURE],
            Self::ReportNotUsed => vec![LATE_REPORT, UNUSABLE_REPORT],
            Self::PromptNotDelivered => Undeliverable::NOTES.to_vec(),
            Self::Escalated => vec![
                AGING_IN_PROGRESS,
                AGING_IN_REVIEW,
                AGING,
                IMPEDIMENT,
                WAITING_FOR_APPROVAL,
                AGENT_WAITING_FOR_APPROVAL,
                REVIEWER_WAITING_FOR_APPROVAL,
                FINALIZER_WAITING_FOR_APPROVAL,
            ],
            _ => Vec::new(),
        }
    }

    /// What the program wrote as the note of such an event. `None` for what somebody
    /// else wrote, and for an error.
    pub fn read_note(self, note: &str) -> Option<Message> {
        let mut templates = self.note_templates().into_iter();
        templates.find_map(|template| {
            let values = values_in(template, note)?;
            let values = values
                .into_iter()
                .enumerate()
                .map(|(index, value)| {
                    // A time or an error that herdr-scrum wrote is shown in the language and
                    // units of the board. Anything else stays as it is written.
                    let is_duration =
                        self.is_lasted(template, index) && parse_lasted(&value).is_some();
                    let is_sentence = is_written(template, index) && value.contains(' ');
                    match is_duration || is_sentence {
                        true => Value::Written(value),
                        false => Value::Text(value),
                    }
                })
                .collect();
            Some(Message::parts(template, values))
        })
    }

    /// Whether the value at `index` of `template` is a time that herdr-scrum wrote.
    fn is_lasted(self, template: &str, index: usize) -> bool {
        match self {
            EventKind::TakenBack => template == TAKEN_FROM_OFFLINE && index == 1,
            EventKind::Escalated => index + 1 == template.matches("{}").count(),
            _ => false,
        }
    }
}

/// Whether the value at `index` of `template` is English that herdr-scrum wrote, such as an
/// error or a refusal, which the board shows in its own language where it knows it.
fn is_written(template: &str, index: usize) -> bool {
    matches!(
        (template, index),
        (NOT_STARTED, 1)
            | (NOT_PACKED, 1)
            | (PROGRESS_NOT_ON_BRANCH, 3)
            | (UNUSABLE_REPORT, 1)
            | (AutoReview::CHECKS_FAILED, 0)
            | (AutoReview::NOT_STARTED, 0)
            | (AutoReview::NOT_MERGED, 0)
            | (AutoReview::DOD_UNMET, 0)
            | ("approved, but it could not be accepted: {}", 0)
            | ("its worktree could not be prepared: {}", 0)
            | ("the DoD checks have no result: {}", 0)
            | ("no automatic Rework left; {}", 0)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_says_which_checks_did_not_run_after_a_failure() {
        for (note, template, expected) in [
            (
                "2/6 DoD checks passed on 1a2b3c4; failed: clippy; not run: 3",
                CHECKED_COMMIT_WITH_FAILURES_NOT_RUN,
                vec!["2", "6", "1a2b3c4", "clippy", "3"],
            ),
            (
                "0/4 DoD checks passed; failed: lint; not run: 3",
                CHECKED_WITH_FAILURES_NOT_RUN,
                vec!["0", "4", "lint", "3"],
            ),
            (
                "0/4 DoD checks passed on 1a2b3c4; not run: 3",
                CHECKED_COMMIT_NOT_RUN,
                vec!["0", "4", "1a2b3c4", "3"],
            ),
            (
                "0/4 DoD checks passed; not run: 3",
                CHECKED_NOT_RUN,
                vec!["0", "4", "3"],
            ),
            // A run in which every check ran reads as it did before, and so does an old note.
            (
                "2/2 DoD checks passed on 1a2b3c4",
                CHECKED_COMMIT,
                vec!["2", "2", "1a2b3c4"],
            ),
            (
                "2/3 DoD checks passed on 1a2b3c4; failed: clippy",
                CHECKED_COMMIT_WITH_FAILURES,
                vec!["2", "3", "1a2b3c4", "clippy"],
            ),
            ("1/2 DoD checks passed", CHECKED, vec!["1", "2"]),
            (
                "1/2 DoD checks passed; failed: clippy",
                CHECKED_WITH_FAILURES,
                vec!["1", "2", "clippy"],
            ),
        ] {
            let values = expected
                .into_iter()
                .map(|value| Value::Text(value.to_string()))
                .collect();
            let read = EventKind::DodChecked.read_note(note);
            assert_eq!(read, Some(Message::parts(template, values)), "{note}");
        }
    }

    #[test]
    fn every_note_is_read_by_the_template_that_it_was_made_of() {
        for kind in EventKind::ALL {
            for template in kind.note_templates() {
                let count = template.matches("{}").count();
                let values: Vec<String> = (1..=count).map(|value| value.to_string()).collect();
                let values = values.into_iter().map(Value::Text).collect();
                let note = Message::parts(template, values);
                let read = kind.read_note(&note.to_string());
                assert_eq!(read, Some(note), "{kind}: {template}");
            }
        }
        let theirs = EventKind::Blocked.read_note("reviewer 1 approved it");
        assert_eq!(theirs, None, "the reason of a human");
        assert_eq!(EventKind::AgentSync.read_note("agent resumed"), None);
    }
}
