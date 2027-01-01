//! Work items: creation, queries, moves, ranking, edits, transfer and archiving.

use std::collections::HashSet;
use std::str::FromStr;

use jiff::civil::Date;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::agents::{clear_link, is_any_agent, this_server};
use super::auto_review::review_is_due;
use super::checks::end_checks;
use super::dispatches::{NOT_RECEIVED, guard_may_leave_board};
use super::error::StoreError;
use super::machines::{assign_in_tx, guard_new_items, record_assignment};
use super::merge_queue::archive_queued;
use super::relations::set_parent_in_tx;
use super::reviews::end_review_visit;
use super::sprint_close::record_scope_event;
use super::sprint_plan::insert_plan_items;
use super::sprints::SprintFilter;
use super::start_queue::{fail_dependents, leave_start_queue};
use super::started_here::is_started_here;
use super::steps::end_round;
use super::transitions::{closed_sprint_name, is_terminal, move_in_tx};
use super::turns::mark_own;
use super::waiting::{waits, waits_after_move};
use super::{Store, clean_text, now_rfc3339};
use crate::domain::{
    AgentLinkPayload, AgentRole, AgentWait, BlockedBy, Difficulty, DomainError, EditDetail,
    EditPayload, EditedField, EventKind, EventPayload, Item, ItemKind, Message, NewItem,
    QueuedStart, Status, event_note, machine_name,
};

/// SQL: the agent that has been Waiting for Approval for the longest while the item is in Review,
/// as [`map_wait`] reads it. The table has to be called `item`.
macro_rules! waiting {
    () => {
        concat!(
            "CASE WHEN item.status = 'review' THEN (
               SELECT json_array(wait.role, wait.agent, wait.since, wait.machine)
               FROM (",
            waits!(),
            ") wait WHERE wait.item_id = item.id ORDER BY wait.since LIMIT 1
             ) END AS waiting"
        )
    };
}

pub(super) const ITEM_COLUMNS: &str = concat!("id, board_id, key, kind, title, description, acceptance, status, \
                            priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, \
                            blocked_by, labels, external_ref, created_at, updated_at, completed_at, \
                            archived_at, rank, parent_id, due_on, estimate_minutes,
                            spent_minutes, awaiting_agent_work, goal_item, base_branch, machine,
                            always_worktree, branch, difficulty, ", waiting!());

/// Qualified form for queries that join another table with overlapping column
/// names (for example `item_dependency.created_at`).
pub(super) const ITEM_COLUMNS_QUALIFIED: &str = concat!(
    "item.id, item.board_id, item.key, item.kind, item.title, \
                                      item.description, item.acceptance, item.status, \
                                      item.priority, item.points, item.sprint_id, \
                                      item.workspace_id, item.pane_id, item.tab_id, \
                                      item.agent_name, item.blocked_by, item.labels, \
                                      item.external_ref, item.created_at, item.updated_at, \
                                      item.completed_at, item.archived_at, item.rank, \
                                      item.parent_id, item.due_on, item.estimate_minutes, \
                                      item.spent_minutes, item.awaiting_agent_work, \
                                      item.goal_item, item.base_branch, item.machine, \
                                      item.always_worktree, item.branch, item.difficulty, ",
    waiting!()
);

/// Where an item should move inside its status + priority group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReorderTarget {
    Top,
    Before(String),
    After(String),
}

pub(super) fn query_item(
    conn: &Connection,
    board_id: i64,
    key: &str,
) -> rusqlite::Result<Option<Item>> {
    conn.query_row(
        &format!("SELECT {ITEM_COLUMNS} FROM item WHERE board_id = ?1 AND key = ?2"),
        params![board_id, key],
        map_item,
    )
    .optional()
}

pub(super) fn map_item(row: &Row<'_>) -> rusqlite::Result<Item> {
    let kind: String = row.get("kind")?;
    let status: String = row.get("status")?;
    let labels = row
        .get::<_, Option<String>>("labels")?
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    let blocked_by = row
        .get::<_, Option<String>>("blocked_by")?
        .and_then(|value| BlockedBy::parse(&value));
    let difficulty = row
        .get::<_, Option<String>>("difficulty")?
        .and_then(|value| value.parse().ok());

    Ok(Item {
        id: row.get("id")?,
        board_id: row.get("board_id")?,
        key: row.get("key")?,
        kind: ItemKind::from_str(&kind).unwrap_or_default(),
        title: row.get("title")?,
        description: row.get("description")?,
        acceptance: row.get("acceptance")?,
        status: Status::from_str(&status).unwrap_or(Status::Backlog),
        priority: row.get::<_, i64>("priority")? as u8,
        points: row.get::<_, Option<i64>>("points")?.map(|p| p as u32),
        difficulty,
        sprint_id: row.get("sprint_id")?,
        workspace_id: row.get("workspace_id")?,
        pane_id: row.get("pane_id")?,
        tab_id: row.get("tab_id")?,
        agent_name: row.get("agent_name")?,
        blocked_by,
        labels,
        external_ref: row.get("external_ref")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        completed_at: row.get("completed_at")?,
        archived_at: row.get("archived_at")?,
        rank: row.get("rank")?,
        parent_id: row.get("parent_id")?,
        due_on: row.get("due_on")?,
        estimate_minutes: row
            .get::<_, Option<i64>>("estimate_minutes")?
            .map(|minutes| minutes.max(0) as u32),
        spent_minutes: row
            .get::<_, Option<i64>>("spent_minutes")?
            .map(|minutes| minutes.max(0) as u32),
        awaiting_agent_work: row.get::<_, i64>("awaiting_agent_work")? != 0,
        goal_item: row.get::<_, i64>("goal_item")? != 0,
        base_branch: row.get("base_branch")?,
        machine: row.get("machine")?,
        always_worktree: row.get("always_worktree")?,
        branch: row.get("branch")?,
        waiting: row
            .get::<_, Option<String>>("waiting")?
            .and_then(|wait| map_wait(&wait)),
    })
}

fn map_wait(wait: &str) -> Option<AgentWait> {
    let (role, agent, since, machine): (String, _, _, _) = serde_json::from_str(wait).ok()?;
    Some(AgentWait {
        role: AgentRole::parse(&role)?,
        agent,
        since,
        machine,
    })
}

/// A human moves an item.
fn move_by_hand(
    tx: &Transaction<'_>,
    board_id: i64,
    key: &str,
    to: Status,
    kind: EventKind,
) -> Result<(), StoreError> {
    let before = query_item(tx, board_id, key)?;
    move_in_tx(tx, board_id, key, to, kind)?;
    let Some(before) = before else {
        return Ok(());
    };
    if to == Status::Review {
        // Together with the move: nobody would review it if this process was killed now.
        review_is_due(tx, before.id)?;
    }
    waits_after_move(tx, &before)
}

pub(super) fn validate_due_on(value: Option<&str>) -> Result<Option<String>, StoreError> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    value
        .parse::<Date>()
        .map_err(|_| StoreError::InvalidDueDate(value.to_string()))?;
    Ok(Some(value.to_string()))
}

/// What an edit sets. `None` keeps the value that the item has when the edit is written, which may
/// be another one than the editor has seen; `Some(None)` clears it.
#[derive(Debug, Clone, Default)]
pub struct ItemEdit {
    pub title: Option<String>,
    pub kind: Option<ItemKind>,
    pub priority: Option<u8>,
    pub points: Option<Option<u32>>,
    pub difficulty: Option<Option<Difficulty>>,
    pub description: Option<Option<String>>,
    pub acceptance: Option<Option<String>>,
    pub labels: Option<Vec<String>>,
    pub external_ref: Option<Option<String>>,
    pub due_on: Option<Option<String>>,
    pub estimate_minutes: Option<Option<u32>>,
    pub spent_minutes: Option<Option<u32>>,
    pub machine: Option<Option<String>>,
    pub base_branch: Option<Option<String>>,
    pub parent: Option<Option<String>>,
}

impl ItemEdit {
    /// Sets every field to what `item` has.
    pub fn of(item: &Item) -> Self {
        Self {
            title: Some(item.title.clone()),
            kind: Some(item.kind),
            priority: Some(item.priority),
            points: Some(item.points),
            difficulty: Some(item.difficulty),
            description: Some(item.description.clone()),
            acceptance: Some(item.acceptance.clone()),
            labels: Some(item.labels.clone()),
            external_ref: Some(item.external_ref.clone()),
            due_on: Some(item.due_on.clone()),
            estimate_minutes: Some(item.estimate_minutes),
            spent_minutes: Some(item.spent_minutes),
            machine: Some(item.machine.clone()),
            base_branch: Some(item.base_branch.clone()),
            parent: None,
        }
    }

    /// Leaves out what `other` sets to the same.
    pub fn without(self, other: &Self) -> Self {
        fn new<T: PartialEq>(mine: Option<T>, other: &Option<T>) -> Option<T> {
            mine.filter(|mine| other.as_ref() != Some(mine))
        }
        Self {
            title: new(self.title, &other.title),
            kind: new(self.kind, &other.kind),
            priority: new(self.priority, &other.priority),
            points: new(self.points, &other.points),
            difficulty: new(self.difficulty, &other.difficulty),
            description: new(self.description, &other.description),
            acceptance: new(self.acceptance, &other.acceptance),
            labels: new(self.labels, &other.labels),
            external_ref: new(self.external_ref, &other.external_ref),
            due_on: new(self.due_on, &other.due_on),
            estimate_minutes: new(self.estimate_minutes, &other.estimate_minutes),
            spent_minutes: new(self.spent_minutes, &other.spent_minutes),
            machine: new(self.machine, &other.machine),
            base_branch: new(self.base_branch, &other.base_branch),
            parent: new(self.parent, &other.parent),
        }
    }

    /// The names of the fields that it sets, as the human's editor shows them.
    pub fn fields(&self) -> Vec<&'static str> {
        [
            ("title", self.title.is_some()),
            ("kind", self.kind.is_some()),
            ("priority", self.priority.is_some()),
            ("points", self.points.is_some()),
            ("difficulty", self.difficulty.is_some()),
            ("labels", self.labels.is_some()),
            ("external_ref", self.external_ref.is_some()),
            ("due_on", self.due_on.is_some()),
            ("estimate_minutes", self.estimate_minutes.is_some()),
            ("spent_minutes", self.spent_minutes.is_some()),
            ("machine", self.machine.is_some()),
            ("base_branch", self.base_branch.is_some()),
            ("description", self.description.is_some()),
            ("acceptance", self.acceptance.is_some()),
            ("parent", self.parent.is_some()),
        ]
        .into_iter()
        .filter_map(|(field, is_set)| is_set.then_some(field))
        .collect()
    }

    fn validate(&self) -> Result<(), DomainError> {
        if self.title.as_deref().is_some_and(|it| it.trim().is_empty()) {
            return Err(DomainError::EmptyTitle);
        }
        if self.priority.is_some_and(|it| !(1..=5).contains(&it)) {
            return Err(DomainError::InvalidPriority);
        }
        if self.points.flatten().is_some_and(|points| points > 100) {
            return Err(DomainError::InvalidPoints);
        }
        Ok(())
    }
}

/// Refuse an `edit` of somebody who has seen the item as in `seen`, if it sets a field that has
/// got another value since. They would replace what they do not know of.
pub(super) fn guard_seen(now: &Item, seen: &Item, edit: &ItemEdit) -> Result<(), StoreError> {
    let now = ItemEdit::of(now);
    let mut fields = edit.clone().without(&now).fields();
    let changed = now.without(&ItemEdit::of(seen)).fields();
    fields.retain(|field| changed.contains(field));
    if fields.is_empty() {
        return Ok(());
    }
    Err(StoreError::ChangedMeanwhile(fields.join(", ")))
}

/// See [`Store::update_item`]. The `item` has been read in the same transaction.
pub(super) fn update_in_tx(
    tx: &Transaction<'_>,
    item: &Item,
    edit: &ItemEdit,
    caller_pane: Option<&str>,
    now: &str,
) -> Result<(), StoreError> {
    edit.validate()?;
    let title = edit.title.as_deref().unwrap_or(&item.title).trim();
    let labels = serde_json::to_string(edit.labels.as_ref().unwrap_or(&item.labels))?;
    let description = match &edit.description {
        Some(text) => clean_text(text.as_deref()),
        None => item.description.clone(),
    };
    let acceptance = match &edit.acceptance {
        Some(text) => clean_text(text.as_deref()),
        None => item.acceptance.clone(),
    };
    let due_on = match &edit.due_on {
        Some(value) => validate_due_on(value.as_deref())?,
        None => item.due_on.clone(),
    };
    let difficulty = edit.difficulty.unwrap_or(item.difficulty);
    let base_branch = match &edit.base_branch {
        Some(value) => value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        None => item.base_branch.clone(),
    };

    tx.execute(
        "UPDATE item
         SET title = ?1, kind = ?2, priority = ?3, points = ?4,
             description = ?5, acceptance = ?6, labels = ?7,
             external_ref = ?8, updated_at = ?9,
             due_on = ?10, estimate_minutes = ?11, spent_minutes = ?12,
             difficulty = ?13, base_branch = ?14
         WHERE id = ?15",
        params![
            title,
            edit.kind.unwrap_or(item.kind).as_str(),
            edit.priority.unwrap_or(item.priority),
            edit.points.unwrap_or(item.points),
            description,
            acceptance,
            labels,
            edit.external_ref.as_ref().unwrap_or(&item.external_ref),
            now,
            due_on,
            edit.estimate_minutes.unwrap_or(item.estimate_minutes),
            edit.spent_minutes.unwrap_or(item.spent_minutes),
            difficulty.map(Difficulty::as_str),
            base_branch,
            item.id
        ],
    )?;
    let mut edited = query_item(tx, item.board_id, &item.key)?
        .ok_or_else(|| StoreError::ItemNotFound(item.key.clone()))?;
    if let Some(machine) = &edit.machine {
        edited.machine = machine.as_deref().map(machine_name).transpose()?;
    }
    let by_agent = is_any_agent(tx, caller_pane)?;
    record_edit(tx, item, &edited, by_agent, now)?;
    if let Some(machine) = &edit.machine {
        assign_in_tx(tx, item, machine.as_deref(), now)?;
    }
    if let Some(parent) = &edit.parent {
        set_parent_in_tx(tx, item.board_id, &item.key, parent.as_deref())?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ItemFilter {
    pub status: Option<Status>,
    pub sprint: SprintFilter,
    /// Include soft-archived items (normally hidden).
    pub include_archived: bool,
}

/// Record an edit of an item: the fields in which it differs `after` that, and what its
/// description and its acceptance criteria said `before`, if they are among them.
pub(super) fn record_edit(
    tx: &Transaction<'_>,
    before: &Item,
    after: &Item,
    by_agent: bool,
    now: &str,
) -> Result<(), StoreError> {
    let changed = EditedField::changed(before, after);
    let note = if changed.is_empty() {
        event_note::FIELDS_UPDATED.to_string()
    } else {
        let names: Vec<&str> = changed.iter().map(|field| field.as_str()).collect();
        let template = if by_agent {
            event_note::CHANGED_BY_AGENT
        } else {
            event_note::CHANGED
        };
        Message::new(template, [names.join(", ")]).to_string()
    };
    let detail = EditDetail::of(before, &changed, !by_agent);
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note, payload_json)
         VALUES (?1, ?2, 'edited', ?3, ?3, ?4, ?5)",
        params![
            before.id,
            now,
            before.status.as_str(),
            note,
            detail.as_ref().map(|detail| {
                EventPayload::Edit(EditPayload {
                    before: detail.before.clone(),
                })
                .to_json_for(EventKind::Edited)
            })
        ],
    )?;
    if !by_agent {
        mark_own(tx, tx.last_insert_rowid())?;
    }
    Ok(())
}

/// See [`Store::set_item_sprint`].
fn assign_sprint(
    tx: &rusqlite::Transaction<'_>,
    board_id: i64,
    key: &str,
    sprint_id: Option<i64>,
) -> Result<(), StoreError> {
    let item =
        query_item(tx, board_id, key)?.ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
    if matches!(item.status, Status::Done | Status::Cancelled) {
        return Err(StoreError::ItemNotPlannable(item.status));
    }

    let sprint_name = match sprint_id {
        Some(id) => {
            let name = tx
                .query_row(
                    "SELECT name FROM sprint
                     WHERE id = ?1 AND board_id = ?2 AND state = 'active'",
                    params![id, board_id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            Some(name.ok_or(StoreError::NoActiveSprint(board_id))?)
        }
        None => None,
    };

    let now = now_rfc3339();
    tx.execute(
        "UPDATE item SET sprint_id = ?1, updated_at = ?2 WHERE id = ?3",
        params![sprint_id, now, item.id],
    )?;
    if item.sprint_id != sprint_id {
        if let Some(previous) = item.sprint_id {
            let previous_name: String =
                tx.query_row("SELECT name FROM sprint WHERE id = ?1", [previous], |row| {
                    row.get(0)
                })?;
            record_scope_event(
                tx,
                item.id,
                EventKind::RemovedFromSprint,
                previous,
                &previous_name,
                &now,
            )?;
        }
        if let (Some(id), Some(name)) = (sprint_id, &sprint_name) {
            record_scope_event(tx, item.id, EventKind::AddedToSprint, id, name, &now)?;
        }
    }
    Ok(())
}

/// Whether an item always has a worktree of its own, see [`Item::always_worktree`]. It has to be
/// said before the item is started: work that has begun stays where it is.
pub(super) fn mark_always_worktree(
    tx: &rusqlite::Transaction<'_>,
    board_id: i64,
    key: &str,
    always_worktree: bool,
) -> Result<(), StoreError> {
    let changed = tx.execute(
        "UPDATE item SET always_worktree = ?1 WHERE board_id = ?2 AND key = ?3",
        params![always_worktree, board_id, key],
    )?;
    if changed == 0 {
        return Err(StoreError::ItemNotFound(key.to_string()));
    }
    Ok(())
}

pub(super) fn count_own_items(conn: &Connection, board_id: i64) -> Result<i64, StoreError> {
    let count = format!("SELECT COUNT(*) FROM item i WHERE i.board_id = ?1 AND {NOT_RECEIVED}");
    Ok(conn.query_row(&count, [board_id], |row| row.get(0))?)
}

impl Store {
    pub fn create_item(
        &mut self,
        board_id: i64,
        new: &NewItem,
        sprint_id: Option<i64>,
    ) -> Result<Item, StoreError> {
        new.validate()?;

        let tx = self.write_tx()?;
        guard_new_items(&tx, std::iter::once(new.machine.as_deref()))?;
        let next: i64 = tx.query_row(
            "SELECT COALESCE(MAX(CAST(SUBSTR(key, 3) AS INTEGER)), 0) + 1
             FROM item
             WHERE board_id = ?1 AND key LIKE 'S-%'",
            [board_id],
            |row| row.get(0),
        )?;
        let key = format!("S-{next}");
        let now = now_rfc3339();
        let labels = serde_json::to_string(&new.labels)?;

        tx.execute(
            "INSERT INTO item
               (board_id, key, kind, title, description, acceptance, status, priority, points,
                sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels,
                external_ref, created_at, updated_at, completed_at,
                due_on, estimate_minutes, spent_minutes, goal_item, machine, difficulty)
             VALUES
               (?1, ?2, ?3, ?4, ?5, ?6, 'backlog', ?7, ?8,
                ?9, ?10, ?11, ?12, ?13, NULL, ?14, ?15,
                ?16, ?16, NULL, ?17, ?18, ?19, ?20, ?21, ?22)",
            params![
                board_id,
                key,
                new.kind.as_str(),
                new.title.trim(),
                new.description.as_deref(),
                new.acceptance.as_deref(),
                new.priority,
                new.points,
                sprint_id,
                new.workspace_id.as_deref(),
                new.pane_id.as_deref(),
                new.tab_id.as_deref(),
                new.agent_name.as_deref(),
                labels,
                new.external_ref.as_deref(),
                now,
                validate_due_on(new.due_on.as_deref())?,
                new.estimate_minutes,
                new.spent_minutes,
                new.goal_item,
                new.machine.as_deref(),
                new.difficulty.map(Difficulty::as_str),
            ],
        )?;
        let id = tx.last_insert_rowid();

        tx.execute(
            "INSERT INTO item_event
               (item_id, at, kind, from_status, to_status, note, payload_json)
             VALUES (?1, ?2, 'created', NULL, 'backlog', ?3, ?4)",
            params![
                id,
                now,
                new.title.trim(),
                new.is_linked().then(|| {
                    EventPayload::AgentLink(AgentLinkPayload {
                        herdr_socket: this_server(),
                        agent_kind: None,
                        agent_session: None,
                    })
                    .to_json_for(EventKind::Created)
                })
            ],
        )?;
        record_assignment(&tx, id, None, new.machine.as_deref(), &now)?;
        if let Some(sprint_id) = sprint_id {
            let name: String = tx.query_row(
                "SELECT name FROM sprint WHERE id = ?1",
                [sprint_id],
                |row| row.get(0),
            )?;
            record_scope_event(&tx, id, EventKind::AddedToSprint, sprint_id, &name, &now)?;
        }

        tx.commit()?;
        self.get_item(board_id, &key)?
            .ok_or_else(|| StoreError::ItemNotFound(key))
    }

    pub fn get_item(&self, board_id: i64, key: &str) -> Result<Option<Item>, StoreError> {
        Ok(query_item(&self.conn, board_id, key)?)
    }

    /// Whether a board has ever had an item: archived ones count as well.
    pub fn has_items(&self, board_id: i64) -> Result<bool, StoreError> {
        let has_items = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM item WHERE board_id = ?1)",
            [board_id],
            |row| row.get(0),
        )?;
        Ok(has_items)
    }

    /// How many items the board has that were created on this computer, those that are over or
    /// archived included. Others came with a Dispatch while another board was joined in its
    /// place.
    pub fn count_own_items(&self, board_id: i64) -> Result<i64, StoreError> {
        count_own_items(&self.conn, board_id)
    }

    pub fn list_items(&self, board_id: i64, filter: ItemFilter) -> Result<Vec<Item>, StoreError> {
        let current_sprint_id = self.current_sprint(board_id)?.map(|sprint| sprint.id);
        let sprint_mode = match filter.sprint {
            SprintFilter::All => "all",
            SprintFilter::Backlog => "backlog",
            SprintFilter::Current => "current",
            SprintFilter::CurrentWork => "current_work",
        };
        let status = filter.status.map(Status::as_str);

        let sql = format!(
            "SELECT {ITEM_COLUMNS}
             FROM item
             WHERE board_id = ?1
               AND (?2 IS NULL OR status = ?2)
               AND (?3 = 'all'
                    OR (?3 = 'backlog' AND sprint_id IS NULL)
                    OR (?3 = 'current' AND sprint_id = ?4)
                    OR (?3 = 'current_work'
                        AND (status NOT IN ('done', 'cancelled')
                             OR sprint_id = ?4
                             OR (?4 IS NULL
                                 AND NOT EXISTS (
                                     SELECT 1 FROM sprint
                                     WHERE sprint.id = item.sprint_id
                                       AND sprint.state IN ('closed', 'cancelled'))))))
               AND (?5 = 1 OR archived_at IS NULL)
             ORDER BY priority ASC, rank ASC, id ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![
                board_id,
                status,
                sprint_mode,
                current_sprint_id,
                filter.include_archived
            ],
            map_item,
        )?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }
        Ok(items)
    }

    /// Items assigned to one sprint, including closed sprints. Used by the
    /// board's history view. Archived items are excluded unless requested.
    pub fn list_items_for_sprint(
        &self,
        board_id: i64,
        sprint_id: i64,
        include_archived: bool,
    ) -> Result<Vec<Item>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {ITEM_COLUMNS} FROM item
             WHERE board_id = ?1 AND sprint_id = ?2
               AND (?3 = 1 OR archived_at IS NULL)
             ORDER BY priority ASC, rank ASC, id ASC"
        ))?;
        let rows = stmt.query_map(params![board_id, sprint_id, include_archived], map_item)?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }
        Ok(items)
    }

    pub fn move_item(&mut self, board_id: i64, key: &str, to: Status) -> Result<Item, StoreError> {
        self.move_as(board_id, key, to, EventKind::Moved)
    }

    /// Take back the last move of an item, which goes back `to` where it was.
    pub fn undo_move(&mut self, board_id: i64, key: &str, to: Status) -> Result<Item, StoreError> {
        self.move_as(board_id, key, to, EventKind::MoveUndone)
    }

    fn move_as(
        &mut self,
        board_id: i64,
        key: &str,
        to: Status,
        kind: EventKind,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        move_by_hand(&tx, board_id, key, to, kind)?;
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// Move several items in one transaction. Duplicate keys are ignored.
    pub fn move_items(
        &mut self,
        board_id: i64,
        keys: &[String],
        to: Status,
    ) -> Result<Vec<Item>, StoreError> {
        if keys.is_empty() {
            return Err(StoreError::NoItemsToMove);
        }

        let tx = self.write_tx()?;
        let mut seen = HashSet::new();
        for key in keys {
            if seen.insert(key.as_str()) {
                move_by_hand(&tx, board_id, key, to, EventKind::Moved)?;
            }
        }
        tx.commit()?;

        let mut items = Vec::with_capacity(keys.len());
        let mut seen = HashSet::new();
        for key in keys {
            if seen.insert(key)
                && let Some(item) = self.get_item(board_id, key)?
            {
                items.push(item);
            }
        }
        Ok(items)
    }

    /// Reorder an item inside its status + priority group.
    pub fn reorder_item(
        &mut self,
        board_id: i64,
        key: &str,
        target: ReorderTarget,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;

        let mut group: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, key FROM item
                 WHERE board_id = ?1 AND status = ?2 AND priority = ?3
                   AND archived_at IS NULL
                 ORDER BY rank ASC, id ASC",
            )?;
            let rows = stmt.query_map(
                params![board_id, item.status.as_str(), item.priority],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        group.retain(|(id, _)| *id != item.id);

        let anchor = match &target {
            ReorderTarget::Top => None,
            ReorderTarget::Before(anchor) | ReorderTarget::After(anchor) => Some(anchor.as_str()),
        };
        if let Some(anchor) = anchor {
            if anchor == item.key {
                return Ok(item);
            }
            let anchor_item = query_item(&tx, board_id, anchor)?
                .ok_or_else(|| StoreError::ItemNotFound(anchor.to_string()))?;
            if anchor_item.status != item.status || anchor_item.priority != item.priority {
                return Err(StoreError::RankMismatch(
                    anchor.to_string(),
                    item.key.clone(),
                ));
            }
        }

        let index = match &target {
            ReorderTarget::Top => 0,
            ReorderTarget::Before(anchor) => group
                .iter()
                .position(|(_, key)| key.as_str() == anchor)
                .ok_or_else(|| StoreError::RankAnchorMissing(anchor.clone()))?,
            ReorderTarget::After(anchor) => group
                .iter()
                .position(|(_, key)| key.as_str() == anchor)
                .map(|index| index + 1)
                .ok_or_else(|| StoreError::RankAnchorMissing(anchor.clone()))?,
        };
        group.insert(index, (item.id, item.key.clone()));

        for (rank, (id, _)) in group.iter().enumerate() {
            tx.execute(
                "UPDATE item SET rank = ?1 WHERE id = ?2",
                params![rank as i64, id],
            )?;
        }

        let note = match &target {
            ReorderTarget::Top => "moved to top".to_string(),
            ReorderTarget::Before(anchor) => format!("moved before {anchor}"),
            ReorderTarget::After(anchor) => format!("moved after {anchor}"),
        };
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, 'ranked', ?3)",
            params![item.id, now_rfc3339(), note],
        )?;
        tx.commit()?;

        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn get_item_by_id(&self, board_id: i64, id: i64) -> Result<Option<Item>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {ITEM_COLUMNS} FROM item WHERE board_id = ?1 AND id = ?2"),
                params![board_id, id],
                map_item,
            )
            .optional()?)
    }

    /// Copy or move an item into another board.
    ///
    /// Links, events, dependencies and hierarchy are not copied. A move
    /// archives the source item and records `moved_to_board`, keeping its
    /// history on the source board. The Machine goes along, unless it is only
    /// [the one that the item was started on](Self::is_started_here).
    pub fn transfer_item(
        &mut self,
        source_board_id: i64,
        target_board_id: i64,
        key: &str,
        copy: bool,
    ) -> Result<Item, StoreError> {
        self.transfer(source_board_id, target_board_id, key, copy, true)
    }

    /// Copy an item as [`Self::transfer_item`] does, but not the Machine that it is assigned to.
    pub fn copy_item_unassigned(
        &mut self,
        source_board_id: i64,
        target_board_id: i64,
        key: &str,
    ) -> Result<Item, StoreError> {
        self.transfer(source_board_id, target_board_id, key, true, false)
    }

    fn transfer(
        &mut self,
        source_board_id: i64,
        target_board_id: i64,
        key: &str,
        copy: bool,
        stays_assigned: bool,
    ) -> Result<Item, StoreError> {
        if source_board_id == target_board_id {
            return Err(StoreError::SameBoardTransfer);
        }
        let target_board = self
            .board_by_id(target_board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(target_board_id.to_string()))?;
        if target_board.archived_at.is_some() {
            return Err(StoreError::BoardArchived(target_board.slug));
        }

        let tx = self.write_tx()?;
        let source = query_item(&tx, source_board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if source.archived_at.is_some() {
            return Err(StoreError::ItemArchived(source.key));
        }
        // On the other board, nobody has begun to work on it.
        let keeps_machine = stays_assigned && !is_started_here(&tx, &source)?;

        let new = NewItem {
            kind: source.kind,
            title: source.title.clone(),
            description: source.description.clone(),
            acceptance: source.acceptance.clone(),
            priority: source.priority,
            points: source.points,
            difficulty: source.difficulty,
            labels: source.labels.clone(),
            external_ref: source.external_ref.clone(),
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: source.due_on.clone(),
            estimate_minutes: source.estimate_minutes,
            spent_minutes: source.spent_minutes,
            goal_item: false,
            machine: source.machine.clone().filter(|_| keeps_machine),
        };
        new.validate()?;

        let now = now_rfc3339();
        let keys = insert_plan_items(&tx, target_board_id, None, std::slice::from_ref(&new), &now)?;
        let target_key = keys
            .into_iter()
            .next()
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        mark_always_worktree(&tx, target_board_id, &target_key, source.always_worktree)?;

        if !copy {
            guard_may_leave_board(&tx, &source)?;
            tx.execute(
                "UPDATE item
                 SET archived_at = ?1, updated_at = ?1,
                     workspace_id = NULL, pane_id = NULL, tab_id = NULL, agent_name = NULL
                 WHERE id = ?2",
                params![now, source.id],
            )?;
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, note)
                 VALUES (?1, ?2, 'moved_to_board', ?3)",
                params![
                    source.id,
                    now,
                    format!("moved to board {}", target_board.slug)
                ],
            )?;
            archive_queued(&tx, source.id)?;
            leave_start_queue(&tx, source.id)?;
            fail_dependents(&tx, &source, QueuedStart::TRANSFERRED)?;
        }
        tx.commit()?;

        self.get_item(target_board_id, &target_key)?
            .ok_or_else(|| StoreError::ItemNotFound(target_key))
    }

    /// What `mark_always_worktree` does, for an item that nobody dispatches: what was done on it
    /// before is on its branch.
    pub fn set_always_worktree(
        &mut self,
        board_id: i64,
        key: &str,
        always_worktree: bool,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        mark_always_worktree(&tx, board_id, key, always_worktree)?;
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// Write what `edit` sets. All other fields keep what they have by now.
    ///
    /// `caller_pane` is the Herdr pane the request comes from: the history says whether it was one
    /// of an agent, because an agent can change the criteria that its own work is judged by.
    pub fn update_item(
        &mut self,
        board_id: i64,
        key: &str,
        edit: &ItemEdit,
        caller_pane: Option<&str>,
    ) -> Result<Item, StoreError> {
        self.update(board_id, key, edit, None, caller_pane)
    }

    /// The same for somebody who began some time ago, when the item was as in `seen`. It is refused
    /// as a whole if it sets a field that has got another value since.
    pub fn update_item_since(
        &mut self,
        seen: &Item,
        edit: &ItemEdit,
        caller_pane: Option<&str>,
    ) -> Result<Item, StoreError> {
        self.update(seen.board_id, &seen.key, edit, Some(seen), caller_pane)
    }

    fn update(
        &mut self,
        board_id: i64,
        key: &str,
        edit: &ItemEdit,
        seen: Option<&Item>,
        caller_pane: Option<&str>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if let Some(seen) = seen {
            guard_seen(&item, seen, edit)?;
        }
        update_in_tx(&tx, &item, edit, caller_pane, &now_rfc3339())?;
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// Move an item into the active sprint, or back to the backlog with
    /// `sprint_id = None`. Done and cancelled items are historical, so they
    /// cannot be replanned.
    pub fn set_item_sprint(
        &mut self,
        board_id: i64,
        key: &str,
        sprint_id: Option<i64>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        assign_sprint(&tx, board_id, key, sprint_id)?;
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// Like [`Self::set_item_sprint`] for several items: all of them, or none if one is
    /// refused.
    pub fn set_items_sprint(
        &mut self,
        board_id: i64,
        keys: &[String],
        sprint_id: Option<i64>,
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        for key in keys {
            assign_sprint(&tx, board_id, key, sprint_id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Hide an item from normal lists without deleting its history.
    pub fn archive_item(&mut self, board_id: i64, key: &str) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if item.archived_at.is_some() {
            return Ok(item);
        }
        guard_may_leave_board(&tx, &item)?;
        let now = now_rfc3339();
        tx.execute(
            "UPDATE item SET archived_at = ?1, updated_at = ?1 WHERE id = ?2",
            params![now, item.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, 'archived', ?3)",
            params![item.id, now, format!("from {}", item.status.as_str())],
        )?;
        archive_queued(&tx, item.id)?;
        leave_start_queue(&tx, item.id)?;
        fail_dependents(&tx, &item, QueuedStart::ARCHIVED)?;
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn unarchive_item(&mut self, board_id: i64, key: &str) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if item.archived_at.is_none() {
            return Ok(item);
        }
        let now = now_rfc3339();
        tx.execute(
            "UPDATE item SET archived_at = NULL, updated_at = ?1 WHERE id = ?2",
            params![now, item.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind) VALUES (?1, ?2, 'unarchived')",
            params![item.id, now],
        )?;
        // Archived in-flight work skips the carryover of `close_sprint`. If
        // its sprint closed meanwhile, apply that carryover now instead of
        // reviving it inside a closed sprint.
        if !is_terminal(item.status)
            && let Some(closed) = closed_sprint_name(&tx, &item)?
        {
            tx.execute(
                "UPDATE item
                 SET sprint_id = NULL, status = 'backlog', blocked_by = NULL
                 WHERE id = ?1",
                params![item.id],
            )?;
            clear_link(&tx, item.id)?;
            if item.status == Status::Review {
                end_review_visit(&tx, item.id, &now, "closed by sprint close")?;
            } else {
                end_checks(&tx, item.id, "closed by sprint close")?;
            }
            end_round(&tx, item.id)?;
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                 VALUES (?1, ?2, 'sprint_closed', ?3, 'backlog', ?4)",
                params![item.id, now, item.status.as_str(), closed],
            )?;
        }
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{BlockedBy, DomainError, ItemKind, Status};
    use crate::store::sqlite::Store;
    use crate::store::sqlite::error::StoreError;
    use crate::store::sqlite::sprints::SprintFilter;
    use crate::store::sqlite::test_support::*;

    #[test]
    fn creates_items_with_sequential_keys() {
        let mut store = store();
        let board = board(&mut store);

        let first = store
            .create_item(board.id, &new_item("first", Some(3)), None)
            .expect("first");
        let second = store
            .create_item(board.id, &new_item("second", Some(5)), None)
            .expect("second");

        assert_eq!(first.key, "S-1");
        assert_eq!(second.key, "S-2");
        assert_eq!(first.status, Status::Backlog);
        assert_eq!(first.labels, vec!["test".to_string()]);
    }

    #[test]
    fn only_a_board_that_never_had_an_item_has_none() {
        let mut store = store();
        let board = board(&mut store);
        let other = store.get_or_create_board("other", "Other", None).unwrap();
        assert!(!store.has_items(board.id).unwrap());

        let item = store
            .create_item(board.id, &new_item("first", None), None)
            .expect("item");
        assert!(store.has_items(board.id).unwrap());
        store.archive_item(board.id, &item.key).expect("archive");
        assert!(store.has_items(board.id).unwrap());
        assert!(!store.has_items(other.id).unwrap());
    }

    #[test]
    fn enforces_state_machine() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("story", Some(3)), None)
            .expect("item");

        assert!(matches!(
            store.move_item(board.id, &item.key, Status::InProgress),
            Err(StoreError::Transition(_))
        ));

        let item = store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        let item = store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("in progress");
        let item = store
            .move_item(board.id, &item.key, Status::Blocked)
            .expect("blocked");
        assert_eq!(item.blocked_by, Some(BlockedBy::Human));

        let item = store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("unblocked");
        assert_eq!(item.blocked_by, None);

        let item = store
            .move_item(board.id, &item.key, Status::Review)
            .expect("review");
        let item = store
            .move_item(board.id, &item.key, Status::Done)
            .expect("done");
        assert_eq!(item.status, Status::Done);
        assert!(item.completed_at.is_some());
    }

    #[test]
    fn archive_event_records_the_previous_status() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("review me", Some(1)), None)
            .expect("item");
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            store.move_item(board.id, &item.key, status).expect("move");
        }
        store.archive_item(board.id, &item.key).expect("archive");

        let events = store
            .events_for_board(board.id)
            .expect("events")
            .remove(&item.id)
            .expect("item events");
        let archived = events
            .iter()
            .find(|event| event.kind == "archived")
            .expect("archived event");
        assert_eq!(archived.note.as_deref(), Some("from review"));
    }

    #[test]
    fn archives_and_unarchives_items() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("archive me", Some(1)), None)
            .expect("item");

        let filter = |include_archived| ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived,
        };
        assert_eq!(store.list_items(board.id, filter(false)).unwrap().len(), 1);

        let archived = store.archive_item(board.id, &item.key).expect("archive");
        assert!(archived.archived_at.is_some());
        assert!(
            store
                .list_items(board.id, filter(false))
                .unwrap()
                .is_empty(),
            "archived items are hidden by default"
        );
        assert_eq!(store.list_items(board.id, filter(true)).unwrap().len(), 1);
        assert!(
            store.get_item(board.id, &item.key).unwrap().is_some(),
            "archived items are still addressable by key"
        );
        assert!(
            store
                .events_for_item(item.id)
                .unwrap()
                .iter()
                .any(|event| event.kind == "archived")
        );

        let unarchived = store
            .unarchive_item(board.id, &item.key)
            .expect("unarchive");
        assert!(unarchived.archived_at.is_none());
        assert_eq!(store.list_items(board.id, filter(false)).unwrap().len(), 1);
    }

    #[test]
    fn current_work_leaves_out_what_is_finished_unless_it_is_in_the_active_sprint() {
        let mut store = store();
        let board = board(&mut store);
        let add = |store: &mut Store, title: &str, sprint: Option<i64>| {
            store
                .create_item(board.id, &new_item(title, None), sprint)
                .expect("item")
                .key
        };
        let titles = |store: &Store, include_archived| {
            let filter = ItemFilter {
                status: None,
                sprint: SprintFilter::CurrentWork,
                include_archived,
            };
            let items = store.list_items(board.id, filter).expect("items");
            items.into_iter().map(|item| item.title).collect::<Vec<_>>()
        };

        // A board that has never had a sprint shows everything.
        let done = add(&mut store, "done without sprint", None);
        walk_to_done(&mut store, board.id, &done);
        let cancelled = add(&mut store, "cancelled without sprint", None);
        store
            .move_item(board.id, &cancelled, Status::Cancelled)
            .unwrap();
        add(&mut store, "open", None);
        let without_sprint = ["done without sprint", "cancelled without sprint", "open"];
        assert_eq!(titles(&store, false), without_sprint);

        let first = store.start_sprint(board.id, "s1", 7, None).unwrap().id;
        let done = add(&mut store, "done in s1", Some(first));
        walk_to_done(&mut store, board.id, &done);
        let cancelled = add(&mut store, "cancelled in s1", Some(first));
        store
            .move_item(board.id, &cancelled, Status::Cancelled)
            .unwrap();
        for title in ["carried over", "archived in s1"] {
            let key = add(&mut store, title, Some(first));
            store.move_item(board.id, &key, Status::Ready).unwrap();
        }
        store.archive_item(board.id, "S-7").unwrap();
        assert_eq!(
            titles(&store, false),
            ["open", "done in s1", "cancelled in s1", "carried over"]
        );

        // Between sprints, only those of the closed one go.
        store.close_sprint(board.id).unwrap();
        let mut between = without_sprint.to_vec();
        between.push("carried over");
        assert_eq!(titles(&store, false), between);
        between.push("archived in s1");
        assert_eq!(titles(&store, true), between, "it is unfinished");

        let second = store.start_sprint(board.id, "s2", 7, None).unwrap().id;
        let done = add(&mut store, "done in s2", Some(second));
        walk_to_done(&mut store, board.id, &done);
        assert_eq!(
            titles(&store, false),
            ["open", "carried over", "done in s2"]
        );

        // A cancelled sprint is over as well.
        store.cancel_sprint(board.id, "obsolete").unwrap();
        between.pop();
        assert_eq!(titles(&store, false), between);
    }

    #[test]
    fn moves_items_in_one_transaction() {
        let mut store = store();
        let board = board(&mut store);
        let first = store
            .create_item(board.id, &new_item("first", None), None)
            .expect("first");
        let second = store
            .create_item(board.id, &new_item("second", None), None)
            .expect("second");

        let moved = store
            .move_items(
                board.id,
                &[first.key.clone(), second.key.clone(), first.key.clone()],
                Status::Ready,
            )
            .expect("bulk move");
        assert_eq!(moved.len(), 2);
        assert!(moved.iter().all(|item| item.status == Status::Ready));

        // A bad transition rolls the whole batch back.
        let third = store
            .create_item(board.id, &new_item("third", None), None)
            .expect("third");
        let done = store
            .create_item(board.id, &new_item("done", None), None)
            .expect("done");
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store
                .move_item(board.id, &done.key, status)
                .expect("finish");
        }
        let error = store
            .move_items(
                board.id,
                &[third.key.clone(), done.key.clone()],
                Status::Ready,
            )
            .expect_err("done -> ready is invalid");
        assert!(matches!(error, StoreError::Transition(_)));
        assert_eq!(
            store
                .get_item(board.id, &third.key)
                .expect("get")
                .expect("item")
                .status,
            Status::Backlog,
            "the rollback restores earlier items"
        );
    }

    #[test]
    fn reorders_items_inside_a_priority_group() {
        let mut store = store();
        let board = board(&mut store);
        let first = store
            .create_item(board.id, &new_item("first", None), None)
            .expect("first");
        let second = store
            .create_item(board.id, &new_item("second", None), None)
            .expect("second");
        let third = store
            .create_item(board.id, &new_item("third", None), None)
            .expect("third");
        store
            .move_items(
                board.id,
                &[first.key.clone(), second.key.clone(), third.key.clone()],
                Status::Ready,
            )
            .expect("ready");

        let keys = |store: &Store| {
            store
                .list_items(
                    board.id,
                    ItemFilter {
                        status: Some(Status::Ready),
                        sprint: SprintFilter::All,
                        include_archived: false,
                    },
                )
                .expect("items")
                .into_iter()
                .map(|item| item.key)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            keys(&store),
            vec![first.key.clone(), second.key.clone(), third.key.clone()]
        );

        store
            .reorder_item(board.id, &third.key, ReorderTarget::Top)
            .expect("top");
        assert_eq!(
            keys(&store),
            vec![third.key.clone(), first.key.clone(), second.key.clone()]
        );

        store
            .reorder_item(
                board.id,
                &third.key,
                ReorderTarget::After(second.key.clone()),
            )
            .expect("after");
        assert_eq!(
            keys(&store),
            vec![first.key.clone(), second.key.clone(), third.key.clone()]
        );

        store
            .move_item(board.id, &first.key, Status::Backlog)
            .expect("back to backlog");
        assert!(matches!(
            store.reorder_item(
                board.id,
                &third.key,
                ReorderTarget::After(first.key.clone())
            ),
            Err(StoreError::RankMismatch(_, _))
        ));
    }

    #[test]
    fn creates_items_with_due_and_time_tracking() {
        let mut store = store();
        let board = board(&mut store);
        let mut new = new_item("timed", Some(2));
        new.due_on = Some("2027-01-15".to_string());
        new.estimate_minutes = Some(90);
        new.spent_minutes = Some(30);

        let item = store.create_item(board.id, &new, None).expect("create");
        assert_eq!(item.due_on.as_deref(), Some("2027-01-15"));
        assert_eq!(item.estimate_minutes, Some(90));
        assert_eq!(item.spent_minutes, Some(30));

        let mut invalid = new_item("bad due", None);
        invalid.due_on = Some("tomorrow".to_string());
        assert!(matches!(
            store.create_item(board.id, &invalid, None),
            Err(StoreError::InvalidDueDate(_))
        ));
    }

    #[test]
    fn a_database_from_before_the_difficulty_gets_it_without_any() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let board = board(&mut store);
        store
            .create_item(board.id, &new_item("work", Some(2)), None)
            .expect("item");
        // As v50 left it.
        store
            .conn
            .execute_batch("ALTER TABLE item DROP COLUMN difficulty; PRAGMA user_version = 50;")
            .expect("v50");
        drop(store);

        let mut store = Store::open(&path).expect("upgrade");
        let item = store.get_item(board.id, "S-1").unwrap().expect("S-1");
        assert_eq!((item.points, item.difficulty), (Some(2), None));
        let mut new = new_item("more", None);
        new.difficulty = Some(Difficulty::Hard);
        let item = store.create_item(board.id, &new, None).expect("item");
        assert_eq!(item.difficulty, Some(Difficulty::Hard));
    }

    #[test]
    fn transfers_items_between_boards() {
        let mut store = store();
        let source_board = store
            .get_or_create_board("source", "Source", None)
            .expect("source board");
        let target_board = store
            .get_or_create_board("target", "Target", None)
            .expect("target board");
        let item = store
            .create_item(source_board.id, &new_item("transfer me", Some(3)), None)
            .expect("item");

        let copied = store
            .transfer_item(source_board.id, target_board.id, &item.key, true)
            .expect("copy");
        assert_eq!(copied.title, item.title);
        assert_eq!(copied.points, Some(3));
        assert_eq!(copied.sprint_id, None);
        assert!(
            store
                .get_item(source_board.id, &item.key)
                .expect("source")
                .expect("item")
                .archived_at
                .is_none(),
            "a copy leaves the source visible"
        );

        let moved = store
            .transfer_item(source_board.id, target_board.id, &item.key, false)
            .expect("move");
        assert_eq!(moved.title, item.title);
        let source = store
            .get_item(source_board.id, &item.key)
            .expect("source")
            .expect("item");
        assert!(source.archived_at.is_some(), "a move archives the source");
        assert!(matches!(
            store.transfer_item(source_board.id, source_board.id, &item.key, true),
            Err(StoreError::SameBoardTransfer)
        ));
    }

    #[test]
    fn an_edit_records_or_clears_the_base_branch() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("work", Some(1)), None)
            .expect("item");
        let recorded = ItemEdit {
            base_branch: Some(Some(" main ".to_string())),
            ..ItemEdit::default()
        };
        let updated = store
            .update_item(board.id, &item.key, &recorded, None)
            .expect("record");
        assert_eq!(updated.base_branch.as_deref(), Some("main"));
        let events = store.events_for_item(item.id).expect("events");
        assert_eq!(
            events.last().expect("event").note.as_deref(),
            Some("changed: base_branch")
        );

        let cleared = ItemEdit {
            base_branch: Some(None),
            ..ItemEdit::default()
        };
        let updated = store
            .update_item(board.id, &item.key, &cleared, None)
            .expect("clear");
        assert_eq!(updated.base_branch, None);
    }

    #[test]
    fn updates_item_fields() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("original", Some(1)), None)
            .expect("item");

        let edit = ItemEdit {
            title: Some("updated title".to_string()),
            kind: Some(ItemKind::Bug),
            priority: Some(1),
            points: Some(Some(8)),
            difficulty: None,
            description: Some(Some("new description".to_string())),
            acceptance: Some(Some("new acceptance".to_string())),
            labels: Some(vec!["a".to_string(), "b".to_string()]),
            external_ref: None,
            due_on: Some(Some("2027-01-15".to_string())),
            estimate_minutes: Some(Some(90)),
            spent_minutes: Some(Some(45)),
            machine: None,
            base_branch: None,
            parent: None,
        };
        let updated = store
            .update_item(board.id, &item.key, &edit, None)
            .expect("update");
        assert_eq!(updated.title, "updated title");
        assert_eq!(updated.kind, ItemKind::Bug);
        assert_eq!(updated.due_on.as_deref(), Some("2027-01-15"));
        assert_eq!(updated.estimate_minutes, Some(90));
        assert_eq!(updated.spent_minutes, Some(45));
        assert_eq!(updated.priority, 1);
        assert_eq!(updated.points, Some(8));
        assert_eq!(updated.description.as_deref(), Some("new description"));
        assert_eq!(updated.acceptance.as_deref(), Some("new acceptance"));
        assert_eq!(updated.labels, vec!["a".to_string(), "b".to_string()]);

        let events = store.events_for_item(item.id).expect("events");
        assert_eq!(events.last().expect("event").kind, "edited");

        let invalid = ItemEdit {
            title: Some("  ".to_string()),
            ..edit.clone()
        };
        assert!(matches!(
            store.update_item(board.id, &item.key, &invalid, None),
            Err(StoreError::Domain(DomainError::EmptyTitle))
        ));

        let invalid_due = ItemEdit {
            due_on: Some(Some("not-a-date".to_string())),
            ..edit
        };
        assert!(matches!(
            store.update_item(board.id, &item.key, &invalid_due, None),
            Err(StoreError::InvalidDueDate(_))
        ));
    }

    #[test]
    fn the_history_says_what_an_edit_has_changed() {
        let mut store = store();
        let board = board(&mut store);
        let new = NewItem {
            acceptance: Some("- fast\n- safe\n".to_string()),
            ..new_item("upload", Some(1))
        };
        let item = store.create_item(board.id, &new, None).expect("item");
        let mut edit = |change: &dyn Fn(&mut ItemEdit)| {
            let item = store.get_item(board.id, &item.key).unwrap().unwrap();
            let mut edit = ItemEdit {
                machine: None,
                ..ItemEdit::of(&item)
            };
            change(&mut edit);
            store
                .update_item(board.id, &item.key, &edit, None)
                .expect("edit");
            let mut events = store.events_for_item(item.id).expect("events");
            events.retain(|event| event.is(EventKind::Edited));
            let last = events.pop().expect("an edit");
            let detail = last.edit.map(|edit| serde_json::json!(edit));
            (last.note.expect("a note"), detail.unwrap_or_default())
        };
        let nothing = serde_json::Value::Null;
        // Only the blanks around the criteria are gone.
        let unchanged = ("fields updated".to_string(), nothing.clone());
        assert_eq!(edit(&|_| ()), unchanged);
        let some = edit(&|edit| {
            edit.points = Some(Some(2));
            edit.due_on = Some(Some("2027-01-15".to_string()));
            edit.machine = Some(Some("mini".to_string()));
        });
        assert_eq!(
            some,
            ("changed: points, due_on, machine".to_string(), nothing)
        );
        let texts = edit(&|edit| {
            edit.title = Some("download".to_string());
            edit.acceptance = Some(Some("- fast".to_string()));
            edit.description = Some(Some("why".to_string()));
        });
        assert_eq!(texts.0, "changed: title, description, acceptance");
        let before = serde_json::json!({ "acceptance": "- fast\n- safe", "description": null });
        let detail = serde_json::json!({ "before": before, "by_human": true });
        assert_eq!(texts.1, detail);
        assert_eq!(edit(&|_| ()), unchanged);
    }

    #[test]
    fn an_edit_is_by_an_agent_if_it_comes_from_the_pane_of_one() {
        let mut store = store();
        let board = board(&mut store);
        let agent = ready_item(&mut store, board.id);
        store
            .start_item_link(board.id, &agent, "w5", "w5:p1", None, "scrum-s-1")
            .expect("start");
        let reviewed = item_in_review(&mut store, board.id, "reviewed");
        start_test_review(&mut store, board.id, &reviewed.key);
        let mut count = 0;
        let mut by_human = |store: &mut Store, key: &str, pane: Option<&str>| {
            count += 1;
            let item = store.get_item(board.id, key).unwrap().unwrap();
            let edit = ItemEdit {
                acceptance: Some(Some(format!("version {count}"))),
                ..ItemEdit::default()
            };
            store.update_item(board.id, key, &edit, pane).expect("edit");
            let event = store.events_for_item(item.id).expect("events").pop();
            let event = event.expect("an event");
            let by_human = event.edit.expect("a detail").by_human;
            let note = if by_human {
                "changed: acceptance"
            } else {
                "changed by an agent: acceptance"
            };
            assert_eq!(event.note.as_deref(), Some(note));
            let marked = store.events_by_human(board.id).expect("events");
            assert_eq!(marked.contains(&event.id), by_human);
            by_human
        };
        // The agent of the item, that of another one and a Reviewer.
        assert!(!by_human(&mut store, &agent, Some("w5:p1")));
        assert!(!by_human(&mut store, &reviewed.key, Some("w5:p1")));
        assert!(!by_human(&mut store, &reviewed.key, Some("w10:p1")));
        assert!(by_human(&mut store, &agent, None));
        assert!(by_human(&mut store, &agent, Some("w5:p2")));
        // Every Herdr session has a pane with this id.
        let item = store.get_item(board.id, &agent).unwrap().unwrap();
        link_in_session(&store, item.id, Some("/sessions/other/herdr.sock"));
        assert!(by_human(&mut store, &agent, Some("w5:p1")));
    }

    #[test]
    fn an_edit_leaves_the_other_fields_as_they_are_by_now() {
        let mut store = store();
        let board = board(&mut store);
        let seen = store
            .create_item(board.id, &new_item("original", Some(1)), None)
            .expect("item");
        let points = ItemEdit {
            points: Some(Some(8)),
            labels: Some(Vec::new()),
            ..ItemEdit::default()
        };
        store
            .update_item(board.id, "S-1", &points, None)
            .expect("edit");

        let title = ItemEdit {
            title: Some("other".to_string()),
            ..ItemEdit::default()
        };
        let item = store.update_item_since(&seen, &title, None).expect("edit");
        assert_eq!((item.title.as_str(), item.points), ("other", Some(8)));
        assert_eq!(item.labels, [] as [String; 0]);

        // Both have set the points to the same, so nobody loses anything.
        store
            .update_item_since(&seen, &points, None)
            .expect("the same");
        let both = ItemEdit {
            priority: Some(1),
            points: Some(Some(5)),
            labels: Some(vec!["a".to_string()]),
            ..ItemEdit::default()
        };
        let refused = store.update_item_since(&seen, &both, None).unwrap_err();
        assert_eq!(
            refused.to_string(),
            "changed on the board in the meantime: points, labels"
        );
        let item = store.get_item(board.id, "S-1").unwrap().unwrap();
        assert_eq!((item.priority, item.points), (seen.priority, Some(8)));
        store
            .update_item_since(&item, &both, None)
            .expect("seen by now");
    }
}
