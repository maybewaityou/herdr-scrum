//! Daily standup report shared by `herdr-scrum standup` and the TUI.
//!
//! The report is computed from plain domain data (items, events and the
//! current agent status map) so both front ends agree on what "yesterday",
//! "today" and "blockers" mean.

use std::collections::{HashMap, HashSet};

use jiff::Timestamp;
use serde::{Serialize, Serializer};

use super::flow::{age, block_reason};
use crate::domain::{BlockedBy, GoalProgress, Item, ItemEvent, Sprint, Status, Wording};
use crate::store::{Store, StoreError};

#[derive(Debug, Clone, Serialize)]
pub struct StandupItem {
    pub key: String,
    pub title: String,
    pub status: Status,
    pub points: Option<u32>,
    pub agent: Option<String>,
    pub agent_status: Option<String>,
    /// The Machine that is working on the item, when that is another one. `None` when it is
    /// this computer, also in JSON.
    pub machine: Option<String>,
    pub note: Option<Block>,
}

/// The Machine of every item of `board` that another Machine works on, by the id of the item.
/// What [`build_standup_report`] and [`attach_sprint_goal`] take as `machines`.
pub fn machines_elsewhere(
    store: &Store,
    board_id: i64,
) -> Result<HashMap<i64, String>, StoreError> {
    let dispatches = store.open_dispatches(board_id)?;
    Ok(dispatches
        .into_iter()
        .map(|(item_id, dispatch)| (item_id, dispatch.machine))
        .collect())
}

/// Why an item cannot go on. In JSON it is the English text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub by: Option<BlockedBy>,
    /// How long it has lasted.
    pub hours: Option<i64>,
    pub reason: Option<String>,
}

impl Block {
    fn by(by: Option<BlockedBy>) -> Self {
        Self {
            by,
            hours: None,
            reason: None,
        }
    }

    pub fn text(&self, words: Wording) -> String {
        let by = match self.by {
            Some(BlockedBy::Human) => "blocked by human",
            Some(BlockedBy::Agent) => "blocked by agent",
            None => "blocked",
        };
        let mut text = words.say(by, &[]);
        if let Some(hours) = self.hours {
            text = words.say("{} for {}", &[&text, &age(hours, words)]);
        }
        match &self.reason {
            Some(reason) => words.say("{}: {}", &[&text, &block_reason(reason, words)]),
            None => text,
        }
    }
}

impl Serialize for Block {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.text(Wording::ENGLISH))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StandupReport {
    pub generated_at: String,
    pub since: String,
    pub yesterday: Vec<StandupItem>,
    pub today: Vec<StandupItem>,
    pub blockers: Vec<StandupItem>,
    /// Progress toward the active sprint's goal, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sprint_goal: Option<StandupGoal>,
}

/// Daily Scrum focus: how the Developers are progressing toward the Sprint
/// Goal, and which goal items still need work.
#[derive(Debug, Clone, Serialize)]
pub struct StandupGoal {
    pub sprint: String,
    pub goal: Option<String>,
    pub done: u32,
    pub total: u32,
    /// Unfinished goal items, blockers first.
    pub open: Vec<StandupItem>,
}

/// Add the Sprint Goal section for `sprint` (normally the active sprint).
///
/// Nothing is added when there is no sprint, or the sprint has neither a goal
/// nor goal items. `machines` are those of [`machines_elsewhere`].
pub fn attach_sprint_goal(
    report: &mut StandupReport,
    sprint: Option<&Sprint>,
    items: &[Item],
    agent_status: &HashMap<i64, String>,
    machines: &HashMap<i64, String>,
) {
    let Some(sprint) = sprint else {
        return;
    };
    let sprint_items: Vec<Item> = items
        .iter()
        .filter(|item| item.sprint_id == Some(sprint.id))
        .cloned()
        .collect();
    let progress = GoalProgress::of(&sprint_items);
    if sprint.goal.is_none() && progress.total == 0 {
        return;
    }
    let mut open: Vec<StandupItem> = sprint_items
        .iter()
        .filter(|item| {
            item.goal_item
                && item.archived_at.is_none()
                && !matches!(item.status, Status::Done | Status::Cancelled)
        })
        .map(|item| {
            let blocked = item.column() == Status::Blocked;
            let note = blocked.then(|| Block::by(raised_by(item)));
            standup_item(item, agent_status, machines, note)
        })
        .collect();
    open.sort_by(|a, b| {
        (b.status == Status::Blocked)
            .cmp(&(a.status == Status::Blocked))
            .then_with(|| a.key.cmp(&b.key))
    });
    report.sprint_goal = Some(StandupGoal {
        sprint: sprint.name.clone(),
        goal: sprint.goal.clone(),
        done: progress.done,
        total: progress.total,
        open,
    });
}

/// Who keeps an item from going on.
fn raised_by(item: &Item) -> Option<BlockedBy> {
    match item.agent_wait() {
        Some(_) => Some(BlockedBy::Agent),
        None => item.blocked_by,
    }
}

/// Build the report from a board snapshot.
///
/// `yesterday` holds items that reached Review or Done inside the window,
/// `today` the items currently In Progress, and `blockers` every item in the Blocked
/// column together with who owns the block. `agent_status` is what
/// [`agent_statuses`](super::agent_statuses) returns, and `machines` what
/// [`machines_elsewhere`] returns.
pub fn build_standup_report(
    items: &[Item],
    events: &HashMap<i64, Vec<ItemEvent>>,
    agent_status: &HashMap<i64, String>,
    machines: &HashMap<i64, String>,
    now: Timestamp,
    cutoff: Timestamp,
) -> StandupReport {
    let item_by_id: HashMap<i64, &Item> = items.iter().map(|item| (item.id, item)).collect();

    let mut yesterday_ids = HashSet::new();
    for item_events in events.values() {
        for event in item_events {
            if !in_window(&event.at, cutoff) {
                continue;
            }
            if matches!(event.to_status, Some(Status::Review | Status::Done)) {
                yesterday_ids.insert(event.item_id);
            }
        }
    }

    let mut yesterday = yesterday_ids
        .iter()
        .filter_map(|id| {
            item_by_id
                .get(id)
                .map(|item| standup_item(item, agent_status, machines, None))
        })
        .collect::<Vec<_>>();
    yesterday.sort_by(|a, b| a.key.cmp(&b.key));

    let mut today = items
        .iter()
        .filter(|item| item.status == Status::InProgress)
        .map(|item| standup_item(item, agent_status, machines, None))
        .collect::<Vec<_>>();
    today.sort_by(|a, b| a.key.cmp(&b.key));

    // The impediment log gives each open block its reason and how long it
    // has been standing, which is what the Daily Scrum needs to act on.
    let open_impediments = super::flow::impediments(items, events, now, None, None);
    let mut blockers = items
        .iter()
        .filter(|item| item.column() == Status::Blocked)
        .map(|item| {
            let by = raised_by(item);
            let open = open_impediments
                .iter()
                .find(|impediment| impediment.key == item.key && impediment.to.is_none());
            let note = match open {
                Some(open) => Some(Block {
                    by,
                    hours: Some(open.hours),
                    reason: open.reason.clone(),
                }),
                None => by.map(|by| Block::by(Some(by))),
            };
            standup_item(item, agent_status, machines, note)
        })
        .collect::<Vec<_>>();
    blockers.sort_by(|a, b| a.key.cmp(&b.key));

    StandupReport {
        generated_at: now.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
        since: cutoff.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
        yesterday,
        today,
        blockers,
        sprint_goal: None,
    }
}

/// Render the report as the Markdown printed by the CLI and written by the
/// TUI's `w` key.
pub fn render_standup_markdown(report: &StandupReport) -> String {
    let mut out = String::new();
    let date = report
        .generated_at
        .parse::<Timestamp>()
        .ok()
        .map(|at| {
            at.to_zoned_datetime(jiff::tz::TimeZone::system())
                .date()
                .strftime("%Y-%m-%d")
                .to_string()
        })
        .or_else(|| report.generated_at.get(..10).map(str::to_string))
        .unwrap_or_else(|| report.generated_at.clone());
    out.push_str(&format!("# Standup — {date}\n\n"));
    out.push_str(&format!("Since: {}\n\n", report.since));

    if let Some(goal) = &report.sprint_goal {
        out.push_str("## Sprint Goal progress\n\n");
        out.push_str(&format!(
            "{}: {}\n\n",
            goal.sprint,
            goal.goal.as_deref().unwrap_or("_no goal text_")
        ));
        if goal.total == 0 {
            out.push_str("_No items are marked as goal items (`item edit KEY --goal-item`)._\n\n");
        } else {
            out.push_str(&format!(
                "Goal items done: {}/{}\n\n",
                goal.done, goal.total
            ));
            if !goal.open.is_empty() {
                section(&mut out, "Open goal items", &goal.open);
            }
        }
    }

    section(&mut out, "Yesterday", &report.yesterday);
    section(&mut out, "Today", &report.today);
    section(&mut out, "Blockers", &report.blockers);

    out
}

fn section(out: &mut String, title: &str, items: &[StandupItem]) {
    out.push_str(&format!("## {title}\n\n"));
    if items.is_empty() {
        out.push_str("_None._\n\n");
        return;
    }

    for item in items {
        let machine = item
            .machine
            .as_deref()
            .map(|machine| format!(" (on {machine})"))
            .unwrap_or_default();
        let points = item
            .points
            .map(|points| format!(" · {points}pt"))
            .unwrap_or_default();
        let agent = match (&item.agent, &item.agent_status) {
            (Some(agent), Some(status)) => format!(" · {agent}:{status}"),
            (Some(agent), None) => format!(" · {agent}"),
            _ => String::new(),
        };
        let note = item
            .note
            .as_ref()
            .map(|note| format!(" — {}", note.text(Wording::ENGLISH)))
            .unwrap_or_default();
        out.push_str(&format!(
            "- **{}** {} — {}{}{}{}{}\n",
            item.key,
            item.title,
            item.status.label(),
            machine,
            points,
            agent,
            note
        ));
    }
    out.push('\n');
}

fn in_window(at: &str, cutoff: Timestamp) -> bool {
    at.parse::<Timestamp>()
        .map(|timestamp| timestamp >= cutoff)
        .unwrap_or(false)
}

fn standup_item(
    item: &Item,
    agent_status: &HashMap<i64, String>,
    machines: &HashMap<i64, String>,
    note: Option<Block>,
) -> StandupItem {
    StandupItem {
        key: item.key.clone(),
        title: item.title.clone(),
        status: item.column(),
        points: item.points,
        agent: item.agent_name.clone(),
        agent_status: agent_status.get(&item.id).cloned(),
        machine: machines.get(&item.id).cloned(),
        note,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{AgentRole, AgentWait};

    #[test]
    fn sections_split_review_in_progress_and_blocked_items() {
        let now = Timestamp::now();
        let cutoff = now
            .checked_sub(jiff::SignedDuration::from_hours(24))
            .unwrap();
        let mut items = Vec::new();
        for (id, key, status) in [
            (1, "S-1", Status::Review),
            (2, "S-2", Status::InProgress),
            (3, "S-3", Status::Blocked),
            (4, "S-4", Status::Backlog),
            (5, "S-5", Status::Review),
        ] {
            items.push(test_item(id, key, status));
        }
        items[2].blocked_by = Some(BlockedBy::Human);
        items[4].waiting = Some(AgentWait {
            role: AgentRole::Reviewer,
            agent: Some("review-s-5".to_string()),
            since: "2026-12-10T00:00:00Z".to_string(),
            machine: None,
        });
        let events = HashMap::from([(
            1,
            vec![ItemEvent {
                id: 1,
                item_id: 1,
                at: now.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
                kind: "moved".to_string(),
                from_status: Some(Status::InProgress),
                to_status: Some(Status::Review),
                note: None,
                edit: None,
                extra_changes: None,
                from_machine: None,
                rework: None,
            }],
        )]);

        let report = build_standup_report(
            &items,
            &events,
            &HashMap::new(),
            &HashMap::new(),
            now,
            cutoff,
        );

        assert_eq!(report.yesterday.len(), 1);
        assert_eq!(report.yesterday[0].key, "S-1");
        assert_eq!(report.today.len(), 1);
        assert_eq!(report.today[0].key, "S-2");
        assert_eq!(report.blockers.len(), 2);
        assert_eq!(
            report.blockers[1].note,
            Some(Block::by(Some(BlockedBy::Agent))),
            "its Reviewer waits"
        );
        assert_eq!(report.blockers[1].status, Status::Blocked);
        assert_eq!(
            report.blockers[0].note,
            Some(Block::by(Some(BlockedBy::Human)))
        );
    }

    #[test]
    fn events_outside_the_window_are_ignored() {
        let now = Timestamp::now();
        let cutoff = now
            .checked_sub(jiff::SignedDuration::from_hours(24))
            .unwrap();
        let items = vec![test_item(1, "S-1", Status::Review)];
        let events = HashMap::from([(
            1,
            vec![ItemEvent {
                id: 1,
                item_id: 1,
                at: now
                    .checked_sub(jiff::SignedDuration::from_hours(48))
                    .unwrap()
                    .strftime("%Y-%m-%dT%H:%M:%SZ")
                    .to_string(),
                kind: "moved".to_string(),
                from_status: Some(Status::InProgress),
                to_status: Some(Status::Review),
                note: None,
                edit: None,
                extra_changes: None,
                from_machine: None,
                rework: None,
            }],
        )]);

        let report = build_standup_report(
            &items,
            &events,
            &HashMap::new(),
            &HashMap::new(),
            now,
            cutoff,
        );

        assert!(report.yesterday.is_empty());
    }

    #[test]
    fn markdown_lists_every_section() {
        let now = Timestamp::now();
        let report = build_standup_report(
            &[],
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
            now,
            now.checked_sub(jiff::SignedDuration::from_hours(24))
                .unwrap(),
        );

        let markdown = render_standup_markdown(&report);

        assert!(markdown.contains("# Standup"));
        assert!(markdown.contains("## Yesterday"));
        assert!(markdown.contains("## Today"));
        assert!(markdown.contains("## Blockers"));
        assert_eq!(markdown.matches("_None._").count(), 3);
    }

    #[test]
    fn items_at_another_machine_name_it_in_markdown_and_json() {
        let now = Timestamp::now();
        let cutoff = now
            .checked_sub(jiff::SignedDuration::from_hours(24))
            .unwrap();
        let mut items = vec![
            test_item(1, "S-1", Status::Blocked),
            test_item(2, "S-2", Status::InProgress),
        ];
        items[0].blocked_by = Some(BlockedBy::Human);
        let machines = HashMap::from([(1, "mini".to_string())]);

        let report = build_standup_report(
            &items,
            &HashMap::new(),
            &HashMap::new(),
            &machines,
            now,
            cutoff,
        );

        assert_eq!(report.blockers[0].machine.as_deref(), Some("mini"));
        assert_eq!(report.today[0].machine, None);
        let markdown = render_standup_markdown(&report);
        assert!(
            markdown.contains("- **S-1** item S-1 — Blocked (on mini) · 2pt — blocked by human"),
            "{markdown}"
        );
        assert!(
            markdown.contains("- **S-2** item S-2 — In Progress · 2pt\n"),
            "{markdown}"
        );
        let json = serde_json::to_value(&report).expect("json");
        assert_eq!(json["blockers"][0]["machine"], "mini");
        assert_eq!(json["today"][0]["machine"], serde_json::Value::Null);
        assert!(json["today"][0].get("machine").is_some());
    }

    #[test]
    fn open_goal_items_name_the_machine_that_works_on_them() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let sprint = store
            .start_sprint(board.id, "S1", 7, Some("Ship it"))
            .expect("sprint");
        let dispatched = crate::store::dispatched_to_mini(&mut store, &board);
        let item = store
            .set_item_sprint(board.id, &dispatched.key, Some(sprint.id))
            .expect("in sprint");
        store
            .set_goal_item(board.id, &dispatched.key, true)
            .expect("goal item");
        let machines = machines_elsewhere(&store, board.id).expect("machines");
        assert_eq!(machines.get(&item.id).map(String::as_str), Some("mini"));
        let items = store
            .list_items(
                board.id,
                crate::store::ItemFilter {
                    status: None,
                    sprint: crate::store::SprintFilter::All,
                    include_archived: false,
                },
            )
            .expect("items");
        let now = Timestamp::now();
        let cutoff = now
            .checked_sub(jiff::SignedDuration::from_hours(24))
            .unwrap();
        let mut report = build_standup_report(
            &items,
            &HashMap::new(),
            &HashMap::new(),
            &machines,
            now,
            cutoff,
        );
        attach_sprint_goal(
            &mut report,
            Some(&sprint),
            &items,
            &HashMap::new(),
            &machines,
        );

        let goal = report.sprint_goal.as_ref().expect("sprint goal");
        assert_eq!(goal.open.len(), 1);
        assert_eq!(goal.open[0].key, item.key);
        assert_eq!(goal.open[0].machine.as_deref(), Some("mini"));
        let markdown = render_standup_markdown(&report);
        assert!(
            markdown.contains("— In Progress (on mini) · scrum-demo-s-1"),
            "{markdown}"
        );
    }

    fn test_item(id: i64, key: &str, status: Status) -> Item {
        Item {
            id,
            board_id: 1,
            key: key.to_string(),
            kind: crate::domain::ItemKind::Task,
            title: format!("item {key}"),
            description: None,
            acceptance: None,
            status,
            priority: 3,
            points: Some(2),
            difficulty: None,
            sprint_id: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            blocked_by: None,
            labels: Vec::new(),
            external_ref: None,
            created_at: "2026-12-10T00:00:00Z".to_string(),
            updated_at: "2026-12-10T00:00:00Z".to_string(),
            completed_at: None,
            archived_at: None,
            rank: 0,
            parent_id: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            awaiting_agent_work: false,
            waiting: None,
            base_branch: None,
            goal_item: false,
            machine: None,
            always_worktree: false,
            branch: None,
        }
    }
}
