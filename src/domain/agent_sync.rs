//! How a Herdr agent status moves its linked work item.
//!
//! The store applies these decisions in a transaction; the rules themselves
//! are pure so they can be tested without SQLite or a running Herdr.

use jiff::{SignedDuration, Timestamp};

use super::{BlockedBy, Item, Status, can_transition};

/// The status Herdr reports for an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentStatus {
    Working,
    Blocked,
    /// A finished turn the user has not looked at yet.
    Done,
    /// A finished turn the user has seen, or an agent that never started.
    Idle,
    /// Any status this plugin does not act on, kept verbatim for display.
    Other(String),
}

impl AgentStatus {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "working" => Self::Working,
            "blocked" => Self::Blocked,
            "done" => Self::Done,
            "idle" => Self::Idle,
            _ => Self::Other(value.to_string()),
        }
    }

    /// Parse Herdr's optional field; a missing status is `unknown`.
    pub fn from_field(value: Option<&str>) -> Self {
        value.map_or_else(|| Self::Other("unknown".to_string()), Self::parse)
    }

    /// Whether the agent has ended its turn, or has yet to begin one.
    pub fn is_at_rest(&self) -> bool {
        matches!(self, Self::Done | Self::Idle)
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Idle => "idle",
            Self::Other(value) => value,
        }
    }
}

/// Label recorded on a sync change when the linked agent is no longer listed.
pub const AGENT_GONE: &str = "gone";

/// Why the sync moved an item to In Progress.
pub const AGENT_WORKING: &str = "agent working";

/// Why the sync moved an item to Blocked.
const AGENT_BLOCKED: &str = "agent blocked";

/// Why the sync moved an item to Review. An agent that reports its completion
/// moves the item itself, so an item the sync still finds in progress has no
/// Completion Report.
const STOPPED: &str = "agent stopped without a Completion Report";
const EXITED: &str = "agent exited without a Completion Report";

/// Every note of an `agent_sync` event.
pub(super) const NOTES: &[&str] = &[AGENT_WORKING, AGENT_BLOCKED, STOPPED, EXITED];

/// How long a freshly started/linked run is protected from the agent's
/// initial `idle` state. Covers the window between `agent prompt` returning
/// and the agent actually transitioning to `working`.
pub const AGENT_SETTLE_GRACE_SECS: i64 = 20;

/// A status change the sync should apply to an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSyncTransition {
    pub to: Status,
    pub blocked_by: Option<BlockedBy>,
    pub note: &'static str,
}

/// Everything one agent observation means for its linked item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentSyncDecision {
    /// The agent picked the item up again, so a pending rework wait is over.
    /// Status changes clear the flag anyway; this covers `working` while the
    /// item is already In Progress.
    pub resume_work: bool,
    pub transition: Option<AgentSyncTransition>,
}

/// Decide what an agent observation does to its linked item.
///
/// `agent` is `None` when Herdr no longer lists the item's agent or pane.
/// The result only ever names a transition the state machine allows.
pub fn agent_sync_transition(
    item: &Item,
    agent: Option<&AgentStatus>,
    now: Timestamp,
) -> AgentSyncDecision {
    decide(item, agent, !link_is_fresh(item, now))
}

/// The same for what another Machine has said about its agent. That Machine has waited for
/// the settle grace, and says it only once, so it counts however fresh the item is here.
pub(super) fn told_agent_transition(item: &Item, agent: Option<&AgentStatus>) -> AgentSyncDecision {
    decide(item, agent, true)
}

fn decide(item: &Item, agent: Option<&AgentStatus>, settled: bool) -> AgentSyncDecision {
    let resume_work = item.awaiting_agent_work
        && matches!(agent, Some(AgentStatus::Working | AgentStatus::Blocked));

    let transition = match agent {
        // Herdr only lists live agents. A linked item whose agent or pane
        // disappeared (agent exited, workspace closed) would otherwise stay
        // In Progress forever; bring it back for a human instead.
        None if settled && is_active_work(item) => Some((Status::Review, None, EXITED)),
        None => None,
        Some(AgentStatus::Working)
            if item.status == Status::Ready
                || (item.status == Status::Blocked
                    && item.blocked_by == Some(BlockedBy::Agent)) =>
        {
            Some((Status::InProgress, None, AGENT_WORKING))
        }
        Some(AgentStatus::Blocked) if item.status == Status::InProgress => {
            Some((Status::Blocked, Some(BlockedBy::Agent), AGENT_BLOCKED))
        }
        Some(AgentStatus::Done)
            if matches!(item.status, Status::InProgress | Status::Blocked)
                && item.blocked_by != Some(BlockedBy::Human)
                && !item.awaiting_agent_work =>
        {
            Some((Status::Review, None, STOPPED))
        }
        // A finished turn is reported as `done` until the user has seen it,
        // then as `idle`. Treat idle as a stop, but only after a short
        // grace period so the immediate reload after `start`/`link` (agent
        // still idle, prompt not yet picked up) cannot bounce the item into
        // Review.
        Some(AgentStatus::Idle) if settled && is_active_work(item) && !item.awaiting_agent_work => {
            Some((Status::Review, None, STOPPED))
        }
        Some(_) => None,
    }
    .filter(|(to, _, _)| can_transition(item.status, *to))
    .map(|(to, blocked_by, note)| AgentSyncTransition {
        to,
        blocked_by,
        note,
    });

    AgentSyncDecision {
        resume_work,
        transition,
    }
}

/// How long until the agent's stop moves its item, if only the settle grace
/// holds that back.
///
/// Whoever polls sees the agent again later. The event hook runs once per
/// change, so it has to wait this long and look again.
pub fn agent_settles_in(
    item: &Item,
    agent: Option<&AgentStatus>,
    now: Timestamp,
) -> Option<SignedDuration> {
    let settled_at = item
        .updated_at
        .parse::<Timestamp>()
        .ok()?
        .checked_add(SignedDuration::from_secs(AGENT_SETTLE_GRACE_SECS))
        .ok()?;
    let moves_at = |at| agent_sync_transition(item, agent, at).transition.is_some();
    (!moves_at(now) && moves_at(settled_at)).then(|| settled_at.duration_since(now))
}

fn link_is_fresh(item: &Item, now: Timestamp) -> bool {
    let Ok(updated_at) = item.updated_at.parse::<Timestamp>() else {
        return true;
    };
    now.duration_since(updated_at) < SignedDuration::from_secs(AGENT_SETTLE_GRACE_SECS)
}

/// The item is in a state where an agent is (or should be) actively working.
/// Blocked-by-human items are excluded: a human owns their next transition.
fn is_active_work(item: &Item) -> bool {
    item.status == Status::InProgress
        || (item.status == Status::Blocked && item.blocked_by != Some(BlockedBy::Human))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::domain::ItemKind;

    pub const NOW: &str = "2026-12-11T12:00:00Z";
    pub const LONG_AGO: &str = "2026-12-11T11:00:00Z";
    pub const JUST_NOW: &str = "2026-12-11T11:59:55Z";

    pub fn item(status: Status, updated_at: &str) -> Item {
        Item {
            id: 1,
            board_id: 1,
            key: "S-1".to_string(),
            kind: ItemKind::Task,
            title: "t".to_string(),
            description: None,
            acceptance: None,
            status,
            priority: 2,
            points: None,
            difficulty: None,
            sprint_id: None,
            workspace_id: None,
            pane_id: Some("p1".to_string()),
            tab_id: None,
            agent_name: Some("agent".to_string()),
            blocked_by: None,
            labels: vec![],
            external_ref: None,
            created_at: LONG_AGO.to_string(),
            updated_at: updated_at.to_string(),
            completed_at: None,
            archived_at: None,
            rank: 0,
            parent_id: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
            awaiting_agent_work: false,
            base_branch: None,
            machine: None,
            always_worktree: false,
            branch: None,
        }
    }

    fn decide(item: &Item, agent: Option<AgentStatus>) -> Option<(Status, &'static str)> {
        agent_sync_transition(item, agent.as_ref(), NOW.parse().unwrap())
            .transition
            .map(|t| (t.to, t.note))
    }

    #[test]
    fn parses_known_statuses_and_keeps_others() {
        assert_eq!(AgentStatus::parse("Working"), AgentStatus::Working);
        assert_eq!(AgentStatus::parse("idle"), AgentStatus::Idle);
        assert_eq!(
            AgentStatus::parse("thinking"),
            AgentStatus::Other("thinking".to_string())
        );
        assert_eq!(AgentStatus::from_field(None).as_str(), "unknown");
    }

    #[test]
    fn working_starts_ready_and_agent_blocked_items() {
        let ready = item(Status::Ready, LONG_AGO);
        assert_eq!(
            decide(&ready, Some(AgentStatus::Working)),
            Some((Status::InProgress, "agent working"))
        );

        let mut blocked = item(Status::Blocked, LONG_AGO);
        blocked.blocked_by = Some(BlockedBy::Agent);
        assert_eq!(
            decide(&blocked, Some(AgentStatus::Working)).map(|(to, _)| to),
            Some(Status::InProgress)
        );

        blocked.blocked_by = Some(BlockedBy::Human);
        assert_eq!(decide(&blocked, Some(AgentStatus::Working)), None);
    }

    #[test]
    fn blocked_only_blocks_in_progress_work() {
        let decision = agent_sync_transition(
            &item(Status::InProgress, LONG_AGO),
            Some(&AgentStatus::Blocked),
            NOW.parse().unwrap(),
        );
        let transition = decision.transition.expect("blocks");
        assert_eq!(transition.to, Status::Blocked);
        assert_eq!(transition.blocked_by, Some(BlockedBy::Agent));
        assert_eq!(
            decide(&item(Status::Review, LONG_AGO), Some(AgentStatus::Blocked)),
            None
        );
    }

    #[test]
    fn done_moves_active_work_to_review_unless_awaiting_rework() {
        let mut active = item(Status::InProgress, JUST_NOW);
        assert_eq!(
            decide(&active, Some(AgentStatus::Done)),
            Some((Status::Review, STOPPED))
        );
        active.awaiting_agent_work = true;
        assert_eq!(decide(&active, Some(AgentStatus::Done)), None);
    }

    #[test]
    fn idle_and_gone_wait_for_the_settle_grace() {
        let fresh = item(Status::InProgress, JUST_NOW);
        assert_eq!(decide(&fresh, Some(AgentStatus::Idle)), None);
        assert_eq!(decide(&fresh, None), None);

        let settled = item(Status::InProgress, LONG_AGO);
        assert_eq!(
            decide(&settled, Some(AgentStatus::Idle)),
            Some((Status::Review, STOPPED))
        );
        assert_eq!(decide(&settled, None), Some((Status::Review, EXITED)));
    }

    #[test]
    fn only_a_stop_within_the_settle_grace_is_worth_waiting_for() {
        let wait = |item: &Item, agent: Option<AgentStatus>| {
            agent_settles_in(item, agent.as_ref(), NOW.parse().unwrap()).map(|wait| wait.as_secs())
        };
        // Changed 5 seconds ago, so 15 of the 20 are left.
        let fresh = item(Status::InProgress, JUST_NOW);
        assert_eq!(wait(&fresh, Some(AgentStatus::Idle)), Some(15));
        assert_eq!(wait(&fresh, None), Some(15));

        // These act at once, or never.
        assert_eq!(wait(&fresh, Some(AgentStatus::Done)), None);
        assert_eq!(wait(&fresh, Some(AgentStatus::Working)), None);
        assert_eq!(
            wait(&item(Status::Review, JUST_NOW), Some(AgentStatus::Idle)),
            None
        );
        let mut waiting = item(Status::InProgress, JUST_NOW);
        waiting.awaiting_agent_work = true;
        assert_eq!(wait(&waiting, Some(AgentStatus::Idle)), None);

        let settled = item(Status::InProgress, LONG_AGO);
        assert_eq!(wait(&settled, Some(AgentStatus::Idle)), None);
        assert_eq!(
            wait(
                &item(Status::InProgress, "garbage"),
                Some(AgentStatus::Idle)
            ),
            None
        );
    }

    #[test]
    fn unparseable_timestamps_count_as_fresh() {
        assert_eq!(
            decide(
                &item(Status::InProgress, "garbage"),
                Some(AgentStatus::Idle)
            ),
            None
        );
    }

    #[test]
    fn working_or_blocked_ends_a_rework_wait() {
        let mut waiting = item(Status::InProgress, LONG_AGO);
        waiting.awaiting_agent_work = true;
        let now = NOW.parse().unwrap();
        assert!(agent_sync_transition(&waiting, Some(&AgentStatus::Working), now).resume_work);
        assert!(agent_sync_transition(&waiting, Some(&AgentStatus::Blocked), now).resume_work);
        assert!(!agent_sync_transition(&waiting, Some(&AgentStatus::Idle), now).resume_work);
        assert!(!agent_sync_transition(&waiting, None, now).resume_work);
    }

    #[test]
    fn unknown_statuses_change_nothing() {
        assert_eq!(
            decide(
                &item(Status::InProgress, LONG_AGO),
                Some(AgentStatus::Other("unknown".to_string()))
            ),
            None
        );
    }
}
