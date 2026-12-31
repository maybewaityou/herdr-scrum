//! What a Machine tells the Main Machine about the agent of an item that was dispatched to it.
//! The protocol of the Hub says how.

use jiff::Timestamp;

use super::agent_sync::{
    AgentStatus, AgentSyncDecision, ItemChecks, agent_settles_in, told_agent_transition,
    waits_for_checks,
};
use super::item::Item;

/// The kind of the message that says how the agent is.
pub const AGENT: &str = "agent";

/// The kinds of the messages about an Impediment that was declared there, or is over.
pub const BLOCKED: &str = "blocked";
pub const UNBLOCKED: &str = "unblocked";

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
    /// An agent that waits for these checks is at work: the Main Machine does not know that they
    /// run, and an older one could not be told.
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
