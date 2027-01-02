//! The Facilitator step of every sync.
//!
//! Applies the rules in [`crate::domain::facilitator`] to one board: records
//! Escalations as item events, keeps board-level reminder marks, and returns
//! the notices to send. Per ADR 0001 it never changes an item's status,
//! order, points or Sprint scope, and never messages an agent.

use anyhow::Context;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;

use crate::config::{Config, FacilitatorSettings};
use crate::domain::facilitator::{
    CadenceInput, Escalation, EscalationKind, EscalationThresholds, OfflineStep, OfflineWork,
    REFINE_MARK, RefineInput, Reminder, STANDUP_MARK, aging_escalated, aging_note, aging_status,
    approval_escalation_due, cadence_due, date_key, escalation_due, format_lasted, offline_work,
    refine_due, standup_due,
};
use crate::domain::{
    AgentRole, Board, EventKind, Item, KeyAction, Keymap, Message, Sprint, Status,
};
use crate::herdr::Agent;
use crate::store::{ItemFilter, SprintFilter, Store};

use super::away;
use super::flow::{overdue_message, wip_aging};
use super::moves::readiness_problems;
use super::standup::{StandupReport, attach_sprint_goal, build_standup_report, machines_elsewhere};
use super::start_queue::ready_to_start;
use super::sync::agent_statuses;

/// One message for the human.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub board: String,
    pub kind: NoticeKind,
    /// As the command line and the history write it, with the real names of the Machines.
    pub body: String,
    /// The same with the aliases of the Machines, for the desktop notification.
    #[serde(skip)]
    pub shown: String,
}

/// The text of a notice in two forms: with the real names of the Machines and with their aliases.
struct NoticeText {
    body: String,
    shown: String,
}

impl NoticeText {
    /// A text that names no Machine, so both forms are the same.
    fn plain(text: String) -> Self {
        Self {
            body: text.clone(),
            shown: text,
        }
    }
}

/// Render `text` twice: with the real names of the Machines and with their aliases.
fn in_two_words(config: &Config, text: impl Fn(&dyn Fn(&str) -> String) -> String) -> NoticeText {
    NoticeText {
        body: text(&|name| name.to_string()),
        shown: text(&|name| config.display_name(name).to_string()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    Escalation,
    Standup,
    Reminder,
}

impl NoticeKind {
    pub fn label(self) -> &'static str {
        match self {
            NoticeKind::Escalation => "escalation",
            NoticeKind::Standup => "standup",
            NoticeKind::Reminder => "reminder",
        }
    }
}

/// Run every Facilitator rule for `board` at `now` (local time in `tz`).
///
/// `settings` are those of `config` for the board. `agents` are those of this Herdr session, for
/// the standup digest. Escalations are recorded before they are returned, so a failed
/// notification is not retried; reminder marks likewise.
///
/// The Background Timer, a `sync --watch` and a `sync` by hand can get here at
/// the same moment. One after the other, each sees what the one before it said.
pub fn facilitate(
    store: &mut Store,
    board: &Board,
    settings: &FacilitatorSettings,
    config: &Config,
    now: Timestamp,
    tz: &TimeZone,
    agents: &[Agent],
) -> anyhow::Result<Vec<Notice>> {
    // An archived board is done with and stays quiet.
    if board.archived_at.is_some() || config.settings_unreadable {
        return Ok(Vec::new());
    }
    let _lock = super::sync::lock(store, "facilitator").context("lock the Facilitator")?;
    let mut notices = Vec::new();
    escalate(store, board, settings, config, now, &mut notices)?;
    remind_aging(store, board, settings, config, now, &mut notices)?;
    report_offline_machines(store, board, config, now, &mut notices)?;

    let local = now.to_zoned_datetime(tz.clone());
    let active = store.current_sprint(board.id)?;
    let mut marks = store.facilitator_marks(board.id)?;

    if standup_due(
        local.datetime(),
        settings.standup_at,
        &marks,
        active.is_some(),
    ) {
        let digest = standup_digest(store, board, active.as_ref(), now, agents, config)?;
        let today = date_key(local.date());
        store.set_facilitator_mark(board.id, STANDUP_MARK, &today)?;
        marks.insert(STANDUP_MARK.to_string(), today);
        notices.push(notice(board, NoticeKind::Standup, digest));
    }

    let last_finished = last_finished_sprint(store, board.id)?;
    let last_activity = store
        .last_activity_at(board.id)?
        .and_then(|at| at.parse::<Timestamp>().ok());
    let input = CadenceInput {
        today: local.date(),
        tz,
        active: active.as_ref(),
        auto_close: config.sprint.auto_close,
        last_finished: last_finished.as_ref(),
        last_activity,
    };
    let keymap = Keymap::from_config(&config.keys);
    for due in cadence_due(&input, &marks) {
        store.set_facilitator_mark(board.id, due.mark_key, &due.mark_value)?;
        notices.push(notice(
            board,
            NoticeKind::Reminder,
            NoticeText::plain(reminder_text(&due.reminder, &keymap)),
        ));
    }
    let step = RefineStep {
        today: local.date(),
        tz,
        active: active.as_ref(),
        last_activity,
        marks: &marks,
    };
    remind_refinement(store, board, settings, config, &step, &mut notices)?;
    Ok(notices)
}

/// What the refinement reminder reads from the Facilitator step.
struct RefineStep<'a> {
    today: jiff::civil::Date,
    tz: &'a TimeZone,
    active: Option<&'a Sprint>,
    last_activity: Option<Timestamp>,
    marks: &'a std::collections::HashMap<String, String>,
}

/// Remind the human once a day when fewer Ready items can start than `refine_below`
/// while the Backlog has items to refine.
///
/// It only looks and notifies (ADR 0001): it changes no item and runs no command.
fn remind_refinement(
    store: &mut Store,
    board: &Board,
    settings: &FacilitatorSettings,
    config: &Config,
    step: &RefineStep<'_>,
    notices: &mut Vec<Notice>,
) -> anyhow::Result<()> {
    if !settings.enabled || settings.refine_below == 0 || board.archived_at.is_some() {
        return Ok(());
    }
    if step.active.is_none() {
        return Ok(());
    }
    let startable = ready_to_start(store, board, config, None)?.len();
    if startable >= settings.refine_below {
        return Ok(());
    }
    let backlog = store.list_items(
        board.id,
        ItemFilter {
            status: Some(Status::Backlog),
            sprint: SprintFilter::All,
            include_archived: false,
        },
    )?;
    let input = RefineInput {
        today: step.today,
        tz: step.tz,
        archived: board.archived_at.is_some(),
        active_sprint: true,
        last_activity: step.last_activity,
        startable,
        backlog: &backlog,
        refine_below: settings.refine_below,
    };
    if !refine_due(&input, step.marks) {
        return Ok(());
    }
    let dor_active = config.dor_for(&board.slug).is_active();
    let problems: Vec<Vec<Message>> = if dor_active {
        backlog
            .iter()
            .map(|item| readiness_problems(store, board, config, item))
            .collect::<anyhow::Result<_>>()?
    } else {
        backlog.iter().map(|_| Vec::new()).collect()
    };
    let text = refinement_text(startable, &backlog, &problems, dor_active);
    store.set_facilitator_mark(board.id, REFINE_MARK, &date_key(step.today))?;
    notices.push(notice(board, NoticeKind::Reminder, NoticeText::plain(text)));
    Ok(())
}

/// The text of a refinement reminder: how many Ready items can start, how many items the
/// Backlog has and which of them miss the Definition of Ready, and the three most important
/// ones, with what each is missing.
fn refinement_text(
    startable: usize,
    backlog: &[Item],
    problems: &[Vec<Message>],
    dor_active: bool,
) -> String {
    let total = backlog.len();
    let startable = match startable {
        0 => "no Ready item can start".to_string(),
        1 => "only 1 Ready item can start".to_string(),
        n => format!("only {n} Ready items can start"),
    };
    let item = if total == 1 { "item" } else { "items" };
    let mut text = format!("{startable}, and the Backlog has {total} {item}");
    if dor_active {
        let not_ready = problems
            .iter()
            .filter(|problems| !problems.is_empty())
            .count();
        match not_ready {
            0 => text.push_str(", all meeting the Definition of Ready"),
            1 if total == 1 => text.push_str(", not meeting the Definition of Ready"),
            1 => text.push_str(", 1 of them not meeting the Definition of Ready"),
            n => text.push_str(&format!(
                ", {n} of them not meeting the Definition of Ready"
            )),
        }
    }
    text.push(':');
    let top: Vec<String> = backlog
        .iter()
        .zip(problems)
        .take(3)
        .map(|(item, problems)| {
            let missing = if dor_active && !problems.is_empty() {
                format!(" ({})", Message::join(problems, ", "))
            } else {
                String::new()
            };
            format!("{} {}{missing}", item.key, item.title)
        })
        .collect();
    text.push(' ');
    text.push_str(&top.join("; "));
    text.push_str("; refine one with `herdr-scrum item refine KEY`");
    text
}

fn escalate(
    store: &mut Store,
    board: &Board,
    settings: &FacilitatorSettings,
    config: &Config,
    now: Timestamp,
    notices: &mut Vec<Notice>,
) -> anyhow::Result<()> {
    let thresholds = EscalationThresholds {
        approval_after: settings.approval_after,
        impediment_after: settings.impediment_after,
    };
    let blocked = store.list_items(
        board.id,
        ItemFilter {
            status: Some(Status::Blocked),
            sprint: SprintFilter::All,
            include_archived: false,
        },
    )?;
    for item in blocked {
        // The Main Machine of its board tells the human.
        if store.is_received(item.id)? {
            continue;
        }
        let events = store.events_for_item(item.id)?;
        let Some(escalation) = escalation_due(&item, &events, now, &thresholds) else {
            continue;
        };
        let note = format!(
            "{} for {}",
            escalation.kind.as_str(),
            format_lasted(escalation.lasted)
        );
        store.record_item_event(board.id, &item.key, EventKind::Escalated, Some(&note))?;
        let machine = store.open_dispatch(item.id)?.map(|there| there.machine);
        notices.push(notice(
            board,
            NoticeKind::Escalation,
            in_two_words(config, |display| {
                escalation_text(&item, &escalation, machine.as_deref(), display)
            }),
        ));
    }
    for waiting in store.waiting_agents(board.id)? {
        let (key, wait) = (&waiting.key, &waiting.wait);
        let Ok(since) = wait.since.parse::<Timestamp>() else {
            continue;
        };
        let events = store.events_for_item(waiting.item_id)?;
        let Some(lasted) = approval_escalation_due(since, &events, now, &thresholds) else {
            continue;
        };
        let role = match wait.role {
            AgentRole::Developer => "agent",
            role => role.as_str(),
        };
        let agent = wait.agent.as_deref().unwrap_or("-");
        let lasted = format!(
            "{} for {}",
            EscalationKind::WaitingForApproval.as_str(),
            format_lasted(lasted)
        );
        let note = format!("{role} {agent} {lasted}");
        store.record_item_event(board.id, key, EventKind::Escalated, Some(&note))?;
        let text = in_two_words(config, |display| {
            let there = wait
                .machine
                .as_deref()
                .map(|name| format!(" on {}", display(name)));
            let there = there.unwrap_or_default();
            format!(
                "{key} {}: {role} {agent} has been {lasted}; answer its prompt in Herdr{there}",
                waiting.title
            )
        });
        notices.push(notice(board, NoticeKind::Escalation, text));
    }
    Ok(())
}

/// Remind the human once when an item has stayed In Progress or in Review for too long.
///
/// How long an item has stayed in its status is what `report aging` shows, with its own
/// code. Blocked has its own Escalations, and an item on which a queued start, review,
/// checks or merge is underway or waiting is left out: nobody is needed there now. Items
/// of another Machine are left to its Main Machine.
fn remind_aging(
    store: &mut Store,
    board: &Board,
    settings: &FacilitatorSettings,
    config: &Config,
    now: Timestamp,
    notices: &mut Vec<Notice>,
) -> anyhow::Result<()> {
    if !settings.enabled {
        return Ok(());
    }
    let Some(aging_after) = settings
        .aging_after
        .filter(|aging_after| !aging_after.is_zero())
    else {
        return Ok(());
    };
    let threshold = aging_after.as_hours().max(1);
    let items = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: false,
        },
    )?;
    let candidates: Vec<Item> = items
        .into_iter()
        .filter(|item| matches!(item.status, Status::InProgress | Status::Review))
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }
    let mut events = std::collections::HashMap::new();
    for item in &candidates {
        events.insert(item.id, store.events_for_item(item.id)?);
    }
    let review_auto = config.review_for(&board.slug).auto;
    let nobody_at_work = store.items_with_nobody_at_work(board.id, review_auto)?;
    for aging in wip_aging(&candidates, &events, now, threshold) {
        let Some(phrase) = aging_status(aging.status) else {
            continue;
        };
        if !aging.stale {
            continue;
        }
        let Some(item) = candidates.iter().find(|item| item.key == aging.key) else {
            continue;
        };
        if store.is_received(item.id)? || !nobody_at_work.contains(&item.id) {
            continue;
        }
        let Ok(since) = aging.since.parse::<Timestamp>() else {
            continue;
        };
        let item_events = events.get(&item.id).map(Vec::as_slice).unwrap_or(&[]);
        if aging_escalated(item_events, since, aging.status) {
            continue;
        }
        let lasted = now.duration_since(since).max(SignedDuration::ZERO);
        let note = aging_note(aging.status, lasted);
        store.record_item_event(board.id, &aging.key, EventKind::Escalated, Some(&note))?;
        let machine = item_machine(store, item)?;
        notices.push(notice(
            board,
            NoticeKind::Reminder,
            in_two_words(config, |display| {
                aging_text(
                    &aging.key,
                    &aging.title,
                    aging.status,
                    phrase,
                    &display(&machine),
                    lasted,
                )
            }),
        ));
    }
    Ok(())
}

/// The Machine on which the item is, as its name in commands: an open Dispatch first, then
/// the Machine that it is assigned to or that started it, and this computer if the Hub
/// knows its name.
fn item_machine(store: &Store, item: &Item) -> anyhow::Result<String> {
    if let Some(dispatch) = store.open_dispatch(item.id)? {
        return Ok(dispatch.machine);
    }
    if let Some(machine) = item.machine.as_deref() {
        return Ok(machine.to_string());
    }
    Ok(match store.hub()? {
        Some(hub) => hub.name,
        None => "this computer".to_string(),
    })
}

fn aging_text(
    key: &str,
    title: &str,
    status: Status,
    phrase: &str,
    machine: &str,
    lasted: SignedDuration,
) -> String {
    let next = match status {
        Status::Review => "check whether it needs you",
        _ => "check whether it is stuck",
    };
    format!(
        "{key} {title} has been {phrase} for {} (on {machine}); {next}",
        format_lasted(lasted)
    )
}

/// Tell the human of the Machines that have been Offline for too long while items of the board
/// are being worked on there, or wait to be started there. The items stay as they are, and so
/// does their history.
fn report_offline_machines(
    store: &mut Store,
    board: &Board,
    config: &Config,
    now: Timestamp,
    notices: &mut Vec<Notice>,
) -> anyhow::Result<()> {
    let Some(hub) = store.hub()? else {
        return Ok(());
    };
    let work = store.work_by_machine(board.id)?;
    let waiting = store.queued_by_machine(board.id)?;
    let marks = store.facilitator_marks(board.id)?;
    for offline in offline_work(&work, &waiting, &hub, now) {
        let key = offline.mark_key();
        let mark = marks.get(&key).map(String::as_str);
        match offline.step(mark, now) {
            Some(OfflineStep::Note(mark)) => {
                store.set_facilitator_mark(board.id, &key, &mark)?;
            }
            Some(OfflineStep::Tell(mark)) => {
                store.set_facilitator_mark(board.id, &key, &mark)?;
                let next = away::what_goes_on(store, board, config, &hub, offline.machine)?;
                let text = in_two_words(config, |display| {
                    let mut text = offline_text(&offline, display);
                    if let Some(next) = &next {
                        text += &format!("; {next}");
                    }
                    text
                });
                notices.push(notice(board, NoticeKind::Reminder, text));
            }
            None => {}
        }
    }
    Ok(())
}

fn offline_text(offline: &OfflineWork<'_>, display: &dyn Fn(&str) -> String) -> String {
    let (keys, waiting) = (offline.keys.join(", "), offline.waiting.join(", "));
    let work = match (keys.is_empty(), waiting.is_empty()) {
        (_, true) => format!("works on {keys}"),
        (true, false) => format!("is to start {waiting}"),
        (false, false) => format!("works on {keys} and is to start {waiting}"),
    };
    format!(
        "{}, which {work}, has been offline for {}; check whether it is on and connected",
        display(offline.machine),
        format_lasted(offline.lasted)
    )
}

/// Says how long it has lasted and what the human can do. The agent is at another `machine`,
/// if there is one.
fn escalation_text(
    item: &Item,
    escalation: &Escalation,
    machine: Option<&str>,
    display: &dyn Fn(&str) -> String,
) -> String {
    let lasted = format_lasted(escalation.lasted);
    match escalation.kind {
        EscalationKind::WaitingForApproval => format!(
            "{} {} has been waiting for approval for {lasted}{}; answer its prompt in Herdr{}",
            item.key,
            item.title,
            item.agent_name
                .as_deref()
                .map(|agent| format!(" (agent {agent})"))
                .unwrap_or_default(),
            machine
                .map(|machine| format!(" on {}", display(machine)))
                .unwrap_or_default()
        ),
        EscalationKind::Impediment => format!(
            "{} {} has been blocked for {lasted}{}{}",
            item.key,
            item.title,
            machine
                .map(|machine| format!(" (on {})", display(machine)))
                .unwrap_or_default(),
            escalation
                .reason
                .as_deref()
                .map(|reason| format!(": {reason}"))
                .unwrap_or_default()
        ),
    }
}

/// A one-notification summary of the Daily Scrum, centred on the Sprint Goal.
fn standup_digest(
    store: &Store,
    board: &Board,
    sprint: Option<&Sprint>,
    now: Timestamp,
    agents: &[Agent],
    config: &Config,
) -> anyhow::Result<NoticeText> {
    let items = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: false,
        },
    )?;
    let events = store.events_for_board(board.id)?;
    let cutoff = now.checked_sub(jiff::SignedDuration::from_hours(24))?;
    let agent_status = agent_statuses(store, board, agents, config)?;
    let machines = machines_elsewhere(store, board.id)?;
    let mut report = build_standup_report(&items, &events, &agent_status, &machines, now, cutoff);
    attach_sprint_goal(&mut report, sprint, &items, &agent_status, &machines);
    let review = items
        .iter()
        .filter(|item| item.column() == Status::Review)
        .count();
    Ok(in_two_words(config, |display| {
        render_digest(sprint, &report, review, display)
    }))
}

fn render_digest(
    sprint: Option<&Sprint>,
    report: &StandupReport,
    review: usize,
    display: &dyn Fn(&str) -> String,
) -> String {
    let mut parts = Vec::new();
    match (&report.sprint_goal, sprint) {
        (Some(goal), _) => {
            let mut line = goal.sprint.clone();
            if let Some(text) = &goal.goal {
                line.push_str(&format!(" · {text}"));
            }
            if goal.total > 0 {
                line.push_str(&format!(" · goal items {}/{} done", goal.done, goal.total));
                let open: Vec<String> = goal
                    .open
                    .iter()
                    .take(3)
                    .map(|item| {
                        let key = item.key.as_str();
                        match (item.status, item.machine.as_deref()) {
                            (Status::Blocked, Some(machine)) => {
                                format!("{key} (blocked, on {})", display(machine))
                            }
                            (Status::Blocked, None) => format!("{key} (blocked)"),
                            _ => key.to_string(),
                        }
                    })
                    .collect();
                if !open.is_empty() {
                    let more = goal.open.len().saturating_sub(open.len());
                    line.push_str(&format!(" · open: {}", open.join(", ")));
                    if more > 0 {
                        line.push_str(&format!(" +{more}"));
                    }
                }
            }
            parts.push(line);
        }
        (None, Some(sprint)) => parts.push(sprint.name.clone()),
        (None, None) => {}
    }
    parts.push(format!(
        "{} done since yesterday · {} in progress · {} in review · {} blocked",
        report.yesterday.len(),
        report.today.len(),
        review,
        report.blockers.len()
    ));
    parts.push("details: herdr-scrum standup".to_string());
    parts.join("\n")
}

fn reminder_text(reminder: &Reminder, keymap: &Keymap) -> String {
    match reminder {
        Reminder::SprintEndsSoon { sprint, ends_today } => format!(
            "sprint {sprint} ends {}; hold the Sprint Review (`herdr-scrum sprint review`) and \
             the Retrospective (`herdr-scrum retro write`)",
            if *ends_today { "today" } else { "tomorrow" }
        ),
        Reminder::SprintOverdue { sprint, days } => overdue_message(sprint, *days),
        Reminder::HoldSprintEvents {
            sprint,
            review,
            retro,
        } => {
            let word = super::finalize::shell_word(sprint);
            let mut missing = Vec::new();
            if *review {
                missing.push(format!("`herdr-scrum sprint review --sprint {word}`"));
            }
            if *retro {
                missing.push(format!("`herdr-scrum retro write --sprint {word}`"));
            }
            let what = match (review, retro) {
                (true, true) => "Sprint Review and Retrospective have",
                (true, false) => "Sprint Review has",
                _ => "Retrospective has",
            };
            format!(
                "sprint {sprint} is over but its {what} not been held: {}",
                missing.join(", ")
            )
        }
        Reminder::NoActiveSprint => {
            let command = "`herdr-scrum sprint start`";
            match keymap.key(KeyAction::Planner) {
                Some(key) => format!(
                    "no sprint is active; plan the next one (`{key}` in the board, or {command})"
                ),
                None => format!("no sprint is active; plan the next one ({command})"),
            }
        }
    }
}

/// The most recently closed or cancelled sprint.
fn last_finished_sprint(store: &Store, board_id: i64) -> anyhow::Result<Option<Sprint>> {
    Ok(store
        .list_sprints(board_id)?
        .into_iter()
        .filter(|sprint| sprint.state.is_finished())
        .max_by(|a, b| a.closed_at.cmp(&b.closed_at).then(a.id.cmp(&b.id))))
}

fn notice(board: &Board, kind: NoticeKind, text: NoticeText) -> Notice {
    Notice {
        board: board.slug.clone(),
        kind,
        body: text.body,
        shown: text.shown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::domain::agent_message::ToldStatus;
    use crate::domain::{HubLink, ItemKind, NewItem, ReviewVerdict};
    use crate::service::notify::your_turns;
    use crate::service::wip_limits::exceeded_limits;
    use crate::store::{
        EntryVerdicts, FirstStep, NewFinalize, NewMerge, NewQueuedStart, NewReview,
        dispatched_to_mini, received_from_mac,
    };
    use jiff::SignedDuration;

    fn settings() -> FacilitatorSettings {
        FacilitatorSettings {
            enabled: true,
            standup_at: Some(jiff::civil::time(9, 0, 0, 0)),
            approval_after: SignedDuration::from_mins(10),
            impediment_after: SignedDuration::from_hours(4),
            aging_after: Some(SignedDuration::from_hours(48)),
            refine_below: 3,
        }
    }

    fn fixture() -> (Store, Board) {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        (store, board)
    }

    fn new_item(title: &str) -> NewItem {
        NewItem {
            kind: ItemKind::Task,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 2,
            points: Some(3),
            difficulty: None,
            labels: vec![],
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: true,
            machine: None,
        }
    }

    fn run(store: &mut Store, board: &Board, now: Timestamp) -> Vec<Notice> {
        facilitate(
            store,
            board,
            &settings(),
            &Config::default(),
            now,
            &TimeZone::UTC,
            &[],
        )
        .expect("facilitate")
    }

    fn kinds(notices: &[Notice]) -> Vec<NoticeKind> {
        notices.iter().map(|notice| notice.kind).collect()
    }

    fn refine_notices(notices: &[Notice]) -> Vec<&Notice> {
        notices
            .iter()
            .filter(|notice| notice.body.contains("the Backlog has"))
            .collect()
    }

    fn aging_notices(notices: &[Notice]) -> Vec<&Notice> {
        notices
            .iter()
            .filter(|notice| notice.kind == NoticeKind::Reminder)
            .filter(|notice| {
                notice.body.contains(" has been in progress ")
                    || notice.body.contains(" has been in review ")
            })
            .collect()
    }

    /// An item of the board that walked through `path` to its status.
    fn item_in(store: &mut Store, board: &Board, title: &str, path: &[Status]) -> Item {
        let item = store.create_item(board.id, &new_item(title), None).unwrap();
        for status in path {
            store.move_item(board.id, &item.key, *status).unwrap();
        }
        item
    }

    fn items_in_order(store: &Store, board: &Board) -> Vec<(String, Status, i64)> {
        let filter = ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: false,
        };
        let items = store.list_items(board.id, filter).expect("items");
        let items = items.into_iter();
        items
            .map(|item| (item.key, item.status, item.rank))
            .collect()
    }

    #[test]
    fn an_item_that_stays_in_progress_too_long_is_reminded_once() {
        let (mut store, board) = fixture();
        let item = item_in(
            &mut store,
            &board,
            "stuck work",
            &[Status::Ready, Status::InProgress],
        );
        store
            .create_item(board.id, &new_item("other work"), None)
            .unwrap();
        let before = items_in_order(&store, &board);

        let now = Timestamp::now();
        let early = run(&mut store, &board, now + SignedDuration::from_hours(47));
        assert!(aging_notices(&early).is_empty(), "{early:?}");

        let later = now + SignedDuration::from_hours(49);
        let notices = run(&mut store, &board, later);
        let aging = aging_notices(&notices);
        assert_eq!(aging.len(), 1, "{notices:?}");
        assert_eq!(
            aging[0].body,
            format!(
                "{} stuck work has been in progress for 2d 1h (on this computer); \
                 check whether it is stuck",
                item.key
            )
        );
        let events = store.events_for_item(item.id).unwrap();
        let last = events.last().expect("an Escalation");
        assert!(last.is(EventKind::Escalated), "{last:?}");
        assert_eq!(last.note.as_deref(), Some("aging: in progress for 2d 1h"));

        let again = run(&mut store, &board, later + SignedDuration::from_hours(1));
        assert!(aging_notices(&again).is_empty(), "{again:?}");
        assert_eq!(
            items_in_order(&store, &board),
            before,
            "a reminder changes neither status nor order"
        );
    }

    #[test]
    fn an_item_that_stays_in_review_too_long_names_its_machine() {
        let (mut store, board) = fixture();
        let mut new = new_item("waiting work");
        new.machine = Some("mini".to_string());
        let item = store.create_item(board.id, &new, None).unwrap();
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            store.move_item(board.id, &item.key, status).unwrap();
        }

        let later = Timestamp::now() + SignedDuration::from_hours(49);
        let notices = run(&mut store, &board, later);
        let aging = aging_notices(&notices);
        assert_eq!(aging.len(), 1, "{notices:?}");
        assert_eq!(
            aging[0].body,
            format!(
                "{} waiting work has been in review for 2d 1h (on mini); \
                 check whether it needs you",
                item.key
            )
        );
    }

    #[test]
    fn the_facilitator_says_nothing_without_readable_settings() {
        let (mut store, board) = fixture();
        item_in(
            &mut store,
            &board,
            "stuck work",
            &[Status::Ready, Status::InProgress],
        );
        let when = Timestamp::now() + SignedDuration::from_hours(49);
        let config = Config {
            settings_unreadable: true,
            ..Config::default()
        };
        let notices = facilitate(
            &mut store,
            &board,
            &settings(),
            &config,
            when,
            &TimeZone::UTC,
            &[],
        )
        .expect("facilitate");
        assert!(notices.is_empty(), "{notices:?}");
    }

    #[test]
    fn aging_reminders_are_off_when_zero_or_when_the_facilitator_is_off() {
        let (mut store, board) = fixture();
        item_in(
            &mut store,
            &board,
            "stuck work",
            &[Status::Ready, Status::InProgress],
        );
        let when = Timestamp::now() + SignedDuration::from_hours(49);
        let config = Config::default();
        let notices = |store: &mut Store, settings: FacilitatorSettings| {
            facilitate(store, &board, &settings, &config, when, &TimeZone::UTC, &[])
                .expect("facilitate")
        };

        let mut zero = settings();
        zero.aging_after = Some(SignedDuration::ZERO);
        assert!(aging_notices(&notices(&mut store, zero)).is_empty());
        let mut off = settings();
        off.aging_after = None;
        assert!(aging_notices(&notices(&mut store, off)).is_empty());
        let mut disabled = settings();
        disabled.enabled = false;
        assert!(aging_notices(&notices(&mut store, disabled)).is_empty());
    }

    #[test]
    fn leaving_a_status_and_coming_back_restarts_the_aging_clock() {
        let (mut store, board) = fixture();
        let item = item_in(
            &mut store,
            &board,
            "stuck work",
            &[Status::Ready, Status::InProgress],
        );
        let later = Timestamp::now() + SignedDuration::from_hours(49);
        assert_eq!(
            aging_notices(&run(&mut store, &board, later)).len(),
            1,
            "once in the first visit"
        );

        for status in [Status::Review, Status::InProgress] {
            store.move_item(board.id, &item.key, status).unwrap();
        }
        let again = Timestamp::now() + SignedDuration::from_hours(49);
        let notices = run(&mut store, &board, again);
        assert_eq!(
            aging_notices(&notices).len(),
            1,
            "a new visit is reminded again: {notices:?}"
        );
    }

    #[test]
    fn a_pending_review_round_keeps_the_human_from_an_aging_reminder() {
        let (mut store, board) = fixture();
        let item = item_in(
            &mut store,
            &board,
            "under review",
            &[Status::Ready, Status::InProgress, Status::Review],
        );
        let review = NewReview {
            board_id: board.id,
            key: &item.key,
            reviewer_agent: "reviewer",
            agent_kind: "claude",
            instead_of: None,
            reviewer_pane: None,
            reviewer_workspace: None,
            reviewer_tab: None,
            token: "t",
            base_ref: None,
            head_ref: None,
            commit: None,
            auto_review: None,
            settled: &[],
        };
        store.start_review(review).expect("start review");

        let later = Timestamp::now() + SignedDuration::from_hours(49);
        let notices = run(&mut store, &board, later);
        assert!(aging_notices(&notices).is_empty(), "{notices:?}");
    }

    #[test]
    fn checks_underway_or_queued_keep_the_human_from_an_aging_reminder() {
        let (mut store, board) = fixture();
        let item = item_in(
            &mut store,
            &board,
            "checked",
            &[Status::Ready, Status::InProgress, Status::Review],
        );
        let round = store
            .request_check(board.id, &item.key, None)
            .expect("request checks");
        let later = Timestamp::now() + SignedDuration::from_hours(49);
        assert!(aging_notices(&run(&mut store, &board, later)).is_empty());

        assert!(store.begin_check(round.id).expect("begin checks"));
        let notices = run(&mut store, &board, later);
        assert!(aging_notices(&notices).is_empty(), "{notices:?}");
    }

    #[test]
    fn a_queued_or_pending_merge_keeps_the_human_from_an_aging_reminder() {
        let (mut store, board) = fixture();
        let queued = item_in(
            &mut store,
            &board,
            "queued merge",
            &[Status::Ready, Status::InProgress, Status::Review],
        );
        store
            .queue_finalize(NewMerge {
                board_id: board.id,
                key: &queued.key,
                base_ref: Some("main"),
                head_ref: Some("scrum/demo/s-1"),
                worktree_path: None,
                source_checkout: None,
                accepted_commit: None,
                auto_review: None,
                chosen_agent: None,
            })
            .expect("queue merge");
        let merging = item_in(
            &mut store,
            &board,
            "being merged",
            &[Status::Ready, Status::InProgress, Status::Review],
        );
        store
            .start_finalize(NewFinalize {
                queued: None,
                board_id: board.id,
                key: &merging.key,
                agent: "finalizer",
                pane_id: None,
                workspace_id: None,
                tab_id: None,
                token: "t",
                base_ref: Some("main"),
                head_ref: Some("scrum/demo/s-2"),
                worktree_path: None,
                source_checkout: None,
                auto_review: None,
                ahead: None,
            })
            .expect("start merge");

        let later = Timestamp::now() + SignedDuration::from_hours(49);
        let notices = run(&mut store, &board, later);
        assert!(aging_notices(&notices).is_empty(), "{notices:?}");
    }

    #[test]
    fn automatic_review_keeps_the_human_from_an_aging_reminder_until_it_stops() {
        let (mut store, board) = fixture();
        let asking = item_in(
            &mut store,
            &board,
            "asking a reviewer",
            &[Status::Ready, Status::InProgress, Status::Review],
        );
        store
            .start_auto_review(asking.id, None, FirstStep::Asking)
            .expect("automatic review");

        let accepting = item_in(
            &mut store,
            &board,
            "accepting",
            &[Status::Ready, Status::InProgress, Status::Review],
        );
        let review = NewReview {
            board_id: board.id,
            key: &accepting.key,
            reviewer_agent: "reviewer",
            agent_kind: "claude",
            instead_of: None,
            reviewer_pane: None,
            reviewer_workspace: None,
            reviewer_tab: None,
            token: "t",
            base_ref: None,
            head_ref: None,
            commit: None,
            auto_review: None,
            settled: &[],
        };
        store.start_review(review).expect("start review");
        store
            .finish_review(
                board.id,
                &accepting.key,
                ReviewVerdict::Approved,
                None,
                "t",
                true,
                EntryVerdicts::default(),
            )
            .expect("approve");

        let stopped = item_in(
            &mut store,
            &board,
            "stopped",
            &[Status::Ready, Status::InProgress, Status::Review],
        );
        store
            .start_auto_review(
                stopped.id,
                None,
                FirstStep::Stopped {
                    cause: crate::domain::StopCause::NoNewCommit,
                    note: None,
                },
            )
            .expect("stopped automatic review");

        let auto: Config = toml::from_str("[review]\nauto = true\n").expect("config");
        let later = Timestamp::now() + SignedDuration::from_hours(49);
        let notices = facilitate(
            &mut store,
            &board,
            &settings(),
            &auto,
            later,
            &TimeZone::UTC,
            &[],
        )
        .expect("facilitate");
        let aging = aging_notices(&notices);
        assert_eq!(aging.len(), 1, "{notices:?}");
        assert!(
            aging[0]
                .body
                .starts_with(&format!("{} stopped has been in review", stopped.key)),
            "{}",
            aging[0].body
        );
    }

    #[test]
    fn processes_that_sync_at_the_same_time_remind_of_aging_once() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        item_in(
            &mut store,
            &board,
            "stuck work",
            &[Status::Ready, Status::InProgress],
        );
        let later = Timestamp::now() + SignedDuration::from_hours(49);
        let sync = |now| {
            let mut store = Store::open(&path).expect("store");
            let notices = run(&mut store, &board, now);
            aging_notices(&notices).len()
        };
        let reminded: usize = std::thread::scope(|scope| {
            let syncs: Vec<_> = (0..6).map(|_| scope.spawn(|| sync(later))).collect();
            let counts = syncs.into_iter().map(|sync| sync.join().expect("sync"));
            counts.sum()
        });
        assert_eq!(reminded, 1);
        assert_eq!(
            sync(later + SignedDuration::from_hours(1)),
            0,
            "a restarted process does not repeat it"
        );
    }

    #[test]
    fn an_impediment_is_escalated_once_and_recorded() {
        let (mut store, board) = fixture();
        let item = store
            .create_item(board.id, &new_item("deploy"), None)
            .unwrap();
        store.move_item(board.id, &item.key, Status::Ready).unwrap();
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .unwrap();
        store
            .block_item(board.id, &item.key, Some("waiting for API keys"), None)
            .unwrap();

        let soon = Timestamp::now() + SignedDuration::from_hours(1);
        assert!(
            run(&mut store, &board, soon)
                .iter()
                .all(|notice| notice.kind != NoticeKind::Escalation)
        );

        let later = Timestamp::now() + SignedDuration::from_hours(5);
        let notices = run(&mut store, &board, later);
        let escalations: Vec<&Notice> = notices
            .iter()
            .filter(|notice| notice.kind == NoticeKind::Escalation)
            .collect();
        assert_eq!(escalations.len(), 1, "{notices:?}");
        assert!(
            escalations[0]
                .body
                .contains("S-1 deploy has been blocked for 5h: waiting for API keys"),
            "{}",
            escalations[0].body
        );
        let events = store.events_for_item(item.id).unwrap();
        let escalated = events.last().expect("event");
        assert!(escalated.is(EventKind::Escalated));
        assert_eq!(escalated.note.as_deref(), Some("impediment for 5h"));
        let unchanged = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(
            unchanged.status,
            Status::Blocked,
            "the Facilitator never moves items"
        );
    }

    /// It can only be answered in front of that computer.
    #[test]
    fn an_approval_wait_at_another_machine_is_escalated_with_its_name() {
        let (mut store, board) = fixture();
        let dispatched = dispatched_to_mini(&mut store, &board);
        let there = store.get_item(board.id, &dispatched.key).unwrap().unwrap();
        let now = Timestamp::now();
        let dispatch = store.open_dispatch(there.id).unwrap().expect("a dispatch");
        let told = store
            .in_one_transaction(|handling| handling.agent_is(&dispatch, ToldStatus::Blocked, now));
        told.expect("handle");
        let escalations = |store: &mut Store, after: i64| -> Vec<String> {
            let notices = run(store, &board, now + SignedDuration::from_mins(after));
            let notices = notices.into_iter();
            let escalations = notices.filter(|it| it.kind == NoticeKind::Escalation);
            escalations.map(|notice| notice.body).collect()
        };
        assert_eq!(escalations(&mut store, 5), [""; 0]);
        let expected = format!(
            "{} {} has been waiting for approval for 11m (agent scrum-demo-s-1); \
             answer its prompt in Herdr on mini",
            there.key, there.title
        );
        assert_eq!(escalations(&mut store, 11), [expected]);
        assert_eq!(escalations(&mut store, 12), [""; 0], "once is enough");
    }

    #[test]
    fn an_approval_wait_in_review_is_escalated_as_well() {
        let (mut store, board) = fixture();
        let dispatched = dispatched_to_mini(&mut store, &board);
        let key = &dispatched.key;
        let item = store.move_item(board.id, key, Status::Review).unwrap();
        let now = Timestamp::now();
        let dispatch = store.open_dispatch(item.id).unwrap().expect("a dispatch");
        let told = store
            .in_one_transaction(|handling| handling.agent_is(&dispatch, ToldStatus::Blocked, now));
        told.expect("handle");
        let expected = format!(
            "{key} {}: agent scrum-demo-s-1 has been waiting for approval for 11m; \
             answer its prompt in Herdr on mini",
            item.title
        );
        for (after, said) in [(5, vec![]), (11, vec![expected]), (12, vec![])] {
            let notices = run(&mut store, &board, now + SignedDuration::from_mins(after));
            let notices = notices.into_iter();
            let escalations = notices.filter(|it| it.kind == NoticeKind::Escalation);
            let escalations: Vec<String> = escalations.map(|notice| notice.body).collect();
            assert_eq!(escalations, said, "after {after} minutes");
        }
    }

    #[test]
    fn an_impediment_names_the_other_machine_until_the_item_is_taken_back() {
        let (mut store, board) = fixture();
        let sprint = store.start_sprint(board.id, "S1", 7, None).unwrap();
        let key = dispatched_to_mini(&mut store, &board).key;
        let there = store
            .set_item_sprint(board.id, &key, Some(sprint.id))
            .unwrap();
        store.set_goal_item(board.id, &key, true).unwrap();
        let dispatch = store.open_dispatch(there.id).unwrap().expect("a dispatch");
        let told = store.in_one_transaction(|handling| {
            handling.agent_is_impeded(&dispatch, Some("why?"), Timestamp::now())
        });
        told.expect("handle");
        let notices = |store: &mut Store, after: i64| -> [String; 2] {
            let now = Timestamp::now();
            let digest = standup_digest(store, &board, Some(&sprint), now, &[], &Config::default())
                .expect("digest");
            let digest = digest.body.lines().next().unwrap_or_default().to_string();
            let notices = run(store, &board, now + SignedDuration::from_hours(after));
            let mut escalations = notices
                .into_iter()
                .filter(|it| it.kind == NoticeKind::Escalation);
            [escalations.next().expect("an Escalation").body, digest]
        };
        let title = &there.title;
        assert_eq!(
            notices(&mut store, 5),
            [
                format!("{key} {title} has been blocked for 5h (on mini): why?"),
                format!("S1 · goal items 0/1 done · open: {key} (blocked, on mini)"),
            ]
        );

        store
            .take_back(board.id, std::slice::from_ref(&key))
            .unwrap();
        store
            .move_item(board.id, &key, Status::InProgress)
            .expect("go on here");
        store
            .block_item(board.id, &key, Some("why?"), None)
            .expect("block");
        // An Impediment is escalated once a day.
        let lasted = format_lasted(SignedDuration::from_hours(30));
        assert_eq!(
            notices(&mut store, 30),
            [
                format!("{key} {title} has been blocked for {lasted}: why?"),
                format!("S1 · goal items 0/1 done · open: {key} (blocked)"),
            ]
        );
    }

    /// A title is free text: what it says about a machine stays as it is, while the machine that
    /// the notice speaks about is shown by its alias.
    #[test]
    fn a_title_that_names_a_machine_keeps_it_while_the_machine_is_shown_by_its_alias() {
        let (mut store, board) = fixture();
        let key = dispatched_to_mini(&mut store, &board).key;
        let edit = crate::domain::ItemEdit {
            title: Some("fix mini bug".to_string()),
            kind: None,
            priority: None,
            points: None,
            difficulty: None,
            description: None,
            acceptance: None,
            labels: None,
            external_ref: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            machine: None,
            base_branch: None,
            parent: None,
        };
        store
            .update_item(board.id, &key, &edit, None)
            .expect("rename");
        store
            .block_item(board.id, &key, Some("waiting for mini"), None)
            .expect("block");
        let config: Config =
            toml::from_str("[machines.mini]\nalias = \"M6 主机\"\n").expect("config");
        let later = Timestamp::now() + SignedDuration::from_hours(5);
        let notices = facilitate(
            &mut store,
            &board,
            &settings(),
            &config,
            later,
            &TimeZone::UTC,
            &[],
        )
        .expect("facilitate");
        let notice = notices
            .iter()
            .find(|it| it.kind == NoticeKind::Escalation)
            .expect("an escalation");
        assert_eq!(
            notice.body,
            format!("{key} fix mini bug has been blocked for 5h (on mini): waiting for mini")
        );
        assert_eq!(
            notice.shown,
            format!("{key} fix mini bug has been blocked for 5h (on M6 主机): waiting for mini")
        );
    }

    /// The Main Machine does, and nobody plans a Sprint for a board that only has such items.
    #[test]
    fn nobody_is_told_here_about_an_item_from_another_machine() {
        let (mut store, board) = fixture();
        let later = Timestamp::now() + SignedDuration::from_hours(5);
        let told = |store: &mut Store, key: &str| {
            let blocked = store.block_item(board.id, key, Some("no key"), None);
            blocked.expect("block");
            let notices = run(store, &board, later);
            kinds(&notices)
        };
        let received = received_from_mac(&mut store, &board);
        assert_eq!(told(&mut store, &received.key), []);
        let own = store.create_item(board.id, &new_item("own"), None).unwrap();
        for status in [Status::Ready, Status::InProgress] {
            store.move_item(board.id, &own.key, status).unwrap();
        }
        assert_eq!(
            told(&mut store, &own.key),
            [NoticeKind::Escalation, NoticeKind::Reminder]
        );
    }

    #[test]
    fn the_standup_digest_goes_out_once_a_day_with_an_active_sprint() {
        let (mut store, board) = fixture();
        let sprint = store
            .start_sprint(board.id, "S1", 7, Some("Ship it"))
            .unwrap();
        let item = store
            .create_item(board.id, &new_item("goal work"), Some(sprint.id))
            .unwrap();
        store.move_item(board.id, &item.key, Status::Ready).unwrap();

        let morning: Timestamp = format!("{}T09:30:00Z", sprint.starts_on).parse().unwrap();
        let first = run(&mut store, &board, morning);
        let standups: Vec<&Notice> = first
            .iter()
            .filter(|notice| notice.kind == NoticeKind::Standup)
            .collect();
        assert_eq!(standups.len(), 1, "{first:?}");
        assert!(
            standups[0]
                .body
                .starts_with("S1 · Ship it · goal items 0/1 done · open: S-1")
        );
        assert!(standups[0].body.contains("details: herdr-scrum standup"));

        let again = run(&mut store, &board, morning + SignedDuration::from_hours(2));
        assert!(!kinds(&again).contains(&NoticeKind::Standup));
    }

    #[test]
    fn the_no_sprint_reminder_names_the_configured_planner_key() {
        for (binding, expected) in [
            (
                "planner = \"K\"",
                "no sprint is active; plan the next one (`K` in the board, or \
                 `herdr-scrum sprint start`)",
            ),
            (
                "plan = \"Z\"\nplanner = \"P\"",
                "no sprint is active; plan the next one (`P` in the board, or \
                 `herdr-scrum sprint start`)",
            ),
            (
                "planner = \"\\t\"",
                "no sprint is active; plan the next one (`herdr-scrum sprint start`)",
            ),
        ] {
            let (mut store, board) = fixture();
            item_in(&mut store, &board, "work", &[Status::Ready]);
            let config: Config = toml::from_str(&format!("[keys]\n{binding}\n")).expect("config");
            let notices = facilitate(
                &mut store,
                &board,
                &settings(),
                &config,
                Timestamp::now(),
                &TimeZone::UTC,
                &[],
            )
            .expect("facilitate");
            let reminder = notices
                .iter()
                .find(|notice| notice.kind == NoticeKind::Reminder)
                .expect("a reminder");
            assert_eq!(reminder.body, expected, "{binding}");
        }
    }

    #[test]
    fn a_sprint_name_with_spaces_is_quoted_in_the_reminder_commands() {
        let reminder = Reminder::HoldSprintEvents {
            sprint: "Sprint One".to_string(),
            review: true,
            retro: true,
        };
        let text = reminder_text(&reminder, &Keymap::default());
        assert!(
            text.contains("`herdr-scrum sprint review --sprint 'Sprint One'`"),
            "{text}"
        );
        assert!(
            text.contains("`herdr-scrum retro write --sprint 'Sprint One'`"),
            "{text}"
        );
    }

    #[test]
    fn the_reminder_text_keeps_the_sprint_name_unquoted() {
        let text = reminder_text(
            &Reminder::HoldSprintEvents {
                sprint: "Sprint One".to_string(),
                review: true,
                retro: true,
            },
            &Keymap::default(),
        );
        assert!(text.starts_with("sprint Sprint One is over"), "{text}");
        assert!(
            text.contains("`herdr-scrum sprint review --sprint 'Sprint One'`"),
            "{text}"
        );
        assert!(
            text.contains("`herdr-scrum retro write --sprint 'Sprint One'`"),
            "{text}"
        );

        let text = reminder_text(
            &Reminder::HoldSprintEvents {
                sprint: "O'Brien".to_string(),
                review: true,
                retro: false,
            },
            &Keymap::default(),
        );
        assert!(text.starts_with("sprint O'Brien is over"), "{text}");
        assert!(
            text.contains("`herdr-scrum sprint review --sprint 'O'\\''Brien'`"),
            "{text}"
        );
        assert!(!text.contains("retro write"), "{text}");
    }

    #[test]
    fn an_ordinary_sprint_name_is_not_quoted_in_the_reminder_commands() {
        let text = reminder_text(
            &Reminder::HoldSprintEvents {
                sprint: "S1".to_string(),
                review: true,
                retro: true,
            },
            &Keymap::default(),
        );
        assert!(
            text.contains("`herdr-scrum sprint review --sprint S1`"),
            "{text}"
        );
        assert!(
            text.contains("`herdr-scrum retro write --sprint S1`"),
            "{text}"
        );
        assert!(!text.contains("'S1'"), "{text}");
    }

    #[test]
    fn the_reminder_commands_run_as_they_are_shown() {
        use std::process::Command;

        use crate::process;
        use crate::test_fake::write_fake;

        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).expect("bin");
        let args = dir.path().join("args");
        write_fake(
            bin.join("herdr-scrum"),
            format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n", args.display()),
        );
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var_os("PATH").expect("PATH").to_string_lossy()
        );
        for sprint in ["S1", "Sprint One", "O'Brien", "a;echo no"] {
            let text = reminder_text(
                &Reminder::HoldSprintEvents {
                    sprint: sprint.to_string(),
                    review: true,
                    retro: true,
                },
                &Keymap::default(),
            );
            let commands: Vec<&str> = text
                .split('`')
                .skip(1)
                .step_by(2)
                .filter(|part| part.contains("--sprint"))
                .collect();
            assert_eq!(commands.len(), 2, "{text}");
            for command in commands {
                let output =
                    process::output(Command::new("sh").arg("-c").arg(command).env("PATH", &path))
                        .expect("run");
                assert!(output.status.success(), "{command}: {output:?}");
                let shown = std::fs::read_to_string(&args).expect("args");
                let shown: Vec<&str> = shown.lines().collect();
                let at = shown
                    .iter()
                    .position(|arg| *arg == "--sprint")
                    .expect("--sprint");
                assert_eq!(shown.get(at + 1), Some(&sprint), "{command}: {shown:?}");
            }
        }
    }

    #[test]
    fn reminders_follow_the_sprint_cadence_until_the_events_are_held() {
        let (mut store, board) = fixture();
        let sprint = store.start_sprint(board.id, "S1", 1, None).unwrap();
        store
            .create_item(board.id, &new_item("work"), Some(sprint.id))
            .unwrap();
        store.move_item(board.id, "S-1", Status::Ready).unwrap();
        let today: Timestamp = format!("{}T10:00:00Z", sprint.starts_on).parse().unwrap();
        let notices = run(&mut store, &board, today);
        let ending: Vec<&Notice> = notices
            .iter()
            .filter(|notice| notice.kind == NoticeKind::Reminder)
            .collect();
        assert_eq!(ending.len(), 1);
        assert!(
            ending[0].body.starts_with("sprint S1 ends today"),
            "{}",
            ending[0].body
        );

        store.close_sprint(board.id).unwrap();
        let next_day = Timestamp::now() + SignedDuration::from_hours(24);
        let notices = run(&mut store, &board, next_day);
        let bodies: Vec<&str> = notices
            .iter()
            .filter(|notice| notice.kind == NoticeKind::Reminder)
            .map(|notice| notice.body.as_str())
            .collect();
        assert_eq!(bodies.len(), 2, "{bodies:?}");
        assert!(bodies[0].contains("Sprint Review and Retrospective have not been held"));
        assert!(bodies[1].starts_with("no sprint is active"));
        assert!(run(&mut store, &board, next_day).is_empty(), "once a day");

        store
            .record_scrum_event_held(sprint.id, crate::domain::ScrumEvent::SprintReview)
            .unwrap();
        store
            .record_scrum_event_held(sprint.id, crate::domain::ScrumEvent::Retrospective)
            .unwrap();
        let day_after = next_day + SignedDuration::from_hours(24);
        let bodies: Vec<String> = run(&mut store, &board, day_after)
            .into_iter()
            .map(|notice| notice.body)
            .collect();
        assert_eq!(
            bodies.len(),
            1,
            "only the no-sprint reminder is left: {bodies:?}"
        );
        assert!(bodies[0].starts_with("no sprint is active"));
    }

    /// Record that this computer, `mini`, has just heard from the Hub when the others were
    /// there last: `air` and `studio`, so many minutes ago.
    fn hear_from_hub(store: &mut Store, air: i64, studio: i64) {
        let now = Timestamp::now();
        let mut link = HubLink::sample(now);
        for (row, minutes) in [(0, air), (2, studio)] {
            link.machines[row].last_seen_at = Some(now - SignedDuration::from_mins(minutes));
            link.machines[row].online = minutes < 3;
        }
        store
            .connect_hub(&link.machine_id, &link.name, true, &link.machines)
            .expect("connect");
    }

    const IN_PROGRESS: &[Status] = &[Status::Ready, Status::InProgress];

    /// Items for these Machines, each moved to the statuses next to it.
    fn assign(store: &mut Store, board: &Board, items: &[(&str, &[Status])]) {
        for (machine, statuses) in items {
            let mut new = new_item("work");
            new.machine = Some(machine.to_string());
            let key = store.create_item(board.id, &new, None).expect("item").key;
            for status in *statuses {
                store.move_item(board.id, &key, *status).expect("move");
            }
        }
    }

    /// What the human is told about Machines by a sync now and by one two minutes later. Only
    /// the second one can be sure that a Machine does not just come back.
    fn told_of_machines(store: &mut Store, board: &Board) -> Vec<String> {
        let now = Timestamp::now();
        let mut told = Vec::new();
        for now in [now, now + SignedDuration::from_mins(2)] {
            let bodies = run(store, board, now).into_iter().map(|notice| notice.body);
            told.extend(bodies.filter(|body| body.contains("offline")));
        }
        told
    }

    #[test]
    fn a_machine_that_is_offline_for_too_long_is_reported_once_with_all_its_work() {
        use Status::{Blocked, InProgress, Ready, Review};

        let (mut store, board) = fixture();
        assign(
            &mut store,
            &board,
            &[
                ("studio", IN_PROGRESS),
                ("studio", &[Ready, InProgress, Blocked]),
                ("air", IN_PROGRESS),
                ("studio", &[Ready, InProgress, Review]),
                ("studio", &[Ready]),
                ("vps", IN_PROGRESS),
                ("mini", IN_PROGRESS),
                ("studio", &[]),
            ],
        );
        // Without a connection to the Hub nobody knows, as before.
        assert_eq!(told_of_machines(&mut store, &board), [""; 0]);
        hear_from_hub(&mut store, 0, 20);
        assert_eq!(told_of_machines(&mut store, &board), [""; 0]);

        hear_from_hub(&mut store, 0, 29);
        let told = told_of_machines(&mut store, &board);
        let expected = "studio, which works on S-1, S-2, has been offline for 31m; \
                        check whether it is on and connected";
        assert_eq!(told, [expected]);

        // It was back in between, and so the time begins again.
        hear_from_hub(&mut store, 0, 0);
        assert_eq!(told_of_machines(&mut store, &board), [""; 0]);
        hear_from_hub(&mut store, 45, 10);
        let told = told_of_machines(&mut store, &board);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].starts_with("air, which works on S-3, "), "{told:?}");
        hear_from_hub(&mut store, 0, 40);
        assert_eq!(told_of_machines(&mut store, &board).len(), 1);
    }

    #[test]
    fn a_machine_that_items_wait_for_in_the_start_queue_is_reported_as_well() {
        let (mut store, board) = fixture();
        let ready = &IN_PROGRESS[..1];
        let items: [(&str, &[Status]); 4] = [
            ("studio", ready),
            ("studio", ready),
            ("studio", ready),
            ("studio", IN_PROGRESS),
        ];
        assign(&mut store, &board, &items);
        store
            .add_dependency(board.id, "S-3", "S-4")
            .expect("depend");
        hear_from_hub(&mut store, 0, 29);
        let claude = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: None,
        };
        // S-1 is just Ready, and S-3 does not wait for the Machine yet.
        let keys = ["S-2", "S-3"].map(str::to_string);
        store.queue_starts(board.id, &keys, claude).expect("queue");
        let told = told_of_machines(&mut store, &board);
        let expected = "studio, which works on S-4 and is to start S-2, has been offline for 31m; \
                        check whether it is on and connected";
        assert_eq!(told, [expected]);
        // It waits, and nobody has to do anything about the item.
        assert_eq!(store.start_queue(board.id).expect("queue").len(), 2);

        hear_from_hub(&mut store, 0, 0);
        for status in [Status::Review, Status::Done] {
            store.move_item(board.id, "S-4", status).expect("move");
        }
        hear_from_hub(&mut store, 0, 31);
        let told = told_of_machines(&mut store, &board);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].starts_with("studio, which is to start S-2, S-3, has"),
            "{told:?}"
        );
        assert_eq!(told_of_machines(&mut store, &board), [""; 0]);
    }

    #[test]
    fn a_machine_is_reported_once_however_often_the_board_is_synced() {
        let (mut store, board) = fixture();
        assign(&mut store, &board, &[("studio", IN_PROGRESS)]);
        hear_from_hub(&mut store, 0, 45);
        assert_eq!(told_of_machines(&mut store, &board).len(), 1);
        let marks = store.facilitator_marks(board.id).expect("marks");
        assert_eq!(told_of_machines(&mut store, &board), [""; 0]);
        // Work that comes there later is no news about the Machine.
        assign(&mut store, &board, &[("studio", IN_PROGRESS)]);
        assert_eq!(told_of_machines(&mut store, &board), [""; 0]);
        assert_eq!(store.facilitator_marks(board.id).expect("marks"), marks);
    }

    #[test]
    fn processes_that_sync_at_the_same_time_report_a_machine_once() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let work = [("studio", IN_PROGRESS), ("studio", IN_PROGRESS)];
        assign(&mut store, &board, &work);
        hear_from_hub(&mut store, 0, 45);
        let now = Timestamp::now();
        let sync = |now| {
            let mut store = Store::open(&path).expect("store");
            let notices = run(&mut store, &board, now).into_iter();
            notices.filter(|it| it.body.contains("offline")).count()
        };
        assert_eq!(sync(now), 0);
        let later = now + SignedDuration::from_mins(2);
        let told: usize = std::thread::scope(|scope| {
            let syncs: Vec<_> = (0..6).map(|_| scope.spawn(|| sync(later))).collect();
            let told = syncs.into_iter().map(|sync| sync.join().expect("sync"));
            told.sum()
        });
        assert_eq!(told, 1);
    }

    /// This computer cannot tell then who else is.
    #[test]
    fn nobody_is_reported_while_this_computer_does_not_reach_the_hub() {
        let (mut store, board) = fixture();
        assign(&mut store, &board, &[("studio", IN_PROGRESS)]);
        hear_from_hub(&mut store, 0, 25);
        assert_eq!(told_of_machines(&mut store, &board), [""; 0]);
        for minutes in [3, 30, 600] {
            let later = Timestamp::now() + SignedDuration::from_mins(minutes);
            let notices = run(&mut store, &board, later);
            let told = notices.iter().any(|it| it.body.contains("offline"));
            assert!(!told, "{minutes}: {notices:?}");
        }
    }

    #[test]
    fn an_offline_machine_changes_nothing_about_its_items() {
        let (mut store, board) = fixture();
        let work = [
            ("studio", IN_PROGRESS),
            ("studio", IN_PROGRESS),
            ("studio", &IN_PROGRESS[..1]),
        ];
        assign(&mut store, &board, &work);
        let config: Config = toml::from_str("[wip_limits]\nin_progress = 1").expect("config");
        let look = |store: &Store| {
            let filter = ItemFilter {
                status: None,
                sprint: SprintFilter::All,
                include_archived: true,
            };
            (
                format!("{:?}", store.list_items(board.id, filter).expect("items")),
                store.last_event_id().expect("events"),
                exceeded_limits(store, &board, &config).expect("limits"),
            )
        };
        hear_from_hub(&mut store, 0, 0);
        let online = look(&store);
        assert_eq!(online.2.len(), 1);
        hear_from_hub(&mut store, 0, 45);
        assert_eq!(told_of_machines(&mut store, &board).len(), 1);
        assert_eq!(look(&store), online);
        for facilitator in [false, true] {
            let config = format!("[facilitator]\nenabled = {facilitator}");
            let config = toml::from_str(&config).expect("config");
            let turns = your_turns(&store, &board, &config).expect("turns");
            assert!(turns.is_empty(), "{turns:?}");
        }
    }

    /// Only its Main Machine tells the human about a Shared Board.
    #[test]
    fn a_copy_of_the_board_reports_no_machine() {
        let (mut store, board) = fixture();
        assign(&mut store, &board, &[("studio", IN_PROGRESS)]);
        hear_from_hub(&mut store, 0, 45);
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("copy.db");
        let copy = store.copy_of_board(board.id).expect("copy");
        std::fs::write(&path, copy.database).expect("write");
        let mut copy = Store::open(&path).expect("open the copy");
        assert_eq!(copy.work_by_machine(board.id).expect("work").len(), 1);
        assert_eq!(told_of_machines(&mut copy, &board), [""; 0]);
        assert_eq!(told_of_machines(&mut store, &board).len(), 1);
    }

    /// What was dispatched to another Machine and has not started there counts for its limit,
    /// as the Facilitator's step sees it.
    #[test]
    fn a_machine_counts_what_is_on_its_way_to_it() {
        use crate::domain::dispatch::{NewDispatch, StartPayload};
        use crate::store::connect_to_sample_hub;
        use crate::test_dispatch::TestDispatch;

        let (mut store, board) = fixture();
        connect_to_sample_hub(&mut store);
        store.share_board(board.id, "b_1").expect("share");
        assign(
            &mut store,
            &board,
            &[("air", IN_PROGRESS), ("air", IN_PROGRESS)],
        );
        let mut new = new_item("on its way");
        new.machine = Some("air".to_string());
        let sent = store.create_item(board.id, &new, None).expect("item");
        store
            .move_item(board.id, &sent.key, Status::Ready)
            .expect("ready");
        let start = TestDispatch {
            key: sent.key,
            ..TestDispatch::default()
        };
        let start: StartPayload = serde_json::from_value(start.start()).expect("a start");
        store
            .in_one_transaction(|handling| {
                handling.dispatch(NewDispatch {
                    board_id: board.id,
                    machine: "air",
                    start: &start,
                    file: None,
                    replaces: None,
                    turn: None,
                })
            })
            .expect("dispatch");
        let config: Config =
            toml::from_str("[wip_limits]\nin_progress = 5\n[wip_limits.machines]\nair = 2")
                .expect("config");
        let exceeded = exceeded_limits(&store, &board, &config).expect("limits");
        assert_eq!(exceeded.len(), 1);
        assert_eq!(
            (
                exceeded[0].machine.as_deref(),
                exceeded[0].count,
                exceeded[0].limit,
                exceeded[0].includes_dispatched,
            ),
            (Some("air"), 3, 2, true)
        );
        assert_eq!(
            exceeded[0].warning().to_string(),
            "air has 3 item(s) In Progress or on their way; the WIP limit there is 2"
        );
    }

    #[test]
    fn backlog_refinement_is_reminded_once_a_day_with_counts_and_top_three() {
        let (mut store, board) = fixture();
        store.start_sprint(board.id, "S1", 7, None).unwrap();
        let ready = store
            .create_item(board.id, &new_item("startable"), None)
            .unwrap();
        store
            .move_item(board.id, &ready.key, Status::Ready)
            .unwrap();

        let mut high = new_item("Fix login");
        high.priority = 1;
        high.points = None;
        store.create_item(board.id, &high, None).unwrap();
        let mut middle = new_item("Add search");
        middle.acceptance = Some("- finds items".to_string());
        middle.points = None;
        store.create_item(board.id, &middle, None).unwrap();
        let mut third = new_item("Clean up");
        third.priority = 3;
        third.acceptance = Some("- tidy".to_string());
        store.create_item(board.id, &third, None).unwrap();
        let mut low = new_item("Later");
        low.priority = 4;
        low.acceptance = Some("- later".to_string());
        store.create_item(board.id, &low, None).unwrap();

        let config: Config =
            toml::from_str("[dor]\nrequire_acceptance = true\nrequire_points = true\n")
                .expect("config");
        let run = |store: &mut Store, now| {
            facilitate(
                store,
                &board,
                &settings(),
                &config,
                now,
                &TimeZone::UTC,
                &[],
            )
            .expect("facilitate")
        };
        let look = |store: &Store| {
            let filter = ItemFilter {
                status: None,
                sprint: SprintFilter::All,
                include_archived: false,
            };
            format!("{:?}", store.list_items(board.id, filter).unwrap())
        };
        let now = Timestamp::now();
        let before = look(&store);
        let events_before = store.last_event_id().unwrap();
        let notices = run(&mut store, now);
        let refine = refine_notices(&notices);
        assert_eq!(refine.len(), 1, "{notices:?}");
        assert_eq!(
            refine[0].body,
            "only 1 Ready item can start, and the Backlog has 4 items, 2 of them not meeting \
             the Definition of Ready: S-2 Fix login (no acceptance criteria, not estimated); \
             S-3 Add search (not estimated); S-4 Clean up; \
             refine one with `herdr-scrum item refine KEY`"
        );
        assert_eq!(look(&store), before, "no item changes");
        assert_eq!(
            store.last_event_id().unwrap(),
            events_before,
            "no item event is recorded"
        );
        let today = date_key(now.to_zoned_datetime(TimeZone::UTC).date());
        assert_eq!(
            store
                .facilitator_marks(board.id)
                .unwrap()
                .get(REFINE_MARK)
                .map(String::as_str),
            Some(today.as_str()),
            "the reminder is marked like the other daily ones"
        );

        assert!(
            refine_notices(&run(&mut store, now)).is_empty(),
            "at most once a day"
        );
        let next_day = run(&mut store, now + SignedDuration::from_hours(24));
        assert_eq!(refine_notices(&next_day).len(), 1, "again the next day");
    }

    #[test]
    fn backlog_refinement_is_off_at_zero_or_when_the_facilitator_is_off() {
        let (mut store, board) = fixture();
        store.start_sprint(board.id, "S1", 7, None).unwrap();
        store
            .create_item(board.id, &new_item("later"), None)
            .unwrap();
        let now = Timestamp::now();
        let config = Config::default();
        let notices = |store: &mut Store, settings: FacilitatorSettings| {
            facilitate(store, &board, &settings, &config, now, &TimeZone::UTC, &[]).unwrap()
        };
        let mut zero = settings();
        zero.refine_below = 0;
        assert!(refine_notices(&notices(&mut store, zero)).is_empty());
        let mut off = settings();
        off.enabled = false;
        assert!(refine_notices(&notices(&mut store, off)).is_empty());
    }

    #[test]
    fn backlog_refinement_needs_an_active_sprint() {
        let (mut store, board) = fixture();
        store
            .create_item(board.id, &new_item("later"), None)
            .unwrap();
        let notices = run(&mut store, &board, Timestamp::now());
        assert!(refine_notices(&notices).is_empty(), "{notices:?}");
    }

    #[test]
    fn backlog_refinement_needs_backlog_items() {
        let (mut store, board) = fixture();
        store.start_sprint(board.id, "S1", 7, None).unwrap();
        let item = store
            .create_item(board.id, &new_item("ready"), None)
            .unwrap();
        store.move_item(board.id, &item.key, Status::Ready).unwrap();
        let notices = run(&mut store, &board, Timestamp::now());
        assert!(refine_notices(&notices).is_empty(), "{notices:?}");
    }

    #[test]
    fn an_archived_board_gets_no_facilitator_notices() {
        let (mut store, board) = fixture();
        store.start_sprint(board.id, "S1", 1, None).unwrap();
        store
            .create_item(board.id, &new_item("later"), None)
            .unwrap();
        let archived = store.archive_board(board.id).unwrap();
        let notices = run(&mut store, &archived, Timestamp::now());
        assert!(notices.is_empty(), "{notices:?}");
    }

    #[test]
    fn backlog_refinement_skips_an_archived_board() {
        let (mut store, board) = fixture();
        store.start_sprint(board.id, "S1", 7, None).unwrap();
        store
            .create_item(board.id, &new_item("later"), None)
            .unwrap();
        let archived = store.archive_board(board.id).unwrap();
        let notices = run(&mut store, &archived, Timestamp::now());
        assert!(refine_notices(&notices).is_empty(), "{notices:?}");
        assert!(
            !store
                .facilitator_marks(board.id)
                .unwrap()
                .contains_key(REFINE_MARK)
        );
    }

    #[test]
    fn backlog_refinement_skips_a_board_without_recent_activity() {
        let (mut store, board) = fixture();
        store.start_sprint(board.id, "S1", 7, None).unwrap();
        store
            .create_item(board.id, &new_item("later"), None)
            .unwrap();
        let later = Timestamp::now() + SignedDuration::from_hours(8 * 24);
        let notices = run(&mut store, &board, later);
        assert!(refine_notices(&notices).is_empty(), "{notices:?}");
        assert!(
            !store
                .facilitator_marks(board.id)
                .unwrap()
                .contains_key(REFINE_MARK)
        );
    }

    #[test]
    fn backlog_refinement_does_not_count_queued_ready_items() {
        let (mut store, board) = fixture();
        store.start_sprint(board.id, "S1", 7, None).unwrap();
        store
            .create_item(board.id, &new_item("later"), None)
            .unwrap();
        let ready: Vec<String> = ["one", "two", "three"]
            .iter()
            .map(|title| {
                let item = store.create_item(board.id, &new_item(title), None).unwrap();
                store.move_item(board.id, &item.key, Status::Ready).unwrap();
                item.key
            })
            .collect();
        let now = Timestamp::now();
        assert!(
            refine_notices(&run(&mut store, &board, now)).is_empty(),
            "three can start"
        );
        let claude = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: None,
        };
        store
            .queue_starts(board.id, &ready[..1], claude)
            .expect("queue");
        let notices = run(&mut store, &board, now);
        let refine = refine_notices(&notices);
        assert_eq!(refine.len(), 1, "{notices:?}");
        assert!(
            refine[0].body.starts_with("only 2 Ready items can start"),
            "{}",
            refine[0].body
        );
    }

    #[test]
    fn backlog_refinement_without_dor_lists_only_the_counts_and_top_items() {
        let (mut store, board) = fixture();
        store.start_sprint(board.id, "S1", 7, None).unwrap();
        store
            .create_item(board.id, &new_item("First"), None)
            .unwrap();
        let mut important = new_item("Important");
        important.priority = 1;
        store.create_item(board.id, &important, None).unwrap();
        let notices = run(&mut store, &board, Timestamp::now());
        let refine = refine_notices(&notices);
        assert_eq!(refine.len(), 1, "{notices:?}");
        assert_eq!(
            refine[0].body,
            "no Ready item can start, and the Backlog has 2 items: S-2 Important; S-1 First; \
             refine one with `herdr-scrum item refine KEY`"
        );
        assert!(!refine[0].body.contains("Definition of Ready"));
    }
}
