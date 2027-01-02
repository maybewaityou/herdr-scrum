//! Flow health: the sprint timebox, velocity-based forecasts, WIP aging, the
//! time spent in each stage and the impediment log. Everything here is derived from sprints, items and
//! the event log; nothing is stored separately.

use std::collections::{BTreeMap, HashMap};

use jiff::{SignedDuration, Timestamp, civil::Date};
use serde::Serialize;

use super::{live_connection, saved_progress};
use crate::config::Config;
use crate::domain::{
    BlockedBy, Board, EventKind, FinalizeState, GoalOutcome, Item, ItemEvent, Message, Sprint,
    SprintState, Status, WaitsInHistory, Wording,
};
use crate::store::{CycleTime, ItemFilter, SprintCloseSummary, SprintFilter, Store, StoreError};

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
    if config.settings_unreadable {
        return Ok(None);
    }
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

/// The time `items` spent in each stage between `from` and `until`, in seconds. A stage
/// without any item is included, with nothing in it. An item whose agent is Waiting
/// for Approval in Review has not left that stage.
fn stage_spent<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    events: &HashMap<i64, Vec<ItemEvent>>,
    from: Timestamp,
    until: Timestamp,
) -> Vec<(StageTime, i64)> {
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
}

/// The time `items` spent in each stage between `from` and `until`, in whole minutes.
/// A stage without any item is included, with nothing in it. An item whose agent is
/// Waiting for Approval in Review has not left that stage.
pub fn stage_times<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    events: &HashMap<i64, Vec<ItemEvent>>,
    from: Timestamp,
    until: Timestamp,
) -> Vec<StageTime> {
    stage_spent(items, events, from, until)
        .into_iter()
        .map(|(stage, seconds)| StageTime {
            minutes: seconds / 60,
            ..stage
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Flow: the stages of the completed items
// ---------------------------------------------------------------------------

/// One completed item of a sprint, with how long each stage took.
///
/// The stages follow each other: development runs from the first In Progress to the first
/// Completion Report, review and rework from there to the last approval, and merge and queue
/// from that approval to Done. A stage the item did not go through is `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FlowItem {
    pub key: String,
    pub development_minutes: Option<i64>,
    pub review_minutes: Option<i64>,
    pub merge_minutes: Option<i64>,
    pub total_minutes: Option<i64>,
    pub reworks: usize,
    pub machine: Option<String>,
    pub machine_alias: Option<String>,
    pub points: Option<u32>,
}

/// Median, average and longest of one stage, over the items that had it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct FlowStageStats {
    pub count: usize,
    pub median_minutes: Option<i64>,
    pub average_minutes: Option<i64>,
    pub longest_minutes: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub longest_key: Option<String>,
}

/// The summary of the completed items, and of those of one Machine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct FlowSummary {
    pub completed: usize,
    pub development: FlowStageStats,
    pub review: FlowStageStats,
    pub merge: FlowStageStats,
    pub total: FlowStageStats,
}

/// One Machine's completed items, with the same summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FlowMachine {
    pub machine: Option<String>,
    pub machine_alias: Option<String>,
    #[serde(flatten)]
    pub summary: FlowSummary,
}

/// How many merges the board can do, measured when another item was waiting to merge.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct MergeCapacity {
    /// Completed items of the sprint that went through the merge step.
    pub merges: usize,
    /// Consecutive merges measured while the later one waited to merge.
    pub gaps: usize,
    pub average_gap_minutes: Option<f64>,
    pub merges_per_hour: Option<f64>,
    /// Average items In Progress while those gaps lasted.
    pub average_in_progress: Option<f64>,
}

/// The flow report of a sprint.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FlowReport {
    pub items: Vec<FlowItem>,
    pub summary: FlowSummary,
    pub machines: Vec<FlowMachine>,
    pub merge_capacity: MergeCapacity,
}

/// Where an event stands in the history, also when two happened in the same second.
type EventKey = (Timestamp, i64);

struct FlowEntry {
    item: FlowItem,
    finished: Option<Timestamp>,
    done_key: Option<EventKey>,
    /// When the item waited in the Merge Queue: from `finalize_queued` to its end.
    waits: Vec<(EventKey, Option<EventKey>)>,
    merge_step: bool,
}

fn event_time(event: &ItemEvent) -> Option<Timestamp> {
    event.at.parse().ok()
}

fn event_key(event: &ItemEvent) -> Option<EventKey> {
    Some((event_time(event)?, event.id))
}

fn minutes_between(from: Timestamp, to: Timestamp) -> i64 {
    (to - from).as_mins().max(0)
}

/// The stretches in which the item waited in the Merge Queue.
fn merge_waits(history: &[ItemEvent]) -> Vec<(EventKey, Option<EventKey>)> {
    let mut waits = Vec::new();
    let mut start: Option<EventKey> = None;
    for event in history {
        if event.is(EventKind::FinalizeQueued) {
            start = event_key(event);
            continue;
        }
        let Some(waiting) = start else {
            continue;
        };
        let ends = matches!(
            event.event_kind(),
            Some(
                EventKind::FinalizeRequested
                    | EventKind::FinalizeCancelled
                    | EventKind::FinalizeFailed
                    | EventKind::Finalized
            )
        ) || event.to_status.is_some_and(|to| to != Status::Review)
            || event.is(EventKind::Archived);
        if ends && let Some(end) = event_key(event) {
            waits.push((waiting, Some(end)));
            start = None;
        }
    }
    if let Some(waiting) = start {
        waits.push((waiting, None));
    }
    waits
}

fn waiting_at(waits: &[(EventKey, Option<EventKey>)], at: EventKey) -> bool {
    waits
        .iter()
        .any(|(start, end)| *start < at && end.is_none_or(|end| at < end))
}

fn stage_stats<'a>(items: impl IntoIterator<Item = (Option<i64>, &'a str)>) -> FlowStageStats {
    let pairs: Vec<(i64, &str)> = items
        .into_iter()
        .filter_map(|(m, k)| Some((m?, k)))
        .collect();
    let values: Vec<i64> = pairs.iter().map(|(minutes, _)| *minutes).collect();
    let mut sorted = values.clone();
    sorted.sort_unstable();
    let median_minutes = match sorted.len() {
        0 => None,
        len if len % 2 == 1 => Some(sorted[len / 2]),
        len => Some((sorted[len / 2 - 1] + sorted[len / 2]) / 2),
    };
    let average_minutes =
        (!values.is_empty()).then(|| values.iter().sum::<i64>() / values.len() as i64);
    let longest = pairs
        .iter()
        .fold(None::<(&str, i64)>, |best, (minutes, key)| match best {
            Some((_, max)) if *minutes <= max => best,
            _ => Some((*key, *minutes)),
        });
    FlowStageStats {
        count: values.len(),
        median_minutes,
        average_minutes,
        longest_minutes: longest.map(|(_, minutes)| minutes),
        longest_key: longest.map(|(key, _)| key.to_string()),
    }
}

fn flow_summary(items: &[FlowItem]) -> FlowSummary {
    FlowSummary {
        completed: items.len(),
        development: stage_stats(
            items
                .iter()
                .map(|item| (item.development_minutes, item.key.as_str())),
        ),
        review: stage_stats(
            items
                .iter()
                .map(|item| (item.review_minutes, item.key.as_str())),
        ),
        merge: stage_stats(
            items
                .iter()
                .map(|item| (item.merge_minutes, item.key.as_str())),
        ),
        total: stage_stats(
            items
                .iter()
                .map(|item| (item.total_minutes, item.key.as_str())),
        ),
    }
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// The stages of the completed items of `sprint`, the summary, the rows by Machine and how
/// much the merges can take while another item waits.
pub fn build_flow_report(
    store: &Store,
    board: &Board,
    sprint: &Sprint,
    aliases: &BTreeMap<String, String>,
) -> Result<FlowReport, StoreError> {
    let items = store.list_items_for_sprint(board.id, sprint.id, true)?;
    let events = store.events_for_board(board.id)?;
    let cycles = store.cycle_times(board.id)?;
    let all_items = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: true,
        },
    )?;
    let mut merged_rounds = HashMap::new();
    for item in items.iter().filter(|item| item.status == Status::Done) {
        let rounds = store.finalizes_for_item(item.id)?;
        if let Some(round) = rounds
            .iter()
            .rev()
            .find(|round| round.state == FinalizeState::Completed)
        {
            let merged = round.merge_commit.is_some()
                || (round.head_ref.is_some() && round.base_ref.is_some());
            merged_rounds.insert(item.id, merged);
        }
    }
    Ok(flow_report_of(
        &items,
        &events,
        &cycles,
        &all_items,
        aliases,
        &merged_rounds,
    ))
}

fn flow_report_of(
    items: &[Item],
    events: &HashMap<i64, Vec<ItemEvent>>,
    cycles: &HashMap<i64, CycleTime>,
    all_items: &[Item],
    aliases: &BTreeMap<String, String>,
    merged_rounds: &HashMap<i64, bool>,
) -> FlowReport {
    let mut entries = Vec::new();
    for item in items.iter().filter(|item| item.status == Status::Done) {
        let history = events.get(&item.id).map_or(&[][..], Vec::as_slice);
        let cycle = cycles.get(&item.id);
        let start_idx = history
            .iter()
            .position(|event| event.to_status == Some(Status::InProgress));
        let report_idx = start_idx.and_then(|start| {
            history[start..]
                .iter()
                .position(|event| event.is(EventKind::CompletionReported))
                .map(|offset| start + offset)
        });
        let last_approval = history
            .iter()
            .rposition(|event| event.is(EventKind::ReviewApproved));
        let finished = cycle
            .map(|cycle| cycle.finished_at)
            .or_else(|| item.completed_at.as_deref().and_then(|at| at.parse().ok()))
            .or_else(|| {
                history.iter().rev().find_map(|event| {
                    (event.to_status == Some(Status::Done))
                        .then(|| event_time(event))
                        .flatten()
                })
            });
        let start_at = start_idx.and_then(|index| event_time(&history[index]));
        let report_at = report_idx.and_then(|index| event_time(&history[index]));
        let development_minutes = match (start_at, report_at) {
            (Some(from), Some(to)) => Some(minutes_between(from, to)),
            _ => None,
        };
        // An approval closes the review of the work that was reported before it; an older
        // one, from before the first report, belongs to work that was returned already.
        let approval_at = last_approval
            .filter(|approval| report_idx.is_none_or(|report| *approval > report))
            .and_then(|index| event_time(&history[index]));
        let review_minutes = match (report_at, approval_at) {
            (Some(from), Some(to)) => Some(minutes_between(from, to)),
            _ => None,
        };
        let merged = merged_in_history(item, history, merged_rounds);
        let last_request = history.iter().rev().find_map(|event| {
            matches!(
                event.event_kind(),
                Some(EventKind::FinalizeQueued | EventKind::FinalizeRequested)
            )
            .then(|| event_time(event))
            .flatten()
        });
        let merge_minutes = match (merged, approval_at.or(last_request), finished) {
            (true, Some(from), Some(to)) => Some(minutes_between(from, to)),
            _ => None,
        };
        let total_minutes = cycle.map(CycleTime::minutes);
        let reworks = history
            .iter()
            .filter(|event| {
                matches!(
                    event.event_kind(),
                    Some(EventKind::ReworkRequested | EventKind::AutoReworkRequested)
                )
            })
            .count();
        let machine = item.machine.clone();
        let machine_alias = machine.as_ref().and_then(|name| aliases.get(name)).cloned();
        let done_key = history
            .iter()
            .rev()
            .find_map(|event| {
                (event.to_status == Some(Status::Done))
                    .then(|| event_key(event))
                    .flatten()
            })
            .or_else(|| finished.map(|at| (at, i64::MAX)));
        entries.push(FlowEntry {
            item: FlowItem {
                key: item.key.clone(),
                development_minutes,
                review_minutes,
                merge_minutes,
                total_minutes,
                reworks,
                machine,
                machine_alias,
                points: item.points,
            },
            finished,
            done_key,
            waits: merge_waits(history),
            merge_step: merged,
        });
    }
    entries.sort_by(|a, b| {
        b.finished
            .cmp(&a.finished)
            .then_with(|| a.item.key.cmp(&b.item.key))
    });

    let flow_items: Vec<FlowItem> = entries.iter().map(|entry| entry.item.clone()).collect();
    let summary = flow_summary(&flow_items);

    let mut grouped: BTreeMap<(bool, String, Option<String>), Vec<FlowItem>> = BTreeMap::new();
    for item in &flow_items {
        let shown = item
            .machine_alias
            .clone()
            .or_else(|| item.machine.clone())
            .unwrap_or_else(|| "-".to_string());
        grouped
            .entry((item.machine.is_none(), shown, item.machine.clone()))
            .or_default()
            .push(item.clone());
    }
    let machines = grouped
        .into_values()
        .map(|group| {
            let first = group.first();
            FlowMachine {
                machine: first.and_then(|item| item.machine.clone()),
                machine_alias: first.and_then(|item| item.machine_alias.clone()),
                summary: flow_summary(&group),
            }
        })
        .collect();

    let mut merges: Vec<&FlowEntry> = entries
        .iter()
        .filter(|entry| entry.merge_step)
        .filter(|entry| entry.done_key.is_some())
        .collect();
    merges.sort_by_key(|entry| entry.done_key);
    let total_merges = entries.iter().filter(|entry| entry.merge_step).count();
    let mut gaps = 0usize;
    let mut gap_seconds = 0i64;
    let mut windows: Vec<(Timestamp, Timestamp)> = Vec::new();
    for pair in merges.windows(2) {
        let (previous, next) = (&pair[0], &pair[1]);
        let previous_key = previous.done_key.expect("a merge has a completion");
        if !waiting_at(&next.waits, previous_key) {
            continue;
        }
        let next_key = next.done_key.expect("a merge has a completion");
        let seconds = (next_key.0 - previous_key.0).as_secs().max(0);
        gaps += 1;
        gap_seconds += seconds;
        if seconds > 0 {
            windows.push((previous_key.0, next_key.0));
        }
    }
    let average_gap_minutes = (gaps > 0).then(|| round2(gap_seconds as f64 / gaps as f64 / 60.0));
    let merges_per_hour =
        (gaps > 0 && gap_seconds > 0).then(|| round2(gaps as f64 * 3600.0 / gap_seconds as f64));
    let mut in_progress_seconds = 0i64;
    let mut window_seconds = 0i64;
    for (from, until) in &windows {
        let seconds = (*until - *from).as_secs().max(0);
        if seconds == 0 {
            continue;
        }
        let stages = stage_spent(all_items.iter(), events, *from, *until);
        if let Some((_, spent)) = stages
            .iter()
            .find(|(stage, _)| stage.status == Status::InProgress)
        {
            in_progress_seconds += spent;
        }
        window_seconds += seconds;
    }
    let average_in_progress =
        (window_seconds > 0).then(|| round2(in_progress_seconds as f64 / window_seconds as f64));

    FlowReport {
        items: flow_items,
        summary,
        machines,
        merge_capacity: MergeCapacity {
            merges: total_merges,
            gaps,
            average_gap_minutes,
            merges_per_hour,
            average_in_progress,
        },
    }
}

/// Whether the item's work actually reached its Base Branch.
///
/// Only a `finalized` event that moved the item to Done can end a merge, and not a
/// `finalize_queued` that was cancelled before, nor a `moved` to Done after one. A Finalizer
/// also runs without a branch, in shared and per-item mode, to clean up: it writes `finalized`
/// but merges nothing. Its round, or the item, then has no branch.
fn merged_in_history(
    item: &Item,
    history: &[ItemEvent],
    merged_rounds: &HashMap<i64, bool>,
) -> bool {
    let finalized = history
        .iter()
        .rev()
        .find(|event| event.to_status == Some(Status::Done))
        .is_some_and(|event| event.is(EventKind::Finalized));
    if !finalized {
        return false;
    }
    if let Some(merged) = merged_rounds.get(&item.id) {
        return *merged;
    }
    item.base_branch.is_some()
        || item.branch.is_some()
        || history
            .iter()
            .any(|event| event.is(EventKind::FinalizeQueued))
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

    #[test]
    fn a_sprint_is_not_closed_automatically_without_readable_settings() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        store
            .backdate_sprint(sprint.id, "2026-01-01", "2026-01-07")
            .unwrap();
        let today: Date = "2026-01-10".parse().unwrap();
        let mut config = Config::default();
        config.sprint.auto_close = true;
        config.settings_unreadable = true;
        let outcome = enforce_timebox(&mut store, &board, &config, today).unwrap();
        assert!(outcome.is_none());
        assert!(store.current_sprint(board.id).unwrap().is_some());
    }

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
            extra_changes: None,
            from_machine: None,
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
    use crate::store::CycleTime;

    fn titled_item(
        id: i64,
        key: &str,
        status: Status,
        machine: Option<&str>,
        points: Option<u32>,
    ) -> Item {
        serde_json::from_value(serde_json::json!({
            "id": id, "board_id": 1, "key": key, "kind": "task", "title": "work",
            "description": null, "acceptance": null, "status": status,
            "priority": 3, "points": points, "sprint_id": 1, "workspace_id": null,
            "pane_id": null, "tab_id": null, "agent_name": null, "blocked_by": null,
            "labels": [], "external_ref": null, "created_at": "2026-12-01T08:00:00Z",
            "updated_at": "2026-12-01T08:00:00Z", "completed_at": null,
            "machine": machine
        }))
        .expect("item")
    }

    fn branched(mut item: Item) -> Item {
        item.base_branch = Some("main".to_string());
        item
    }

    fn cycle(start: &str, finish: &str) -> CycleTime {
        CycleTime {
            started_at: start.parse().expect("start"),
            finished_at: finish.parse().expect("finish"),
        }
    }

    #[test]
    fn flow_report_counts_stages_reworks_and_machines() {
        let items = vec![
            branched(titled_item(1, "S-1", Status::Done, Some("mini"), Some(3))),
            branched(titled_item(2, "S-2", Status::Done, Some("air"), Some(2))),
            titled_item(3, "S-3", Status::Done, None, Some(1)),
            titled_item(4, "S-4", Status::Cancelled, Some("mini"), Some(5)),
        ];
        let events = HashMap::from([
            (
                1,
                vec![
                    event(
                        1,
                        "2026-12-01T09:00:00Z",
                        "moved",
                        Some(Status::Ready),
                        Some(Status::InProgress),
                        None,
                    ),
                    event(
                        2,
                        "2026-12-01T11:00:00Z",
                        "completion_reported",
                        None,
                        None,
                        Some("first"),
                    ),
                    // Waiting for approval in Review stays Review (ADR 0006).
                    event(
                        3,
                        "2026-12-01T11:05:00Z",
                        "agent_waiting",
                        None,
                        None,
                        Some("the Reviewer r is Waiting for Approval"),
                    ),
                    event(
                        4,
                        "2026-12-01T11:25:00Z",
                        "agent_wait_over",
                        None,
                        None,
                        Some("the Reviewer r is not waiting any more"),
                    ),
                    event(
                        5,
                        "2026-12-01T11:15:00Z",
                        "rework_requested",
                        Some(Status::Review),
                        Some(Status::InProgress),
                        Some("fix"),
                    ),
                    event(
                        6,
                        "2026-12-01T12:00:00Z",
                        "completion_reported",
                        None,
                        None,
                        Some("second"),
                    ),
                    event(
                        7,
                        "2026-12-01T12:30:00Z",
                        "review_approved",
                        None,
                        None,
                        None,
                    ),
                    event(
                        8,
                        "2026-12-01T12:35:00Z",
                        "finalize_requested",
                        None,
                        None,
                        None,
                    ),
                    event(
                        9,
                        "2026-12-01T12:50:00Z",
                        "finalized",
                        Some(Status::Review),
                        Some(Status::Done),
                        None,
                    ),
                ],
            ),
            (
                2,
                vec![
                    event(
                        11,
                        "2026-12-01T09:30:00Z",
                        "moved",
                        Some(Status::Ready),
                        Some(Status::InProgress),
                        None,
                    ),
                    event(
                        12,
                        "2026-12-01T10:30:00Z",
                        "completion_reported",
                        None,
                        None,
                        Some("done"),
                    ),
                    event(
                        13,
                        "2026-12-01T11:00:00Z",
                        "review_approved",
                        None,
                        None,
                        None,
                    ),
                    event(
                        14,
                        "2026-12-01T11:05:00Z",
                        "finalize_requested",
                        None,
                        None,
                        None,
                    ),
                    event(
                        15,
                        "2026-12-01T11:10:00Z",
                        "finalized",
                        Some(Status::Review),
                        Some(Status::Done),
                        None,
                    ),
                ],
            ),
            (
                3,
                vec![
                    event(
                        21,
                        "2026-12-01T10:00:00Z",
                        "moved",
                        Some(Status::Ready),
                        Some(Status::InProgress),
                        None,
                    ),
                    event(
                        22,
                        "2026-12-01T11:00:00Z",
                        "completion_reported",
                        None,
                        None,
                        Some("done"),
                    ),
                    event(
                        23,
                        "2026-12-01T11:30:00Z",
                        "review_approved",
                        None,
                        None,
                        None,
                    ),
                    // Accepted without a Finalizer: no merge step.
                    event(
                        24,
                        "2026-12-01T11:40:00Z",
                        "moved",
                        Some(Status::Review),
                        Some(Status::Done),
                        None,
                    ),
                ],
            ),
            (
                4,
                vec![event(
                    31,
                    "2026-12-01T10:30:00Z",
                    "moved",
                    Some(Status::InProgress),
                    Some(Status::Cancelled),
                    None,
                )],
            ),
        ]);
        let cycles = HashMap::from([
            (1, cycle("2026-12-01T09:00:00Z", "2026-12-01T12:50:00Z")),
            (2, cycle("2026-12-01T09:30:00Z", "2026-12-01T11:10:00Z")),
            (3, cycle("2026-12-01T10:00:00Z", "2026-12-01T11:40:00Z")),
        ]);
        let aliases = BTreeMap::from([("mini".to_string(), "M6 主机".to_string())]);
        let report = flow_report_of(&items, &events, &cycles, &items, &aliases, &HashMap::new());

        let keys: Vec<&str> = report.items.iter().map(|item| item.key.as_str()).collect();
        assert_eq!(keys, ["S-1", "S-3", "S-2"]);
        let first = &report.items[0];
        assert_eq!(first.development_minutes, Some(120));
        assert_eq!(first.review_minutes, Some(90));
        assert_eq!(first.merge_minutes, Some(20));
        assert_eq!(first.total_minutes, Some(230));
        assert_eq!(first.reworks, 1);
        assert_eq!(first.machine.as_deref(), Some("mini"));
        assert_eq!(first.machine_alias.as_deref(), Some("M6 主机"));
        assert_eq!(first.points, Some(3));
        let second = &report.items[2];
        assert_eq!(second.key, "S-2");
        assert_eq!(second.development_minutes, Some(60));
        assert_eq!(second.review_minutes, Some(30));
        assert_eq!(second.merge_minutes, Some(10));
        assert_eq!(second.total_minutes, Some(100));
        assert_eq!(second.reworks, 0);
        assert_eq!(second.machine_alias, None);
        let third = &report.items[1];
        assert_eq!(third.key, "S-3");
        assert_eq!(third.development_minutes, Some(60));
        assert_eq!(third.review_minutes, Some(30));
        assert_eq!(third.merge_minutes, None);
        assert_eq!(third.total_minutes, Some(100));

        let summary = &report.summary;
        assert_eq!(summary.completed, 3);
        assert_eq!(summary.development.count, 3);
        assert_eq!(summary.development.median_minutes, Some(60));
        assert_eq!(summary.development.average_minutes, Some(80));
        assert_eq!(summary.development.longest_minutes, Some(120));
        assert_eq!(summary.development.longest_key.as_deref(), Some("S-1"));
        assert_eq!(summary.review.median_minutes, Some(30));
        assert_eq!(summary.review.average_minutes, Some(50));
        assert_eq!(summary.review.longest_minutes, Some(90));
        assert_eq!(summary.review.longest_key.as_deref(), Some("S-1"));
        assert_eq!(summary.merge.count, 2);
        assert_eq!(summary.merge.median_minutes, Some(15));
        assert_eq!(summary.merge.average_minutes, Some(15));
        assert_eq!(summary.merge.longest_minutes, Some(20));
        assert_eq!(summary.merge.longest_key.as_deref(), Some("S-1"));
        assert_eq!(summary.total.median_minutes, Some(100));
        assert_eq!(summary.total.average_minutes, Some(143));
        assert_eq!(summary.total.longest_minutes, Some(230));

        assert_eq!(report.machines.len(), 3);
        let mini = report
            .machines
            .iter()
            .find(|machine| machine.machine.as_deref() == Some("mini"))
            .expect("mini");
        assert_eq!(mini.machine_alias.as_deref(), Some("M6 主机"));
        assert_eq!(mini.summary.completed, 1);
        assert_eq!(mini.summary.development.average_minutes, Some(120));
        let air = report
            .machines
            .iter()
            .find(|machine| machine.machine.as_deref() == Some("air"))
            .expect("air");
        assert_eq!(air.machine_alias, None);
        let none = report
            .machines
            .iter()
            .find(|machine| machine.machine.is_none())
            .expect("no machine");
        assert_eq!(none.summary.completed, 1);
        assert_eq!(report.merge_capacity.merges, 2);
        assert_eq!(report.merge_capacity.average_gap_minutes, None);
    }

    /// An alias may be the name of a machine that has no settings of its own. Each machine
    /// still has a row of its own.
    #[test]
    fn flow_report_has_one_row_for_each_machine_even_when_an_alias_is_another_name() {
        let items = vec![
            titled_item(1, "S-1", Status::Done, Some("air"), Some(1)),
            titled_item(2, "S-2", Status::Done, Some("mini"), Some(1)),
        ];
        let aliases = BTreeMap::from([("air".to_string(), "mini".to_string())]);
        let events = HashMap::new();
        let cycles = HashMap::new();
        let report = flow_report_of(&items, &events, &cycles, &items, &aliases, &HashMap::new());
        let machines = &report.machines;
        assert_eq!(machines.len(), 2, "{machines:?}");
        let air = machines
            .iter()
            .find(|machine| machine.machine.as_deref() == Some("air"))
            .expect("air");
        assert_eq!(air.machine_alias.as_deref(), Some("mini"));
        assert_eq!(air.summary.completed, 1);
        let mini = machines
            .iter()
            .find(|machine| machine.machine.as_deref() == Some("mini"))
            .expect("mini");
        assert_eq!(mini.machine_alias, None);
        assert_eq!(mini.summary.completed, 1);
    }

    #[test]
    fn flow_report_measures_merges_while_another_item_waits() {
        let items = vec![
            branched(titled_item(1, "S-1", Status::Done, None, Some(3))),
            branched(titled_item(2, "S-2", Status::Done, None, Some(3))),
            branched(titled_item(3, "S-3", Status::Done, None, Some(3))),
        ];
        let mut working = titled_item(4, "S-4", Status::InProgress, None, Some(2));
        working.sprint_id = None;
        let mut other = titled_item(5, "S-5", Status::InProgress, None, Some(2));
        other.sprint_id = None;
        let all_items = vec![
            items[0].clone(),
            items[1].clone(),
            items[2].clone(),
            working,
            other,
        ];
        let events = HashMap::from([
            (
                1,
                vec![
                    event(
                        1,
                        "2026-12-01T09:00:00Z",
                        "moved",
                        Some(Status::Ready),
                        Some(Status::InProgress),
                        None,
                    ),
                    event(
                        2,
                        "2026-12-01T09:10:00Z",
                        "moved",
                        Some(Status::InProgress),
                        Some(Status::Review),
                        None,
                    ),
                    event(
                        3,
                        "2026-12-01T09:10:00Z",
                        "completion_reported",
                        None,
                        None,
                        None,
                    ),
                    event(
                        4,
                        "2026-12-01T09:20:00Z",
                        "review_approved",
                        None,
                        None,
                        None,
                    ),
                    event(
                        5,
                        "2026-12-01T09:25:00Z",
                        "finalize_requested",
                        None,
                        None,
                        None,
                    ),
                    event(
                        6,
                        "2026-12-01T10:00:00Z",
                        "finalized",
                        Some(Status::Review),
                        Some(Status::Done),
                        None,
                    ),
                ],
            ),
            (
                2,
                vec![
                    event(
                        11,
                        "2026-12-01T09:00:00Z",
                        "moved",
                        Some(Status::Ready),
                        Some(Status::InProgress),
                        None,
                    ),
                    event(
                        12,
                        "2026-12-01T09:30:00Z",
                        "moved",
                        Some(Status::InProgress),
                        Some(Status::Review),
                        None,
                    ),
                    event(
                        13,
                        "2026-12-01T09:30:00Z",
                        "completion_reported",
                        None,
                        None,
                        None,
                    ),
                    event(
                        14,
                        "2026-12-01T09:40:00Z",
                        "review_approved",
                        None,
                        None,
                        None,
                    ),
                    event(
                        15,
                        "2026-12-01T09:50:00Z",
                        "finalize_queued",
                        Some(Status::Review),
                        Some(Status::Review),
                        Some("1 ahead"),
                    ),
                    event(
                        16,
                        "2026-12-01T10:05:00Z",
                        "finalize_requested",
                        None,
                        None,
                        None,
                    ),
                    event(
                        17,
                        "2026-12-01T10:20:00Z",
                        "finalized",
                        Some(Status::Review),
                        Some(Status::Done),
                        None,
                    ),
                ],
            ),
            (
                3,
                vec![
                    event(
                        21,
                        "2026-12-01T09:05:00Z",
                        "moved",
                        Some(Status::Ready),
                        Some(Status::InProgress),
                        None,
                    ),
                    event(
                        22,
                        "2026-12-01T09:45:00Z",
                        "moved",
                        Some(Status::InProgress),
                        Some(Status::Review),
                        None,
                    ),
                    event(
                        23,
                        "2026-12-01T09:45:00Z",
                        "completion_reported",
                        None,
                        None,
                        None,
                    ),
                    event(
                        24,
                        "2026-12-01T09:55:00Z",
                        "review_approved",
                        None,
                        None,
                        None,
                    ),
                    event(
                        25,
                        "2026-12-01T10:10:00Z",
                        "finalize_queued",
                        Some(Status::Review),
                        Some(Status::Review),
                        Some("1 ahead"),
                    ),
                    event(
                        26,
                        "2026-12-01T10:25:00Z",
                        "finalize_requested",
                        None,
                        None,
                        None,
                    ),
                    event(
                        27,
                        "2026-12-01T11:00:00Z",
                        "finalized",
                        Some(Status::Review),
                        Some(Status::Done),
                        None,
                    ),
                ],
            ),
            (
                4,
                vec![event(
                    31,
                    "2026-12-01T09:50:00Z",
                    "moved",
                    Some(Status::Ready),
                    Some(Status::InProgress),
                    None,
                )],
            ),
            (
                5,
                vec![
                    event(
                        41,
                        "2026-12-01T10:00:00Z",
                        "moved",
                        Some(Status::Ready),
                        Some(Status::InProgress),
                        None,
                    ),
                    event(
                        42,
                        "2026-12-01T10:30:00Z",
                        "moved",
                        Some(Status::InProgress),
                        Some(Status::Review),
                        None,
                    ),
                ],
            ),
        ]);
        let cycles = HashMap::from([
            (1, cycle("2026-12-01T09:00:00Z", "2026-12-01T10:00:00Z")),
            (2, cycle("2026-12-01T09:00:00Z", "2026-12-01T10:20:00Z")),
            (3, cycle("2026-12-01T09:05:00Z", "2026-12-01T11:00:00Z")),
        ]);
        let report = flow_report_of(
            &items,
            &events,
            &cycles,
            &all_items,
            &BTreeMap::new(),
            &HashMap::new(),
        );
        assert_eq!(
            report.merge_capacity,
            MergeCapacity {
                merges: 3,
                gaps: 2,
                average_gap_minutes: Some(30.0),
                merges_per_hour: Some(2.0),
                average_in_progress: Some(1.5),
            }
        );
    }

    #[test]
    fn flow_report_without_completed_items_has_empty_sections() {
        let items = vec![
            titled_item(1, "S-1", Status::Cancelled, Some("mini"), Some(3)),
            titled_item(2, "S-2", Status::InProgress, None, Some(2)),
        ];
        let events = HashMap::from([(
            1,
            vec![event(
                1,
                "2026-12-01T09:00:00Z",
                "moved",
                Some(Status::Ready),
                Some(Status::Cancelled),
                None,
            )],
        )]);
        let report = flow_report_of(
            &items,
            &events,
            &HashMap::new(),
            &items,
            &BTreeMap::new(),
            &HashMap::new(),
        );
        assert!(report.items.is_empty());
        assert_eq!(report.summary.completed, 0);
        for stats in [
            &report.summary.development,
            &report.summary.review,
            &report.summary.merge,
            &report.summary.total,
        ] {
            assert_eq!(stats.count, 0);
            assert_eq!(stats.median_minutes, None);
            assert_eq!(stats.average_minutes, None);
            assert_eq!(stats.longest_minutes, None);
            assert_eq!(stats.longest_key, None);
        }
        assert!(report.machines.is_empty());
        assert_eq!(
            report.merge_capacity,
            MergeCapacity {
                merges: 0,
                gaps: 0,
                average_gap_minutes: None,
                merges_per_hour: None,
                average_in_progress: None,
            }
        );
    }

    #[test]
    fn flow_report_keeps_missing_stages_empty() {
        let items = vec![
            titled_item(1, "S-1", Status::Done, None, Some(2)),
            titled_item(2, "S-2", Status::Done, None, Some(1)),
            titled_item(3, "S-3", Status::Done, None, Some(3)),
        ];
        let events = HashMap::from([
            (
                1,
                vec![
                    event(
                        1,
                        "2026-12-01T09:00:00Z",
                        "moved",
                        Some(Status::Ready),
                        Some(Status::InProgress),
                        None,
                    ),
                    event(
                        2,
                        "2026-12-01T09:30:00Z",
                        "moved",
                        Some(Status::InProgress),
                        Some(Status::Review),
                        None,
                    ),
                    event(
                        3,
                        "2026-12-01T10:00:00Z",
                        "moved",
                        Some(Status::Review),
                        Some(Status::Done),
                        None,
                    ),
                ],
            ),
            (
                2,
                vec![event(
                    11,
                    "2026-12-01T11:00:00Z",
                    "moved",
                    Some(Status::Review),
                    Some(Status::Done),
                    None,
                )],
            ),
            (
                3,
                vec![
                    event(
                        21,
                        "2026-12-01T09:00:00Z",
                        "moved",
                        Some(Status::Ready),
                        Some(Status::InProgress),
                        None,
                    ),
                    event(
                        22,
                        "2026-12-01T09:30:00Z",
                        "completion_reported",
                        None,
                        None,
                        None,
                    ),
                    event(
                        23,
                        "2026-12-01T09:45:00Z",
                        "review_approved",
                        None,
                        None,
                        None,
                    ),
                    event(
                        24,
                        "2026-12-01T10:00:00Z",
                        "moved",
                        Some(Status::Review),
                        Some(Status::Done),
                        None,
                    ),
                ],
            ),
        ]);
        let cycles = HashMap::from([
            (1, cycle("2026-12-01T09:00:00Z", "2026-12-01T10:00:00Z")),
            (3, cycle("2026-12-01T09:00:00Z", "2026-12-01T10:00:00Z")),
        ]);
        let report = flow_report_of(
            &items,
            &events,
            &cycles,
            &items,
            &BTreeMap::new(),
            &HashMap::new(),
        );
        let item = |key: &str| {
            report
                .items
                .iter()
                .find(|item| item.key == key)
                .unwrap_or_else(|| panic!("{key}"))
        };
        let without_report = item("S-1");
        assert_eq!(without_report.development_minutes, None);
        assert_eq!(without_report.review_minutes, None);
        assert_eq!(without_report.merge_minutes, None);
        assert_eq!(without_report.total_minutes, Some(60));
        let without_work = item("S-2");
        assert_eq!(without_work.development_minutes, None);
        assert_eq!(without_work.review_minutes, None);
        assert_eq!(without_work.merge_minutes, None);
        assert_eq!(without_work.total_minutes, None);
        let without_merge = item("S-3");
        assert_eq!(without_merge.development_minutes, Some(30));
        assert_eq!(without_merge.review_minutes, Some(15));
        assert_eq!(without_merge.merge_minutes, None);
        assert_eq!(without_merge.total_minutes, Some(60));
    }
    fn merge_events(done: &str, queued: Option<&str>, requested: Option<&str>) -> Vec<ItemEvent> {
        let mut events = vec![
            event(
                1,
                "2026-12-01T09:00:00Z",
                "moved",
                Some(Status::Ready),
                Some(Status::InProgress),
                None,
            ),
            event(
                2,
                "2026-12-01T09:10:00Z",
                "moved",
                Some(Status::InProgress),
                Some(Status::Review),
                None,
            ),
            event(
                3,
                "2026-12-01T09:10:00Z",
                "completion_reported",
                None,
                None,
                None,
            ),
            event(
                4,
                "2026-12-01T09:20:00Z",
                "review_approved",
                None,
                None,
                None,
            ),
        ];
        if let Some(queued) = queued {
            events.push(event(
                5,
                queued,
                "finalize_queued",
                Some(Status::Review),
                Some(Status::Review),
                Some("1 ahead"),
            ));
        }
        if let Some(requested) = requested {
            events.push(event(6, requested, "finalize_requested", None, None, None));
        }
        events.push(event(
            7,
            done,
            "finalized",
            Some(Status::Review),
            Some(Status::Done),
            None,
        ));
        events
    }

    /// The average concurrency uses seconds, so sub-minute gaps keep their weight.
    #[test]
    fn flow_report_weights_gaps_in_seconds() {
        for (gap, expected_rate) in [(90i64, 40.0), (45, 80.0)] {
            let start: Timestamp = "2026-12-01T09:00:00Z".parse().unwrap();
            let first_done: Timestamp = "2026-12-01T10:00:00Z".parse().unwrap();
            let second_done = first_done + SignedDuration::from_secs(gap);
            let stamp = |at: Timestamp| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
            let items = vec![
                branched(titled_item(1, "S-1", Status::Done, None, Some(3))),
                branched(titled_item(2, "S-2", Status::Done, None, Some(3))),
                titled_item(3, "S-3", Status::InProgress, None, Some(2)),
                titled_item(4, "S-4", Status::InProgress, None, Some(2)),
            ];
            let events = HashMap::from([
                (
                    1,
                    merge_events(&stamp(first_done), None, Some("2026-12-01T09:25:00Z")),
                ),
                (
                    2,
                    merge_events(
                        &stamp(second_done),
                        Some("2026-12-01T09:50:00Z"),
                        Some("2026-12-01T10:00:05Z"),
                    ),
                ),
                (
                    3,
                    vec![event(
                        31,
                        "2026-12-01T09:30:00Z",
                        "moved",
                        Some(Status::Ready),
                        Some(Status::InProgress),
                        None,
                    )],
                ),
                (
                    4,
                    vec![event(
                        41,
                        "2026-12-01T09:30:00Z",
                        "moved",
                        Some(Status::Ready),
                        Some(Status::InProgress),
                        None,
                    )],
                ),
            ]);
            let cycles = HashMap::from([
                (
                    1,
                    CycleTime {
                        started_at: start,
                        finished_at: first_done,
                    },
                ),
                (
                    2,
                    CycleTime {
                        started_at: start,
                        finished_at: second_done,
                    },
                ),
            ]);
            let report = flow_report_of(
                &items[..2],
                &events,
                &cycles,
                &items,
                &BTreeMap::new(),
                &HashMap::new(),
            );
            let capacity = &report.merge_capacity;
            assert_eq!(capacity.merges, 2, "{gap}");
            assert_eq!(capacity.gaps, 1, "{gap}");
            assert_eq!(
                capacity.average_gap_minutes,
                Some(round2(gap as f64 / 60.0)),
                "{gap}"
            );
            assert_eq!(capacity.merges_per_hour, Some(expected_rate), "{gap}");
            assert_eq!(capacity.average_in_progress, Some(2.0), "{gap}");
        }
    }

    /// Gaps of different lengths are weighted by their own duration and overlap.
    #[test]
    fn flow_report_weights_overlapping_time() {
        let items = vec![
            branched(titled_item(1, "S-1", Status::Done, None, Some(3))),
            branched(titled_item(2, "S-2", Status::Done, None, Some(3))),
            branched(titled_item(3, "S-3", Status::Done, None, Some(3))),
            titled_item(4, "S-4", Status::InProgress, None, Some(2)),
            titled_item(5, "S-5", Status::InProgress, None, Some(2)),
            titled_item(6, "S-6", Status::InProgress, None, Some(2)),
            titled_item(7, "S-7", Status::InProgress, None, Some(2)),
        ];
        let events = HashMap::from([
            (
                1,
                merge_events("2026-12-01T10:00:00Z", None, Some("2026-12-01T09:25:00Z")),
            ),
            (
                2,
                merge_events(
                    "2026-12-01T10:00:30Z",
                    Some("2026-12-01T09:50:00Z"),
                    Some("2026-12-01T10:00:05Z"),
                ),
            ),
            (
                3,
                merge_events(
                    "2026-12-01T10:02:00Z",
                    Some("2026-12-01T10:00:10Z"),
                    Some("2026-12-01T10:00:35Z"),
                ),
            ),
            (
                4,
                vec![event(
                    41,
                    "2026-12-01T09:50:00Z",
                    "moved",
                    Some(Status::Ready),
                    Some(Status::InProgress),
                    None,
                )],
            ),
            (
                5,
                vec![event(
                    51,
                    "2026-12-01T09:50:00Z",
                    "moved",
                    Some(Status::Ready),
                    Some(Status::InProgress),
                    None,
                )],
            ),
            (
                6,
                vec![event(
                    61,
                    "2026-12-01T10:00:30Z",
                    "moved",
                    Some(Status::Ready),
                    Some(Status::InProgress),
                    None,
                )],
            ),
            (
                7,
                vec![event(
                    71,
                    "2026-12-01T10:00:30Z",
                    "moved",
                    Some(Status::Ready),
                    Some(Status::InProgress),
                    None,
                )],
            ),
        ]);
        let started = "2026-12-01T09:00:00Z".parse().unwrap();
        let cycles = HashMap::from([
            (
                1,
                CycleTime {
                    started_at: started,
                    finished_at: "2026-12-01T10:00:00Z".parse().unwrap(),
                },
            ),
            (
                2,
                CycleTime {
                    started_at: started,
                    finished_at: "2026-12-01T10:00:30Z".parse().unwrap(),
                },
            ),
            (
                3,
                CycleTime {
                    started_at: started,
                    finished_at: "2026-12-01T10:02:00Z".parse().unwrap(),
                },
            ),
        ]);
        let report = flow_report_of(
            &items[..3],
            &events,
            &cycles,
            &items,
            &BTreeMap::new(),
            &HashMap::new(),
        );
        let capacity = &report.merge_capacity;
        assert_eq!(capacity.gaps, 2);
        assert_eq!(capacity.average_gap_minutes, Some(1.0));
        assert_eq!(capacity.merges_per_hour, Some(60.0));
        // 30 s with 2 items, then 90 s with 4 items: (60 + 360) / 120 = 3.5.
        assert_eq!(capacity.average_in_progress, Some(3.5));
    }

    #[test]
    fn flow_report_excludes_cancelled_and_branchless_finalizes() {
        let items = vec![
            branched(titled_item(1, "S-1", Status::Done, None, Some(3))),
            branched(titled_item(2, "S-2", Status::Done, None, Some(3))),
            titled_item(3, "S-3", Status::Done, None, Some(2)),
        ];
        let events = HashMap::from([
            (
                1,
                merge_events("2026-12-01T10:00:00Z", None, Some("2026-12-01T09:25:00Z")),
            ),
            (
                2,
                vec![
                    event(
                        11,
                        "2026-12-01T09:00:00Z",
                        "moved",
                        Some(Status::Ready),
                        Some(Status::InProgress),
                        None,
                    ),
                    event(
                        12,
                        "2026-12-01T09:10:00Z",
                        "moved",
                        Some(Status::InProgress),
                        Some(Status::Review),
                        None,
                    ),
                    event(
                        13,
                        "2026-12-01T09:10:00Z",
                        "completion_reported",
                        None,
                        None,
                        None,
                    ),
                    event(
                        14,
                        "2026-12-01T09:20:00Z",
                        "review_approved",
                        None,
                        None,
                        None,
                    ),
                    event(
                        15,
                        "2026-12-01T09:50:00Z",
                        "finalize_queued",
                        Some(Status::Review),
                        Some(Status::Review),
                        Some("1 ahead"),
                    ),
                    event(
                        16,
                        "2026-12-01T09:55:00Z",
                        "finalize_cancelled",
                        Some(Status::Review),
                        Some(Status::Review),
                        Some("reported again"),
                    ),
                    event(
                        17,
                        "2026-12-01T10:20:00Z",
                        "moved",
                        Some(Status::Review),
                        Some(Status::Done),
                        None,
                    ),
                ],
            ),
            (
                3,
                vec![
                    event(
                        21,
                        "2026-12-01T09:00:00Z",
                        "moved",
                        Some(Status::Ready),
                        Some(Status::InProgress),
                        None,
                    ),
                    event(
                        22,
                        "2026-12-01T09:10:00Z",
                        "moved",
                        Some(Status::InProgress),
                        Some(Status::Review),
                        None,
                    ),
                    event(
                        23,
                        "2026-12-01T09:10:00Z",
                        "completion_reported",
                        None,
                        None,
                        None,
                    ),
                    event(
                        24,
                        "2026-12-01T09:20:00Z",
                        "review_approved",
                        None,
                        None,
                        None,
                    ),
                    event(
                        25,
                        "2026-12-01T09:55:00Z",
                        "finalize_requested",
                        None,
                        None,
                        None,
                    ),
                    event(
                        26,
                        "2026-12-01T10:10:00Z",
                        "finalized",
                        Some(Status::Review),
                        Some(Status::Done),
                        None,
                    ),
                ],
            ),
        ]);
        let started = "2026-12-01T09:00:00Z".parse().unwrap();
        let cycles = HashMap::from([
            (
                1,
                CycleTime {
                    started_at: started,
                    finished_at: "2026-12-01T10:00:00Z".parse().unwrap(),
                },
            ),
            (
                2,
                CycleTime {
                    started_at: started,
                    finished_at: "2026-12-01T10:20:00Z".parse().unwrap(),
                },
            ),
            (
                3,
                CycleTime {
                    started_at: started,
                    finished_at: "2026-12-01T10:10:00Z".parse().unwrap(),
                },
            ),
        ]);
        let report = flow_report_of(
            &items,
            &events,
            &cycles,
            &items,
            &BTreeMap::new(),
            &HashMap::new(),
        );
        let item = |key: &str| {
            report
                .items
                .iter()
                .find(|item| item.key == key)
                .unwrap_or_else(|| panic!("{key}"))
        };
        assert_eq!(item("S-1").merge_minutes, Some(40));
        assert_eq!(item("S-2").merge_minutes, None);
        assert_eq!(item("S-3").merge_minutes, None);
        assert_eq!(report.summary.merge.count, 1);
        assert_eq!(report.summary.merge.longest_key.as_deref(), Some("S-1"));
        assert_eq!(
            report.merge_capacity,
            MergeCapacity {
                merges: 1,
                gaps: 0,
                average_gap_minutes: None,
                merges_per_hour: None,
                average_in_progress: None,
            }
        );
    }

    #[test]
    fn flow_report_uses_the_recorded_finalize_round() {
        let items = vec![
            branched(titled_item(1, "S-1", Status::Done, None, Some(3))),
            titled_item(2, "S-2", Status::Done, None, Some(3)),
        ];
        let events = HashMap::from([
            (
                1,
                merge_events("2026-12-01T10:00:00Z", None, Some("2026-12-01T09:50:00Z")),
            ),
            (
                2,
                merge_events("2026-12-01T10:10:00Z", None, Some("2026-12-01T09:55:00Z")),
            ),
        ]);
        let cycles = HashMap::from([
            (
                1,
                CycleTime {
                    started_at: "2026-12-01T09:00:00Z".parse().unwrap(),
                    finished_at: "2026-12-01T10:00:00Z".parse().unwrap(),
                },
            ),
            (
                2,
                CycleTime {
                    started_at: "2026-12-01T09:00:00Z".parse().unwrap(),
                    finished_at: "2026-12-01T10:10:00Z".parse().unwrap(),
                },
            ),
        ]);
        let merged = HashMap::from([(1, false), (2, true)]);
        let report = flow_report_of(&items, &events, &cycles, &items, &BTreeMap::new(), &merged);
        let item = |key: &str| {
            report
                .items
                .iter()
                .find(|item| item.key == key)
                .unwrap_or_else(|| panic!("{key}"))
        };
        assert_eq!(item("S-1").merge_minutes, None, "the round merged nothing");
        assert_eq!(item("S-2").merge_minutes, Some(50));
        assert_eq!(report.summary.merge.count, 1);
        assert_eq!(report.summary.merge.longest_key.as_deref(), Some("S-2"));
        assert_eq!(report.merge_capacity.merges, 1);
        assert_eq!(report.merge_capacity.gaps, 0);
    }
}
