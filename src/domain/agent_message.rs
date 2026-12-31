//! What a Machine tells the Main Machine about the agent of an item that was dispatched to it.
//! The protocol of the Hub says how.

use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

use super::agent_sync::{
    AgentStatus, AgentSyncDecision, ItemChecks, agent_settles_in, told_agent_transition,
    waits_for_checks,
};
use super::check::OpenCheck;
use super::item::Item;
use super::steps::Steps;

/// The kind of the message that says how the agent is.
pub const AGENT: &str = "agent";

/// The kinds of the messages about an Impediment that was declared there, or is over.
pub const BLOCKED: &str = "blocked";
pub const UNBLOCKED: &str = "unblocked";

/// How long after the last [`AGENT`] message of a Dispatch the next one goes, if only the Steps or
/// the checks have changed. An agent can report many Steps in a row, and only the last ones count.
pub const TOLD_AGAIN_AFTER: SignedDuration = SignedDuration::from_secs(10);

/// All that an [`AGENT`] message says. Each one is complete, so only the last one counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToldAgent {
    pub status: ToldStatus,
    /// `None` if the agent has reported none in this round of work.
    pub steps: Option<Steps>,
    /// `None` if there are none under way.
    pub check: Option<OpenCheck>,
}

impl From<ToldStatus> for ToldAgent {
    fn from(status: ToldStatus) -> Self {
        Self {
            status,
            steps: None,
            check: None,
        }
    }
}

impl ToldAgent {
    /// The same without the checks if the agent is through with its work: they say why an agent
    /// that has ended its turn has not stopped.
    pub fn with(status: ToldStatus, steps: Option<Steps>, check: Option<OpenCheck>) -> Self {
        Self {
            status,
            steps,
            check: check.filter(|_| !status.is_over()),
        }
    }

    /// Read the payload of a message. `None` if it does not say how the agent is. What this build
    /// does not understand about the Steps or the checks counts as if it was not there.
    pub fn read(payload: &Value) -> Option<Self> {
        let status = payload["status"].as_str().and_then(ToldStatus::parse)?;
        let check = serde_json::from_value(payload["check"].clone()).ok();
        Some(Self {
            status,
            steps: Steps::read(&payload["steps"]),
            check: check.filter(|check| *check != OpenCheck::Queued { ahead: 0 }),
        })
    }

    /// What a message says that is written `at` this time.
    pub fn write(&self, at: &str) -> Value {
        let mut about = json!({ "status": self.status.as_str(), "at": at });
        if let Some(steps) = self.steps {
            about["steps"] = json!(steps);
        }
        if let Some(check) = self.check {
            about["check"] = json!(check);
        }
        about
    }
}

/// How the agent is, in the words of an [`AGENT`] message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToldStatus {
    Working,
    /// It is Waiting for Approval.
    Blocked,
    /// It has stopped, or has yet to begin.
    Idle,
    Unknown,
    /// It has exited.
    Gone,
}

impl ToldStatus {
    const ALL: [Self; 5] = [
        Self::Working,
        Self::Blocked,
        Self::Idle,
        Self::Unknown,
        Self::Gone,
    ];

    /// What the Main Machine has to hear about the agent of `item`, which is `agent` here;
    /// `None` if Herdr does not list it.
    ///
    /// Nothing while it only seems to have stopped because it has yet to begin, or to go on after
    /// the checks of the item. The Main Machine can take what it hears at its word then, and need
    /// not look a second time.
    ///
    /// An agent that waits for these checks is at work: the Main Machine would move the item to
    /// Review otherwise. That they run is said next to it, see [`ToldAgent::check`].
    pub fn of(
        item: &Item,
        agent: Option<&AgentStatus>,
        checks: ItemChecks,
        now: Timestamp,
    ) -> Option<Self> {
        if waits_for_checks(item, agent, checks) {
            return Some(Self::Working);
        }
        if agent_settles_in(item, agent, checks, now).is_some() {
            return None;
        }
        Some(match agent {
            Some(AgentStatus::Working) => Self::Working,
            Some(AgentStatus::Blocked) => Self::Blocked,
            Some(AgentStatus::Done | AgentStatus::Idle) => Self::Idle,
            Some(AgentStatus::Other(_)) => Self::Unknown,
            None => Self::Gone,
        })
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|status| status.as_str() == value)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Idle => "idle",
            Self::Unknown => "unknown",
            Self::Gone => "gone",
        }
    }

    /// Whether the Main Machine moves the item to Review because of it. That happens once, so it
    /// is not repeated for the sake of anything else.
    pub fn is_over(self) -> bool {
        matches!(self, Self::Idle | Self::Gone)
    }

    /// The same as Herdr would say it here; `None` if it would not list the agent.
    pub fn as_listed(self) -> Option<AgentStatus> {
        (self != Self::Gone).then(|| AgentStatus::parse(self.as_str()))
    }

    /// What this means for `item` on the Main Machine.
    pub fn decide(self, item: &Item) -> AgentSyncDecision {
        told_agent_transition(item, self.as_listed().as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::agent_sync::CHECKS_GRACE_SECS;
    use crate::domain::agent_sync::tests::{JUST_NOW, LONG_AGO, NOW, ended, item};
    use crate::domain::{BlockedBy, Status};

    fn told(item: &Item, agent: Option<&str>) -> Option<&'static str> {
        told_with(item, agent, ItemChecks::None)
    }

    fn told_with(item: &Item, agent: Option<&str>, checks: ItemChecks) -> Option<&'static str> {
        let agent = agent.map(AgentStatus::parse);
        let now = NOW.parse().expect("a time");
        ToldStatus::of(item, agent.as_ref(), checks, now).map(ToldStatus::as_str)
    }

    #[test]
    fn a_state_is_told_in_the_words_of_the_protocol() {
        let settled = item(Status::InProgress, LONG_AGO);
        for (agent, status) in [
            (Some("working"), "working"),
            (Some("blocked"), "blocked"),
            (Some("done"), "idle"),
            (Some("idle"), "idle"),
            (Some("thinking"), "unknown"),
            (None, "gone"),
        ] {
            assert_eq!(told(&settled, agent), Some(status), "{agent:?}");
            let read = ToldStatus::parse(status).expect("one of them");
            assert_eq!(read.as_str(), status);
        }
        assert_eq!(ToldStatus::parse("done"), None);
    }

    #[test]
    fn a_stop_is_told_once_it_counts_here() {
        let fresh = item(Status::InProgress, JUST_NOW);
        assert_eq!(told(&fresh, Some("idle")), None);
        assert_eq!(told(&fresh, None), None);
        assert_eq!(told(&fresh, Some("working")), Some("working"));
        assert_eq!(told(&fresh, Some("done")), Some("idle"));
        // Nothing depends on it any more.
        let reported = item(Status::Review, JUST_NOW);
        assert_eq!(told(&reported, Some("idle")), Some("idle"));
        assert_eq!(told(&reported, None), Some("gone"));
    }

    #[test]
    fn an_agent_that_waits_for_checks_is_told_to_be_at_work() {
        let active = item(Status::InProgress, LONG_AGO);
        for agent in [Some("done"), Some("idle")] {
            let told = |item: &Item, checks| told_with(item, agent, checks);
            assert_eq!(told(&active, ItemChecks::Running), Some("working"));
            assert_eq!(told(&active, ended(5)), None);
            assert_eq!(told(&active, ended(CHECKS_GRACE_SECS)), Some("idle"));

            // The Main Machine would take the rework for begun.
            let mut waiting = active.clone();
            waiting.awaiting_agent_work = true;
            assert_eq!(told(&waiting, ItemChecks::Running), Some("idle"));
            let reported = item(Status::Review, LONG_AGO);
            assert_eq!(told(&reported, ItemChecks::Running), Some("idle"));
        }
        for (agent, status) in [(Some("blocked"), "blocked"), (None, "gone")] {
            let told = told_with(&active, agent, ItemChecks::Running);
            assert_eq!(told, Some(status));
        }
    }

    /// The examples of the protocol.
    #[test]
    fn a_message_is_written_as_the_protocol_says_and_read_back_unchanged() {
        let at = "2026-12-28T23:31:00Z";
        let mut example = json!({ "status": "working", "at": at });
        let bare = ToldAgent::read(&example).expect("the example");
        assert_eq!(bare, ToldStatus::Working.into());
        assert_eq!(bare.write(at), example);

        example["steps"] = json!({ "done": 5, "total": 5 });
        for (check, expected) in [
            (json!({ "state": "running" }), OpenCheck::Running),
            (
                json!({ "state": "queued", "ahead": 2 }),
                OpenCheck::Queued { ahead: 2 },
            ),
        ] {
            example["check"] = check;
            let told = ToldAgent::read(&example).expect("the example");
            assert_eq!(told.steps, Some(Steps { done: 5, total: 5 }));
            assert_eq!(told.check, Some(expected));
            assert_eq!(told.write(at), example);
        }
    }

    #[test]
    fn what_is_not_understood_about_the_steps_or_the_checks_is_not_there() {
        let read = |steps: Value, check: Value| {
            let payload = json!({ "status": "blocked", "steps": steps, "check": check });
            let told = ToldAgent::read(&payload).expect("a status");
            assert_eq!(told.status, ToldStatus::Blocked);
            (told.steps, told.check)
        };
        let good = json!({ "done": 1, "total": 3 });
        let steps = Some(Steps { done: 1, total: 3 });
        for wrong in [
            json!(null),
            json!("1/3"),
            json!({ "done": 1 }),
            json!({ "done": 4, "total": 3 }),
            json!({ "done": 0, "total": 0 }),
            json!({ "done": 1, "total": 100 }),
            json!({ "done": -1, "total": 3 }),
            json!({ "done": 1.5, "total": 3 }),
            json!({ "done": 4294967297u64, "total": 4294967299u64 }),
        ] {
            let running = json!({ "state": "running" });
            let told = read(wrong.clone(), running);
            assert_eq!(told, (None, Some(OpenCheck::Running)), "{wrong}");
        }
        for wrong in [
            json!(null),
            json!("running"),
            json!({}),
            json!({ "state": "paused" }),
            json!({ "state": "queued" }),
            json!({ "state": "queued", "ahead": 0 }),
            json!({ "state": "queued", "ahead": -2 }),
            json!({ "state": "queued", "ahead": "2" }),
        ] {
            assert_eq!(read(good.clone(), wrong.clone()), (steps, None), "{wrong}");
        }
        // A later version may say more.
        let more = json!({ "state": "queued", "ahead": 1, "since": "2026-12-28T23:31:00Z" });
        assert_eq!(
            read(good, more),
            (steps, Some(OpenCheck::Queued { ahead: 1 }))
        );
        assert_eq!(
            ToldAgent::read(&json!({ "steps": { "done": 1, "total": 3 } })),
            None
        );
    }

    #[test]
    fn an_agent_that_is_through_is_told_without_checks() {
        for status in ToldStatus::ALL {
            let told = ToldAgent::with(status, None, Some(OpenCheck::Running));
            let is_over = matches!(status, ToldStatus::Idle | ToldStatus::Gone);
            assert_eq!(told.check.is_none(), is_over, "{status:?}");
        }
    }

    /// The Main Machine has just heard of something else, so the item has changed a moment ago.
    #[test]
    fn what_is_told_counts_at_once() {
        let fresh = item(Status::InProgress, JUST_NOW);
        let to = |item: &Item, status: ToldStatus| {
            let transition = status.decide(item).transition;
            transition.map(|transition| (transition.to, transition.note))
        };
        let stopped = "agent stopped without a Completion Report";
        let exited = "agent exited without a Completion Report";
        assert_eq!(
            ToldStatus::ALL.map(|status| to(&fresh, status)),
            [
                None,
                Some((Status::Blocked, "agent blocked")),
                Some((Status::Review, stopped)),
                None,
                Some((Status::Review, exited)),
            ]
        );
        // The rest is as for an agent of this computer.
        let mut declared = item(Status::Blocked, LONG_AGO);
        declared.blocked_by = Some(BlockedBy::Human);
        assert_eq!(ToldStatus::ALL.map(|it| to(&declared, it)), [None; 5]);
    }
}
