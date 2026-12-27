//! The Facilitator step of every sync.
//!
//! Applies the rules in [`crate::domain::facilitator`] to one board: records
//! Escalations as item events, keeps board-level reminder marks, and returns
//! the notices to send. Per ADR 0001 it never changes an item's status,
//! order, points or Sprint scope, and never messages an agent.

use std::collections::HashMap;

use anyhow::Context;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::Serialize;

use crate::config::FacilitatorSettings;
use crate::domain::facilitator::{
    CadenceInput, Escalation, EscalationKind, EscalationThresholds, Reminder, STANDUP_MARK,
    approval_escalation_due, cadence_due, date_key, escalation_due, format_lasted, standup_due,
};
use crate::domain::{Board, EventKind, Item, Sprint, Status};
use crate::store::{ItemFilter, SprintFilter, Store};

use super::flow::overdue_message;
use super::standup::{StandupReport, attach_sprint_goal, build_standup_report};

/// One message for the human.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub board: String,
    pub kind: NoticeKind,
    pub body: String,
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
/// `auto_close` is `[sprint] auto_close`. `agent_status` maps pane ids to Herdr
/// agent statuses for the standup digest. Escalations are recorded before they are returned, so a failed
/// notification is not retried; reminder marks likewise.
///
/// The Background Timer, a `sync --watch` and a `sync` by hand can get here at
/// the same moment. One after the other, each sees what the one before it said.
pub fn facilitate(
    store: &mut Store,
    board: &Board,
    settings: &FacilitatorSettings,
    auto_close: bool,
    now: Timestamp,
    tz: &TimeZone,
    agent_status: &HashMap<String, String>,
) -> anyhow::Result<Vec<Notice>> {
    let _lock = super::sync::lock(store, "facilitator").context("lock the Facilitator")?;
    let mut notices = Vec::new();
    escalate(store, board, settings, now, &mut notices)?;

    let local = now.to_zoned_datetime(tz.clone());
    let active = store.current_sprint(board.id)?;
    let mut marks = store.facilitator_marks(board.id)?;

    if standup_due(
        local.datetime(),
        settings.standup_at,
        &marks,
        active.is_some(),
    ) {
        let digest = standup_digest(store, board, active.as_ref(), now, agent_status)?;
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
        auto_close,
        last_finished: last_finished.as_ref(),
        last_activity,
    };
    for due in cadence_due(&input, &marks) {
        store.set_facilitator_mark(board.id, due.mark_key, &due.mark_value)?;
        notices.push(notice(
            board,
            NoticeKind::Reminder,
            reminder_text(&due.reminder),
        ));
    }
    Ok(notices)
}

fn escalate(
    store: &mut Store,
    board: &Board,
    settings: &FacilitatorSettings,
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
        notices.push(notice(
            board,
            NoticeKind::Escalation,
            escalation_text(&item, &escalation),
        ));
    }
    for wait in store.waiting_agents(board.id)? {
        let Ok(since) = wait.since.parse::<Timestamp>() else {
            continue;
        };
        let events = store.events_for_item(wait.item_id)?;
        let Some(lasted) = approval_escalation_due(since, &events, now, &thresholds) else {
            continue;
        };
        let (role, agent) = (wait.role, &wait.agent);
        let lasted = format!(
            "{} for {}",
            EscalationKind::WaitingForApproval.as_str(),
            format_lasted(lasted)
        );
        let note = format!("{role} {agent} {lasted}");
        store.record_item_event(board.id, &wait.key, EventKind::Escalated, Some(&note))?;
        let text = format!(
            "{} {}: {role} {agent} has been {lasted}; answer its prompt in Herdr",
            wait.key, wait.title
        );
        notices.push(notice(board, NoticeKind::Escalation, text));
    }
    Ok(())
}

/// Says how long it has lasted and what the human can do.
fn escalation_text(item: &Item, escalation: &Escalation) -> String {
    let lasted = format_lasted(escalation.lasted);
    match escalation.kind {
        EscalationKind::WaitingForApproval => format!(
            "{} {} has been waiting for approval for {lasted}{}; answer its prompt in Herdr",
            item.key,
            item.title,
            item.agent_name
                .as_deref()
                .map(|agent| format!(" (agent {agent})"))
                .unwrap_or_default()
        ),
        EscalationKind::Impediment => format!(
            "{} {} has been blocked for {lasted}{}",
            item.key,
            item.title,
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
    agent_status: &HashMap<String, String>,
) -> anyhow::Result<String> {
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
    let mut report = build_standup_report(&items, &events, agent_status, now, cutoff);
    attach_sprint_goal(&mut report, sprint, &items, agent_status);
    let review = items
        .iter()
        .filter(|item| item.status == Status::Review)
        .count();
    Ok(render_digest(sprint, &report, review))
}

fn render_digest(sprint: Option<&Sprint>, report: &StandupReport, review: usize) -> String {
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
                    .map(|item| match item.status {
                        Status::Blocked => format!("{} (blocked)", item.key),
                        _ => item.key.clone(),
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

fn reminder_text(reminder: &Reminder) -> String {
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
            let mut missing = Vec::new();
            if *review {
                missing.push(format!("`herdr-scrum sprint review --sprint {sprint}`"));
            }
            if *retro {
                missing.push(format!("`herdr-scrum retro write --sprint {sprint}`"));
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
        Reminder::NoActiveSprint => "no sprint is active; plan the next one (`G` in the board, \
                                     or `herdr-scrum sprint start`)"
            .to_string(),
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

fn notice(board: &Board, kind: NoticeKind, body: String) -> Notice {
    Notice {
        board: board.slug.clone(),
        kind,
        body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ItemKind, NewItem};
    use jiff::SignedDuration;

    fn settings() -> FacilitatorSettings {
        FacilitatorSettings {
            enabled: true,
            standup_at: Some(jiff::civil::time(9, 0, 0, 0)),
            approval_after: SignedDuration::from_mins(10),
            impediment_after: SignedDuration::from_hours(4),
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
        }
    }

    fn run(store: &mut Store, board: &Board, now: Timestamp) -> Vec<Notice> {
        facilitate(
            store,
            board,
            &settings(),
            false,
            now,
            &TimeZone::UTC,
            &HashMap::new(),
        )
        .expect("facilitate")
    }

    fn kinds(notices: &[Notice]) -> Vec<NoticeKind> {
        notices.iter().map(|notice| notice.kind).collect()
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
    fn reminders_follow_the_sprint_cadence_until_the_events_are_held() {
        let (mut store, board) = fixture();
        let sprint = store.start_sprint(board.id, "S1", 1, None).unwrap();
        store
            .create_item(board.id, &new_item("work"), Some(sprint.id))
            .unwrap();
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
}
