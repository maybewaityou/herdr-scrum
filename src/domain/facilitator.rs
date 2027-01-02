//! The Facilitator's rules: when an Impediment or a Waiting for Approval is
//! escalated, when the human is told that a Machine with work on it is Offline,
//! when the daily standup digest is due, which Sprint event reminders a
//! board needs, and when the Backlog needs refinement.
//!
//! The rules are pure (data in, decisions out) so they can be tested without
//! SQLite, Herdr or the clock. The Facilitator only ever acts on these
//! decisions by notifying the human and recording its own events and marks;
//! it never changes the board (ADR 0001).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

use super::{
    BlockedBy, EventKind, HubLink, Item, ItemEvent, Presence, Sprint, SprintState, Status,
};

/// An Impediment is escalated again at most this often while it lasts.
pub const IMPEDIMENT_REPEAT_EVERY: SignedDuration = SignedDuration::from_hours(24);

/// Days of item activity that keep a board's "no sprint" style reminders on.
pub const ACTIVE_BOARD_DAYS: i64 = 7;

// ---------------------------------------------------------------------------
// Escalation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscalationKind {
    /// An agent halted at an approval or question prompt.
    WaitingForApproval,
    /// A blocker someone declared with `item block`.
    Impediment,
}

impl EscalationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EscalationKind::WaitingForApproval => "waiting for approval",
            EscalationKind::Impediment => "impediment",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Escalation {
    pub kind: EscalationKind,
    /// When the current Blocked period began.
    pub since: Timestamp,
    /// How long it has lasted at `now`.
    pub lasted: SignedDuration,
    /// The reason given when the item was blocked.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EscalationThresholds {
    pub approval_after: SignedDuration,
    pub impediment_after: SignedDuration,
}

/// Whether `item` needs an Escalation now.
///
/// `events` is the item's event log in chronological order. A Waiting for
/// Approval is escalated once per Blocked period (the agent resuming starts a
/// new period); an Impediment is escalated after its threshold and then at
/// most every [`IMPEDIMENT_REPEAT_EVERY`]. Earlier escalations are read back
/// from the log, so the Facilitator never repeats itself across restarts.
pub fn escalation_due(
    item: &Item,
    events: &[ItemEvent],
    now: Timestamp,
    thresholds: &EscalationThresholds,
) -> Option<Escalation> {
    if item.status != Status::Blocked || item.archived_at.is_some() {
        return None;
    }
    let start = events.iter().rev().find(|event| {
        event.to_status == Some(Status::Blocked) && event.from_status != Some(Status::Blocked)
    });
    let since = start
        .map(|event| event.at.as_str())
        .unwrap_or(item.updated_at.as_str())
        .parse::<Timestamp>()
        .ok()?;
    let lasted = now.duration_since(since);

    let (kind, threshold) = match item.blocked_by {
        Some(BlockedBy::Agent) => (
            EscalationKind::WaitingForApproval,
            thresholds.approval_after,
        ),
        Some(BlockedBy::Human) | None => (EscalationKind::Impediment, thresholds.impediment_after),
    };
    if lasted < threshold {
        return None;
    }

    let due = match (kind, last_escalation(events, since)) {
        (_, None) => true,
        (EscalationKind::WaitingForApproval, Some(_)) => false,
        (EscalationKind::Impediment, Some(at)) => now.duration_since(at) >= IMPEDIMENT_REPEAT_EVERY,
    };
    due.then(|| Escalation {
        kind,
        since,
        lasted,
        reason: start
            .and_then(|event| event.note.clone())
            .filter(|note| !note.trim().is_empty() && kind == EscalationKind::Impediment),
    })
}

/// How long an agent of an item in Review has been Waiting for Approval, if that
/// needs an Escalation now. As for an item in progress, each wait is escalated once.
///
/// The item keeps its status meanwhile, so [`escalation_due`] does not see it.
pub fn approval_escalation_due(
    since: Timestamp,
    events: &[ItemEvent],
    now: Timestamp,
    thresholds: &EscalationThresholds,
) -> Option<SignedDuration> {
    let lasted = now.duration_since(since);
    (lasted >= thresholds.approval_after && last_escalation(events, since).is_none())
        .then_some(lasted)
}

/// When an item was last escalated, if that was not before `since`. The status of an
/// item cannot be Review and Blocked as well, so this is about the same wait.
fn last_escalation(events: &[ItemEvent], since: Timestamp) -> Option<Timestamp> {
    events
        .iter()
        .filter(|event| event.is(EventKind::Escalated))
        .filter_map(|event| event.at.parse::<Timestamp>().ok())
        .filter(|at| *at >= since)
        .max()
}

// ---------------------------------------------------------------------------
// WIP aging reminders
// ---------------------------------------------------------------------------

/// The statuses whose aging is reminded about, in the words of a reminder: `in progress`
/// and `in review`. `None` for others; Blocked has Impediments, and the rest are not
/// work in flight.
pub fn aging_status(status: Status) -> Option<&'static str> {
    match status {
        Status::InProgress => Some("in progress"),
        Status::Review => Some("in review"),
        _ => None,
    }
}

/// The note of the `escalated` event that an aging reminder leaves: the status and how
/// long it has lasted.
pub fn aging_note(status: Status, lasted: SignedDuration) -> String {
    match aging_status(status) {
        Some(phrase) => format!("aging: {phrase} for {}", format_lasted(lasted)),
        None => format!("aging for {}", format_lasted(lasted)),
    }
}

/// Whether the human was already reminded that the item stayed too long in `status`
/// during this visit, which began when it last entered the status, or at `since` when
/// there is no such event. Other Escalations, such as one about an Impediment, are about
/// something else.
pub fn aging_escalated(events: &[ItemEvent], since: Timestamp, status: Status) -> bool {
    let Some(phrase) = aging_status(status) else {
        return false;
    };
    let prefix = format!("aging: {phrase} ");
    let is_aging = |event: &ItemEvent| {
        event.is(EventKind::Escalated)
            && event
                .note
                .as_deref()
                .is_some_and(|note| note.starts_with(&prefix))
    };
    let entry = events.iter().rposition(|event| {
        event.to_status == Some(status) && event.from_status.is_some_and(|from| from != status)
    });
    match entry {
        // The order of the events tells the visits apart, also when two are in the same
        // second.
        Some(index) => events[index + 1..].iter().any(is_aging),
        None => events
            .iter()
            .filter(|event| is_aging(event))
            .filter_map(|event| event.at.parse::<Timestamp>().ok())
            .any(|at| at >= since),
    }
}

/// `20s`, `12m`, `4h`, `4h 30m`, `2d 3h`. Under a minute it counts seconds.
pub fn format_lasted(lasted: SignedDuration) -> String {
    let seconds = lasted.as_secs().max(0);
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let mins = seconds / 60;
    match (mins / (24 * 60), (mins / 60) % 24, mins % 60) {
        (0, 0, m) => format!("{m}m"),
        (0, h, 0) => format!("{h}h"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, 0, _) => format!("{d}d"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

/// The same, with seconds for what may have been only a moment ago.
pub fn format_age(age: SignedDuration) -> String {
    format_lasted(age)
}

/// The duration that [`format_lasted`] wrote, such as `12s`, `12m`, `4h`, `4h 30m`, `2d` or
/// `2d 3h`, and the `0m` that older versions wrote for less than a minute. `None` for anything
/// else.
pub fn parse_lasted(text: &str) -> Option<SignedDuration> {
    let mut seconds: i64 = 0;
    for part in text.split(' ') {
        let mut chars = part.chars();
        let unit = chars.next_back()?;
        let number = chars.as_str();
        if number.is_empty() || !number.chars().all(|it| it.is_ascii_digit()) {
            return None;
        }
        let unit = match unit {
            's' => 1,
            'm' => 60,
            'h' => 60 * 60,
            'd' => 24 * 60 * 60,
            _ => return None,
        };
        let count: i64 = number.parse().ok()?;
        seconds = seconds.checked_add(count.checked_mul(unit)?)?;
    }
    let lasted = SignedDuration::from_secs(seconds);
    let written = format_lasted(lasted) == text;
    (written || (text == "0m" && seconds == 0)).then_some(lasted)
}

// ---------------------------------------------------------------------------
// Machines that are Offline
// ---------------------------------------------------------------------------

/// A Machine with work on it may be Offline for this long before the human is told.
pub const OFFLINE_AFTER: SignedDuration = SignedDuration::from_mins(30);

/// How long the Facilitator has to have seen a Machine Offline before it says so.
///
/// While the Hub does not run, it hears from nobody. Once it is back, every Machine seems
/// to have been Offline all that time, until it has reported again. That takes a minute.
pub const OFFLINE_SEEN_FOR: SignedDuration = SignedDuration::from_mins(2);

/// A Machine that is Offline while items are being worked on there, or wait for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfflineWork<'a> {
    pub machine: &'a str,
    /// When the Hub last heard from it.
    pub since: Timestamp,
    /// How long ago that was.
    pub lasted: SignedDuration,
    /// The items there.
    pub keys: &'a [String],
    /// Those in the Start Queue that wait for nothing but this Machine.
    pub waiting: &'a [String],
}

/// The Machines among those in `work` and `waiting` that are Offline `now`, by name. `work` has
/// the keys of the items that are being worked on on each Machine, and `waiting` those of the
/// items that are dispatched there as soon as possible.
///
/// If this computer has not heard from the Hub lately, it does not know of any. If the human has
/// sent one away, they know that nothing starts there. What is still at work there is to be
/// finished there, so they hear of that as usual.
pub fn offline_work<'a>(
    work: &'a BTreeMap<String, Vec<String>>,
    waiting: &'a BTreeMap<String, Vec<String>>,
    hub: &'a HubLink,
    now: Timestamp,
) -> impl Iterator<Item = OfflineWork<'a>> {
    let names: BTreeSet<&String> = work.keys().chain(waiting.keys()).collect();
    names.into_iter().filter_map(move |name| {
        let Presence::Offline(lasted) = hub.presence(name, now) else {
            return None;
        };
        let keys = |machines: &'a BTreeMap<String, Vec<String>>| {
            machines.get(name).map(Vec::as_slice).unwrap_or_default()
        };
        let is_gone = hub.away(name).is_some_and(|away| !away.keep);
        if is_gone && keys(work).is_empty() {
            return None;
        }
        Some(OfflineWork {
            machine: name,
            since: hub.machine(name)?.last_seen_at?,
            lasted,
            keys: keys(work),
            waiting: if is_gone { &[] } else { keys(waiting) },
        })
    })
}

/// What the Facilitator does about an [`OfflineWork`], with the value of the mark that it
/// leaves for that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfflineStep {
    /// Remember that it was seen.
    Note(String),
    /// Tell the human.
    Tell(String),
}

impl OfflineWork<'_> {
    const TOLD: &'static str = "told";

    /// Whether it has lasted long enough for the human to hear of it.
    pub fn is_too_long(&self) -> bool {
        self.lasted >= OFFLINE_AFTER
    }

    pub fn mark_key(&self) -> String {
        format!("offline:{}", self.machine)
    }

    /// What to do `now`, given the `mark` that an earlier sync has left.
    ///
    /// The human is told once until the Machine is back. The mark says since when it was
    /// Offline, so it does not count any more once the Hub has heard from the Machine.
    pub fn step(&self, mark: Option<&str>, now: Timestamp) -> Option<OfflineStep> {
        let since = self.since.to_string();
        let mark = mark.and_then(|mark| mark.split_once(' '));
        let seen = mark.filter(|(of, _)| *of == since).map(|(_, seen)| seen);
        if seen == Some(Self::TOLD) {
            return None;
        }
        let Some(seen_at) = seen.and_then(|at| at.parse::<Timestamp>().ok()) else {
            return Some(OfflineStep::Note(format!("{since} {now}")));
        };
        let is_due = self.is_too_long() && now.duration_since(seen_at) >= OFFLINE_SEEN_FOR;
        is_due.then(|| OfflineStep::Tell(format!("{since} {}", Self::TOLD)))
    }
}

// ---------------------------------------------------------------------------
// Daily standup
// ---------------------------------------------------------------------------

/// Mark key holding the local date the standup digest last went out.
pub const STANDUP_MARK: &str = "standup";

/// Whether the daily standup digest is due at local time `now`.
///
/// It is due once `standup_at` has passed on a day it has not been sent; a
/// poll that missed the exact minute (the machine slept) catches up later the
/// same day. Nothing is sent without an active sprint.
pub fn standup_due(
    now: DateTime,
    standup_at: Option<Time>,
    marks: &HashMap<String, String>,
    has_active_sprint: bool,
) -> bool {
    let Some(at) = standup_at else {
        return false;
    };
    has_active_sprint
        && now.time() >= at
        && marks.get(STANDUP_MARK).map(String::as_str) != Some(&date_key(now.date()))
}

// ---------------------------------------------------------------------------
// Sprint event cadence
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reminder {
    /// The active sprint ends tomorrow (or today, when the day before was missed).
    SprintEndsSoon { sprint: String, ends_today: bool },
    /// The active sprint should have been closed `days` ago.
    SprintOverdue { sprint: String, days: i64 },
    /// A finished sprint still lacks its Review and/or Retrospective.
    HoldSprintEvents {
        sprint: String,
        review: bool,
        retro: bool,
    },
    /// No sprint is active on a board that is still in use.
    NoActiveSprint,
}

/// A reminder that is due, with the mark that records it was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueReminder {
    pub reminder: Reminder,
    pub mark_key: &'static str,
    pub mark_value: String,
}

/// What the cadence rules look at for one board.
pub struct CadenceInput<'a> {
    /// Local date.
    pub today: Date,
    pub tz: &'a TimeZone,
    pub active: Option<&'a Sprint>,
    /// `[sprint] auto_close`: a sync closes the active sprint after its last day.
    pub auto_close: bool,
    /// The most recently closed or cancelled sprint.
    pub last_finished: Option<&'a Sprint>,
    /// The latest item activity on the board (excluding escalations).
    pub last_activity: Option<Timestamp>,
}

const SPRINT_ENDING_MARK: &str = "sprint_ending";
const SPRINT_OVERDUE_MARK: &str = "sprint_overdue";
const SPRINT_EVENTS_MARK: &str = "sprint_events";
const NO_SPRINT_MARK: &str = "no_sprint";

/// The Sprint event reminders due now, given what was already sent (`marks`).
///
/// - The active sprint's end is announced once, the day before its last day.
/// - After its last day it is reminded about once a day, until it is closed or
///   cancelled, unless a sync closes it (`auto_close`).
/// - From the day after a sprint closes, its missing Review and Retrospective
///   are reminded about once a day (a cancelled sprint only needs the Retro),
///   until they are held or the next sprint starts.
/// - Without an active sprint the board is reminded once a day.
///
/// Reminders that apply only while no sprint is active are limited to boards
/// with item activity in the last [`ACTIVE_BOARD_DAYS`] days, so an abandoned
/// board is never nagged.
pub fn cadence_due(input: &CadenceInput<'_>, marks: &HashMap<String, String>) -> Vec<DueReminder> {
    let today = date_key(input.today);
    let already = |key: &str, value: &str| marks.get(key).map(String::as_str) == Some(value);
    let mut due = Vec::new();

    if let Some(sprint) = input.active {
        if let Some(days) = sprint.days_overdue(input.today) {
            if !input.auto_close && !already(SPRINT_OVERDUE_MARK, &today) {
                due.push(DueReminder {
                    reminder: Reminder::SprintOverdue {
                        sprint: sprint.name.clone(),
                        days,
                    },
                    mark_key: SPRINT_OVERDUE_MARK,
                    mark_value: today,
                });
            }
        } else if let Some((_, ends_on)) = sprint.date_range() {
            let ending = format!("{}@{}", sprint.id, date_key(ends_on));
            if input.today >= ends_on.yesterday().unwrap_or(ends_on)
                && !already(SPRINT_ENDING_MARK, &ending)
            {
                due.push(DueReminder {
                    reminder: Reminder::SprintEndsSoon {
                        sprint: sprint.name.clone(),
                        ends_today: input.today == ends_on,
                    },
                    mark_key: SPRINT_ENDING_MARK,
                    mark_value: ending,
                });
            }
        }
        return due;
    }

    if !recently_active(input.today, input.tz, input.last_activity) {
        return due;
    }

    if let Some(sprint) = input.last_finished
        && let Some(closed_on) = sprint
            .closed_at
            .as_deref()
            .and_then(|at| at.parse::<Timestamp>().ok())
            .map(|at| at.to_zoned_datetime(input.tz.clone()).date())
        && closed_on < input.today
    {
        let review = sprint.state == SprintState::Closed && sprint.review_held_at.is_none();
        let retro = sprint.retro_held_at.is_none();
        if (review || retro) && !already(SPRINT_EVENTS_MARK, &today) {
            due.push(DueReminder {
                reminder: Reminder::HoldSprintEvents {
                    sprint: sprint.name.clone(),
                    review,
                    retro,
                },
                mark_key: SPRINT_EVENTS_MARK,
                mark_value: today.clone(),
            });
        }
    }

    if !already(NO_SPRINT_MARK, &today) {
        due.push(DueReminder {
            reminder: Reminder::NoActiveSprint,
            mark_key: NO_SPRINT_MARK,
            mark_value: today,
        });
    }
    due
}

pub fn date_key(date: Date) -> String {
    date.strftime("%Y-%m-%d").to_string()
}

/// Whether the board had item activity within the last [`ACTIVE_BOARD_DAYS`]
/// days up to `today`.
fn recently_active(today: Date, tz: &TimeZone, last_activity: Option<Timestamp>) -> bool {
    last_activity.is_some_and(|at| {
        let day = at.to_zoned_datetime(tz.clone()).date();
        i64::from((today - day).get_days()) < ACTIVE_BOARD_DAYS
    })
}

// ---------------------------------------------------------------------------
// Backlog refinement reminder
// ---------------------------------------------------------------------------

/// Mark key holding the local date the refinement reminder last went out.
pub const REFINE_MARK: &str = "refine";

/// What the refinement reminder looks at for one board.
pub struct RefineInput<'a> {
    /// Local date.
    pub today: Date,
    pub tz: &'a TimeZone,
    /// Whether the board is archived.
    pub archived: bool,
    /// Whether a sprint is active.
    pub active_sprint: bool,
    /// The latest item activity on the board (excluding escalations).
    pub last_activity: Option<Timestamp>,
    /// How many Ready items can start now.
    pub startable: usize,
    /// The Backlog items in board order, highest priority first.
    pub backlog: &'a [Item],
    /// `[facilitator] refine_below`; `0` turns the reminder off.
    pub refine_below: usize,
}

/// Whether the refinement reminder is due now: with an active sprint, fewer Ready
/// items can start than `refine_below`, and the Backlog has items. It is sent at
/// most once a day, only on boards with item activity in the last
/// [`ACTIVE_BOARD_DAYS`] days, and never on an archived board.
pub fn refine_due(input: &RefineInput<'_>, marks: &HashMap<String, String>) -> bool {
    input.refine_below > 0
        && !input.archived
        && input.active_sprint
        && input.startable < input.refine_below
        && !input.backlog.is_empty()
        && recently_active(input.today, input.tz, input.last_activity)
        && marks.get(REFINE_MARK).map(String::as_str) != Some(&date_key(input.today))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Away, ItemKind};

    const HOUR: SignedDuration = SignedDuration::from_hours(1);
    const THRESHOLDS: EscalationThresholds = EscalationThresholds {
        approval_after: SignedDuration::from_mins(10),
        impediment_after: SignedDuration::from_hours(4),
    };

    fn ts(value: &str) -> Timestamp {
        value.parse().unwrap()
    }

    fn blocked_item(by: BlockedBy) -> Item {
        Item {
            id: 1,
            board_id: 1,
            key: "S-1".to_string(),
            kind: ItemKind::Task,
            title: "t".to_string(),
            description: None,
            acceptance: None,
            status: Status::Blocked,
            priority: 2,
            points: None,
            difficulty: None,
            sprint_id: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: Some("agent".to_string()),
            blocked_by: Some(by),
            labels: vec![],
            external_ref: None,
            created_at: "2026-12-01T00:00:00Z".to_string(),
            updated_at: "2026-12-11T09:00:00Z".to_string(),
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

    fn event(at: &str, kind: EventKind, from: Option<Status>, to: Option<Status>) -> ItemEvent {
        ItemEvent {
            id: 0,
            item_id: 1,
            at: at.to_string(),
            kind: kind.as_str().to_string(),
            from_status: from,
            to_status: to,
            note: None,
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        }
    }

    fn blocked_at(at: &str, kind: EventKind, note: Option<&str>) -> ItemEvent {
        ItemEvent {
            note: note.map(str::to_string),
            ..event(at, kind, Some(Status::InProgress), Some(Status::Blocked))
        }
    }

    fn escalated_at(at: &str) -> ItemEvent {
        event(at, EventKind::Escalated, None, None)
    }

    #[test]
    fn waiting_for_approval_is_escalated_once_after_its_threshold() {
        let item = blocked_item(BlockedBy::Agent);
        let mut events = vec![blocked_at(
            "2026-12-11T10:00:00Z",
            EventKind::AgentSync,
            None,
        )];

        assert_eq!(
            escalation_due(&item, &events, ts("2026-12-11T10:09:59Z"), &THRESHOLDS),
            None
        );
        let due = escalation_due(&item, &events, ts("2026-12-11T10:12:00Z"), &THRESHOLDS)
            .expect("due after 10 minutes");
        assert_eq!(due.kind, EscalationKind::WaitingForApproval);
        assert_eq!(due.lasted, SignedDuration::from_mins(12));
        assert_eq!(due.reason, None);

        events.push(escalated_at("2026-12-11T10:12:00Z"));
        assert_eq!(
            escalation_due(&item, &events, ts("2026-12-12T10:00:00Z"), &THRESHOLDS),
            None,
            "never repeated within the same wait"
        );
    }

    /// `studio` was last heard from at `seen`, and works on S-1 and S-4.
    fn offline_studio(seen: &str) -> (BTreeMap<String, Vec<String>>, HubLink) {
        let mut hub = HubLink::sample(ts("2026-12-28T12:00:00Z"));
        hub.machines[2].last_seen_at = Some(ts(seen));
        let keys = |keys: &[&str]| keys.iter().map(ToString::to_string).collect();
        let work = [
            ("air", keys(&["S-2"])),
            ("mini", keys(&["S-3"])),
            ("old", keys(&["S-5"])),
            ("studio", keys(&["S-1", "S-4"])),
            ("vps", keys(&["S-6"])),
        ];
        (
            work.map(|(name, keys)| (name.to_string(), keys)).into(),
            hub,
        )
    }

    #[test]
    fn only_a_machine_that_is_known_to_be_offline_has_work_that_is() {
        let (work, hub) = offline_studio("2026-12-28T11:31:00Z");
        let none = BTreeMap::new();
        let offline = |now: &str| offline_work(&work, &none, &hub, ts(now)).collect::<Vec<_>>();
        // Neither this computer nor one that is online, unknown or not connected yet.
        let expected = OfflineWork {
            machine: "studio",
            since: ts("2026-12-28T11:31:00Z"),
            lasted: SignedDuration::from_mins(29),
            keys: &work["studio"],
            waiting: &[],
        };
        assert_eq!(offline("2026-12-28T12:00:00Z"), [expected]);
        assert!(!expected.is_too_long());
        assert!(offline("2026-12-28T12:01:00Z")[0].is_too_long());
        // This computer has not reached the Hub since.
        assert_eq!(offline("2026-12-28T12:02:31Z"), []);
    }

    /// Whether the human is told by a sync at each of these times, one after the other.
    /// `studio` was last heard from at the time next to it.
    fn syncs(times: &[(&str, &str)]) -> Vec<bool> {
        let at = |time: &str| format!("2026-12-28T{time}:00Z");
        let mut mark: Option<String> = None;
        let mut told = Vec::new();
        for (now, seen) in times {
            let (work, mut hub) = offline_studio(&at(seen));
            let now = ts(&at(now));
            hub.listed_at = Some(now);
            let none = BTreeMap::new();
            let studio = offline_work(&work, &none, &hub, now).next();
            let studio = studio.expect("offline");
            let step = studio.step(mark.as_deref(), now);
            told.push(matches!(step, Some(OfflineStep::Tell(_))));
            if let Some(OfflineStep::Note(value) | OfflineStep::Tell(value)) = step {
                mark = Some(value);
            }
        }
        told
    }

    #[test]
    fn a_machine_that_items_wait_for_counts_as_well() {
        let (work, hub) = offline_studio("2026-12-28T11:31:00Z");
        let (waiting, none) = (work.clone(), BTreeMap::new());
        let now = ts("2026-12-28T12:00:00Z");
        let keys = |work| {
            let offline = offline_work(work, &waiting, &hub, now);
            let keys = offline.map(|it| (it.machine, it.keys.len(), it.waiting.len()));
            keys.collect::<Vec<_>>()
        };
        assert_eq!(keys(&work), [("studio", 2, 2)]);
        assert_eq!(keys(&none), [("studio", 0, 2)]);
    }

    /// The human knows that nothing starts there. But what is still at work there waits for it.
    #[test]
    fn a_machine_that_is_away_only_counts_with_what_it_is_to_finish() {
        let (work, mut hub) = offline_studio("2026-12-28T11:31:00Z");
        let (waiting, none) = (work.clone(), BTreeMap::new());
        let now = ts("2026-12-28T12:00:00Z");
        for (keep, expected) in [
            (false, [Some((2, 0)), None]),
            (true, [Some((2, 2)), Some((0, 2))]),
        ] {
            let studio = hub.machines.iter_mut().find(|it| it.name == "studio");
            studio.expect("studio").away = Some(Away { since: now, keep });
            let found = [&work, &none].map(|work| {
                let offline = offline_work(work, &waiting, &hub, now).next();
                offline.map(|it| (it.keys.len(), it.waiting.len()))
            });
            assert_eq!(found, expected, "keep: {keep}");
        }
    }

    #[test]
    fn a_machine_that_stays_offline_is_reported_once_until_it_was_back() {
        let first = [
            ("11:03", "11:00"),
            ("11:29", "11:00"),
            ("11:30", "11:00"),
            ("11:31", "11:00"),
            ("23:00", "11:00"),
        ];
        assert_eq!(syncs(&first), [false, false, true, false, false]);
        // It was back for a moment, which no sync has seen.
        let again = [("23:05", "23:01"), ("23:30", "23:01"), ("23:31", "23:01")];
        let all = [&first[..], &again].concat();
        assert_eq!(syncs(&all)[5..], [false, false, true]);
    }

    /// Otherwise the human would hear that every Machine was away, when it was the Hub.
    #[test]
    fn a_machine_gets_time_to_report_after_the_hub_was_away() {
        let away = [("12:00", "11:00"), ("12:01", "11:00")];
        assert_eq!(syncs(&away), [false, false]);
        let never_back = [&away[..], &[("12:02", "11:00"), ("12:03", "11:00")]].concat();
        assert_eq!(syncs(&never_back), [false, false, true, false]);
        let back = [&away[..], &[("12:20", "12:02"), ("12:31", "12:02")]].concat();
        assert_eq!(syncs(&back), [false, false, false, false]);
    }

    #[test]
    fn an_aging_reminder_is_remembered_for_this_visit_only() {
        let since = ts("2026-12-01T00:00:00Z");
        let note = aging_note(Status::InProgress, SignedDuration::from_hours(50));
        assert_eq!(note, "aging: in progress for 2d 2h");
        assert_eq!(aging_status(Status::Review), Some("in review"));
        assert_eq!(aging_status(Status::Blocked), None);

        let entered = event(
            "2026-12-01T00:00:00Z",
            EventKind::Moved,
            Some(Status::Ready),
            Some(Status::InProgress),
        );
        let mut events = vec![entered.clone()];
        assert!(!aging_escalated(&events, since, Status::InProgress));
        events.push(ItemEvent {
            note: Some(note),
            ..event("2026-12-03T02:00:00Z", EventKind::Escalated, None, None)
        });
        assert!(aging_escalated(&events, since, Status::InProgress));
        assert!(!aging_escalated(&events, since, Status::Review));
        assert!(!aging_escalated(&events, since, Status::Blocked));
        // An Escalation about something else does not count, nor one from an earlier visit.
        let mut other = events.clone();
        other[1].note = Some("impediment for 5h".to_string());
        assert!(!aging_escalated(&other, since, Status::InProgress));
        events.push(event(
            "2026-12-03T03:00:00Z",
            EventKind::Moved,
            Some(Status::Review),
            Some(Status::InProgress),
        ));
        assert!(
            !aging_escalated(&events, since, Status::InProgress),
            "the new visit begins at the later move"
        );
        // Without an event that moved it there, the time stands in.
        let legacy = vec![ItemEvent {
            note: Some(aging_note(Status::Review, SignedDuration::from_hours(2))),
            ..event("2026-12-03T02:00:00Z", EventKind::Escalated, None, None)
        }];
        assert!(aging_escalated(&legacy, since, Status::Review));
        assert!(!aging_escalated(
            &legacy,
            ts("2026-12-03T03:00:00Z"),
            Status::Review
        ));
    }

    #[test]
    fn a_new_wait_after_the_agent_resumed_restarts_the_clock() {
        let item = blocked_item(BlockedBy::Agent);
        let events = vec![
            blocked_at("2026-12-11T10:00:00Z", EventKind::AgentSync, None),
            escalated_at("2026-12-11T10:12:00Z"),
            event(
                "2026-12-11T10:20:00Z",
                EventKind::AgentSync,
                Some(Status::Blocked),
                Some(Status::InProgress),
            ),
            blocked_at("2026-12-11T11:00:00Z", EventKind::AgentSync, None),
        ];
        assert_eq!(
            escalation_due(&item, &events, ts("2026-12-11T11:05:00Z"), &THRESHOLDS),
            None
        );
        let due = escalation_due(&item, &events, ts("2026-12-11T11:10:00Z"), &THRESHOLDS)
            .expect("the new wait is escalated");
        assert_eq!(due.since, ts("2026-12-11T11:00:00Z"));
    }

    #[test]
    fn a_reviewer_or_finalizer_that_waits_is_escalated_once_per_wait() {
        let due = |since: &str, events: &[ItemEvent], now: &str| {
            approval_escalation_due(ts(since), events, ts(now), &THRESHOLDS)
        };
        let first = "2026-12-11T10:00:00Z";
        assert_eq!(due(first, &[], "2026-12-11T10:09:59Z"), None);
        assert_eq!(
            due(first, &[], "2026-12-11T10:12:00Z"),
            Some(SignedDuration::from_mins(12))
        );
        let events = [escalated_at("2026-12-11T10:12:00Z")];
        assert_eq!(due(first, &events, "2026-12-12T10:00:00Z"), None);
        let next = "2026-12-11T11:00:00Z";
        assert_eq!(due(next, &events, "2026-12-11T11:09:00Z"), None);
        assert!(due(next, &events, "2026-12-11T11:10:00Z").is_some());
    }

    #[test]
    fn impediments_escalate_after_four_hours_then_at_most_daily() {
        let item = blocked_item(BlockedBy::Human);
        let mut events = vec![blocked_at(
            "2026-12-11T08:00:00Z",
            EventKind::Blocked,
            Some("waiting for API keys"),
        )];

        assert_eq!(
            escalation_due(&item, &events, ts("2026-12-11T11:59:00Z"), &THRESHOLDS),
            None
        );
        let due = escalation_due(&item, &events, ts("2026-12-11T12:00:00Z"), &THRESHOLDS)
            .expect("due after 4 hours");
        assert_eq!(due.kind, EscalationKind::Impediment);
        assert_eq!(due.reason.as_deref(), Some("waiting for API keys"));

        events.push(escalated_at("2026-12-11T12:00:00Z"));
        assert_eq!(
            escalation_due(&item, &events, ts("2026-12-12T11:59:00Z"), &THRESHOLDS),
            None
        );
        let again = escalation_due(&item, &events, ts("2026-12-12T12:00:00Z"), &THRESHOLDS)
            .expect("repeated after 24 hours");
        assert_eq!(again.lasted, 28 * HOUR);
    }

    #[test]
    fn escalations_from_an_earlier_block_do_not_count() {
        let item = blocked_item(BlockedBy::Human);
        let events = vec![
            blocked_at("2026-12-10T08:00:00Z", EventKind::Blocked, None),
            escalated_at("2026-12-10T12:00:00Z"),
            event(
                "2026-12-10T13:00:00Z",
                EventKind::Unblocked,
                Some(Status::Blocked),
                Some(Status::InProgress),
            ),
            blocked_at("2026-12-11T08:00:00Z", EventKind::Blocked, None),
        ];
        assert!(escalation_due(&item, &events, ts("2026-12-11T12:00:00Z"), &THRESHOLDS).is_some());
    }

    #[test]
    fn only_blocked_live_items_are_escalated() {
        let events = vec![blocked_at("2026-12-01T08:00:00Z", EventKind::Blocked, None)];
        let now = ts("2026-12-11T12:00:00Z");

        let mut in_progress = blocked_item(BlockedBy::Human);
        in_progress.status = Status::InProgress;
        assert_eq!(
            escalation_due(&in_progress, &events, now, &THRESHOLDS),
            None
        );

        let mut archived = blocked_item(BlockedBy::Human);
        archived.archived_at = Some("2026-12-02T00:00:00Z".to_string());
        assert_eq!(escalation_due(&archived, &events, now, &THRESHOLDS), None);

        // Without a recorded block event the last update stands in.
        let legacy = blocked_item(BlockedBy::Human);
        let later = ts("2026-12-11T13:00:00Z");
        let due = escalation_due(&legacy, &[], later, &THRESHOLDS).expect("legacy block");
        assert_eq!(due.since, ts("2026-12-11T09:00:00Z"));
    }

    #[test]
    fn formats_how_long_something_lasted() {
        assert_eq!(format_lasted(SignedDuration::from_secs(0)), "0s");
        assert_eq!(format_lasted(SignedDuration::from_secs(20)), "20s");
        assert_eq!(format_lasted(SignedDuration::from_secs(59)), "59s");
        assert_eq!(format_lasted(SignedDuration::from_secs(60)), "1m");
        assert_eq!(format_lasted(SignedDuration::from_mins(12)), "12m");
        assert_eq!(format_lasted(4 * HOUR), "4h");
        assert_eq!(format_lasted(SignedDuration::from_mins(270)), "4h 30m");
        assert_eq!(format_lasted(51 * HOUR), "2d 3h");
        assert_eq!(format_lasted(48 * HOUR), "2d");
    }

    #[test]
    fn reads_back_how_long_something_lasted() {
        for (text, minutes) in [
            ("0m", 0),
            ("12m", 12),
            ("4h", 240),
            ("4h 30m", 270),
            ("2d", 2880),
            ("2d 3h", 3060),
        ] {
            assert_eq!(
                parse_lasted(text),
                Some(SignedDuration::from_mins(minutes)),
                "{text}"
            );
        }
        for seconds in [0, 12, 59] {
            let lasted = SignedDuration::from_secs(seconds);
            assert_eq!(parse_lasted(&format!("{seconds}s")), Some(lasted));
        }
        // Older versions wrote `0m` for anything under a minute.
        assert_eq!(parse_lasted("0m"), Some(SignedDuration::ZERO));
        for text in [
            "", "3", "1h 0m", "1m 60s", "-5m", "4h30m", "mini", "主机", "1分钟",
        ] {
            assert_eq!(parse_lasted(text), None, "{text}");
        }
    }

    fn at(hour: i8, minute: i8) -> DateTime {
        jiff::civil::date(2026, 12, 11).at(hour, minute, 0, 0)
    }

    fn marks(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn standup_is_due_once_per_day_after_its_time() {
        let nine = Some(jiff::civil::time(9, 0, 0, 0));
        let none = marks(&[]);
        assert!(!standup_due(at(8, 59), nine, &none, true));
        assert!(standup_due(at(9, 0), nine, &none, true));
        assert!(
            standup_due(at(17, 30), nine, &none, true),
            "caught up later"
        );
        assert!(
            standup_due(
                at(9, 0),
                nine,
                &marks(&[(STANDUP_MARK, "2026-12-10")]),
                true
            ),
            "yesterday's digest does not count"
        );
        assert!(!standup_due(
            at(9, 5),
            nine,
            &marks(&[(STANDUP_MARK, "2026-12-11")]),
            true
        ));
        assert!(
            !standup_due(at(9, 0), nine, &none, false),
            "no active sprint"
        );
        assert!(!standup_due(at(9, 0), None, &none, true), "digest off");
    }

    fn sprint(state: SprintState, ends_on: &str, closed_at: Option<&str>) -> Sprint {
        Sprint {
            id: 7,
            board_id: 1,
            name: "S7".to_string(),
            goal: None,
            starts_on: "2026-12-01".to_string(),
            ends_on: ends_on.to_string(),
            state,
            velocity_points: None,
            created_at: "2026-12-01T00:00:00Z".to_string(),
            closed_at: closed_at.map(str::to_string),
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
        }
    }

    fn reminders(
        today: &str,
        active: Option<&Sprint>,
        last_finished: Option<&Sprint>,
        last_activity: Option<&str>,
        sent: &HashMap<String, String>,
    ) -> Vec<Reminder> {
        let input = CadenceInput {
            today: today.parse().unwrap(),
            tz: &TimeZone::UTC,
            active,
            auto_close: false,
            last_finished,
            last_activity: last_activity.map(ts),
        };
        cadence_due(&input, sent)
            .into_iter()
            .map(|due| due.reminder)
            .collect()
    }

    #[test]
    fn the_sprint_end_is_announced_once_the_day_before() {
        let active = sprint(SprintState::Active, "2026-12-14", None);
        let none = marks(&[]);
        assert!(reminders("2026-12-12", Some(&active), None, None, &none).is_empty());
        assert_eq!(
            reminders("2026-12-13", Some(&active), None, None, &none),
            vec![Reminder::SprintEndsSoon {
                sprint: "S7".to_string(),
                ends_today: false
            }]
        );
        assert_eq!(
            reminders("2026-12-14", Some(&active), None, None, &none),
            vec![Reminder::SprintEndsSoon {
                sprint: "S7".to_string(),
                ends_today: true
            }],
            "a missed day-before is caught up on the last day"
        );
        let sent = marks(&[(SPRINT_ENDING_MARK, "7@2026-12-14")]);
        assert!(reminders("2026-12-14", Some(&active), None, None, &sent).is_empty());
    }

    #[test]
    fn extending_a_sprint_announces_its_new_end_again() {
        let mut active = sprint(SprintState::Active, "2026-12-14", None);
        let none = marks(&[]);
        let due = cadence_due(
            &CadenceInput {
                today: "2026-12-13".parse().unwrap(),
                tz: &TimeZone::UTC,
                active: Some(&active),
                auto_close: false,
                last_finished: None,
                last_activity: None,
            },
            &none,
        );
        assert_eq!(due.len(), 1);
        let sent = marks(&[(due[0].mark_key, due[0].mark_value.as_str())]);

        active.ends_on = "2026-12-21".to_string();
        assert_eq!(
            reminders("2026-12-20", Some(&active), None, None, &sent),
            vec![Reminder::SprintEndsSoon {
                sprint: "S7".to_string(),
                ends_today: false
            }],
            "the sprint now ends later, so its new end is announced as well"
        );
    }

    #[test]
    fn an_overdue_sprint_is_reminded_about_once_a_day() {
        let active = sprint(SprintState::Active, "2026-12-14", None);
        // The last activity does not matter: the sprint still has to be closed.
        let overdue = |today: &str, sent: &[(&str, &str)]| {
            reminders(today, Some(&active), None, None, &marks(sent))
        };
        let ended = |days| {
            vec![Reminder::SprintOverdue {
                sprint: "S7".to_string(),
                days,
            }]
        };
        assert_eq!(overdue("2026-12-15", &[]), ended(1));
        let sent = [
            (SPRINT_ENDING_MARK, "7"),
            (SPRINT_OVERDUE_MARK, "2026-12-15"),
        ];
        assert_eq!(overdue("2026-12-15", &sent), []);
        assert_eq!(overdue("2026-12-16", &sent), ended(2));
        assert_eq!(overdue("2027-01-14", &sent), ended(31));

        let input = CadenceInput {
            today: "2026-12-15".parse().unwrap(),
            tz: &TimeZone::UTC,
            active: Some(&active),
            auto_close: true,
            last_finished: None,
            last_activity: None,
        };
        assert_eq!(cadence_due(&input, &marks(&[])), []);
    }

    #[test]
    fn missing_review_and_retro_are_reminded_daily_from_the_day_after_close() {
        let closed = sprint(
            SprintState::Closed,
            "2026-12-10",
            Some("2026-12-10T17:00:00Z"),
        );
        let activity = Some("2026-12-10T17:00:00Z");
        let none = marks(&[]);

        assert_eq!(
            reminders("2026-12-10", None, Some(&closed), activity, &none),
            vec![Reminder::NoActiveSprint],
            "not on the closing day"
        );
        assert_eq!(
            reminders("2026-12-11", None, Some(&closed), activity, &none),
            vec![
                Reminder::HoldSprintEvents {
                    sprint: "S7".to_string(),
                    review: true,
                    retro: true
                },
                Reminder::NoActiveSprint
            ]
        );
        let sent_today = marks(&[
            (SPRINT_EVENTS_MARK, "2026-12-11"),
            (NO_SPRINT_MARK, "2026-12-11"),
        ]);
        assert!(reminders("2026-12-11", None, Some(&closed), activity, &sent_today).is_empty());
        assert_eq!(
            reminders("2026-12-12", None, Some(&closed), activity, &sent_today).len(),
            2,
            "again the next day"
        );

        let mut reviewed = closed.clone();
        reviewed.review_held_at = Some("2026-12-10T16:00:00Z".to_string());
        assert_eq!(
            reminders("2026-12-11", None, Some(&reviewed), activity, &none)[0],
            Reminder::HoldSprintEvents {
                sprint: "S7".to_string(),
                review: false,
                retro: true
            }
        );
        reviewed.retro_held_at = Some("2026-12-10T16:30:00Z".to_string());
        assert_eq!(
            reminders("2026-12-11", None, Some(&reviewed), activity, &none),
            vec![Reminder::NoActiveSprint]
        );
    }

    #[test]
    fn a_cancelled_sprint_only_needs_its_retro() {
        let cancelled = sprint(
            SprintState::Cancelled,
            "2026-12-14",
            Some("2026-12-09T10:00:00Z"),
        );
        assert_eq!(
            reminders(
                "2026-12-10",
                None,
                Some(&cancelled),
                Some("2026-12-09T10:00:00Z"),
                &marks(&[(NO_SPRINT_MARK, "2026-12-10")])
            ),
            vec![Reminder::HoldSprintEvents {
                sprint: "S7".to_string(),
                review: false,
                retro: true
            }]
        );
    }

    #[test]
    fn the_next_sprint_starting_ends_reminders_about_the_previous_one() {
        let closed = sprint(
            SprintState::Closed,
            "2026-12-10",
            Some("2026-12-10T17:00:00Z"),
        );
        let next = sprint(SprintState::Active, "2026-12-24", None);
        assert!(
            reminders(
                "2026-12-12",
                Some(&next),
                Some(&closed),
                Some("2026-12-12T09:00:00Z"),
                &marks(&[])
            )
            .is_empty()
        );
    }

    #[test]
    fn refinement_is_due_when_startable_work_is_short_and_the_backlog_has_items() {
        let backlog = [blocked_item(BlockedBy::Human)];
        let due = |refine_below: usize,
                   archived: bool,
                   active_sprint: bool,
                   activity: Option<&str>,
                   startable: usize,
                   backlog: &[Item],
                   sent: &[(&str, &str)]| {
            refine_due(
                &RefineInput {
                    today: "2026-12-11".parse().unwrap(),
                    tz: &TimeZone::UTC,
                    archived,
                    active_sprint,
                    last_activity: activity.map(ts),
                    startable,
                    backlog,
                    refine_below,
                },
                &marks(sent),
            )
        };
        let recent = Some("2026-12-10T10:00:00Z");
        assert!(due(3, false, true, recent, 2, &backlog, &[]));
        assert!(due(3, false, true, recent, 0, &backlog, &[]));
        assert!(
            !due(3, false, true, recent, 3, &backlog, &[]),
            "not fewer than refine_below"
        );
        assert!(
            !due(0, false, true, recent, 0, &backlog, &[]),
            "0 turns the reminder off"
        );
        assert!(
            !due(3, false, false, recent, 0, &backlog, &[]),
            "no active sprint"
        );
        assert!(
            !due(3, false, true, recent, 0, &[], &[]),
            "the Backlog is empty"
        );
        assert!(
            !due(3, true, true, recent, 0, &backlog, &[]),
            "an archived board"
        );
        assert!(
            !due(
                3,
                false,
                true,
                Some("2026-12-04T10:00:00Z"),
                0,
                &backlog,
                &[]
            ),
            "seven days without activity"
        );
        assert!(due(
            3,
            false,
            true,
            Some("2026-12-05T10:00:00Z"),
            0,
            &backlog,
            &[]
        ));
        assert!(
            !due(
                3,
                false,
                true,
                recent,
                0,
                &backlog,
                &[(REFINE_MARK, "2026-12-11")]
            ),
            "once a day"
        );
        assert!(due(
            3,
            false,
            true,
            recent,
            0,
            &backlog,
            &[(REFINE_MARK, "2026-12-10")]
        ));
    }

    #[test]
    fn idle_boards_are_not_reminded() {
        let closed = sprint(
            SprintState::Closed,
            "2026-12-01",
            Some("2026-12-01T17:00:00Z"),
        );
        let none = marks(&[]);
        assert!(
            reminders(
                "2026-12-11",
                None,
                Some(&closed),
                Some("2026-12-04T10:00:00Z"),
                &none
            )
            .is_empty()
        );
        assert!(reminders("2026-12-11", None, None, None, &none).is_empty());
        assert_eq!(
            reminders(
                "2026-12-11",
                None,
                None,
                Some("2026-12-05T10:00:00Z"),
                &none
            ),
            vec![Reminder::NoActiveSprint],
            "six days ago is still recent"
        );
    }
}
