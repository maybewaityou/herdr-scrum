//! Flow metrics: daily sprint snapshots, item timings and CFD points.

use std::str::FromStr;

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime, civil::Date};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::error::StoreError;
use super::{Store, parse_rfc3339};
use crate::domain::{CfdPoint, Sprint, SprintSnapshot, Status};

/// Lead/cycle time for one completed item.
#[derive(Debug, Clone, Serialize)]
pub struct ItemTiming {
    pub key: String,
    pub lead_minutes: Option<i64>,
    pub cycle_minutes: Option<i64>,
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
fn local_day(stamp: &str, tz: &TimeZone) -> Option<Date> {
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

        let remaining_points: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(points), 0) FROM item
             WHERE sprint_id = ?1 AND status NOT IN ('done', 'cancelled')
               AND archived_at IS NULL",
            [sprint.id],
            |row| row.get(0),
        )?;
        let done_points: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(points), 0) FROM item
             WHERE sprint_id = ?1 AND status = 'done'",
            [sprint.id],
            |row| row.get(0),
        )?;

        let snapshot = SprintSnapshot {
            sprint_id: sprint.id,
            day: ZonedDateTime::now().date().strftime("%Y-%m-%d").to_string(),
            remaining_points: remaining_points.max(0) as u32,
            done_points: done_points.max(0) as u32,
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

    /// Lead and cycle times for Done items on a board.
    ///
    /// Lead = `created_at` -> completion; cycle = first `in_progress` event ->
    /// completion. Items without a completion timestamp are skipped.
    pub fn item_timings(&self, board_id: i64) -> Result<Vec<ItemTiming>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, key, created_at, completed_at FROM item
             WHERE board_id = ?1 AND status = 'done'
             ORDER BY completed_at DESC, id DESC",
        )?;
        let rows = stmt.query_map([board_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?;

        let mut timings = Vec::new();
        for row in rows {
            let (id, key, created_at, completed_at) = row?;
            let finished = completed_at.as_deref().and_then(parse_rfc3339).or_else(|| {
                self.conn
                    .query_row(
                        "SELECT at FROM item_event
                             WHERE item_id = ?1 AND to_status = 'done'
                             ORDER BY id DESC LIMIT 1",
                        [id],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()
                    .ok()
                    .flatten()
                    .and_then(|value| parse_rfc3339(&value))
            });
            let Some(finished) = finished else {
                continue;
            };

            let created = parse_rfc3339(&created_at);
            let started = self
                .conn
                .query_row(
                    "SELECT at FROM item_event
                     WHERE item_id = ?1 AND to_status = 'in_progress'
                     ORDER BY id ASC LIMIT 1",
                    [id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .and_then(|value| parse_rfc3339(&value));

            timings.push(ItemTiming {
                key,
                lead_minutes: created.map(|created| (finished - created).as_mins().max(0)),
                cycle_minutes: started.map(|started| (finished - started).as_mins().max(0)),
            });
        }
        Ok(timings)
    }

    /// Count non-archived items in one status (used for WIP warnings).
    pub fn count_items_in_status(&self, board_id: i64, status: Status) -> Result<u32, StoreError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM item
             WHERE board_id = ?1 AND status = ?2 AND archived_at IS NULL",
            params![board_id, status.as_str()],
            |row| row.get(0),
        )?;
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
        let rows = stmt.query_map([sprint_id], |row| {
            Ok(SprintSnapshot {
                sprint_id: row.get(0)?,
                day: row.get(1)?,
                remaining_points: row.get::<_, i64>(2)?.max(0) as u32,
                done_points: row.get::<_, i64>(3)?.max(0) as u32,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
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
}
