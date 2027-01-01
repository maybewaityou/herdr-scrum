//! When an item cannot go on without the human.
//!
//! The history of an item says whose turn it is: its last event that has a say
//! in that ([`Automation::decisive`]) either asks for the human or shows that
//! somebody goes on. The human is notified of each such event once.
//!
//! The board also counts the items that wait for the human at the moment. For that
//! the history says what an item waits for while nobody is at work on it
//! ([`TurnEvent::waits`]), and the store knows whether somebody is.

use super::{EventKind, Status};

/// What a board leaves to someone other than the human.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Automation {
    /// Automatic Review judges what is reported.
    pub review: bool,
    /// The Facilitator escalates a Waiting for Approval once it lasts too long.
    pub facilitator: bool,
}

impl Automation {
    /// The events that decide whose turn it is on an item in Review or Blocked, or on a
    /// Ready one that a human has queued or dispatched to be started.
    pub fn decisive(self) -> Vec<EventKind> {
        let mut kinds = vec![
            EventKind::Moved,
            EventKind::MoveUndone,
            EventKind::TakenBack,
            EventKind::StartQueued,
            EventKind::StartUnqueued,
            EventKind::QueuedStartFailed,
            EventKind::Dispatched,
            EventKind::DispatchFailed,
            EventKind::Blocked,
            EventKind::AgentSync,
            EventKind::ReviewRequested,
            EventKind::ReviewApproved,
            EventKind::ReviewRejected,
            EventKind::ReviewCancelled,
            EventKind::ReviewAborted,
            EventKind::AutoReviewStopped,
            EventKind::AutoDoneFailed,
            EventKind::FinalizeQueued,
            EventKind::FinalizeRequested,
            EventKind::FinalizeStopped,
            EventKind::FinalizeCancelled,
            EventKind::FinalizeAborted,
            EventKind::FinalizeFailed,
        ];
        // Automatic Review does not begin again for a report without new work, so
        // that must not hide why it has stopped.
        if !self.review {
            kinds.push(EventKind::CompletionReported);
        }
        kinds
    }

    /// The events that decide what an item waits for while nobody is at work on it.
    ///
    /// That somebody was asked for, or cancelled again, is not among them: the item
    /// then waits for what it waited for before.
    pub fn lasting() -> Vec<EventKind> {
        let mut kinds = Self::default().decisive();
        kinds.retain(|kind| {
            !matches!(
                kind,
                EventKind::ReviewRequested
                    | EventKind::FinalizeQueued
                    | EventKind::FinalizeRequested
                    | EventKind::FinalizeCancelled
            )
        });
        kinds
    }
}

/// The last decisive event of an item, see [`Automation::decisive`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnEvent {
    pub id: i64,
    pub key: String,
    pub kind: EventKind,
    pub to: Option<Status>,
    pub note: Option<String>,
    /// The other Machine on which the agent is that this is about.
    pub machine: Option<String>,
    /// Whether it was the human who did this.
    pub by_human: bool,
    /// Whether the latest review round is that of the current Automatic Review,
    /// which does what follows from it.
    pub automatic: bool,
    /// Whether the item is about to be accepted without the human.
    pub accepting: bool,
    /// Whether Automatic Review is about to return the item for Rework.
    pub returning: bool,
    /// Whether its agent has reported during the merge or after it, and Automatic Review has not
    /// looked yet whether that is about anything new.
    pub reported: bool,
}

impl TurnEvent {
    /// What the item needs the human for. `None` when somebody else goes on, or
    /// when it was the human who did this.
    pub fn reason(&self, by: Automation) -> Option<String> {
        self.reason_with(by, |name| name.to_string())
    }

    /// [`Self::reason`], with the Machines shown through `display`.
    pub fn reason_with(&self, by: Automation, display: impl Fn(&str) -> String) -> Option<String> {
        if self.by_human {
            return None;
        }
        let note = self.note.as_deref().and_then(first_line);
        let with_note = |what: &str| match note {
            Some(note) => format!("{what} · {note}"),
            None => what.to_string(),
        };
        // Everything else is dealt with on the Main Machine, or its note says where.
        let at_its_agent = |what: &str| match &self.machine {
            Some(machine) => format!("{what} (on {})", display(machine)),
            None => what.to_string(),
        };
        let judged = by.review && self.automatic;
        match self.kind {
            EventKind::CompletionReported => Some(with_note("reported as finished")),
            EventKind::AgentSync => match self.to {
                Some(Status::Review) => Some(at_its_agent(
                    note.unwrap_or("its agent stopped without a report"),
                )),
                Some(Status::Blocked) if !by.facilitator => Some(match &self.machine {
                    Some(machine) => {
                        format!("its agent on {} is Waiting for Approval", display(machine))
                    }
                    None => "its agent is Waiting for Approval".to_string(),
                }),
                _ => None,
            },
            EventKind::DispatchFailed if self.to == Some(Status::Review) => {
                Some(with_note("its Rework has not begun"))
            }
            EventKind::QueuedStartFailed | EventKind::DispatchFailed => {
                Some(with_note("it was not started"))
            }
            // The reason can be long, so the Machine comes before it.
            EventKind::Blocked => Some(with_note(&at_its_agent("blocked"))),
            // It is accepted next, or an event says why not. The settings do not
            // tell: they may have changed since the approval.
            EventKind::ReviewApproved if !self.accepting => {
                Some(with_note("approved and waiting to be accepted"))
            }
            EventKind::ReviewRejected if !judged => Some(with_note("rejected")),
            EventKind::ReviewAborted if !judged => {
                Some(note.unwrap_or("its review has no verdict").to_string())
            }
            EventKind::ReviewCancelled if !judged => Some(with_note("its Reviewer gave up")),
            EventKind::AutoReviewStopped | EventKind::FinalizeStopped => note.map(str::to_string),
            EventKind::AutoDoneFailed => Some(with_note("approved, but it could not be accepted")),
            // Its agent deals with it, unless Automatic Review was turned off since.
            EventKind::FinalizeFailed if by.review && self.returning => None,
            // If there is nothing new, the next look tells them.
            EventKind::FinalizeFailed | EventKind::FinalizeAborted
                if by.review && self.reported =>
            {
                None
            }
            EventKind::FinalizeFailed | EventKind::FinalizeAborted => {
                Some(with_note("the merge failed"))
            }
            _ => None,
        }
    }

    /// Whether the item waits for the human while nobody is at work on it: they have
    /// a [reason](Self::reason) to act that no automation takes off their hands.
    pub fn waits(&self) -> bool {
        self.reason(Automation::default()).is_some()
    }
}

/// Notes can be long, and a notification has little room.
fn first_line(note: &str) -> Option<&str> {
    note.lines().map(str::trim).find(|line| !line.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALONE: Automation = Automation {
        review: false,
        facilitator: false,
    };
    const REVIEW: Automation = Automation {
        review: true,
        ..ALONE
    };

    fn event(kind: EventKind, note: Option<&str>) -> TurnEvent {
        TurnEvent {
            id: 1,
            key: "S-1".to_string(),
            kind,
            to: None,
            note: note.map(str::to_string),
            machine: None,
            by_human: false,
            automatic: false,
            accepting: false,
            returning: false,
            reported: false,
        }
    }

    fn synced(to: Status) -> TurnEvent {
        TurnEvent {
            to: Some(to),
            ..event(EventKind::AgentSync, Some("agent stopped"))
        }
    }

    #[test]
    fn a_report_needs_the_human_unless_it_is_reviewed_automatically() {
        assert!(ALONE.decisive().contains(&EventKind::CompletionReported));
        assert!(!REVIEW.decisive().contains(&EventKind::CompletionReported));
        // An agent that only stopped is left to the human in any case.
        for by in [ALONE, REVIEW] {
            let reason = synced(Status::Review).reason(by);
            assert_eq!(reason.as_deref(), Some("agent stopped"));
        }
    }

    #[test]
    fn a_wait_for_approval_is_left_to_the_facilitator() {
        let facilitator = Automation {
            facilitator: true,
            ..ALONE
        };
        assert!(synced(Status::Blocked).reason(ALONE).is_some());
        assert_eq!(synced(Status::Blocked).reason(facilitator), None);
        // A declared block is news at once.
        let blocked = event(EventKind::Blocked, Some("\n which key?\nand where?"));
        assert_eq!(
            blocked.reason(facilitator).as_deref(),
            Some("blocked · which key?")
        );
    }

    /// The human has to know in front of which computer to sit down.
    #[test]
    fn an_agent_at_another_machine_is_named_with_that() {
        let at_mini = |to| TurnEvent {
            machine: Some("mini".to_string()),
            ..synced(to)
        };
        let reason = |to| at_mini(to).reason(ALONE);
        assert_eq!(
            reason(Status::Blocked).as_deref(),
            Some("its agent on mini is Waiting for Approval")
        );
        assert_eq!(
            reason(Status::Review).as_deref(),
            Some("agent stopped (on mini)")
        );
        for (note, reason) in [
            (Some("which key?"), "blocked (on mini) · which key?"),
            (None, "blocked (on mini)"),
        ] {
            let blocked = TurnEvent {
                machine: Some("mini".to_string()),
                ..event(EventKind::Blocked, note)
            };
            assert_eq!(blocked.reason(ALONE).as_deref(), Some(reason));
        }
    }

    /// Nobody has to go to another computer for the rest. If one has to do with it, the note
    /// says so.
    #[test]
    fn what_is_dealt_with_on_the_main_machine_names_no_other() {
        let at_the_agent = [EventKind::AgentSync, EventKind::Blocked];
        for kind in ALONE.decisive() {
            let elsewhere = TurnEvent {
                machine: Some("mini".to_string()),
                ..event(kind, Some("note"))
            };
            let reason = elsewhere.reason(ALONE).unwrap_or_default();
            assert!(
                at_the_agent.contains(&kind) || !reason.contains("mini"),
                "{kind}: {reason}"
            );
        }
    }

    #[test]
    fn a_verdict_needs_the_human_unless_something_follows_from_it() {
        let approved = event(EventKind::ReviewApproved, Some("reviewer r: fine"));
        for by in [ALONE, REVIEW] {
            assert_eq!(
                approved.reason(by).as_deref(),
                Some("approved and waiting to be accepted · reviewer r: fine")
            );
        }
        let accepting = TurnEvent {
            accepting: true,
            ..approved
        };
        for by in [ALONE, REVIEW] {
            assert_eq!(accepting.reason(by), None);
        }

        for kind in [
            EventKind::ReviewRejected,
            EventKind::ReviewAborted,
            EventKind::ReviewCancelled,
        ] {
            let by_human = event(kind, Some("reviewer r"));
            let automatic = TurnEvent {
                automatic: true,
                ..by_human.clone()
            };
            assert!(by_human.reason(REVIEW).is_some(), "{kind}");
            assert_eq!(automatic.reason(REVIEW), None, "{kind}");
            assert!(automatic.reason(ALONE).is_some(), "it was turned off");
        }
    }

    #[test]
    fn a_failed_merge_needs_the_human_unless_the_item_goes_back() {
        let failed = event(EventKind::FinalizeFailed, Some("2 tests failed\nin a.rs"));
        let why = Some("the merge failed · 2 tests failed");
        let returning = TurnEvent {
            returning: true,
            ..failed.clone()
        };
        for by in [ALONE, REVIEW] {
            assert_eq!(failed.reason(by).as_deref(), why);
        }
        assert_eq!(returning.reason(REVIEW), None);
        assert_eq!(returning.reason(ALONE).as_deref(), why, "it was turned off");
    }

    #[test]
    fn a_finalizer_that_stopped_says_itself_what_is_needed() {
        let why = "finalize-s-1 stopped without a result; answer it in its tab";
        for by in [ALONE, REVIEW] {
            assert!(by.decisive().contains(&EventKind::FinalizeStopped));
            let stopped = event(EventKind::FinalizeStopped, Some(why));
            assert_eq!(stopped.reason(by).as_deref(), Some(why));
        }
    }

    #[test]
    fn what_a_human_did_or_someone_works_on_is_no_news() {
        for kind in [
            EventKind::Moved,
            EventKind::MoveUndone,
            EventKind::TakenBack,
            EventKind::StartQueued,
            EventKind::StartUnqueued,
            EventKind::ReviewRequested,
            EventKind::FinalizeQueued,
            EventKind::FinalizeRequested,
            EventKind::FinalizeCancelled,
        ] {
            assert!(ALONE.decisive().contains(&kind));
            assert_eq!(event(kind, Some("note")).reason(ALONE), None, "{kind}");
        }
        for kind in [
            EventKind::Blocked,
            EventKind::CompletionReported,
            EventKind::ReviewCancelled,
        ] {
            let by_agent = event(kind, Some("note"));
            let by_human = TurnEvent {
                by_human: true,
                ..by_agent.clone()
            };
            assert!(by_agent.reason(ALONE).is_some(), "{kind}");
            assert_eq!(by_human.reason(ALONE), None, "{kind}");
        }
    }

    /// What Automatic Review or the Facilitator would see to does not hide what an
    /// item waits for: the store knows whether anybody is at work on it.
    #[test]
    fn every_reason_to_act_lasts_until_somebody_does() {
        let waits =
            |event: &TurnEvent| Automation::lasting().contains(&event.kind) && event.waits();
        for kind in ALONE.decisive() {
            let last = TurnEvent {
                automatic: true,
                returning: true,
                ..event(kind, Some("note"))
            };
            let nobody_asks = matches!(
                kind,
                EventKind::Moved
                    | EventKind::MoveUndone
                    | EventKind::TakenBack
                    | EventKind::StartQueued
                    | EventKind::StartUnqueued
                    | EventKind::Dispatched
                    | EventKind::AgentSync
                    | EventKind::ReviewRequested
                    | EventKind::FinalizeQueued
                    | EventKind::FinalizeRequested
                    | EventKind::FinalizeCancelled
            );
            assert_eq!(waits(&last), !nobody_asks, "{kind}");
        }
        for to in [Status::Review, Status::Blocked] {
            assert!(waits(&synced(to)), "{to:?}");
        }
        let accepting = TurnEvent {
            accepting: true,
            ..event(EventKind::ReviewApproved, None)
        };
        assert!(!waits(&accepting));
    }
}
