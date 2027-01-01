//! Flow metrics: daily sprint snapshots, item timings and CFD points.

use std::collections::HashMap;
use std::str::FromStr;

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime, civil::Date};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use super::error::StoreError;
use super::waiting::waits;
use super::{Store, parse_rfc3339};
use crate::domain::{CfdPoint, Sprint, SprintProgress, SprintSnapshot, Status};

/// Lead/cycle time for one completed item.
#[derive(Debug, Clone, Serialize)]
pub struct ItemTiming {
    pub key: String,
    pub lead_minutes: Option<i64>,
    pub cycle_minutes: Option<i64>,
}

/// From the first In Progress of a Done item until its completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CycleTime {
    pub started_at: Timestamp,
    pub finished_at: Timestamp,
}

impl CycleTime {
    /// Whole minutes, as `report cycle` counts them, not below zero.
    pub fn minutes(&self) -> i64 {
        (self.finished_at - self.started_at).as_mins().max(0)
    }
}

/// One Done item and the times that its timings come from.
struct TimingRow {
    id: i64,
    key: String,
    created_at: Option<Timestamp>,
    started_at: Option<Timestamp>,
    finished_at: Option<Timestamp>,
}

/// The work that is in a sprint at the moment. Done items count even if they are
/// archived; unfinished ones have left the flow then. Cancelled ones never count.
pub(super) struct SprintWork {
    pub done_points: u32,
    pub done_items: u32,
    pub remaining_points: u32,
    pub remaining_items: u32,
}

impl SprintWork {
    pub(super) fn of(conn: &Connection, sprint_id: i64) -> Result<Self, StoreError> {
        let work = conn.query_row(
            "SELECT COALESCE(SUM(points) FILTER (WHERE status = 'done'), 0),
                    COUNT(*) FILTER (WHERE status = 'done'),
                    COALESCE(SUM(points) FILTER (WHERE status != 'done'), 0),
                    COUNT(*) FILTER (WHERE status != 'done')
             FROM item
             WHERE sprint_id = ?1
               AND (status = 'done' OR status != 'cancelled' AND archived_at IS NULL)",
            [sprint_id],
            |row| {
                Ok(Self {
                    done_points: row.get(0)?,
                    done_items: row.get(1)?,
                    remaining_points: row.get(2)?,
                    remaining_items: row.get(3)?,
                })
            },
        )?;
        Ok(work)
    }
}

/// The status an item had at the end of `day`, replayed from its events.
///
/// `events` carry the local day each one happened on, in chronological order.
fn status_on(events: &[(Date, Option<Status>, Status)], current: Status, day: Date) -> Status {
    let mut latest = None;
    for (at, _, to) in events {
        if *at > day {
            break;
        }
        latest = Some(*to);
    }
    latest
        .or_else(|| events.first().and_then(|(_, from, _)| *from))
        .unwrap_or(current)
}

/// The day an RFC 3339 timestamp falls on in `tz`.
///
/// Sprint days are local dates while timestamps are stored in UTC, so the
/// UTC date prefix would move evening events to the next day. A value that
/// does not parse falls back to its `YYYY-MM-DD` prefix.
pub(super) fn local_day(stamp: &str, tz: &TimeZone) -> Option<Date> {
    match stamp.parse::<Timestamp>() {
        Ok(at) => Some(at.to_zoned_datetime(tz.clone()).date()),
        Err(_) => stamp.get(..10)?.parse().ok(),
    }
}

impl Store {
    /// Record today's remaining/done points for the active sprint.
    ///
    /// The write is an upsert so the latest values for the day win. Returns
    /// `None` when the board has no active sprint.
    pub fn snapshot_sprint(&mut self, board_id: i64) -> Result<Option<SprintSnapshot>, StoreError> {
        let Some(sprint) = self.current_sprint(board_id)? else {
            return Ok(None);
        };

        let work = SprintWork::of(&self.conn, sprint.id)?;
        let snapshot = SprintSnapshot {
            sprint_id: sprint.id,
            day: ZonedDateTime::now().date().strftime("%Y-%m-%d").to_string(),
            remaining_points: work.remaining_points,
            done_points: work.done_points,
        };

        // Write nothing when today's snapshot already matches: every write makes
        // the TUIs of other processes reload, and each reload ends up here.
        let existing: Option<(i64, i64)> = self
            .conn
            .query_row(
                "SELECT remaining_points, done_points FROM sprint_snapshot
                 WHERE sprint_id = ?1 AND day = ?2",
                params![snapshot.sprint_id, &snapshot.day],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if existing
            == Some((
                i64::from(snapshot.remaining_points),
                i64::from(snapshot.done_points),
            ))
        {
            return Ok(Some(snapshot));
        }

        self.conn.execute(
            "INSERT INTO sprint_snapshot (sprint_id, day, remaining_points, done_points)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(sprint_id, day) DO UPDATE SET
               remaining_points = excluded.remaining_points,
               done_points = excluded.done_points",
            params![
                snapshot.sprint_id,
                snapshot.day,
                snapshot.remaining_points,
                snapshot.done_points
            ],
        )?;
        Ok(Some(snapshot))
    }

    /// How much of `sprint` is done, as in its burndown. For a finished sprint, that is
    /// what it came to when it ended.
    pub fn sprint_progress(&self, sprint: &Sprint) -> Result<SprintProgress, StoreError> {
        let work = SprintWork::of(&self.conn, sprint.id)?;
        let (mut done, mut total) = (work.done_points, work.done_points + work.remaining_points);
        let mut items = work.done_items + work.remaining_items;
        if sprint.state.is_finished() {
            // Its unfinished items have left it, and what remains may have changed since.
            if let Some(last) = self.list_snapshots(sprint.id)?.last() {
                done = last.done_points;
                total = last.done_points + last.remaining_points;
            } else {
                // It was restored from a backup that is too old to have snapshots.
                done = sprint.velocity_points.unwrap_or(done);
                total = sprint.committed_points.unwrap_or(total).max(done);
            }
            items += self.items_returned_by(sprint)?;
        }
        Ok(if total > 0 {
            SprintProgress::Points { done, total }
        } else {
            SprintProgress::Items {
                done: work.done_items,
                total: items,
            }
        })
    }

    /// How many unfinished items went back to the Product Backlog when `sprint` ended.
    fn items_returned_by(&self, sprint: &Sprint) -> Result<u32, StoreError> {
        // An archived item that is restored later gets the same event, at that time.
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM item_event e JOIN item i ON i.id = e.item_id
             WHERE i.board_id = ?1 AND e.kind IN ('sprint_closed', 'sprint_cancelled')
               AND e.note = ?2 AND e.at = ?3",
            params![sprint.board_id, sprint.name, sprint.closed_at],
            |row| row.get(0),
        )?)
    }

    /// The times that lead and cycle time come from, for every Done item of a board, in
    /// one query whatever number of items the board has.
    fn timing_rows(&self, board_id: i64) -> Result<Vec<TimingRow>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT i.id, i.key, i.created_at, i.completed_at,
                    (SELECT e.at FROM item_event e
                     WHERE e.item_id = i.id AND e.to_status = 'in_progress'
                     ORDER BY e.id ASC LIMIT 1),
                    (SELECT e.at FROM item_event e
                     WHERE e.item_id = i.id AND e.to_status = 'done'
                     ORDER BY e.id DESC LIMIT 1)
             FROM item i
             WHERE i.board_id = ?1 AND i.status = 'done'
             ORDER BY i.completed_at DESC, i.id DESC",
        )?;
        let rows = stmt.query_map([board_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;

        let mut timings = Vec::new();
        for row in rows {
            let (id, key, created_at, completed_at, started_at, done_at) = row?;
            let created = parse_rfc3339(&created_at);
            let finished = completed_at
                .as_deref()
                .and_then(parse_rfc3339)
                .or_else(|| done_at.as_deref().and_then(parse_rfc3339));
            let started = started_at.as_deref().and_then(parse_rfc3339);
            timings.push(TimingRow {
                id,
                key,
                created_at: created,
                started_at: started,
                finished_at: finished,
            });
        }
        Ok(timings)
    }

    /// Lead and cycle times for Done items on a board.
    ///
    /// Lead = `created_at` -> completion; cycle = first `in_progress` event ->
    /// completion. Items without a completion timestamp are skipped.
    pub fn item_timings(&self, board_id: i64) -> Result<Vec<ItemTiming>, StoreError> {
        let timings = self.timing_rows(board_id)?;
        let timings = timings.into_iter().filter_map(|row| {
            let finished = row.finished_at?;
            let lead_minutes = row
                .created_at
                .map(|created| (finished - created).as_mins().max(0));
            let cycle_minutes = row
                .started_at
                .map(|started| (finished - started).as_mins().max(0));
            Some(ItemTiming {
                key: row.key,
                lead_minutes,
                cycle_minutes,
            })
        });
        Ok(timings.collect())
    }

    /// Cycle time of every Done item on a board, by item id: from the first In Progress to
    /// completion, counted as [`Self::item_timings`] does. One query for the whole board.
    pub fn cycle_times(&self, board_id: i64) -> Result<HashMap<i64, CycleTime>, StoreError> {
        let times = self.timing_rows(board_id)?;
        let times = times.into_iter().filter_map(|row| {
            let time = CycleTime {
                started_at: row.started_at?,
                finished_at: row.finished_at?,
            };
            Some((row.id, time))
        });
        Ok(times.collect())
    }

    /// Count the items in one [column](crate::domain::Item::column) of a board.
    pub fn count_items_in_column(&self, board_id: i64, column: Status) -> Result<u32, StoreError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT COUNT(*) FROM item i
             WHERE i.board_id = ?1 AND i.archived_at IS NULL
               AND ?2 = CASE WHEN i.status = 'review' AND i.id IN (SELECT item_id FROM ({}))
                             THEN 'blocked' ELSE i.status END",
            waits!()
        ))?;
        let count: i64 = stmt.query_row(params![board_id, column.as_str()], |row| row.get(0))?;
        Ok(count.max(0) as u32)
    }

    /// Rebuild daily status counts for a sprint's cumulative flow diagram.
    ///
    /// Only items currently in the sprint and not archived are counted; each
    /// item's historical status is replayed from its `to_status` events. Days
    /// after `through` (usually today) are not emitted.
    pub fn cfd_points(&self, sprint: &Sprint, through: Date) -> Result<Vec<CfdPoint>, StoreError> {
        self.cfd_points_in(sprint, through, &TimeZone::system())
    }

    /// [`Store::cfd_points`] with event times bucketed into days of `tz`.
    pub(crate) fn cfd_points_in(
        &self,
        sprint: &Sprint,
        through: Date,
        tz: &TimeZone,
    ) -> Result<Vec<CfdPoint>, StoreError> {
        let Some((start, end)) = sprint.date_range() else {
            return Ok(Vec::new());
        };
        let end = end.min(through);
        if end < start {
            return Ok(Vec::new());
        }

        let mut item_stmt = self.conn.prepare(
            "SELECT id, status, created_at FROM item
             WHERE sprint_id = ?1 AND status != 'cancelled' AND archived_at IS NULL
             ORDER BY id ASC",
        )?;
        let items = item_stmt
            .query_map([sprint.id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut event_stmt = self.conn.prepare(
            "SELECT at, from_status, to_status FROM item_event
             WHERE item_id = ?1 AND to_status IS NOT NULL
             ORDER BY at ASC, id ASC",
        )?;
        let mut replay = Vec::with_capacity(items.len());
        for (id, status, created_at) in &items {
            let current = Status::from_str(status).unwrap_or(Status::Backlog);
            let events = event_stmt
                .query_map([id], |row| {
                    let at: String = row.get(0)?;
                    let from: Option<String> = row.get(1)?;
                    let to: Option<String> = row.get(2)?;
                    Ok((at, from, to))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let events = events
                .into_iter()
                .filter_map(|(at, from, to)| {
                    let to = Status::from_str(&to?).ok()?;
                    let from = from
                        .as_deref()
                        .and_then(|value| Status::from_str(value).ok());
                    Some((local_day(&at, tz)?, from, to))
                })
                .collect::<Vec<_>>();
            replay.push((local_day(created_at, tz), events, current));
        }

        let mut points = Vec::new();
        let mut date = start;
        loop {
            let day = date.strftime("%Y-%m-%d").to_string();
            let mut counts: Vec<(Status, u32)> =
                Status::BOARD.iter().map(|status| (*status, 0)).collect();
            for (created_on, events, current) in &replay {
                if created_on.is_some_and(|created_on| created_on > date) {
                    continue;
                }
                let status = status_on(events, *current, date);
                if let Some(slot) = counts
                    .iter_mut()
                    .find(|(candidate, _)| *candidate == status)
                {
                    slot.1 += 1;
                }
            }
            points.push(CfdPoint { day, counts });
            if date >= end {
                break;
            }
            match date.tomorrow().ok() {
                Some(next) => date = next,
                None => break,
            }
        }
        Ok(points)
    }

    pub fn list_snapshots(&self, sprint_id: i64) -> Result<Vec<SprintSnapshot>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT sprint_id, day, remaining_points, done_points
             FROM sprint_snapshot WHERE sprint_id = ?1 ORDER BY day ASC",
        )?;
        let rows = stmt.query_map([sprint_id], map_snapshot)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Those of every sprint of a board, for a backup.
    pub fn snapshots_of_board(&self, board_id: i64) -> Result<Vec<SprintSnapshot>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT p.sprint_id, p.day, p.remaining_points, p.done_points
             FROM sprint_snapshot p JOIN sprint s ON s.id = p.sprint_id
             WHERE s.board_id = ?1
             ORDER BY p.sprint_id, p.day",
        )?;
        let rows = stmt.query_map([board_id], map_snapshot)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

/// From a row of `sprint_id`, `day`, `remaining_points` and `done_points`.
fn map_snapshot(row: &Row<'_>) -> rusqlite::Result<SprintSnapshot> {
    Ok(SprintSnapshot {
        sprint_id: row.get(0)?,
        day: row.get(1)?,
        remaining_points: row.get::<_, i64>(2)?.max(0) as u32,
        done_points: row.get::<_, i64>(3)?.max(0) as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::ZonedDateTime;

    use crate::domain::Status;
    use crate::store::sqlite::test_support::*;

    #[test]
    fn cfd_counts_current_statuses_for_today() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let first = store
            .create_item(board.id, &new_item("first", Some(5)), Some(sprint.id))
            .expect("first");
        store
            .create_item(board.id, &new_item("second", Some(3)), Some(sprint.id))
            .expect("second");
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store
                .move_item(board.id, &first.key, status)
                .expect("move first");
        }

        let points = store
            .cfd_points(&sprint, ZonedDateTime::now().date())
            .expect("cfd");
        assert_eq!(points.len(), 1, "one day for a sprint starting today");
        let count = |status: Status| {
            points[0]
                .counts
                .iter()
                .find(|(candidate, _)| *candidate == status)
                .map(|(_, count)| *count)
        };
        assert_eq!(count(Status::Done), Some(1));
        assert_eq!(count(Status::Backlog), Some(1));
    }

    #[test]
    fn cfd_buckets_events_by_local_day() {
        // UTC-5: the evening of 2026-12-11 is already 2026-12-12 in UTC.
        let tz = TimeZone::fixed(jiff::tz::offset(-5));
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 1, None)
            .expect("sprint");
        let done = store
            .create_item(
                board.id,
                &new_item("done tonight", Some(5)),
                Some(sprint.id),
            )
            .expect("first");
        walk_to_done(&mut store, board.id, &done.key);
        let late = store
            .create_item(
                board.id,
                &new_item("created tonight", Some(3)),
                Some(sprint.id),
            )
            .expect("second");
        store
            .conn
            .execute_batch(&format!(
                "UPDATE sprint SET starts_on = '2026-12-11', ends_on = '2026-12-11';
                 UPDATE item SET created_at = '2026-12-11T20:00:00Z' WHERE id = {done};
                 UPDATE item SET created_at = '2026-12-12T02:00:00Z' WHERE id = {late};
                 UPDATE item_event SET at = '2026-12-12T01:30:00Z' WHERE item_id = {done};",
                done = done.id,
                late = late.id,
            ))
            .expect("backdate");
        let sprint = store.sprint_by_id(sprint.id).unwrap().unwrap();

        let points = store
            .cfd_points_in(&sprint, jiff::civil::date(2026, 12, 11), &tz)
            .expect("cfd");
        assert_eq!(points.len(), 1);
        let count = |status: Status| {
            points[0]
                .counts
                .iter()
                .find(|(candidate, _)| *candidate == status)
                .map(|(_, count)| *count)
        };
        assert_eq!(count(Status::Done), Some(1), "done at 20:30 local");
        assert_eq!(count(Status::Backlog), Some(1), "created at 21:00 local");
    }

    #[test]
    fn cfd_replay_uses_the_last_event_on_or_before_the_day() {
        let d = |day: &str| day.parse::<Date>().unwrap();
        let events = vec![
            (d("2026-12-03"), Some(Status::Backlog), Status::Ready),
            (d("2026-12-05"), Some(Status::Ready), Status::InProgress),
            (d("2026-12-07"), Some(Status::InProgress), Status::Done),
        ];
        assert_eq!(
            status_on(&events, Status::Done, d("2026-12-01")),
            Status::Backlog
        );
        assert_eq!(
            status_on(&events, Status::Done, d("2026-12-04")),
            Status::Ready
        );
        assert_eq!(
            status_on(&events, Status::Done, d("2026-12-05")),
            Status::InProgress
        );
        assert_eq!(
            status_on(&events, Status::Done, d("2026-12-08")),
            Status::Done
        );
    }

    /// A sprint with items of these points: one that is done, one that is done and
    /// archived, two that are open, one that is open and archived, and one that is
    /// cancelled.
    fn mixed_sprint(store: &mut Store, points: [Option<u32>; 6]) -> (i64, Sprint) {
        let board = board(store).id;
        let sprint = store.start_sprint(board, "s1", 7, None).unwrap();
        let keys = points.map(|points| {
            let new = new_item("work", points);
            store.create_item(board, &new, Some(sprint.id)).unwrap().key
        });
        let [done, archived_done, _, _, archived, cancelled] = &keys;
        walk_to_done(store, board, done);
        walk_to_done(store, board, archived_done);
        store
            .move_item(board, cancelled, Status::Cancelled)
            .unwrap();
        for key in [archived_done, archived] {
            store.archive_item(board, key).unwrap();
        }
        (board, sprint)
    }

    #[test]
    fn the_progress_of_a_sprint_agrees_with_its_burndown_and_its_close() {
        let points = [3, 5, 8, 1, 13, 21].map(Some);
        for cancel in [false, true] {
            let mut store = store();
            let (board, sprint) = mixed_sprint(&mut store, points);
            let progress = SprintProgress::Points { done: 8, total: 17 };
            assert_eq!(store.sprint_progress(&sprint).unwrap(), progress);
            let snapshot = store.snapshot_sprint(board).unwrap().unwrap();
            assert_eq!((snapshot.done_points, snapshot.remaining_points), (8, 9));

            let summary = if cancel {
                store.cancel_sprint(board, "pivot").unwrap()
            } else {
                store.close_sprint(board).unwrap()
            };
            assert_eq!(summary.done_points, 8);
            assert_eq!(store.sprint_progress(&summary.sprint).unwrap(), progress);

            // What happens to the items later does not change how the sprint ended.
            let next = store.start_sprint(board, "s2", 7, None).unwrap();
            store.set_item_sprint(board, "S-3", Some(next.id)).unwrap();
            store.move_item(board, "S-1", Status::InProgress).unwrap();
            store.unarchive_item(board, "S-5").unwrap();
            assert_eq!(store.sprint_progress(&summary.sprint).unwrap(), progress);
            let progress = SprintProgress::Points { done: 0, total: 11 };
            assert_eq!(store.sprint_progress(&next).unwrap(), progress);
        }
    }

    #[test]
    fn a_sprint_without_points_counts_its_items() {
        for cancel in [false, true] {
            let mut store = store();
            let (board, sprint) = mixed_sprint(&mut store, [None; 6]);
            let progress = SprintProgress::Items { done: 2, total: 4 };
            assert_eq!(store.sprint_progress(&sprint).unwrap(), progress);

            let summary = if cancel {
                store.cancel_sprint(board, "pivot").unwrap()
            } else {
                store.close_sprint(board).unwrap()
            };
            assert_eq!(store.sprint_progress(&summary.sprint).unwrap(), progress);

            // Restored a day later, the archived item is returned like the others.
            store
                .conn
                .execute_batch(
                    "UPDATE sprint SET closed_at = '2026-12-01T10:00:00Z';
                     UPDATE item_event SET at = '2026-12-01T10:00:00Z'
                     WHERE kind IN ('sprint_closed', 'sprint_cancelled');",
                )
                .unwrap();
            store.unarchive_item(board, "S-5").unwrap();
            let sprint = store.sprint_by_id(sprint.id).unwrap().unwrap();
            assert_eq!(store.sprint_progress(&sprint).unwrap(), progress);
        }

        // One estimate is enough to count points.
        let mut store = store();
        let points = [None, None, Some(2), None, None, None];
        let (_, sprint) = mixed_sprint(&mut store, points);
        let progress = SprintProgress::Points { done: 0, total: 2 };
        assert_eq!(store.sprint_progress(&sprint).unwrap(), progress);
    }

    #[test]
    fn the_progress_of_a_sprint_from_an_old_backup_needs_no_snapshots() {
        for cancel in [false, true] {
            let mut store = store();
            let (board, _) = mixed_sprint(&mut store, [3, 5, 8, 1, 0, 21].map(Some));
            let sprint = if cancel {
                store.cancel_sprint(board, "pivot").unwrap().sprint
            } else {
                store.close_sprint(board).unwrap().sprint
            };
            store
                .conn
                .execute("DELETE FROM sprint_snapshot", [])
                .unwrap();
            let progress = SprintProgress::Points { done: 8, total: 17 };
            assert_eq!(store.sprint_progress(&sprint).unwrap(), progress);
        }
    }

    #[test]
    fn snapshots_sprint_points_per_day() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let first = store
            .create_item(board.id, &new_item("first", Some(5)), Some(sprint.id))
            .expect("first");
        store
            .create_item(board.id, &new_item("second", Some(3)), Some(sprint.id))
            .expect("second");

        let snapshot = store
            .snapshot_sprint(board.id)
            .expect("snapshot")
            .expect("active sprint");
        assert_eq!(snapshot.remaining_points, 8);
        assert_eq!(snapshot.done_points, 0);

        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store
                .move_item(board.id, &first.key, status)
                .expect("finish first");
        }
        let snapshot = store
            .snapshot_sprint(board.id)
            .expect("snapshot")
            .expect("active sprint");
        assert_eq!(snapshot.remaining_points, 3);
        assert_eq!(snapshot.done_points, 5);
        assert_eq!(
            store.list_snapshots(sprint.id).expect("snapshots").len(),
            1,
            "a second snapshot on the same day upserts"
        );

        store.close_sprint(board.id).expect("close");
        let snapshots = store.list_snapshots(sprint.id).expect("snapshots");
        assert_eq!(
            snapshots.last().expect("final snapshot").remaining_points,
            3
        );
        let closed = store
            .sprint_by_id(sprint.id)
            .expect("sprint")
            .expect("closed");
        assert_eq!(closed.committed_points, Some(8));
        assert_eq!(closed.velocity_points, Some(5));

        let timings = store.item_timings(board.id).expect("timings");
        assert_eq!(timings.len(), 1);
        assert_eq!(timings[0].key, "S-1");
        assert!(timings[0].lead_minutes.is_some());
        assert!(timings[0].cycle_minutes.is_some());
    }

    fn walk(store: &mut Store, board_id: i64, key: &str, statuses: &[Status]) {
        for status in statuses {
            store.move_item(board_id, key, *status).expect("move");
        }
    }

    #[test]
    fn cycle_times_are_the_cycle_of_every_done_item() {
        let mut store = store();
        let board = board(&mut store);
        let reopened = store
            .create_item(board.id, &new_item("reopened", Some(3)), None)
            .expect("reopened");
        walk(
            &mut store,
            board.id,
            &reopened.key,
            &[
                Status::Ready,
                Status::InProgress,
                Status::Review,
                Status::Done,
            ],
        );
        store
            .conn
            .execute(
                "UPDATE item_event SET at = '2026-12-01T09:00:00Z'
                 WHERE item_id = ?1 AND to_status = 'in_progress'",
                [reopened.id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE item_event SET at = '2026-12-01T10:08:00Z'
                 WHERE item_id = ?1 AND to_status = 'done'",
                [reopened.id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE item SET completed_at = '2026-12-01T10:08:00Z' WHERE id = ?1",
                [reopened.id],
            )
            .unwrap();
        let before: i64 = store
            .conn
            .query_row(
                "SELECT COALESCE(MAX(id), 0) FROM item_event WHERE item_id = ?1",
                [reopened.id],
                |row| row.get(0),
            )
            .unwrap();
        // Reopened and completed again: the first In Progress stays the start, and the
        // latest completion the end.
        walk(
            &mut store,
            board.id,
            &reopened.key,
            &[Status::InProgress, Status::Review, Status::Done],
        );
        store
            .conn
            .execute(
                "UPDATE item_event SET at = '2026-12-01T11:00:00Z'
                 WHERE item_id = ?1 AND id > ?2",
                params![reopened.id, before],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE item SET completed_at = '2026-12-01T11:00:00Z' WHERE id = ?1",
                [reopened.id],
            )
            .unwrap();

        // Done without ever having been In Progress.
        let skipped = store
            .create_item(board.id, &new_item("skipped", Some(2)), None)
            .expect("skipped");
        walk(
            &mut store,
            board.id,
            &skipped.key,
            &[
                Status::Ready,
                Status::InProgress,
                Status::Review,
                Status::Done,
            ],
        );
        store
            .conn
            .execute(
                "DELETE FROM item_event WHERE item_id = ?1 AND to_status = 'in_progress'",
                [skipped.id],
            )
            .unwrap();

        // Not Done yet.
        let working = store
            .create_item(board.id, &new_item("working", Some(1)), None)
            .expect("working");
        walk(
            &mut store,
            board.id,
            &working.key,
            &[Status::Ready, Status::InProgress],
        );

        let times = store.cycle_times(board.id).expect("cycle times");
        assert_eq!(times.len(), 1);
        let cycle = times[&reopened.id];
        let expected_start: Timestamp = "2026-12-01T09:00:00Z".parse().unwrap();
        let expected_finish: Timestamp = "2026-12-01T11:00:00Z".parse().unwrap();
        assert_eq!(cycle.started_at, expected_start);
        assert_eq!(cycle.finished_at, expected_finish);
        assert_eq!(cycle.minutes(), 120);
        assert!(!times.contains_key(&skipped.id));
        assert!(!times.contains_key(&working.id));

        let timings = store.item_timings(board.id).expect("timings");
        let matching: Vec<_> = timings
            .iter()
            .filter(|time| time.key == reopened.key)
            .collect();
        assert_eq!(matching.len(), 1);
        assert_eq!(matching[0].cycle_minutes, Some(cycle.minutes()));
    }
}
