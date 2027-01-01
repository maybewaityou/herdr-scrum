//! Flow health: the sprint timebox, velocity-based forecasts, WIP aging, the
//! time spent in each stage and the impediment log. Everything here is derived from sprints, items and
//! the event log; nothing is stored separately.

use std::collections::HashMap;

use jiff::{SignedDuration, Timestamp, civil::Date};
use serde::Serialize;

use super::{live_connection, saved_progress};
use crate::config::Config;
use crate::domain::{
    BlockedBy, Board, EventKind, GoalOutcome, Item, ItemEvent, Message, Sprint, SprintState,
    Status, WaitsInHistory, Wording,
};
use crate::store::{SprintCloseSummary, Store, StoreError};

// ---------------------------------------------------------------------------
// Ending a sprint
// ---------------------------------------------------------------------------

/// A sprint that was just closed or cancelled.
pub struct EndedSprint {
    pub summary: SprintCloseSummary,
    /// The items that were at other Machines are taken back. This is what has become of the work
    /// that was saved here, by their keys.
    pub saved: Vec<(String, Message)>,
}

/// Close the active sprint. Its unfinished items return to the Product Backlog, also from other
/// Machines.
pub fn close_sprint(
    store: &mut Store,
    board: &Board,
    goal_met: Option<GoalOutcome>,
    goal_note: Option<&str>,
) -> Result<EndedSprint, StoreError> {
    let summary = store.close_sprint_with_goal(board.id, goal_met, goal_note)?;
    Ok(after_the_end(store, summary))
}

/// The same for a sprint whose goal is obsolete.
pub fn cancel_sprint(
    store: &mut Store,
    board: &Board,
    reason: &str,
) -> Result<EndedSprint, StoreError> {
    let summary = store.cancel_sprint(board.id, reason)?;
    Ok(after_the_end(store, summary))
}

fn after_the_end(store: &mut Store, summary: SprintCloseSummary) -> EndedSprint {
    live_connection::wake(store);
    let saved = saved_progress::bring_back(store, &summary.carryover);
    EndedSprint { summary, saved }
}

// ---------------------------------------------------------------------------
// Timebox
// ---------------------------------------------------------------------------

pub enum TimeboxOutcome {
    /// The active sprint ran past its end date.
    Overdue { sprint: String, days: i64 },
    /// `[sprint] auto_close` closed it.
    Closed(Box<SprintCloseSummary>),
}

impl TimeboxOutcome {
    pub fn message(&self) -> String {
        match self {
            TimeboxOutcome::Overdue { sprint, days } => overdue_message(sprint, *days),
            TimeboxOutcome::Closed(summary) => format!(
                "sprint {} passed its timebox and was closed automatically ({} done, {} returned to the backlog)",
                summary.sprint.name, summary.done_count, summary.carryover_count
            ),
        }
    }
}

/// The Facilitator notifies the human of an overdue sprint in the same words.
pub(super) fn overdue_message(sprint: &str, days: i64) -> String {
    format!(
        "sprint {sprint} ended {days} day(s) ago; hold the Sprint Review and close it \
         (`herdr-scrum sprint close`)"
    )
}

/// Check the active sprint's timebox; with `[sprint] auto_close = true` an
/// overdue sprint is closed (its goal outcome stays unrecorded).
pub fn enforce_timebox(
    store: &mut Store,
    board: &Board,
    config: &Config,
    today: Date,
) -> anyhow::Result<Option<TimeboxOutcome>> {
    let Some(sprint) = store.current_sprint(board.id)? else {
        return Ok(None);
    };
    let Some(days) = sprint.days_overdue(today) else {
        return Ok(None);
    };
    if config.sprint.auto_close {
        // What was saved of items at other Machines is in their histories.
        let summary = close_sprint(store, board, None, None)?.summary;
        return Ok(Some(TimeboxOutcome::Closed(Box::new(summary))));
    }
    Ok(Some(TimeboxOutcome::Overdue {
        sprint: sprint.name,
        days,
    }))
}

/// How often a sync in the background repeats that a sprint is overdue.
const OVERDUE_REMINDER_EVERY: SignedDuration = SignedDuration::from_hours(1);

/// Whether a sync that nobody asked for should mention `outcome` now. That an
/// overdue sprint was mentioned is remembered across processes.
pub fn timebox_reminder_due(
    store: &mut Store,
    board: &Board,
    outcome: &TimeboxOutcome,
) -> anyhow::Result<bool> {
    match outcome {
        TimeboxOutcome::Closed(_) => Ok(true),
        TimeboxOutcome::Overdue { sprint, .. } => {
            Ok(store.claim_reminder(board.id, "overdue", sprint, OVERDUE_REMINDER_EVERY)?)
        }
    }
}

// ---------------------------------------------------------------------------
// Forecast
// ---------------------------------------------------------------------------

/// Average velocity of the most recent `last` closed sprints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VelocityForecast {
    pub average_points: u32,
    pub sprints: usize,
    pub min_points: u32,
    pub max_points: u32,
}

/// `sprints` newest first, as `list_sprints` returns them. Cancelled sprints
/// do not count.
pub fn velocity_forecast(sprints: &[Sprint], last: usize) -> Option<VelocityForecast> {
    let recent: Vec<u32> = sprints
        .iter()
        .filter(|sprint| sprint.state == SprintState::Closed)
        .filter_map(|sprint| sprint.velocity_points)
        .take(last)
        .collect();
    if recent.is_empty() {
        return None;
    }
    let total: u32 = recent.iter().sum();
    Some(VelocityForecast {
        average_points: total / recent.len() as u32,
        sprints: recent.len(),
        min_points: *recent.iter().min().unwrap_or(&0),
        max_points: *recent.iter().max().unwrap_or(&0),
    })
}

// ---------------------------------------------------------------------------
// WIP aging
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct AgingItem {
    pub key: String,
    pub title: String,
    pub status: Status,
    pub since: String,
    pub age_hours: i64,
    pub stale: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// When the item entered its current status: the last event that moved it
/// there, else its last update.
fn entered_status(item: &Item, events: &[ItemEvent]) -> String {
    events
        .iter()
        .rev()
        .find(|event| {
            event.to_status == Some(item.status)
                && event.from_status.is_some_and(|from| from != item.status)
        })
        .map(|event| event.at.clone())
        .unwrap_or_else(|| item.updated_at.clone())
}

/// In-flight items (In Progress, Blocked, Review) ordered oldest first;
/// `stale` marks the ones older than `threshold_hours`.
pub fn wip_aging(
    items: &[Item],
    events: &HashMap<i64, Vec<ItemEvent>>,
    now: Timestamp,
    threshold_hours: i64,
) -> Vec<AgingItem> {
    let mut aging: Vec<AgingItem> = items
        .iter()
        .filter(|item| {
            item.archived_at.is_none()
                && matches!(
                    item.status,
                    Status::InProgress | Status::Blocked | Status::Review
                )
        })
        .map(|item| {
            let since = match item.agent_wait() {
                Some(wait) => wait.since.clone(),
                None => entered_status(item, events.get(&item.id).map_or(&[], Vec::as_slice)),
            };
            let age_hours = since
                .parse::<Timestamp>()
                .map(|at| (now.as_second() - at.as_second()) / 3600)
                .unwrap_or(0)
                .max(0);
            AgingItem {
                key: item.key.clone(),
                title: item.title.clone(),
                status: item.column(),
                since,
                age_hours,
                stale: age_hours >= threshold_hours,
                agent: item.agent_name.clone(),
            }
        })
        .collect();
    aging.sort_by(|a, b| {
        b.age_hours
            .cmp(&a.age_hours)
            .then_with(|| a.key.cmp(&b.key))
    });
    aging
}

pub fn format_age(hours: i64) -> String {
    age(hours, Wording::ENGLISH)
}

pub fn age(hours: i64, words: Wording) -> String {
    if hours >= 48 {
        words.say("{}d {}h", &[&(hours / 24), &(hours % 24)])
    } else {
        words.say("{}h", &[&hours])
    }
}

pub fn duration(minutes: i64, words: Wording) -> String {
    match minutes {
        ..60 => words.say("{}m", &[&minutes]),
        60..2880 => words.say("{}h {}m", &[&(minutes / 60), &(minutes % 60)]),
        _ => age(minutes / 60, words),
    }
}

// ---------------------------------------------------------------------------
// Time in each stage
// ---------------------------------------------------------------------------

/// How long the items of a sprint were in one status altogether.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StageTime {
    pub status: Status,
    /// Items that were in the status at all.
    pub items: usize,
    pub minutes: i64,
    /// The item that was in it for longest, and for how long.
    pub longest: Option<(String, i64)>,
}

/// The time `items` spent in each stage between `from` and `until`. A stage
/// without any item is included, with nothing in it. An item whose agent is Waiting
/// for Approval in Review has not left that stage.
pub fn stage_times<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    events: &HashMap<i64, Vec<ItemEvent>>,
    from: Timestamp,
    until: Timestamp,
) -> Vec<StageTime> {
    let mut stages: Vec<(StageTime, i64)> = [
        Status::Ready,
        Status::InProgress,
        Status::Blocked,
        Status::Review,
    ]
    .into_iter()
    .map(|status| {
        let stage = StageTime {
            status,
            items: 0,
            minutes: 0,
            longest: None,
        };
        (stage, 0)
    })
    .collect();

    for item in items {
        let visits: Vec<(Timestamp, Status)> = events
            .get(&item.id)
            .into_iter()
            .flatten()
            .filter_map(|event| Some((event.at.parse().ok()?, event.to_status?)))
            .collect();
        let mut seconds: HashMap<Status, i64> = HashMap::new();
        for (index, (entered, status)) in visits.iter().enumerate() {
            let left = visits.get(index + 1).map_or(until, |(at, _)| *at);
            let spent = left.min(until).as_second() - (*entered).max(from).as_second();
            if spent > 0 {
                *seconds.entry(*status).or_default() += spent;
            }
        }
        for (stage, total) in &mut stages {
            let Some(spent) = seconds.get(&stage.status) else {
                continue;
            };
            stage.items += 1;
            *total += spent;
            let minutes = spent / 60;
            if stage
                .longest
                .as_ref()
                .is_none_or(|(_, longest)| minutes > *longest)
            {
                stage.longest = Some((item.key.clone(), minutes));
            }
        }
    }
    stages
        .into_iter()
        .map(|(stage, seconds)| StageTime {
            minutes: seconds / 60,
            ..stage
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Impediments
// ---------------------------------------------------------------------------

/// One stretch of time an item spent in the Blocked column.
#[derive(Debug, Clone, Serialize)]
pub struct Impediment {
    pub key: String,
    pub title: String,
    pub reason: Option<String>,
    /// `human` or `agent`.
    pub raised_by: &'static str,
    pub from: String,
    /// `None` while still blocked.
    pub to: Option<String>,
    pub hours: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    /// Facilitator Escalations raised while it lasted.
    pub escalations: u32,
}

/// Blocked periods from the event log, overlapping `[since, until]` when
/// given, newest first.
pub fn impediments(
    items: &[Item],
    events: &HashMap<i64, Vec<ItemEvent>>,
    now: Timestamp,
    since: Option<&str>,
    until: Option<&str>,
) -> Vec<Impediment> {
    let mut found = Vec::new();
    for item in items {
        let Some(item_events) = events.get(&item.id) else {
            continue;
        };
        let mut open: Option<&ItemEvent> = None;
        let mut escalations = 0;
        let mut waits = WaitsInHistory::default();
        for event in item_events {
            let waited = waits.any();
            waits.follow(event);
            let is_blocked = event.to_status == Some(Status::Blocked);
            // The human can block an item while an agent waits in Review. That is about
            // something else.
            if is_blocked
                && waited
                && let Some(start) = open.take()
            {
                found.push(period(item, start, Some(event), now, escalations));
            }
            let enters =
                is_blocked && event.from_status != Some(Status::Blocked) || !waited && waits.any();
            let leaves = event.from_status == Some(Status::Blocked)
                && event.to_status.is_some_and(|to| to != Status::Blocked)
                || waited && !waits.any();
            if enters {
                open = Some(event);
                escalations = 0;
            } else if leaves && let Some(start) = open.take() {
                found.push(period(item, start, Some(event), now, escalations));
            } else if open.is_some() && event.is(EventKind::Escalated) {
                escalations += 1;
            }
        }
        if let Some(start) = open {
            found.push(period(item, start, None, now, escalations));
        }
    }
    found.retain(|impediment| {
        let ends = impediment.to.as_deref().unwrap_or("9999");
        since.is_none_or(|since| ends >= since)
            && until.is_none_or(|until| impediment.from.as_str() <= until)
    });
    found.sort_by(|a, b| b.from.cmp(&a.from));
    found
}

fn period(
    item: &Item,
    start: &ItemEvent,
    end: Option<&ItemEvent>,
    now: Timestamp,
    escalations: u32,
) -> Impediment {
    let raised_by = match start.event_kind() {
        Some(EventKind::AgentSync | EventKind::AgentWaiting) => BlockedBy::Agent.as_str(),
        _ => BlockedBy::Human.as_str(),
    };
    let end_at = end
        .and_then(|event| event.at.parse::<Timestamp>().ok())
        .unwrap_or(now);
    let hours = start
        .at
        .parse::<Timestamp>()
        .map(|at| (end_at.as_second() - at.as_second()) / 3600)
        .unwrap_or(0)
        .max(0);
    Impediment {
        key: item.key.clone(),
        title: item.title.clone(),
        reason: start.note.clone().filter(|note| !note.trim().is_empty()),
        raised_by,
        from: start.at.clone(),
        to: end.map(|event| event.at.clone()),
        hours,
        resolution: end.and_then(resolution),
        escalations,
    }
}

/// How a block ended, in words: the unblock note, or what took the item out
/// of Blocked when it was not an explicit unblock.
fn resolution(event: &ItemEvent) -> Option<String> {
    match event.event_kind() {
        Some(EventKind::SprintClosed) => Some(format!(
            "returned to the backlog when sprint {} closed",
            event.note.as_deref().unwrap_or("?")
        )),
        Some(EventKind::SprintCancelled) => Some(format!(
            "returned to the backlog when sprint {} was cancelled",
            event.note.as_deref().unwrap_or("?")
        )),
        Some(EventKind::AgentSync) if event.note.is_none() => {
            Some("the agent resumed work".to_string())
        }
        _ => event
            .note
            .clone()
            .filter(|note| !note.trim().is_empty())
            .or_else(|| event.to_status.map(|to| format!("moved to {}", to.label()))),
    }
}

/// Why an item was blocked. If its agent waited for an approval, the sync wrote that.
pub fn block_reason(reason: &str, words: Wording) -> String {
    let kinds = [EventKind::AgentSync, EventKind::AgentWaiting];
    match kinds.into_iter().find_map(|kind| kind.read_note(reason)) {
        Some(note) => words.message(&note),
        None => reason.to_string(),
    }
}

/// ` · escalated 2×`, or nothing when never escalated.
pub fn escalation_suffix(escalations: u32, words: Wording) -> String {
    if escalations == 0 {
        String::new()
    } else {
        words.say(" · escalated {}×", &[&escalations])
    }
}

pub fn render_impediments_markdown(title: &str, impediments: &[Impediment]) -> String {
    let mut out = format!("# Impediments · {title}\n\n");
    if impediments.is_empty() {
        out.push_str("_No blocked periods recorded._\n");
        return out;
    }
    let open = impediments.iter().filter(|item| item.to.is_none()).count();
    let total_hours: i64 = impediments.iter().map(|item| item.hours).sum();
    let escalated = impediments
        .iter()
        .filter(|item| item.escalations > 0)
        .count();
    out.push_str(&format!(
        "{} blocked period(s), {} still open, {} blocked in total, {} escalated.\n\n",
        impediments.len(),
        open,
        format_age(total_hours),
        escalated
    ));
    out.push_str("| Item | Raised by | From | Duration | Reason | Resolution |\n");
    out.push_str("|---|---|---|---:|---|---|\n");
    for item in impediments {
        out.push_str(&format!(
            "| {} {} | {} | {} | {}{}{} | {} | {} |\n",
            item.key,
            item.title,
            item.raised_by,
            item.from.get(..10).unwrap_or(&item.from),
            format_age(item.hours),
            if item.to.is_none() { " (open)" } else { "" },
            escalation_suffix(item.escalations, Wording::ENGLISH),
            item.reason.as_deref().unwrap_or("-"),
            item.resolution.as_deref().unwrap_or("-"),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::AgentRole;

    fn event(
        id: i64,
        at: &str,
        kind: &str,
        from: Option<Status>,
        to: Option<Status>,
        note: Option<&str>,
    ) -> ItemEvent {
        ItemEvent {
            id,
            item_id: 1,
            at: at.to_string(),
            kind: kind.to_string(),
            from_status: from,
            to_status: to,
            note: note.map(str::to_string),
            edit: None,
            rework: None,
        }
    }

    fn item(status: Status) -> Item {
        serde_json::from_value(serde_json::json!({
            "id": 1, "board_id": 1, "key": "S-1", "kind": "task", "title": "work",
            "description": null, "acceptance": null, "status": status,
            "priority": 3, "points": 3, "sprint_id": null, "workspace_id": null,
            "pane_id": null, "tab_id": null, "agent_name": null, "blocked_by": null,
            "labels": [], "external_ref": null, "created_at": "2026-12-01T00:00:00Z",
            "updated_at": "2026-12-01T00:00:00Z", "completed_at": null
        }))
        .expect("item")
    }

    #[test]
    fn impediments_pair_block_and_unblock_events() {
        let events = HashMap::from([(
            1,
            vec![
                event(
                    1,
                    "2026-12-01T00:00:00Z",
                    "moved",
                    Some(Status::Ready),
                    Some(Status::InProgress),
                    None,
                ),
                event(
                    2,
                    "2026-12-02T00:00:00Z",
                    "blocked",
                    Some(Status::InProgress),
                    Some(Status::Blocked),
                    Some("waiting on API key"),
                ),
                event(
                    3,
                    "2026-12-03T12:00:00Z",
                    "unblocked",
                    Some(Status::Blocked),
                    Some(Status::InProgress),
                    Some("key arrived"),
                ),
                event(
                    4,
                    "2026-12-04T00:00:00Z",
                    "agent_sync",
                    Some(Status::InProgress),
                    Some(Status::Blocked),
                    Some("agent asked a question"),
                ),
            ],
        )]);
        let now: Timestamp = "2026-12-05T00:00:00Z".parse().unwrap();
        let found = impediments(&[item(Status::Blocked)], &events, now, None, None);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].raised_by, "agent");
        assert!(found[0].to.is_none());
        assert_eq!(found[0].hours, 24);
        assert_eq!(found[1].reason.as_deref(), Some("waiting on API key"));
        assert_eq!(found[1].resolution.as_deref(), Some("key arrived"));
        assert_eq!(found[1].hours, 36);

        let windowed = impediments(
            &[item(Status::Blocked)],
            &events,
            now,
            Some("2026-12-03T13:00:00Z"),
            None,
        );
        assert_eq!(windowed.len(), 1);
        let markdown = render_impediments_markdown("s1", &found);
        assert!(markdown.contains("1 still open"), "{markdown}");
    }

    /// The status of the item does not change, so only the other events tell.
    #[test]
    fn impediments_have_the_waits_of_agents_in_review() {
        let waits = |id, at: &str, role: AgentRole, waits: bool| {
            let (kind, template) = match waits {
                true => ("agent_waiting", role.waiting()),
                false => ("agent_wait_over", role.wait_over()),
            };
            let note = Message::new(template, ["scrum-s-1".to_string()]).to_string();
            event(id, at, kind, None, None, Some(&note))
        };
        let (reviewer, developer) = (AgentRole::Reviewer, AgentRole::Developer);
        let events = HashMap::from([(
            1,
            vec![
                waits(1, "2026-12-01T00:00:00Z", reviewer, true),
                waits(2, "2026-12-01T06:00:00Z", developer, true),
                // Both have to have an answer.
                waits(3, "2026-12-01T12:00:00Z", reviewer, false),
                waits(4, "2026-12-02T00:00:00Z", developer, false),
                waits(5, "2026-12-03T00:00:00Z", reviewer, true),
                // It has answered with this.
                event(
                    6,
                    "2026-12-03T02:00:00Z",
                    "review_approved",
                    None,
                    None,
                    None,
                ),
                waits(7, "2026-12-04T00:00:00Z", developer, true),
                event(
                    8,
                    "2026-12-04T01:00:00Z",
                    "blocked",
                    Some(Status::Review),
                    Some(Status::Blocked),
                    Some("no key"),
                ),
            ],
        )]);
        let now: Timestamp = "2026-12-04T06:00:00Z".parse().unwrap();
        let found = impediments(&[item(Status::Blocked)], &events, now, None, None);
        let mut found: Vec<_> = found
            .iter()
            .map(|it| (&*it.from, it.hours, it.raised_by, it.to.is_some()))
            .collect();
        found.sort();
        assert_eq!(
            found,
            [
                ("2026-12-01T00:00:00Z", 24, "agent", true),
                ("2026-12-03T00:00:00Z", 2, "agent", true),
                ("2026-12-04T00:00:00Z", 1, "agent", true),
                ("2026-12-04T01:00:00Z", 5, "human", false),
            ]
        );
    }

    #[test]
    fn impediments_count_the_escalations_raised_while_they_lasted() {
        let events = HashMap::from([(
            1,
            vec![
                event(
                    1,
                    "2026-12-01T00:00:00Z",
                    "escalated",
                    None,
                    None,
                    Some("impediment for 4h"),
                ),
                event(
                    2,
                    "2026-12-02T00:00:00Z",
                    "blocked",
                    Some(Status::InProgress),
                    Some(Status::Blocked),
                    None,
                ),
                event(3, "2026-12-02T04:00:00Z", "escalated", None, None, None),
                event(4, "2026-12-03T04:00:00Z", "escalated", None, None, None),
            ],
        )]);
        let now: Timestamp = "2026-12-03T05:00:00Z".parse().unwrap();
        let found = impediments(&[item(Status::Blocked)], &events, now, None, None);
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].escalations, 2,
            "the stray escalation before the block is not counted"
        );
        let markdown = render_impediments_markdown("s1", &found);
        assert!(markdown.contains("escalated 2×"), "{markdown}");
    }

    #[test]
    fn stage_times_add_up_the_visits_within_the_sprint() {
        let visit = |id, at: &str, from, to| event(id, at, "moved", Some(from), Some(to), None);
        let first = vec![
            visit(1, "2026-12-01T00:00:00Z", Status::Backlog, Status::Ready),
            // Not a change of status, so it does not end the visit.
            event(2, "2026-12-01T20:00:00Z", "edited", None, None, None),
            visit(3, "2026-12-02T01:00:00Z", Status::Ready, Status::InProgress),
            visit(
                4,
                "2026-12-02T01:30:00Z",
                Status::InProgress,
                Status::Review,
            ),
            visit(
                5,
                "2026-12-02T02:00:00Z",
                Status::Review,
                Status::InProgress,
            ),
            visit(
                6,
                "2026-12-02T02:15:00Z",
                Status::InProgress,
                Status::Review,
            ),
        ];
        let second = vec![visit(
            7,
            "2026-12-02T23:00:00Z",
            Status::Ready,
            Status::InProgress,
        )];
        let mut other = item(Status::InProgress);
        other.id = 2;
        other.key = "S-2".to_string();
        let items = [item(Status::Review), other];
        let events = HashMap::from([(1, first), (2, second)]);

        let stages = stage_times(
            &items,
            &events,
            "2026-12-02T00:00:00Z".parse().unwrap(),
            "2026-12-03T00:00:00Z".parse().unwrap(),
        );

        let stage = |status, items, minutes, longest: Option<(&str, i64)>| StageTime {
            status,
            items,
            minutes,
            longest: longest.map(|(key, minutes)| (key.to_string(), minutes)),
        };
        assert_eq!(
            stages,
            [
                stage(Status::Ready, 1, 60, Some(("S-1", 60))),
                stage(Status::InProgress, 2, 45 + 60, Some(("S-2", 60))),
                stage(Status::Blocked, 0, 0, None),
                stage(
                    Status::Review,
                    1,
                    30 + 21 * 60 + 45,
                    Some(("S-1", 30 + 21 * 60 + 45))
                ),
            ]
        );
        let format_minutes = |minutes| duration(minutes, Wording::ENGLISH);
        assert_eq!(format_minutes(59), "59m");
        assert_eq!(format_minutes(60), "1h 0m");
        assert_eq!(format_minutes(50 * 60 + 5), "2d 2h");
    }

    #[test]
    fn aging_uses_the_last_entry_into_the_status() {
        let events = HashMap::from([(
            1,
            vec![event(
                1,
                "2026-12-01T00:00:00Z",
                "moved",
                Some(Status::Ready),
                Some(Status::InProgress),
                None,
            )],
        )]);
        let now: Timestamp = "2026-12-04T06:00:00Z".parse().unwrap();
        let aging = wip_aging(&[item(Status::InProgress)], &events, now, 48);
        assert_eq!(aging[0].age_hours, 78);
        assert!(aging[0].stale);
        assert_eq!(format_age(aging[0].age_hours), "3d 6h");
        assert!(wip_aging(&[item(Status::Done)], &events, now, 48).is_empty());
    }

    #[test]
    fn forecast_averages_recent_closed_sprints() {
        let sprint = |state, velocity| Sprint {
            id: 1,
            board_id: 1,
            name: "s".to_string(),
            goal: None,
            starts_on: "2026-12-01".to_string(),
            ends_on: "2026-12-14".to_string(),
            state,
            velocity_points: velocity,
            created_at: String::new(),
            closed_at: None,
            requirements_path: None,
            capacity_points: None,
            committed_points: None,
            goal_met: None,
            goal_note: None,
            goal_progress: None,
            cancel_reason: None,
            scope_added_points: None,
            scope_removed_points: None,
            review_held_at: None,
            retro_held_at: None,
        };
        let sprints = vec![
            sprint(SprintState::Active, None),
            sprint(SprintState::Closed, Some(10)),
            sprint(SprintState::Cancelled, Some(1)),
            sprint(SprintState::Closed, Some(14)),
            sprint(SprintState::Closed, Some(30)),
        ];
        let forecast = velocity_forecast(&sprints, 2).unwrap();
        assert_eq!(forecast.average_points, 12);
        assert_eq!((forecast.min_points, forecast.max_points), (10, 14));
        assert!(velocity_forecast(&sprints[..1], 3).is_none());

        let mut active = sprint(SprintState::Active, None);
        active.ends_on = "2026-12-10".to_string();
        assert_eq!(active.days_overdue("2026-12-12".parse().unwrap()), Some(2));
        assert_eq!(active.days_overdue("2026-12-10".parse().unwrap()), None);
    }
}
