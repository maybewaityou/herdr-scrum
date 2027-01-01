//! Closing and cancelling sprints: carry-over, velocity and scope changes.

use std::collections::{BTreeMap, HashSet};

use jiff::ZonedDateTime;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use super::checks::end_checks;
use super::error::StoreError;
use super::items::{ITEM_COLUMNS, map_item};
use super::metrics::{SprintWork, local_day};
use super::reviews::end_review_visit;
use super::sprints::map_sprint;
use super::start_queue::leave_start_queue;
use super::steps::end_round;
use super::take_back::take_back_if_dispatched;
use super::{Store, clean_text, now_rfc3339};
use crate::domain::{EventKind, GoalOutcome, Item, Sprint, SprintState, Status};

#[derive(Debug, Clone, Serialize)]
pub struct SprintCloseSummary {
    pub sprint: Sprint,
    pub done_points: u32,
    pub done_count: u32,
    pub carryover_count: u32,
    /// Archived unfinished items left untouched in the closed sprint.
    pub archived_count: u32,
    pub archived_points: u32,
    /// Points that joined the sprint after its first day.
    pub scope_added_points: u32,
    /// Points that left the sprint (back to the backlog) after its first day.
    pub scope_removed_points: u32,
    pub carryover_keys: Vec<String>,
    /// Items returned to the backlog, captured before their links were
    /// cleared. Used by callers to close managed tabs and clear badges.
    /// Not part of the `sprint close --json` contract.
    #[serde(skip)]
    pub carryover: Vec<Item>,
}

enum SprintEnd<'a> {
    Close {
        goal_met: Option<GoalOutcome>,
        goal_note: Option<&'a str>,
    },
    Cancel {
        reason: &'a str,
    },
}

/// Points added to and removed from `sprint` after its first day, from the
/// `added_to_sprint` / `removed_from_sprint` events (matched by sprint id).
///
/// Additions count items still in the sprint (not cancelled); removals count
/// items that left and did not come back. Work added on the first day is
/// part of Sprint Planning, not a scope change. Sprint dates are local while
/// events are stored in UTC, so days are compared in `tz`.
fn scope_changes(
    conn: &Connection,
    sprint: &Sprint,
    tz: &TimeZone,
) -> Result<(i64, i64), StoreError> {
    let Ok(start) = sprint.starts_on.parse::<Date>() else {
        return Ok((0, 0));
    };
    let added = points_after_day(
        conn,
        sprint.id,
        start,
        tz,
        "SELECT i.id, i.points, e.at FROM item i
         JOIN item_event e ON e.item_id = i.id
         WHERE i.sprint_id = ?1 AND i.status != 'cancelled'
           AND e.kind = 'added_to_sprint'
           AND json_extract(e.payload_json, '$.sprint_id') = ?1",
    )?;
    let removed = points_after_day(
        conn,
        sprint.id,
        start,
        tz,
        "SELECT i.id, i.points, e.at FROM item i
         JOIN item_event e ON e.item_id = i.id
         WHERE (i.sprint_id IS NULL OR i.sprint_id != ?1)
           AND e.kind = 'removed_from_sprint'
           AND json_extract(e.payload_json, '$.sprint_id') = ?1",
    )?;
    Ok((added, removed))
}

/// Each item's points once if any of the events of `sql` falls on a local day
/// after `start`.
fn points_after_day(
    conn: &Connection,
    sprint_id: i64,
    start: Date,
    tz: &TimeZone,
    sql: &str,
) -> Result<i64, StoreError> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([sprint_id], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, Option<i64>>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut counted = HashSet::new();
    let mut total = 0;
    for row in rows {
        let (id, points, at) = row?;
        if counted.contains(&id) {
            continue;
        }
        if local_day(&at, tz).is_some_and(|day| day > start) {
            counted.insert(id);
            total += points.unwrap_or(0);
        }
    }
    Ok(total)
}

/// Record that an item joined or left a sprint. The sprint id lives in the
/// payload so scope accounting survives a sprint rename.
pub(super) fn record_scope_event(
    tx: &rusqlite::Transaction<'_>,
    item_id: i64,
    kind: EventKind,
    sprint_id: i64,
    sprint_name: &str,
    now: &str,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, note, payload_json)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            item_id,
            now,
            kind.as_str(),
            sprint_name,
            scope_payload(sprint_id)
        ],
    )?;
    Ok(())
}

/// What such an event keeps in `payload_json`.
pub(super) fn scope_payload(sprint_id: i64) -> String {
    serde_json::json!({ "sprint_id": sprint_id }).to_string()
}

impl Store {
    /// The sprints that the items of a board have joined or left, by the ids of the events
    /// that say so, for a backup.
    pub fn event_sprints(&self, board_id: i64) -> Result<BTreeMap<i64, i64>, StoreError> {
        let mut stmt = self.conn.prepare(
            // An alias called `sprint_id` would be the column of the item in the condition.
            "SELECT e.id, json_extract(e.payload_json, '$.sprint_id') AS joined_or_left
             FROM item_event e JOIN item i ON i.id = e.item_id
             WHERE i.board_id = ?1 AND e.kind IN ('added_to_sprint', 'removed_from_sprint')
               AND joined_or_left IS NOT NULL",
        )?;
        let rows = stmt.query_map([board_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    #[cfg(test)]
    pub fn close_sprint(&mut self, board_id: i64) -> Result<SprintCloseSummary, StoreError> {
        self.close_sprint_with_goal(board_id, None, None)
    }

    /// [`Self::close_sprint`] with scope-change days taken in `tz`.
    #[cfg(test)]
    pub fn close_sprint_in(
        &mut self,
        board_id: i64,
        tz: &TimeZone,
    ) -> Result<SprintCloseSummary, StoreError> {
        self.end_sprint_in(
            board_id,
            SprintEnd::Close {
                goal_met: None,
                goal_note: None,
            },
            tz,
        )
    }

    /// Close the active sprint and record whether its Sprint Goal was met.
    pub fn close_sprint_with_goal(
        &mut self,
        board_id: i64,
        goal_met: Option<GoalOutcome>,
        goal_note: Option<&str>,
    ) -> Result<SprintCloseSummary, StoreError> {
        self.end_sprint(
            board_id,
            SprintEnd::Close {
                goal_met,
                goal_note,
            },
        )
    }

    /// Cancel the active sprint: unfinished work returns to the backlog and
    /// the sprint is not counted in velocity.
    pub fn cancel_sprint(
        &mut self,
        board_id: i64,
        reason: &str,
    ) -> Result<SprintCloseSummary, StoreError> {
        if reason.trim().is_empty() {
            return Err(StoreError::CancelReasonRequired);
        }
        self.end_sprint(board_id, SprintEnd::Cancel { reason })
    }

    fn end_sprint(
        &mut self,
        board_id: i64,
        end: SprintEnd<'_>,
    ) -> Result<SprintCloseSummary, StoreError> {
        self.end_sprint_in(board_id, end, &TimeZone::system())
    }

    fn end_sprint_in(
        &mut self,
        board_id: i64,
        end: SprintEnd<'_>,
        tz: &TimeZone,
    ) -> Result<SprintCloseSummary, StoreError> {
        let (goal_met, goal_note, cancel_reason) = match end {
            SprintEnd::Close {
                goal_met,
                goal_note,
            } => (goal_met, clean_text(goal_note), None),
            SprintEnd::Cancel { reason } => (None, None, clean_text(Some(reason))),
        };
        let cancelled = cancel_reason.is_some();
        let tx = self.write_tx()?;
        let sprint = tx
            .query_row(
                "SELECT id, board_id, name, goal, starts_on, ends_on, state,
                        velocity_points, created_at, closed_at,
                        requirements_path, capacity_points, committed_points, goal_met, goal_note,
                        goal_items_done, goal_items_total, cancel_reason,
                        scope_added_points, scope_removed_points, review_held_at, retro_held_at
                 FROM sprint
                 WHERE board_id = ?1 AND state = 'active'
                 ORDER BY id DESC LIMIT 1",
                [board_id],
                map_sprint,
            )
            .optional()?
            .ok_or(StoreError::NoActiveSprint(board_id))?;

        let work = SprintWork::of(&tx, sprint.id)?;
        let done_points = work.done_points;
        let committed_points: i64 = tx.query_row(
            "SELECT COALESCE(SUM(points), 0) FROM item
             WHERE sprint_id = ?1 AND status != 'cancelled'",
            [sprint.id],
            |row| row.get(0),
        )?;
        let (scope_added, scope_removed) = scope_changes(&tx, &sprint, tz)?;
        let (goal_done, goal_total): (i64, i64) = tx.query_row(
            "SELECT COALESCE(SUM(status = 'done'), 0), COUNT(*) FROM item
             WHERE sprint_id = ?1 AND goal_item = 1 AND status != 'cancelled'
               AND archived_at IS NULL",
            [sprint.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;

        let carryover: Vec<Item> = {
            let mut stmt = tx.prepare(&format!(
                "SELECT {ITEM_COLUMNS} FROM item
                 WHERE sprint_id = ?1 AND status NOT IN ('done', 'cancelled')
                   AND archived_at IS NULL"
            ))?;
            let rows = stmt.query_map([sprint.id], map_item)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        // Archived work has left the active flow: it stays archived with its
        // sprint/status snapshot intact instead of being reopened as backlog.
        // Reported separately so the close summary does not silently drop it.
        let (archived_count, archived_points): (i64, i64) = tx.query_row(
            "SELECT COUNT(*), COALESCE(SUM(points), 0) FROM item
             WHERE sprint_id = ?1 AND archived_at IS NOT NULL
               AND status NOT IN ('done', 'cancelled')",
            [sprint.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;

        let now = now_rfc3339();
        let day = ZonedDateTime::now().date().strftime("%Y-%m-%d").to_string();
        tx.execute(
            "INSERT INTO sprint_snapshot (sprint_id, day, remaining_points, done_points)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(sprint_id, day) DO UPDATE SET
               remaining_points = excluded.remaining_points,
               done_points = excluded.done_points",
            params![sprint.id, day, work.remaining_points, done_points],
        )?;

        let mut carryover_keys = Vec::new();
        let mut released = Vec::with_capacity(carryover.len());
        for item in carryover {
            // Another Machine must not go on with what is in the backlog.
            take_back_if_dispatched(&tx, &item)?;
            let item_id = item.id;
            let key = item.key.clone();
            let status = item.status;
            released.push(item);
            // Returning work to the backlog also ends its agent run, so the
            // workspace/pane/agent link must not survive into the next sprint.
            tx.execute(
                "UPDATE item
                 SET sprint_id = NULL, status = 'backlog', blocked_by = NULL,
                     workspace_id = NULL, pane_id = NULL, tab_id = NULL,
                     agent_name = NULL, awaiting_agent_work = 0,
                     updated_at = ?1
                 WHERE id = ?2",
                params![now, item_id],
            )?;
            let kind = if cancelled {
                EventKind::SprintCancelled
            } else {
                EventKind::SprintClosed
            };
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                 VALUES (?1, ?2, ?3, ?4, 'backlog', ?5)",
                params![item_id, now, kind.as_str(), status.as_str(), sprint.name],
            )?;
            if status == Status::Review {
                end_review_visit(&tx, item_id, &now, "closed by sprint close")?;
            } else {
                end_checks(&tx, item_id, "closed by sprint close")?;
            }
            leave_start_queue(&tx, item_id)?;
            end_round(&tx, item_id)?;
            carryover_keys.push(key);
        }

        let state = if cancelled {
            SprintState::Cancelled
        } else {
            SprintState::Closed
        };
        // A cancelled sprint delivered no committed Increment, so it records
        // no velocity; its Done items keep the sprint for history.
        let velocity = (!cancelled).then_some(done_points);
        tx.execute(
            "UPDATE sprint
             SET state = ?9, velocity_points = ?1, committed_points = ?2,
                 closed_at = ?3, goal_met = ?5, goal_note = ?6,
                 goal_items_done = ?7, goal_items_total = ?8, cancel_reason = ?10,
                 scope_added_points = ?11, scope_removed_points = ?12
             WHERE id = ?4",
            params![
                velocity,
                committed_points,
                now,
                sprint.id,
                goal_met.map(GoalOutcome::as_str),
                goal_note,
                goal_done,
                goal_total,
                state.as_str(),
                cancel_reason,
                scope_added,
                scope_removed
            ],
        )?;
        tx.commit()?;

        let sprint = self
            .sprint_by_id(sprint.id)?
            .ok_or_else(|| StoreError::NoActiveSprint(board_id))?;

        Ok(SprintCloseSummary {
            sprint,
            done_points,
            done_count: work.done_items,
            carryover_count: carryover_keys.len() as u32,
            archived_count: archived_count.max(0) as u32,
            archived_points: archived_points.max(0) as u32,
            scope_added_points: scope_added.max(0) as u32,
            scope_removed_points: scope_removed.max(0) as u32,
            carryover_keys,
            carryover: released,
        })
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::Date;
    use jiff::tz::TimeZone;

    use crate::domain::{EventKind, ReviewState, SprintState, Status};
    use crate::store::sqlite::Store;
    use crate::store::sqlite::error::StoreError;
    use crate::store::sqlite::reviews::pending_review;
    use crate::store::sqlite::sprints::SprintEdit;
    use crate::store::sqlite::test_support::*;

    #[test]
    fn closes_sprint_and_returns_unfinished_items_to_backlog() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 14, Some("ship it"))
            .expect("sprint");

        let done = store
            .create_item(board.id, &new_item("done", Some(3)), Some(sprint.id))
            .expect("done item");
        let carried = store
            .create_item(board.id, &new_item("carried", Some(5)), Some(sprint.id))
            .expect("carried item");

        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store
                .move_item(board.id, &done.key, status)
                .expect("move done item");
        }

        let summary = store.close_sprint(board.id).expect("close sprint");
        assert_eq!(summary.done_points, 3);
        assert_eq!(summary.done_count, 1);
        assert_eq!(summary.carryover_count, 1);
        assert_eq!(summary.carryover_keys, vec![carried.key.clone()]);
        assert_eq!(summary.sprint.state, SprintState::Closed);

        let carried = store
            .get_item(board.id, &carried.key)
            .expect("get carried")
            .expect("carried exists");
        assert_eq!(carried.status, Status::Backlog);
        assert_eq!(carried.sprint_id, None);

        let done = store
            .get_item(board.id, &done.key)
            .expect("get done")
            .expect("done exists");
        assert_eq!(done.status, Status::Done);
        assert_eq!(done.sprint_id, Some(sprint.id));

        let last = store
            .last_closed_sprint(board.id)
            .expect("last closed sprint")
            .expect("exists");
        assert_eq!(last.id, sprint.id);
        assert_eq!(last.velocity_points, Some(3));
    }

    #[test]
    fn close_sprint_leaves_archived_items_in_place() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 14, Some("ship it"))
            .expect("sprint");

        let done = store
            .create_item(board.id, &new_item("done", Some(3)), Some(sprint.id))
            .expect("done item");
        let archived = store
            .create_item(board.id, &new_item("archived", Some(5)), Some(sprint.id))
            .expect("archived item");
        let carried = store
            .create_item(board.id, &new_item("carried", Some(2)), Some(sprint.id))
            .expect("carried item");

        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store
                .move_item(board.id, &done.key, status)
                .expect("move done item");
        }
        store
            .move_item(board.id, &archived.key, Status::Ready)
            .expect("ready");
        let archived = store
            .move_item(board.id, &archived.key, Status::InProgress)
            .expect("in progress");
        store
            .archive_item(board.id, &archived.key)
            .expect("archive");

        let summary = store.close_sprint(board.id).expect("close sprint");
        assert_eq!(summary.done_count, 1);
        assert_eq!(summary.carryover_keys, vec![carried.key.clone()]);
        // Archived work does not come back as carryover; it is reported.
        assert_eq!(summary.archived_count, 1);
        assert_eq!(summary.archived_points, 5);

        let archived = store
            .get_item(board.id, &archived.key)
            .expect("get archived")
            .expect("archived exists");
        assert!(archived.archived_at.is_some());
        assert_eq!(archived.status, Status::InProgress);
        assert_eq!(archived.sprint_id, Some(sprint.id));

        let carried = store
            .get_item(board.id, &carried.key)
            .expect("get carried")
            .expect("carried exists");
        assert_eq!(carried.status, Status::Backlog);
        assert_eq!(carried.sprint_id, None);
    }

    #[test]
    fn close_records_mid_sprint_scope_changes() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        let planned = store
            .create_item(board.id, &new_item("planned", Some(3)), Some(sprint.id))
            .unwrap();
        let dropped = store
            .create_item(board.id, &new_item("dropped", Some(2)), Some(sprint.id))
            .unwrap();
        // Planning happened on day one; everything after that is a change.
        store
            .backdate_sprint(sprint.id, "2026-01-01", "2026-01-07")
            .unwrap();
        let added = store
            .create_item(board.id, &new_item("urgent", Some(5)), Some(sprint.id))
            .unwrap();
        store.set_item_sprint(board.id, &dropped.key, None).unwrap();
        walk_to_done(&mut store, board.id, &planned.key);

        let events = store.events_for_item(added.id).unwrap();
        assert!(
            events
                .iter()
                .any(|event| event.is(EventKind::AddedToSprint))
        );
        let events = store.events_for_item(dropped.id).unwrap();
        assert!(
            events
                .iter()
                .any(|event| event.is(EventKind::RemovedFromSprint))
        );

        let summary = store.close_sprint(board.id).unwrap();
        assert_eq!(summary.scope_added_points, 5);
        assert_eq!(summary.scope_removed_points, 2);
        assert_eq!(summary.sprint.scope_added_points, Some(5));
        assert_eq!(summary.sprint.committed_points, Some(8));
    }

    #[test]
    fn scope_changes_follow_local_days() {
        let stamp = |tz: &TimeZone, local: &str| -> String {
            let local: jiff::civil::DateTime = local.parse().unwrap();
            local
                .to_zoned_datetime(tz.clone())
                .unwrap()
                .timestamp()
                .to_string()
        };
        let set_event_at = |store: &Store, item_id: i64, kind: &str, at: &str| {
            let updated = store
                .conn
                .execute(
                    "UPDATE item_event SET at = ?1 WHERE item_id = ?2 AND kind = ?3",
                    rusqlite::params![at, item_id, kind],
                )
                .unwrap();
            assert_eq!(updated, 1);
        };

        // UTC-5 puts a first-evening event on the next UTC day; UTC+8 puts a
        // second-morning event on the previous UTC day. By local date the first
        // evening is still the first day and does not count, while the second
        // morning is the second day and does count.
        for offset in [-5, 8] {
            let tz = TimeZone::fixed(jiff::tz::offset(offset));
            let day1_evening = "2026-01-01T19:30:00";
            let day2_morning = "2026-01-02T07:30:00";
            let day1_morning = "2026-01-01T09:00:00";
            if offset < 0 {
                assert!(stamp(&tz, day1_evening).starts_with("2026-01-02"));
            } else {
                assert!(stamp(&tz, day2_morning).starts_with("2026-01-01"));
            }

            let mut store = Store::open_in_memory().expect("store");
            let board = store.get_or_create_board("demo", "Demo", None).unwrap();
            let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
            store
                .backdate_sprint(sprint.id, "2026-01-01", "2026-01-07")
                .unwrap();

            let planned = store
                .create_item(board.id, &new_item("planned", Some(3)), Some(sprint.id))
                .unwrap();
            set_event_at(
                &store,
                planned.id,
                "added_to_sprint",
                &stamp(&tz, day1_morning),
            );

            let added_evening = store
                .create_item(
                    board.id,
                    &new_item("evening addition", Some(5)),
                    Some(sprint.id),
                )
                .unwrap();
            set_event_at(
                &store,
                added_evening.id,
                "added_to_sprint",
                &stamp(&tz, day1_evening),
            );

            let added_morning = store
                .create_item(
                    board.id,
                    &new_item("morning addition", Some(7)),
                    Some(sprint.id),
                )
                .unwrap();
            set_event_at(
                &store,
                added_morning.id,
                "added_to_sprint",
                &stamp(&tz, day2_morning),
            );

            let removed_evening = store
                .create_item(
                    board.id,
                    &new_item("evening removal", Some(11)),
                    Some(sprint.id),
                )
                .unwrap();
            set_event_at(
                &store,
                removed_evening.id,
                "added_to_sprint",
                &stamp(&tz, day1_morning),
            );
            store
                .set_item_sprint(board.id, &removed_evening.key, None)
                .unwrap();
            set_event_at(
                &store,
                removed_evening.id,
                "removed_from_sprint",
                &stamp(&tz, day1_evening),
            );

            let removed_morning = store
                .create_item(
                    board.id,
                    &new_item("morning removal", Some(13)),
                    Some(sprint.id),
                )
                .unwrap();
            set_event_at(
                &store,
                removed_morning.id,
                "added_to_sprint",
                &stamp(&tz, day1_morning),
            );
            store
                .set_item_sprint(board.id, &removed_morning.key, None)
                .unwrap();
            set_event_at(
                &store,
                removed_morning.id,
                "removed_from_sprint",
                &stamp(&tz, day2_morning),
            );

            let summary = store.close_sprint_in(board.id, &tz).unwrap();
            assert_eq!(summary.scope_added_points, 7, "offset {offset}");
            assert_eq!(summary.scope_removed_points, 13, "offset {offset}");
            assert_eq!(summary.sprint.scope_added_points, Some(7));
            assert_eq!(summary.sprint.scope_removed_points, Some(13));
        }
    }

    #[test]
    fn cancelling_a_sprint_returns_work_and_records_no_velocity() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        let done = store
            .create_item(board.id, &new_item("done", Some(3)), Some(sprint.id))
            .unwrap();
        let open = store
            .create_item(board.id, &new_item("open", Some(2)), Some(sprint.id))
            .unwrap();
        walk_to_done(&mut store, board.id, &done.key);

        assert!(matches!(
            store.cancel_sprint(board.id, "  "),
            Err(StoreError::CancelReasonRequired)
        ));
        let summary = store.cancel_sprint(board.id, "pivot").unwrap();
        assert_eq!(summary.sprint.state, SprintState::Cancelled);
        assert_eq!(summary.sprint.velocity_points, None);
        assert_eq!(summary.sprint.cancel_reason.as_deref(), Some("pivot"));
        assert_eq!(summary.carryover_keys, vec![open.key.clone()]);
        let open = store.get_item(board.id, &open.key).unwrap().unwrap();
        assert_eq!(open.sprint_id, None);
        let events = store.events_for_item(open.id).unwrap();
        assert!(
            events
                .iter()
                .any(|event| event.is(EventKind::SprintCancelled))
        );
        assert!(store.current_sprint(board.id).unwrap().is_none());
        // A new sprint can start right away.
        store.start_sprint(board.id, "s2", 7, None).unwrap();
        // Edits to the cancelled sprint are refused like a closed one.
        assert!(
            store
                .update_sprint(board.id, sprint.id, &SprintEdit::default())
                .is_err()
        );
    }

    #[test]
    fn overdue_sprints_are_reported_or_auto_closed() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        store
            .backdate_sprint(sprint.id, "2026-01-01", "2026-01-07")
            .unwrap();
        let today: Date = "2026-01-10".parse().unwrap();
        let config = crate::config::Config::default();
        let outcome = crate::service::flow::enforce_timebox(&mut store, &board, &config, today)
            .unwrap()
            .expect("overdue");
        assert!(
            outcome.message().contains("3 day(s) ago"),
            "{}",
            outcome.message()
        );
        assert!(store.current_sprint(board.id).unwrap().is_some());

        let mut config = crate::config::Config::default();
        config.sprint.auto_close = true;
        let outcome = crate::service::flow::enforce_timebox(&mut store, &board, &config, today)
            .unwrap()
            .expect("closed");
        assert!(matches!(
            outcome,
            crate::service::flow::TimeboxOutcome::Closed(_)
        ));
        assert!(store.current_sprint(board.id).unwrap().is_none());
    }

    #[test]
    fn closing_a_sprint_ends_pending_review_rounds_of_carried_over_work() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let item = store
            .create_item(board.id, &new_item("in review", Some(3)), Some(sprint.id))
            .expect("item");
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            store.move_item(board.id, &item.key, status).expect("move");
        }
        let review = start_test_review(&mut store, board.id, &item.key);

        store.close_sprint(board.id).expect("close");

        assert!(
            pending_review(&store.conn, item.id)
                .expect("pending")
                .is_none()
        );
        let rounds = store.reviews_for_item(item.id).expect("rounds");
        let round = rounds
            .iter()
            .find(|round| round.id == review.id)
            .expect("round");
        assert_eq!(round.state, ReviewState::Cancelled);
        let superseded: Option<String> = store
            .conn
            .query_row(
                "SELECT superseded_at FROM item_review WHERE id = ?1",
                [review.id],
                |row| row.get(0),
            )
            .expect("superseded_at");
        assert!(superseded.is_some());
    }

    #[test]
    fn archived_done_items_still_count_as_velocity() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let item = store
            .create_item(board.id, &new_item("delivered", Some(5)), Some(sprint.id))
            .expect("item");
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store.move_item(board.id, &item.key, status).expect("move");
        }
        store.archive_item(board.id, &item.key).expect("archive");

        let summary = store.close_sprint(board.id).expect("close");
        assert_eq!(summary.done_count, 1);
        assert_eq!(summary.done_points, 5);
        assert_eq!(summary.archived_count, 0);
        assert_eq!(summary.sprint.velocity_points, Some(5));

        // Restoring a delivered item keeps it attached to the closed sprint.
        let restored = store.unarchive_item(board.id, &item.key).expect("restore");
        assert_eq!(restored.status, Status::Done);
        assert_eq!(restored.sprint_id, Some(sprint.id));
        let last = store
            .last_closed_sprint(board.id)
            .expect("last closed sprint")
            .expect("exists");
        assert_eq!(last.velocity_points, Some(5));
    }

    #[test]
    fn closing_a_sprint_releases_links_and_tabs() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store.start_sprint(board.id, "s1", 7, None).expect("sprint");
        let item = store
            .create_item(board.id, &new_item("carry me", Some(2)), Some(sprint.id))
            .expect("item");
        store.move_item(board.id, &item.key, Status::Ready).unwrap();
        store
            .start_item_link(
                board.id,
                &item.key,
                "w9",
                "w9:p1",
                Some("w9:t1"),
                "scrum-s-1",
            )
            .expect("link");

        let summary = store.close_sprint(board.id).expect("close");

        assert_eq!(summary.carryover.len(), 1);
        assert_eq!(summary.carryover[0].tab_id.as_deref(), Some("w9:t1"));

        let stored = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(stored.status, Status::Backlog);
        assert_eq!(stored.workspace_id, None);
        assert_eq!(stored.pane_id, None);
        assert_eq!(stored.tab_id, None);
        assert_eq!(stored.agent_name, None);
        assert!(!stored.awaiting_agent_work);
    }
}
