//! Validating and restoring a board from a backup payload.

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::params;

use super::boards::creation_time;
use super::error::StoreError;
use super::relations::ItemDependency;
use super::started_here::forget_old_name;
use super::{Store, now_rfc3339};
use crate::domain::{
    AgentRole, BlockedBy, Board, Difficulty, EditPayload, EventKind, EventPayload, FollowUp,
    FollowUpState, GoalOutcome, Item, ItemEvent, ProductGoal, ProductGoalState, ReworkPayload,
    ScopePayload, Sprint, SprintSnapshot, SprintState, Status, WaitsInHistory, is_valid_board_slug,
    is_valid_item_key,
};
use crate::store::migrations::BY_HUMAN_BEFORE_V29;

/// A backup payload prepared for insertion into a fresh board.
///
/// A backup file carries database ids only so it is self-describing; restore
/// remaps every reference to the ids SQLite assigns. These come in the same order.
#[derive(Debug, Clone)]
pub struct RestorePayload {
    pub board_slug: String,
    pub board_name: String,
    pub board_repo_root: Option<String>,
    pub sprints: Vec<Sprint>,
    /// The burndowns of the sprints. Empty for a backup from before it had them.
    pub sprint_snapshots: Vec<SprintSnapshot>,
    pub items: Vec<Item>,
    /// Events keyed by item key.
    pub events: BTreeMap<String, Vec<ItemEvent>>,
    /// The ids of the events that are what the human did. `None` if the backup is
    /// from a version that did not record it.
    pub events_by_human: Option<HashSet<i64>>,
    /// The sprints that items have joined or left, by the ids of the events that say so. Empty
    /// for a backup from before it had them. Nothing in the database makes sure that an event
    /// names a sprint that is there, so one that is not in the backup is no reason to refuse it.
    pub event_sprints: BTreeMap<i64, i64>,
    /// Dependencies use item keys so a backup stays self-describing.
    pub dependencies: Vec<ItemDependency>,
    /// Product Goals, in any order; at most one may be active.
    pub product_goals: Vec<ProductGoal>,
    /// Follow-ups name their items by key. Empty for a backup from before there were any.
    pub follow_ups: Vec<FollowUp>,
}

impl Store {
    /// Validate a backup payload without writing anything.
    ///
    /// `restore` runs this for `--dry-run` and again before opening its
    /// transaction, so an invalid file never leaves a partial board behind.
    pub fn validate_restore(&self, payload: &RestorePayload) -> Result<(), StoreError> {
        if !is_valid_board_slug(&payload.board_slug) {
            return Err(StoreError::InvalidBoardSlug(payload.board_slug.clone()));
        }
        if self.board_by_slug(&payload.board_slug)?.is_some() {
            return Err(StoreError::BoardSlugExists(payload.board_slug.clone()));
        }

        let mut sprint_ids = HashSet::with_capacity(payload.sprints.len());
        for sprint in &payload.sprints {
            if !sprint_ids.insert(sprint.id) {
                return Err(StoreError::DuplicateSprintId(sprint.id));
            }
        }
        let active_sprints = payload
            .sprints
            .iter()
            .filter(|sprint| sprint.state == SprintState::Active)
            .count();
        if active_sprints > 1 {
            return Err(StoreError::MultipleActiveSprints);
        }

        let mut snapshots = HashSet::with_capacity(payload.sprint_snapshots.len());
        for snapshot in &payload.sprint_snapshots {
            if !sprint_ids.contains(&snapshot.sprint_id) {
                return Err(StoreError::UnknownSnapshotSprint(snapshot.sprint_id));
            }
            if !snapshots.insert((snapshot.sprint_id, &snapshot.day)) {
                return Err(StoreError::DuplicateSnapshot {
                    sprint_id: snapshot.sprint_id,
                    day: snapshot.day.clone(),
                });
            }
        }

        let mut item_keys = HashSet::with_capacity(payload.items.len());
        for item in &payload.items {
            if !is_valid_item_key(&item.key) {
                return Err(StoreError::InvalidItemKey(item.key.clone()));
            }
            if !item_keys.insert(item.key.clone()) {
                return Err(StoreError::DuplicateItemKey(item.key.clone()));
            }
            if let Some(sprint_id) = item.sprint_id
                && !sprint_ids.contains(&sprint_id)
            {
                return Err(StoreError::UnknownSprintReference {
                    key: item.key.clone(),
                    sprint_id,
                });
            }
        }

        for key in payload.events.keys() {
            if !item_keys.contains(key) {
                return Err(StoreError::UnknownEventItem(key.clone()));
            }
        }

        let item_ids: HashSet<i64> = payload.items.iter().map(|item| item.id).collect();
        let mut parents: HashMap<i64, i64> = HashMap::new();
        for item in &payload.items {
            let Some(parent_id) = item.parent_id else {
                continue;
            };
            if parent_id == item.id {
                return Err(StoreError::ParentSelf(item.key.clone()));
            }
            if !item_ids.contains(&parent_id) {
                return Err(StoreError::UnknownParentReference {
                    key: item.key.clone(),
                    parent_id,
                });
            }
            parents.insert(item.id, parent_id);
        }
        for item in &payload.items {
            let mut seen = HashSet::new();
            let mut current = parents.get(&item.id).copied();
            while let Some(id) = current {
                if id == item.id || !seen.insert(id) {
                    return Err(StoreError::BackupParentCycle(item.key.clone()));
                }
                current = parents.get(&id).copied();
            }
        }

        let mut dependencies = HashSet::new();
        for dependency in &payload.dependencies {
            if dependency.blocker_key == dependency.blocked_key {
                return Err(StoreError::DependencySelf(dependency.blocker_key.clone()));
            }
            for key in [&dependency.blocker_key, &dependency.blocked_key] {
                if !item_keys.contains(key) {
                    return Err(StoreError::UnknownDependencyItem(key.clone()));
                }
            }
            if !dependencies.insert((
                dependency.blocker_key.clone(),
                dependency.blocked_key.clone(),
            )) {
                return Err(StoreError::DuplicateDependency(
                    dependency.blocker_key.clone(),
                    dependency.blocked_key.clone(),
                ));
            }
        }

        for follow_up in &payload.follow_ups {
            for key in [Some(&follow_up.item), follow_up.filed_as.as_ref()]
                .into_iter()
                .flatten()
            {
                if !item_keys.contains(key) {
                    return Err(StoreError::UnknownFollowUpItem(key.clone()));
                }
            }
            if follow_up.filed_as.is_some() != (follow_up.state == FollowUpState::Filed) {
                return Err(StoreError::InconsistentFollowUp(follow_up.id));
            }
        }

        Ok(())
    }

    /// Insert a validated payload into a brand-new board in one transaction.
    ///
    /// Sprints and items are inserted in the order of their old ids, because lists and
    /// forecasts go by the new ones, and events in their recorded order.
    pub fn restore_board(&mut self, payload: &RestorePayload) -> Result<Board, StoreError> {
        self.validate_restore(payload)?;

        let now = now_rfc3339();
        let tx = self.write_tx()?;

        tx.execute(
            "INSERT INTO board (slug, name, repo_root, workspace_id, created_at, archived_at)
             VALUES (?1, ?2, ?3, NULL, ?4, NULL)",
            params![
                payload.board_slug,
                payload.board_name,
                payload.board_repo_root,
                creation_time()
            ],
        )?;
        let board_id = tx.last_insert_rowid();

        let mut sprints: Vec<&Sprint> = payload.sprints.iter().collect();
        sprints.sort_by_key(|sprint| sprint.id);
        let mut sprint_ids = HashMap::with_capacity(sprints.len());
        for sprint in sprints {
            tx.execute(
                "INSERT INTO sprint
                   (board_id, name, goal, starts_on, ends_on, state, velocity_points,
                    created_at, closed_at, requirements_path, capacity_points,
                    committed_points, goal_met, goal_note, goal_items_done,
                    goal_items_total, cancel_reason, scope_added_points,
                    scope_removed_points, review_held_at, retro_held_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                         ?16, ?17, ?18, ?19, ?20, ?21)",
                params![
                    board_id,
                    sprint.name,
                    sprint.goal,
                    sprint.starts_on,
                    sprint.ends_on,
                    sprint.state.as_str(),
                    sprint.velocity_points,
                    sprint.created_at,
                    sprint.closed_at,
                    sprint.requirements_path,
                    sprint.capacity_points,
                    sprint.committed_points,
                    sprint.goal_met.map(GoalOutcome::as_str),
                    sprint.goal_note,
                    sprint.goal_progress.map(|progress| progress.done),
                    sprint.goal_progress.map(|progress| progress.total),
                    sprint.cancel_reason,
                    sprint.scope_added_points,
                    sprint.scope_removed_points,
                    sprint.review_held_at,
                    sprint.retro_held_at
                ],
            )?;
            sprint_ids.insert(sprint.id, tx.last_insert_rowid());
        }
        for snapshot in &payload.sprint_snapshots {
            tx.execute(
                "INSERT INTO sprint_snapshot (sprint_id, day, remaining_points, done_points)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    sprint_ids[&snapshot.sprint_id],
                    snapshot.day,
                    snapshot.remaining_points,
                    snapshot.done_points
                ],
            )?;
        }

        let mut items: Vec<&Item> = payload.items.iter().collect();
        items.sort_by_key(|item| item.id);
        let mut item_ids = HashMap::with_capacity(items.len());
        for &item in &items {
            let sprint_id = item
                .sprint_id
                .map(|old_id| {
                    sprint_ids.get(&old_id).copied().ok_or_else(|| {
                        StoreError::UnknownSprintReference {
                            key: item.key.clone(),
                            sprint_id: old_id,
                        }
                    })
                })
                .transpose()?;
            let labels = serde_json::to_string(&item.labels)?;

            tx.execute(
                "INSERT INTO item
                   (board_id, key, kind, title, description, acceptance, status, priority,
                    points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by,
                    labels, external_ref, created_at, updated_at, completed_at,
                    archived_at, rank, due_on, estimate_minutes, spent_minutes,
                    awaiting_agent_work, goal_item, base_branch, machine,
                    always_worktree, difficulty)
                 VALUES
                   (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                    ?10, NULL, NULL, NULL, NULL, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                    ?19, ?20, ?21, 0, ?22, ?23, ?24, ?25, ?26)",
                params![
                    board_id,
                    item.key,
                    item.kind.as_str(),
                    item.title,
                    item.description,
                    item.acceptance,
                    item.status.as_str(),
                    item.priority,
                    item.points,
                    sprint_id,
                    item.blocked_by.map(BlockedBy::as_str),
                    labels,
                    item.external_ref,
                    item.created_at,
                    item.updated_at,
                    item.completed_at,
                    item.archived_at,
                    item.rank,
                    item.due_on,
                    item.estimate_minutes,
                    item.spent_minutes,
                    item.goal_item,
                    item.base_branch,
                    item.machine,
                    item.always_worktree,
                    item.difficulty.map(Difficulty::as_str)
                ],
            )?;
            item_ids.insert(item.key.clone(), tx.last_insert_rowid());
        }

        let by_human = |event: &ItemEvent| {
            let own = payload.events_by_human.as_ref();
            own.is_some_and(|own| own.contains(&event.id))
        };
        let sprint_of = |event: &ItemEvent| {
            let sprint = payload.event_sprints.get(&event.id)?;
            sprint_ids.get(sprint).copied()
        };
        for &item in &items {
            let item_id = item_ids[&item.key];
            if let Some(events) = payload.events.get(&item.key) {
                for event in events {
                    let payload = if let Some(detail) = event.rework.as_ref().filter(|detail| {
                        detail.kind.is_some()
                            || detail.agent_kind.is_some()
                            || detail.commit.is_some()
                    }) {
                        let kind = event.event_kind().unwrap_or(EventKind::ReworkRequested);
                        Some(
                            EventPayload::Rework(ReworkPayload {
                                kind: detail.kind,
                                agent_kind: detail.agent_kind.clone(),
                                commit: detail.commit.clone(),
                            })
                            .to_json_for(kind),
                        )
                    } else if let Some(edit) = event.edit.as_ref() {
                        Some(
                            EventPayload::Edit(EditPayload {
                                before: edit.before.clone(),
                            })
                            .to_json_for(EventKind::Edited),
                        )
                    } else if let Some(extra) = event.extra_changes.as_ref() {
                        let payload = EventPayload::ExtraChanges(extra.clone());
                        Some(payload.to_json_for(EventKind::ExtraChanges))
                    } else {
                        sprint_of(event).map(|sprint_id| {
                            let kind = event.event_kind().unwrap_or(EventKind::AddedToSprint);
                            EventPayload::Scope(ScopePayload { sprint_id }).to_json_for(kind)
                        })
                    };
                    tx.execute(
                        "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note,
                                                 payload_json, announced_at, by_human,
                                                 from_machine)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?2, ?8, ?9)",
                        params![
                            item_id,
                            event.at,
                            event.kind,
                            event.from_status.map(Status::as_str),
                            event.to_status.map(Status::as_str),
                            event.note,
                            payload,
                            by_human(event),
                            event.from_machine
                        ],
                    )?;
                }
                // A backup may have been written while an agent was Waiting for Approval. The
                // agent is not on the restored board, so its wait ends with the restore.
                for (role, agent) in open_waits(events) {
                    tx.execute(
                        "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note,
                                                 announced_at, by_human)
                         VALUES (?1, ?2, ?3, NULL, NULL, ?4, ?2, 0)",
                        params![
                            item_id,
                            now,
                            EventKind::AgentWaitOver.as_str(),
                            role.wait_over_note(&agent)
                        ],
                    )?;
                }
            }
        }
        if payload.events_by_human.is_none() {
            tx.execute(
                &format!(
                    "UPDATE item_event AS e SET by_human = 1
                     WHERE e.item_id IN (SELECT id FROM item WHERE board_id = ?1)
                       AND {BY_HUMAN_BEFORE_V29}"
                ),
                [board_id],
            )?;
        }

        for item in &payload.items {
            let Some(parent_id) = item.parent_id else {
                continue;
            };
            let parent = payload
                .items
                .iter()
                .find(|candidate| candidate.id == parent_id)
                .ok_or_else(|| StoreError::UnknownParentReference {
                    key: item.key.clone(),
                    parent_id,
                })?;
            tx.execute(
                "UPDATE item SET parent_id = ?1 WHERE id = ?2",
                params![item_ids[&parent.key], item_ids[&item.key]],
            )?;
        }

        let mut goals: Vec<&ProductGoal> = payload.product_goals.iter().collect();
        goals.sort_by_key(|goal| goal.id);
        let mut active_seen = false;
        for goal in goals {
            // A malformed backup with two active goals keeps the oldest active.
            let state = if goal.state == ProductGoalState::Active && active_seen {
                ProductGoalState::Abandoned
            } else {
                goal.state
            };
            active_seen |= state == ProductGoalState::Active;
            tx.execute(
                "INSERT INTO product_goal (board_id, text, state, created_at, closed_at, note)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    board_id,
                    goal.text,
                    state.as_str(),
                    goal.created_at,
                    goal.closed_at,
                    goal.note
                ],
            )?;
        }

        for dependency in &payload.dependencies {
            tx.execute(
                "INSERT INTO item_dependency (blocker_id, blocked_id, created_at)
                 VALUES (?1, ?2, ?3)",
                params![
                    item_ids[&dependency.blocker_key],
                    item_ids[&dependency.blocked_key],
                    now
                ],
            )?;
        }

        for follow_up in &payload.follow_ups {
            let filed = follow_up.filed_as.as_ref();
            tx.execute(
                "INSERT INTO follow_up (item_id, text, source, agent, created_at, state,
                                        filed_id, settled_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    item_ids[&follow_up.item],
                    follow_up.text,
                    follow_up.source.as_str(),
                    follow_up.agent,
                    follow_up.created_at,
                    follow_up.state.as_str(),
                    filed.map(|key| item_ids[key]),
                    follow_up.settled_at
                ],
            )?;
        }

        // The backup may be from another computer.
        forget_old_name(&tx, Some(board_id))?;
        tx.commit()?;
        self.board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(payload.board_slug.clone()))
    }
}

/// The waits that `events` leave open, each with the agent that waits.
fn open_waits(events: &[ItemEvent]) -> Vec<(AgentRole, String)> {
    let mut waits = WaitsInHistory::default();
    for event in events {
        waits.follow(event);
    }
    let mut open = Vec::new();
    for role in waits.open_roles() {
        let agent = events
            .iter()
            .rev()
            .filter(|event| event.event_kind() == Some(EventKind::AgentWaiting))
            .find_map(|event| {
                let waiting = AgentRole::of_event(event)?;
                (waiting == role)
                    .then(|| AgentRole::waiting_agent(event))
                    .flatten()
            })
            .unwrap_or_else(|| "-".to_string());
        open.push((role, agent));
    }
    open
}
