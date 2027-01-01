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

/// How long a Reviewer or a Finalizer that has not checked in yet is protected from being taken
/// for stopped, and from the stale-review reaper. It is the same settle window used by agent sync.
pub const REVIEW_SETTLE_GRACE_SECS: i64 = 20;

/// What a board says about an agent instead of [`AgentStatus::Done`] or [`AgentStatus::Idle`]
/// while that only waits for the checks of its item, see [`waits_for_checks`].
pub const AGENT_CHECKING: &str = "checking";

/// The same while these checks wait for their turn in the Check Queue.
pub const AGENT_QUEUED: &str = "queued";

/// How long an agent has to go on after the checks of its item have ended. Some are told at
/// once that a command has ended, others look every now and then.
pub const CHECKS_GRACE_SECS: i64 = 60;

/// How long the board waits for one test that an agent runs, see [`ItemChecks::of_test`].
pub const DEFAULT_TEST_LIMIT: SignedDuration = SignedDuration::from_mins(60);

/// The settle grace of this build. A test of a debug build can make it longer or shorter with
/// [`SETTLE_GRACE`], so that the event hook has only a moment left to wait while a program
/// that waited the whole grace would take an hour, and tests that do not check the grace do not
/// wait it out. Release builds ignore the variable, as the Live Connection does with its minute.
fn settle_grace() -> SignedDuration {
    configured_grace(SETTLE_GRACE, AGENT_SETTLE_GRACE_SECS)
}

/// The settle grace of a Reviewer or a Finalizer of this build, for the same reason as
/// [`settle_grace`]. Integration tests shorten it with the same variable as the agent's.
pub fn review_settle_grace() -> SignedDuration {
    configured_grace(SETTLE_GRACE, REVIEW_SETTLE_GRACE_SECS)
}

/// The checks grace of this build, for the same reason as [`settle_grace`].
pub fn checks_grace() -> SignedDuration {
    configured_grace(CHECKS_GRACE, CHECKS_GRACE_SECS)
}

const SETTLE_GRACE: &str = "HERDR_SCRUM_TEST_SETTLE_GRACE_MS";
const CHECKS_GRACE: &str = "HERDR_SCRUM_TEST_CHECKS_GRACE_MS";

fn configured_grace(variable: &str, seconds: i64) -> SignedDuration {
    let default = std::time::Duration::from_secs(seconds.unsigned_abs());
    let setting = super::test_setting(variable, default);
    SignedDuration::try_from(setting).unwrap_or(SignedDuration::from_secs(seconds))
}

/// What the Definition of Done checks of an item mean for its agent. An agent can have them run
/// in the background and end its turn until they are through.
///
/// It does not matter who has started them. An agent cannot run the same checks next to those of
/// a human, so it waits for these as well.
///
/// The tests that an agent runs itself count as well, those of a Reviewer or a Finalizer and what
/// a Developer Agent runs with `item test`, each for that agent only. Of several, the greatest one
/// says what they mean together.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ItemChecks {
    /// There were none since the item came to In Progress.
    #[default]
    None,
    /// They have ended at this time, with or without a result.
    Ended(Timestamp),
    /// A process runs them now, or waits for its turn to do so.
    Running,
}

impl ItemChecks {
    /// What a test means for the agent that has started it. It counts while it runs for less
    /// than `limit`.
    ///
    /// One that takes too long counts no more until it ends. It may hang, or never have been
    /// meant to end, and the board would wait for it forever.
    pub fn of_test(
        started: Timestamp,
        ended: Option<Timestamp>,
        now: Timestamp,
        limit: SignedDuration,
    ) -> Self {
        match ended {
            Some(ended) => Self::Ended(ended),
            None if now.duration_since(started) < limit => Self::Running,
            None => Self::None,
        }
    }

    /// How long an agent that has ended its turn is excused because of them, `None` if it is
    /// not. While they run, that is the least time that it can take.
    pub fn excuse_for(self, now: Timestamp) -> Option<SignedDuration> {
        let until = self.excuse_until(now)?;
        Some(now.duration_until(until)).filter(SignedDuration::is_positive)
    }

    /// Until when an agent that has ended its turn may do so because of them. While they run,
    /// that is the earliest possible time.
    fn excuse_until(self, now: Timestamp) -> Option<Timestamp> {
        let ended = match self {
            Self::None => return None,
            Self::Running => now,
            Self::Ended(at) => at,
        };
        ended.checked_add(checks_grace()).ok()
    }
}

/// Whether an agent has ended its turn only until the checks of its `item` are through. An item
/// that waits for its agent to begin does not count: that has not asked for these checks.
pub fn waits_for_checks(item: &Item, agent: Option<&AgentStatus>, checks: ItemChecks) -> bool {
    checks == ItemChecks::Running && waits_for_checks_only(item, agent)
}

/// Whether the checks of `item` would hold back the stop of `agent` if they still ran.
fn waits_for_checks_only(item: &Item, agent: Option<&AgentStatus>) -> bool {
    agent.is_some_and(AgentStatus::is_at_rest) && is_active_work(item) && !item.awaiting_agent_work
}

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
    /// Whether the agent of an item in Review is Waiting for Approval. The item keeps its status
    /// then, see [`AgentWait`](super::AgentWait). `None` in any other status, and if the agent
    /// says nothing either way.
    pub waits: Option<bool>,
    pub transition: Option<AgentSyncTransition>,
}

/// Decide what an agent observation does to its linked item.
///
/// `agent` is `None` when Herdr no longer lists the item's agent or pane.
/// The result only ever names a transition the state machine allows.
pub fn agent_sync_transition(
    item: &Item,
    agent: Option<&AgentStatus>,
    checks: ItemChecks,
    now: Timestamp,
) -> AgentSyncDecision {
    let rest = if waits_for_checks(item, agent, checks) {
        Rest::Waits
    } else if checks.excuse_for(now).is_some() {
        Rest::Excused
    } else {
        Rest::Stopped
    };
    decide(item, agent, rest, !link_is_fresh(item, now))
}

/// The same for what another Machine has said about its agent. That Machine has waited for
/// the settle grace and for the checks, and says it only once, so it counts however fresh the
/// item is here.
pub(super) fn told_agent_transition(item: &Item, agent: Option<&AgentStatus>) -> AgentSyncDecision {
    decide(item, agent, Rest::Stopped, true)
}

/// What it means that an agent has ended its turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rest {
    /// It has stopped.
    Stopped,
    /// It waits for the checks of its item.
    Waits,
    /// These have only just ended, and it may be about to go on.
    Excused,
}

fn decide(
    item: &Item,
    agent: Option<&AgentStatus>,
    rest: Rest,
    settled: bool,
) -> AgentSyncDecision {
    let resume_work = item.awaiting_agent_work
        && matches!(agent, Some(AgentStatus::Working | AgentStatus::Blocked));
    let waits = match item.status {
        Status::Review => is_waiting(agent),
        _ => None,
    };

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
        // It would still be Waiting for Approval otherwise. Its work goes on with the checks,
        // and nobody has seen it work since then.
        Some(AgentStatus::Done | AgentStatus::Idle)
            if rest == Rest::Waits && item.blocked_by == Some(BlockedBy::Agent) =>
        {
            Some((Status::InProgress, None, AGENT_WORKING))
        }
        Some(AgentStatus::Done | AgentStatus::Idle) if rest != Rest::Stopped => None,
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
        waits,
        transition,
    }
}

/// Whether an agent is Waiting for Approval. One that has gone on, has stopped or has exited is
/// not. `None` if its status says nothing about that.
pub fn is_waiting(agent: Option<&AgentStatus>) -> Option<bool> {
    match agent {
        Some(AgentStatus::Blocked) => Some(true),
        Some(AgentStatus::Other(_)) => None,
        Some(AgentStatus::Working | AgentStatus::Done | AgentStatus::Idle) | None => Some(false),
    }
}

/// How long until an agent that has ended its turn counts as stopped, and what holds it back.
/// `None` when no stop is due.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SettlesIn {
    /// A stop that only the settle grace holds back, due after this time. Zero or less means
    /// that it is due already and is looked at again at once.
    pub settle: Option<SignedDuration>,
    /// A stop that the grace after checks that have ended holds back, due after this time.
    pub checks_ended: Option<SignedDuration>,
    /// Checks that still run hold a stop back, as if they ended now after this time. Their
    /// end is no event: the process that ends them looks again.
    pub checks_running: Option<SignedDuration>,
}

impl SettlesIn {
    /// Adds what another item, round or agent waits for.
    pub fn joined(self, other: Self) -> Self {
        Self {
            settle: self.settle.max(other.settle),
            checks_ended: self.checks_ended.max(other.checks_ended),
            checks_running: self.checks_running.max(other.checks_running),
        }
    }

    /// How long until a stop is due, whichever of them holds it back.
    pub fn wait(&self) -> Option<SignedDuration> {
        self.settle.max(self.checks_ended).max(self.checks_running)
    }
}

/// How long until the agent's stop moves its item, if only the settle grace or
/// the checks of the item hold that back. While the checks run, it is the least time
/// that it can take.
///
/// Whoever polls sees the agent again later. The event hook runs once per
/// change, and the end of the checks is none, so a process that polls has to wait this
/// long and look again.
pub fn agent_settles_in(
    item: &Item,
    agent: Option<&AgentStatus>,
    checks: ItemChecks,
    now: Timestamp,
) -> Option<SignedDuration> {
    agent_stop_wait(item, agent, checks, now)
        .and_then(|wait| wait.wait())
        .filter(SignedDuration::is_positive)
}

/// What holds the stop of the agent back, as of `now`: the settle grace, the grace after
/// checks that have ended, or checks that still run.
pub fn agent_stop_wait(
    item: &Item,
    agent: Option<&AgentStatus>,
    checks: ItemChecks,
    now: Timestamp,
) -> Option<SettlesIn> {
    let at_rest = agent.is_some_and(AgentStatus::is_at_rest);
    let mut settled_at = item
        .updated_at
        .parse::<Timestamp>()
        .ok()?
        .checked_add(settle_grace())
        .ok()?;
    if at_rest {
        let excuse = checks.excuse_until(now);
        settled_at = excuse.map_or(settled_at, |until| settled_at.max(until));
    }
    let moves_at = |checks, at| {
        let decision = agent_sync_transition(item, agent, checks, at);
        decision.transition.is_some()
    };
    // The stop becomes possible because the checks have ended, even if their grace is over
    // already: it is due at once then.
    let held_by_checks = waits_for_checks_only(item, agent) && checks != ItemChecks::None;
    if moves_at(checks, now) {
        return (held_by_checks && matches!(checks, ItemChecks::Ended(_))).then(|| SettlesIn {
            checks_ended: Some(SignedDuration::ZERO),
            ..SettlesIn::default()
        });
    }
    let through = match checks {
        ItemChecks::Running => ItemChecks::Ended(now),
        ended => ended,
    };
    let wait = moves_at(through, settled_at).then(|| settled_at.duration_since(now))?;
    let mut waits = SettlesIn::default();
    if held_by_checks {
        match checks {
            ItemChecks::Running => waits.checks_running = Some(wait),
            ItemChecks::Ended(_) => waits.checks_ended = Some(wait),
            ItemChecks::None => unreachable!("held_by_checks requires checks"),
        }
    } else {
        waits.settle = Some(wait);
    }
    Some(waits)
}

fn link_is_fresh(item: &Item, now: Timestamp) -> bool {
    let Ok(updated_at) = item.updated_at.parse::<Timestamp>() else {
        return true;
    };
    now.duration_since(updated_at) < settle_grace()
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
            waiting: None,
            base_branch: None,
            machine: None,
            always_worktree: false,
            branch: None,
        }
    }

    fn decide(item: &Item, agent: Option<AgentStatus>) -> Option<(Status, &'static str)> {
        decide_with(item, agent, ItemChecks::None)
    }

    fn decide_with(
        item: &Item,
        agent: Option<AgentStatus>,
        checks: ItemChecks,
    ) -> Option<(Status, &'static str)> {
        agent_sync_transition(item, agent.as_ref(), checks, NOW.parse().unwrap())
            .transition
            .map(|t| (t.to, t.note))
    }

    /// The checks have ended so many seconds before [`NOW`].
    pub fn ended(secs: i64) -> ItemChecks {
        let now: Timestamp = NOW.parse().unwrap();
        ItemChecks::Ended(now - SignedDuration::from_secs(secs))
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
            ItemChecks::None,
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
    fn an_agent_that_waits_in_review_moves_nothing_and_is_noted() {
        let waits = |status, agent: Option<&str>| {
            let agent = agent.map(AgentStatus::parse);
            let now = NOW.parse().unwrap();
            let item = item(status, JUST_NOW);
            let decision = agent_sync_transition(&item, agent.as_ref(), ItemChecks::None, now);
            assert!(status != Status::Review || decision.transition.is_none());
            decision.waits
        };
        for (agent, expected) in [
            (Some("blocked"), Some(true)),
            (Some("working"), Some(false)),
            (Some("done"), Some(false)),
            (Some("idle"), Some(false)),
            (None, Some(false)),
            (Some("unknown"), None),
        ] {
            assert_eq!(waits(Status::Review, agent), expected, "{agent:?}");
        }
        // There the item gets the status Blocked, or it does not matter.
        for status in [Status::Ready, Status::InProgress, Status::Done] {
            assert_eq!(waits(status, Some("blocked")), None, "{status}");
        }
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

    fn wait_with(item: &Item, agent: Option<AgentStatus>, checks: ItemChecks) -> Option<i64> {
        let now = NOW.parse().unwrap();
        agent_settles_in(item, agent.as_ref(), checks, now).map(|wait| wait.as_secs())
    }

    #[test]
    fn only_a_stop_within_the_settle_grace_is_worth_waiting_for() {
        let wait =
            |item: &Item, agent: Option<AgentStatus>| wait_with(item, agent, ItemChecks::None);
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
        for checks in [ItemChecks::None, ItemChecks::Running, ended(5)] {
            let ends_it = |agent: Option<AgentStatus>| {
                let now = NOW.parse().unwrap();
                agent_sync_transition(&waiting, agent.as_ref(), checks, now).resume_work
            };
            assert!(ends_it(Some(AgentStatus::Working)));
            assert!(ends_it(Some(AgentStatus::Blocked)));
            // The human can run the checks before the agent has picked the item up.
            assert!(!ends_it(Some(AgentStatus::Idle)));
            assert!(!ends_it(None));
        }
    }

    const AT_REST: [AgentStatus; 2] = [AgentStatus::Done, AgentStatus::Idle];

    #[test]
    fn an_agent_that_waits_for_the_checks_of_its_item_has_not_stopped() {
        let stopped = Some((Status::Review, STOPPED));
        for updated_at in [LONG_AGO, JUST_NOW] {
            let active = item(Status::InProgress, updated_at);
            for agent in AT_REST {
                let with = |checks| decide_with(&active, Some(agent.clone()), checks);
                assert_eq!(with(ItemChecks::Running), None);
                assert_eq!(with(ended(0)), None);
                assert_eq!(with(ended(CHECKS_GRACE_SECS - 1)), None);
                if updated_at == LONG_AGO {
                    assert_eq!(with(ended(CHECKS_GRACE_SECS)), stopped);
                }
            }
        }
    }

    #[test]
    fn checks_excuse_nothing_but_an_agent_at_rest() {
        let active = item(Status::InProgress, LONG_AGO);
        let mut declared = item(Status::Blocked, LONG_AGO);
        declared.blocked_by = Some(BlockedBy::Human);
        for checks in [ItemChecks::Running, ended(5)] {
            assert_eq!(
                decide_with(&active, None, checks),
                Some((Status::Review, EXITED))
            );
            assert_eq!(
                decide_with(&active, Some(AgentStatus::Blocked), checks),
                Some((Status::Blocked, AGENT_BLOCKED))
            );
            assert_eq!(
                decide_with(&active, Some(AgentStatus::Working), checks),
                None
            );
            for agent in AT_REST {
                assert_eq!(decide_with(&declared, Some(agent), checks), None);
            }
        }
    }

    /// The approval was given, and the turn over, before anybody looked.
    #[test]
    fn an_agent_that_waits_for_checks_is_no_longer_waiting_for_approval() {
        let mut blocked = item(Status::Blocked, LONG_AGO);
        blocked.blocked_by = Some(BlockedBy::Agent);
        for agent in AT_REST {
            let with = |checks| decide_with(&blocked, Some(agent.clone()), checks);
            assert_eq!(
                with(ItemChecks::Running),
                Some((Status::InProgress, AGENT_WORKING))
            );
            assert_eq!(with(ended(5)), None);
            let long_ago = ended(CHECKS_GRACE_SECS);
            assert_eq!(with(long_ago), Some((Status::Review, STOPPED)));
        }
    }

    #[test]
    fn only_an_agent_that_has_begun_waits_for_checks() {
        let mut active = item(Status::InProgress, LONG_AGO);
        let waits = |item: &Item, agent: Option<AgentStatus>, checks| {
            waits_for_checks(item, agent.as_ref(), checks)
        };
        for agent in AT_REST {
            assert!(waits(&active, Some(agent.clone()), ItemChecks::Running));
            assert!(!waits(&active, Some(agent.clone()), ItemChecks::None));
            assert!(!waits(&active, Some(agent.clone()), ended(5)));
            let reported = item(Status::Review, LONG_AGO);
            assert!(!waits(&reported, Some(agent), ItemChecks::Running));
        }
        for agent in [Some(AgentStatus::Working), Some(AgentStatus::Blocked), None] {
            assert!(!waits(&active, agent, ItemChecks::Running));
        }
        active.awaiting_agent_work = true;
        for agent in AT_REST {
            assert!(!waits(&active, Some(agent), ItemChecks::Running));
        }
    }

    #[test]
    fn a_stop_behind_checks_is_worth_waiting_for() {
        let active = item(Status::InProgress, LONG_AGO);
        for agent in AT_REST {
            let wait = |item: &Item, checks| wait_with(item, Some(agent.clone()), checks);
            // They could end right now.
            assert_eq!(wait(&active, ItemChecks::Running), Some(CHECKS_GRACE_SECS));
            assert_eq!(wait(&active, ended(5)), Some(CHECKS_GRACE_SECS - 5));
            assert_eq!(wait(&active, ended(CHECKS_GRACE_SECS)), None);
            // Whichever grace ends last.
            let fresh = item(Status::InProgress, JUST_NOW);
            assert_eq!(wait(&fresh, ended(5)), Some(CHECKS_GRACE_SECS - 5));

            let reported = item(Status::Review, LONG_AGO);
            assert_eq!(wait(&reported, ItemChecks::Running), None);
            let mut waiting = item(Status::InProgress, LONG_AGO);
            waiting.awaiting_agent_work = true;
            assert_eq!(wait(&waiting, ItemChecks::Running), None);
        }
        let fresh = item(Status::InProgress, JUST_NOW);
        let idle = Some(AgentStatus::Idle);
        assert_eq!(
            wait_with(&fresh, idle, ended(CHECKS_GRACE_SECS - 1)),
            Some(15)
        );
        // An agent that has exited waits for nothing.
        assert_eq!(wait_with(&fresh, None, ItemChecks::Running), Some(15));
        assert_eq!(wait_with(&active, None, ItemChecks::Running), None);
        let working = Some(AgentStatus::Working);
        assert_eq!(wait_with(&active, working, ItemChecks::Running), None);
    }

    #[test]
    fn a_test_counts_until_it_has_ended_or_takes_too_long() {
        let now: Timestamp = NOW.parse().unwrap();
        let ago = |secs| now - SignedDuration::from_secs(secs);
        let limit = DEFAULT_TEST_LIMIT.as_secs();
        for (started, runs) in [(0, true), (limit - 1, true), (limit, false)] {
            let expected = if runs {
                ItemChecks::Running
            } else {
                ItemChecks::None
            };
            let started = ago(started);
            assert_eq!(
                ItemChecks::of_test(started, None, now, DEFAULT_TEST_LIMIT),
                expected
            );
            // However long it took.
            assert_eq!(
                ItemChecks::of_test(started, Some(ago(0)), now, DEFAULT_TEST_LIMIT),
                ended(0)
            );
        }
    }

    #[test]
    fn a_test_counts_for_the_limit_that_it_is_given() {
        let now: Timestamp = NOW.parse().unwrap();
        let started = now - SignedDuration::from_mins(90);
        let running =
            |mins| ItemChecks::of_test(started, None, now, SignedDuration::from_mins(mins));
        assert_eq!(running(91), ItemChecks::Running);
        assert_eq!(running(90), ItemChecks::None);
        assert_eq!(running(120), ItemChecks::Running);

        let young = now - SignedDuration::from_mins(10);
        let short = SignedDuration::from_mins(5);
        assert_eq!(
            ItemChecks::of_test(young, None, now, short),
            ItemChecks::None
        );
        assert_eq!(
            ItemChecks::of_test(young, None, now, SignedDuration::from_mins(11)),
            ItemChecks::Running
        );
    }

    #[test]
    fn of_several_checks_those_that_go_on_or_ended_last_count() {
        let now = NOW.parse().unwrap();
        let excuse = |checks: &[ItemChecks]| {
            let checks = checks.iter().copied().max().unwrap_or_default();
            checks.excuse_for(now).map(|wait| wait.as_secs())
        };
        let (none, running) = (ItemChecks::None, ItemChecks::Running);
        assert_eq!(excuse(&[]), None);
        assert_eq!(excuse(&[none, ended(CHECKS_GRACE_SECS)]), None);
        assert_eq!(excuse(&[ended(5), none]), Some(CHECKS_GRACE_SECS - 5));
        let last = [ended(50), ended(5), ended(CHECKS_GRACE_SECS)];
        assert_eq!(excuse(&last), Some(CHECKS_GRACE_SECS - 5));
        // They could end right now.
        assert_eq!(excuse(&[running, ended(5)]), Some(CHECKS_GRACE_SECS));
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
