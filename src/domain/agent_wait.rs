//! An agent that is Waiting for Approval while its item is in Review.
//!
//! The item keeps its status meanwhile, and with that its checks, its review, its acceptance and
//! its place in the Merge Queue. Only the column that it is shown in is another one, see
//! [`Item::column`](super::Item::column) and ADR 0006.
//!
//! In Progress there is no need for this: the item gets the status Blocked, and nothing is lost.

use serde::Serialize;

use super::auto_review::values_in;
use super::{EventKind, ItemEvent, Message, Status};

/// What an agent does for an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Developer,
    Reviewer,
    Finalizer,
}

impl AgentRole {
    pub const ALL: [Self; 3] = [Self::Developer, Self::Reviewer, Self::Finalizer];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Developer => "developer",
            Self::Reviewer => "reviewer",
            Self::Finalizer => "finalizer",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.as_str() == value)
    }

    /// Its name in the glossary.
    pub fn label(self) -> &'static str {
        match self {
            Self::Developer => "Developer Agent",
            Self::Reviewer => "Reviewer",
            Self::Finalizer => "Finalizer",
        }
    }

    /// What the history says once it waits. The value is its name.
    pub const fn waiting(self) -> &'static str {
        match self {
            Self::Developer => "the Developer Agent {} is Waiting for Approval",
            Self::Reviewer => "the Reviewer {} is Waiting for Approval",
            Self::Finalizer => "the Finalizer {} is Waiting for Approval",
        }
    }

    /// The same once it does not wait any more: it goes on, has stopped or has exited.
    pub const fn wait_over(self) -> &'static str {
        match self {
            Self::Developer => "the Developer Agent {} is not waiting any more",
            Self::Reviewer => "the Reviewer {} is not waiting any more",
            Self::Finalizer => "the Finalizer {} is not waiting any more",
        }
    }

    /// Whose wait an event is about that begins or ends one.
    pub fn of_event(event: &ItemEvent) -> Option<Self> {
        let template = match event.event_kind()? {
            EventKind::AgentWaiting => Self::waiting,
            EventKind::AgentWaitOver => Self::wait_over,
            _ => return None,
        };
        let note = event.note.as_deref()?;
        let mut roles = Self::ALL.into_iter();
        roles.find(|role| values_in(template(*role), note).is_some())
    }

    /// The agent whose wait `event` begins.
    pub fn waiting_agent(event: &ItemEvent) -> Option<String> {
        if event.event_kind()? != EventKind::AgentWaiting {
            return None;
        }
        let role = Self::of_event(event)?;
        let note = event.note.as_deref()?;
        values_in(role.waiting(), note)?.into_iter().next()
    }

    /// What the history says once the wait of `agent` is over.
    pub fn wait_over_note(self, agent: &str) -> String {
        Message::new(self.wait_over(), [agent.to_string()]).to_string()
    }

    /// Whether this ends the work of the agent, so that it cannot wait any more. That is no
    /// event about its wait: whoever records a verdict does not look at that.
    fn ends_with(self, kind: EventKind) -> bool {
        match self {
            Self::Developer => false,
            Self::Reviewer => matches!(
                kind,
                EventKind::ReviewApproved
                    | EventKind::ReviewRejected
                    | EventKind::ReviewCancelled
                    | EventKind::ReviewAborted
            ),
            Self::Finalizer => matches!(
                kind,
                EventKind::Finalized
                    | EventKind::FinalizeFailed
                    | EventKind::FinalizeCancelled
                    | EventKind::FinalizeAborted
            ),
        }
    }
}

/// Who waits, and since when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentWait {
    pub role: AgentRole,
    /// Its name, or its pane if it has none. Nobody knows either if the item was unlinked.
    pub agent: Option<String>,
    pub since: String,
    /// The other Machine that it is on. Only a Developer Agent can be on one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

impl AgentWait {
    /// What the item needs the human for, as for an item in progress whose agent waits.
    #[cfg(test)]
    pub fn reason(&self) -> String {
        self.reason_with(|name| name.to_string())
    }

    /// [`Self::reason`], with the Machines shown through `display`.
    pub fn reason_with(&self, display: impl Fn(&str) -> String) -> String {
        match (self.role, &self.machine) {
            (AgentRole::Developer, Some(machine)) => {
                format!("its agent on {} is Waiting for Approval", display(machine))
            }
            (AgentRole::Developer, None) => "its agent is Waiting for Approval".to_string(),
            (role, _) => format!("its {} is Waiting for Approval", role.label()),
        }
    }
}

/// Which agents of an item in Review wait, going by its history.
#[derive(Debug, Clone, Default)]
pub struct WaitsInHistory(Vec<AgentRole>);

impl WaitsInHistory {
    /// Go on to the next event of the item.
    pub fn follow(&mut self, event: &ItemEvent) {
        if event.to_status.is_some_and(|to| to != Status::Review) {
            self.0.clear();
            return;
        }
        let Some(kind) = event.event_kind() else {
            return;
        };
        let about = AgentRole::of_event(event);
        self.0
            .retain(|role| about != Some(*role) && !role.ends_with(kind));
        if kind == EventKind::AgentWaiting {
            self.0.extend(about);
        }
    }

    pub fn any(&self) -> bool {
        !self.0.is_empty()
    }

    /// The roles that are still waiting after the events followed so far.
    pub fn open_roles(&self) -> impl Iterator<Item = AgentRole> + '_ {
        self.0.iter().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: EventKind, to: Option<Status>, note: &str) -> ItemEvent {
        ItemEvent {
            id: 1,
            item_id: 1,
            at: "2026-12-31T08:00:00Z".to_string(),
            kind: kind.as_str().to_string(),
            from_status: None,
            to_status: to,
            note: Some(note.to_string()),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        }
    }

    fn waits(role: AgentRole) -> ItemEvent {
        let note = role.waiting().replace("{}", "scrum-s-1");
        event(EventKind::AgentWaiting, None, &note)
    }

    #[test]
    fn a_role_is_read_from_what_the_history_says() {
        for role in AgentRole::ALL {
            assert_eq!(AgentRole::parse(role.as_str()), Some(role));
            assert_eq!(AgentRole::of_event(&waits(role)), Some(role));
            let over = role.wait_over().replace("{}", "scrum-s-1");
            let over = event(EventKind::AgentWaitOver, None, &over);
            assert_eq!(AgentRole::of_event(&over), Some(role));
        }
        let verdict = event(EventKind::ReviewApproved, None, "reviewer r");
        assert_eq!(AgentRole::of_event(&verdict), None);
    }

    #[test]
    fn a_wait_ends_with_an_answer_a_result_or_the_visit_to_review() {
        use AgentRole::*;
        let after = |events: &[ItemEvent]| {
            let mut waiting = WaitsInHistory::default();
            events.iter().for_each(|event| waiting.follow(event));
            waiting.any()
        };
        let over = |role: AgentRole| {
            let note = role.wait_over().replace("{}", "scrum-s-1");
            event(EventKind::AgentWaitOver, None, &note)
        };
        let result = |kind| event(kind, None, "");
        let moved = |to| event(EventKind::Moved, Some(to), "");

        assert!(!after(&[]));
        for role in AgentRole::ALL {
            assert!(after(&[waits(role)]));
            assert!(!after(&[waits(role), over(role)]));
            assert!(!after(&[waits(role), moved(Status::InProgress)]));
            // What the Facilitator does or an edit does not answer anybody.
            assert!(after(&[waits(role), result(EventKind::Escalated)]));
        }
        assert!(!after(&[
            waits(Reviewer),
            result(EventKind::ReviewRejected)
        ]));
        assert!(after(&[
            waits(Developer),
            result(EventKind::ReviewRejected)
        ]));
        assert!(!after(&[
            waits(Finalizer),
            result(EventKind::FinalizeFailed)
        ]));
        assert!(after(&[waits(Developer), waits(Reviewer), over(Reviewer)]));
    }

    #[test]
    fn the_reason_names_the_agent_as_for_an_item_in_progress() {
        let wait = |role, machine: Option<&str>| AgentWait {
            role,
            agent: Some("a".to_string()),
            since: String::new(),
            machine: machine.map(str::to_string),
        };
        for (wait, reason) in [
            (
                wait(AgentRole::Developer, None),
                "its agent is Waiting for Approval",
            ),
            (
                wait(AgentRole::Developer, Some("mini")),
                "its agent on mini is Waiting for Approval",
            ),
            (
                wait(AgentRole::Reviewer, None),
                "its Reviewer is Waiting for Approval",
            ),
            (
                wait(AgentRole::Finalizer, None),
                "its Finalizer is Waiting for Approval",
            ),
        ] {
            assert_eq!(wait.reason(), reason);
        }
    }
}
