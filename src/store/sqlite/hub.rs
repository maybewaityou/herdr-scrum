//! The connection of this computer to the Hub, and the Machines that the Hub knows.

use jiff::Timestamp;
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::error::StoreError;
use super::joined_boards::leave_all;
use super::machine_choice::stay_here;
use super::messages::forget_messages;
use super::started_here::forget_old_name;
use super::{Store, parse_rfc3339, rfc3339};
use crate::domain::{Absence, Away, HubLink, HubStop, Machine};

/// The connection as it was last recorded. `None` if there is none.
pub(super) fn hub_link(conn: &Connection) -> Result<Option<HubLink>, StoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT machine_id, name, can_invite, listed_at, stopped, stopped_protocol,
                stopped_reason, stopped_version
         FROM hub",
    )?;
    let link = stmt.query_row([], |row| {
        Ok(HubLink {
            machine_id: row.get("machine_id")?,
            name: row.get("name")?,
            can_invite: row.get("can_invite")?,
            listed_at: time(row, "listed_at")?,
            stopped: stop(row)?,
            stopped_version: row.get("stopped_version")?,
            machines: Vec::new(),
        })
    });
    let Some(mut link) = link.optional()? else {
        return Ok(None);
    };
    let mut stmt = conn.prepare_cached(
        "SELECT machine.*, away_machine.since AS away_since, away_machine.keep
         FROM machine LEFT JOIN away_machine ON away_machine.machine_id = machine.id
         ORDER BY name, id",
    )?;
    let machines = stmt.query_map([], |row| {
        Ok(Machine {
            id: row.get("id")?,
            name: row.get("name")?,
            platform: row.get("platform")?,
            program_version: row.get("program_version")?,
            last_seen_at: time(row, "last_seen_at")?,
            online: row.get("online")?,
            is_live: None,
            without_live_since: time(row, "without_live_since")?,
            away: match time(row, "away_since")? {
                Some(since) => Some(Away {
                    since,
                    keep: row.get("keep")?,
                }),
                None => None,
            },
            absence: absence(row)?,
        })
    })?;
    link.machines = machines.collect::<rusqlite::Result<_>>()?;
    Ok(Some(link))
}

pub(super) fn machine_name(conn: &Connection, id: &str) -> Result<Option<String>, StoreError> {
    let mut stmt = conn.prepare_cached("SELECT name FROM machine WHERE id = ?1")?;
    Ok(stmt.query_row([id], |row| row.get(0)).optional()?)
}

fn time(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<Timestamp>> {
    let text: Option<String> = row.get(column)?;
    Ok(text.as_deref().and_then(parse_rfc3339))
}

fn absence(row: &Row<'_>) -> rusqlite::Result<Option<Absence>> {
    let since = time(row, "absent_since")?.zip(time(row, "absence_noticed_at")?);
    let back_since = time(row, "back_since")?;
    Ok(since.map(|(since, noticed_at)| Absence {
        since,
        noticed_at,
        back_since,
    }))
}

fn stop(row: &Row<'_>) -> rusqlite::Result<Option<HubStop>> {
    let kind: Option<String> = row.get("stopped")?;
    Ok(match kind.as_deref() {
        None => None,
        Some("revoked") => Some(HubStop::Revoked),
        Some("protocol") => Some(HubStop::Protocol(row.get("stopped_protocol")?)),
        Some("unusable") => Some(HubStop::Unusable {
            reason: row
                .get::<_, Option<String>>("stopped_reason")?
                .unwrap_or_default(),
        }),
        Some(other) => {
            let error = format!("unknown reason {other}").into();
            return Err(rusqlite::Error::FromSqlConversionFailure(
                4,
                Type::Text,
                error,
            ));
        }
    })
}

/// Replace the list of the Machines by the one that the Hub has just sent. Which of them the human
/// has sent away stays as it is.
fn write_machines(tx: &rusqlite::Transaction<'_>, machines: &[Machine]) -> Result<(), StoreError> {
    tx.execute("DELETE FROM machine", [])?;
    for machine in machines {
        let absence = machine.absence;
        tx.execute(
            "INSERT INTO machine (id, name, platform, program_version, last_seen_at, online,
                                  without_live_since, absent_since, absence_noticed_at, back_since)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                machine.id,
                machine.name,
                machine.platform,
                machine.program_version,
                machine.last_seen_at.map(|at| at.to_string()),
                machine.online,
                machine.without_live_since.map(|at| at.to_string()),
                absence.map(|absence| absence.since.to_string()),
                absence.map(|absence| absence.noticed_at.to_string()),
                absence.and_then(|absence| Some(absence.back_since?.to_string())),
            ],
        )?;
    }
    tx.execute(
        "DELETE FROM away_machine WHERE machine_id NOT IN (SELECT id FROM machine)",
        [],
    )?;
    Ok(())
}

/// See [`Store::code_name`].
pub(super) fn code_name(conn: &Connection) -> Result<Option<String>, StoreError> {
    let mut stmt = conn.prepare_cached("SELECT COALESCE(code_name, name) FROM hub")?;
    Ok(stmt.query_row([], |row| row.get(0)).optional()?)
}

impl Store {
    pub fn hub(&self) -> Result<Option<HubLink>, StoreError> {
        hub_link(&self.conn)
    }

    /// The name of this computer as its Connection Code has it, which the Hub cannot change. A
    /// Change Request has it, and so has a copy that says who may send one. `None` if it is not
    /// connected.
    pub fn code_name(&self) -> Result<Option<String>, StoreError> {
        code_name(&self.conn)
    }

    /// Whether `name` is the Machine that this computer is.
    pub fn is_this_machine(&self, name: &str) -> Result<bool, StoreError> {
        Ok(self.hub()?.is_some_and(|hub| hub.is_this(name)))
    }

    /// Record that this computer is now connected as that Machine, instead of any before. The
    /// Hub has thrown away all messages of a Machine that is gone, so those that still wait
    /// here go as well.
    pub fn connect_hub(
        &mut self,
        machine_id: &str,
        name: &str,
        can_invite: bool,
        machines: &[Machine],
    ) -> Result<(), StoreError> {
        self.connect_hub_with(machine_id, name, can_invite, machines, None)
    }

    /// The same with the name that the Connection Code has for this computer. Without one, that
    /// stays as it is, or else is the one from the Hub.
    pub fn connect_hub_with(
        &mut self,
        machine_id: &str,
        name: &str,
        can_invite: bool,
        machines: &[Machine],
        code_name: Option<&str>,
    ) -> Result<(), StoreError> {
        let now = Timestamp::now();
        let tx = self.write_tx()?;
        let machines = match hub_link(&tx)? {
            Some(before) if before.machine_id == machine_id => before.go_on(machines, now),
            Some(_) => {
                forget_messages(&tx, None)?;
                machines.to_vec()
            }
            None => machines.to_vec(),
        };
        let known = "SELECT code_name FROM hub WHERE machine_id = ?1";
        let known: Option<Option<String>> = tx
            .query_row(known, [machine_id], |row| row.get(0))
            .optional()?;
        let code_name = code_name.map(str::to_string).or(known.flatten());
        tx.execute(
            "INSERT OR REPLACE INTO hub (id, machine_id, name, can_invite, listed_at, code_name)
             VALUES (1, ?1, ?2, ?3, ?4, ?5)",
            params![
                machine_id,
                name,
                can_invite,
                rfc3339(now),
                code_name.as_deref().unwrap_or(name)
            ],
        )?;
        write_machines(&tx, &machines)?;
        forget_old_name(&tx, None)?;
        tx.commit()?;
        Ok(())
    }

    /// For a copy, which is told all of this by the computer that shows it.
    pub(super) fn replace_hub(&mut self, link: &HubLink) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        tx.execute(
            "INSERT OR REPLACE INTO hub (id, machine_id, name, can_invite, listed_at)
             VALUES (1, ?1, ?2, ?3, ?4)",
            params![
                link.machine_id,
                link.name,
                link.can_invite,
                link.listed_at.map(|at| at.to_string())
            ],
        )?;
        write_machines(&tx, &link.machines)?;
        tx.commit()?;
        Ok(())
    }

    /// Record what the Hub has said to the Machine `machine_id`, which this computer is.
    /// Whatever kept it from asking is over with that.
    ///
    /// Nothing is written if that is [the same](HubLink::is_the_same) as a moment ago.
    ///
    /// The Hub only says who is without a Live Connection now, and who is Offline. Since when that
    /// is so comes from [the list before](HubLink::go_on).
    ///
    /// Somebody may have ended the connection while the Hub was asked. Then this does
    /// nothing and returns `false`.
    pub fn record_hub_contact(
        &mut self,
        machine_id: &str,
        name: &str,
        can_invite: bool,
        machines: &[Machine],
    ) -> Result<bool, StoreError> {
        let now = Timestamp::now();
        let known = self.hub()?.filter(|hub| hub.machine_id == machine_id);
        if known.is_some_and(|hub| hub.is_the_same(name, can_invite, machines, now)) {
            return Ok(true);
        }
        let tx = self.write_tx()?;
        // Somebody else may have recorded a list since.
        let Some(known) = hub_link(&tx)?.filter(|hub| hub.machine_id == machine_id) else {
            return Ok(false);
        };
        tx.execute(
            "UPDATE hub SET name = ?2, can_invite = ?3, listed_at = ?4,
                            stopped = NULL, stopped_protocol = NULL, stopped_reason = NULL,
                            stopped_version = NULL
             WHERE machine_id = ?1",
            params![machine_id, name, can_invite, rfc3339(now)],
        )?;
        write_machines(&tx, &known.go_on(machines, now))?;
        tx.commit()?;
        Ok(true)
    }

    /// Record why the Hub is not asked any more by the Machine `machine_id`. `version` is the
    /// build of herdr-scrum that records the stop: another one tries an `Unusable` stop once
    /// more and records itself if the Hub refuses again.
    pub fn stop_hub(
        &mut self,
        machine_id: &str,
        stop: &HubStop,
        version: &str,
    ) -> Result<(), StoreError> {
        let (kind, spoken, reason, stopped_version) = match stop {
            HubStop::Revoked => ("revoked", None, None, None),
            HubStop::Protocol(spoken) => ("protocol", Some(spoken), None, None),
            HubStop::Unusable { reason } => {
                ("unusable", None, Some(reason.as_str()), Some(version))
            }
        };
        self.conn.execute(
            "UPDATE hub SET stopped = ?2, stopped_protocol = ?3, stopped_reason = ?4,
                            stopped_version = ?5
             WHERE machine_id = ?1",
            params![machine_id, kind, spoken, reason, stopped_version],
        )?;
        Ok(())
    }

    /// The name of the Machine with this id, if the Hub knows it.
    pub fn machine_name(&self, id: &str) -> Result<Option<String>, StoreError> {
        machine_name(&self.conn, id)
    }

    /// Forget the connection, all Machines, which boards were shared or joined through it, and
    /// the messages about them. `false` if there was none.
    ///
    /// The ids of the messages that were handled stay: with the same connection code, the
    /// Hub could send one of them again.
    pub fn forget_hub(&mut self) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        leave_all(&tx)?;
        let forgotten = tx.execute("DELETE FROM hub", [])? > 0;
        tx.execute("DELETE FROM machine", [])?;
        tx.execute("DELETE FROM away_machine", [])?;
        tx.execute("DELETE FROM shared_board", [])?;
        forget_messages(&tx, None)?;
        stay_here(&tx, None)?;
        forget_old_name(&tx, None)?;
        tx.commit()?;
        Ok(forgotten)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::SignedDuration;

    use crate::store::sqlite::test_support::*;

    fn machine(name: &str, online: bool) -> Machine {
        Machine {
            id: format!("m_{name}"),
            name: name.to_string(),
            online,
            last_seen_at: online.then(|| "2026-12-28T12:00:00Z".parse().expect("a time")),
            ..Machine::default()
        }
    }

    #[test]
    fn a_connection_is_recorded_updated_and_forgotten() {
        let mut store = store();
        assert_eq!(store.hub().expect("hub"), None);
        assert!(!store.forget_hub().expect("nothing to forget"));

        let both = [machine("mini", true), machine("air", false)];
        store
            .connect_hub("m_mini", "mini", true, &both)
            .expect("connect");
        let link = store.hub().expect("hub").expect("a connection");
        assert_eq!((&*link.name, link.can_invite), ("mini", true));
        assert_eq!(link.machines, [both[1].clone(), both[0].clone()]);
        assert!(link.is_current(Timestamp::now()));

        for stop in [
            HubStop::Revoked,
            HubStop::Protocol(1),
            HubStop::Unusable {
                reason: "the hub refused: no (UNAUTHORIZED)".to_string(),
            },
        ] {
            store
                .stop_hub("m_mini", &stop, "0.4.0 (test)")
                .expect("stop");
            let link = store.hub().expect("hub").expect("a connection");
            let version = matches!(stop, HubStop::Unusable { .. }).then_some("0.4.0 (test)");
            assert_eq!(link.stopped, Some(stop));
            assert_eq!(link.stopped_version.as_deref(), version);
            assert_eq!(link.machines.len(), 2, "it keeps what it knows");
        }
        let one = [machine("mini", true)];
        let recorded = store.record_hub_contact("m_mini", "mini", false, &one);
        assert!(recorded.expect("record"));
        let link = store.hub().expect("hub").expect("a connection");
        assert_eq!((link.stopped, link.can_invite), (None, false));
        assert_eq!(link.stopped_version, None);
        assert_eq!(link.machines, one);

        assert!(store.forget_hub().expect("forget"));
        assert_eq!(store.hub().expect("hub"), None);
    }

    #[test]
    fn what_is_known_is_not_written_again() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let mut both = [machine("air", false), machine("mini", true)];
        both[0].last_seen_at = both[1].last_seen_at;
        store
            .connect_hub("m_mini", "mini", true, &both)
            .expect("connect");
        // As an open board looks at it.
        let board = Store::open(&path).expect("store");
        let mut record = |machines: &[Machine]| {
            let before = board.data_version().expect("version");
            let recorded = store.record_hub_contact("m_mini", "mini", true, machines);
            assert!(recorded.expect("record"));
            assert_eq!(board.hub().unwrap().unwrap().machines.len(), machines.len());
            board.data_version().expect("version") != before
        };
        assert!(!record(&both));
        // It is online all the time.
        both[1].last_seen_at = Some(Timestamp::now());
        assert!(!record(&both));
        both[0].last_seen_at = Some(Timestamp::now());
        assert!(record(&both), "it was offline for less long");
        both[0].online = true;
        assert!(record(&both));
        assert!(!record(&both));
        assert!(record(&both[1..]));

        // Whoever reads it has to know that it still holds.
        let old = Timestamp::now() - SignedDuration::from_secs(50);
        let aged = Store::open(&path).expect("store");
        aged.conn
            .execute("UPDATE hub SET listed_at = ?1", [old.to_string()])
            .expect("age it");
        assert!(record(&both[1..]));
        assert!(!record(&both[1..]));
        // This is over now.
        let mut stopped = Store::open(&path).expect("store");
        stopped
            .stop_hub("m_mini", &HubStop::Revoked, "0.4.0 (test)")
            .expect("stop");
        assert!(record(&both[1..]));
        assert_eq!(board.hub().unwrap().unwrap().stopped, None);
    }

    /// The Hub says the same with every step, only at another time.
    #[test]
    fn it_is_written_once_that_a_machine_is_without_a_live_connection() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let mut both = [machine("air", true), machine("mini", true)];
        store
            .connect_hub("m_mini", "mini", true, &both)
            .expect("connect");
        let board = Store::open(&path).expect("store");
        let since = || board.hub().unwrap().unwrap().machines[0].without_live_since;
        assert_eq!(since(), None);

        let begun = Timestamp::now();
        both[0].without_live_since = Some(begun);
        let mut writes = Vec::new();
        for seconds in [0, 5, 10] {
            both[0].without_live_since = Some(begun + SignedDuration::from_secs(seconds));
            let before = board.data_version().expect("version");
            store
                .record_hub_contact("m_mini", "mini", true, &both)
                .expect("record");
            writes.push(board.data_version().expect("version") != before);
            assert_eq!(since(), Some(begun));
        }
        assert_eq!(writes, [true, false, false]);

        // Half a minute later it is written again, and so it is by `hub status`.
        let earlier = begun - SignedDuration::from_mins(5);
        let older = Store::open(&path).expect("store");
        older
            .conn
            .execute(
                "UPDATE machine SET without_live_since = ?1 WHERE name = 'air'",
                [earlier.to_string()],
            )
            .expect("make it older");
        let listed = (begun - SignedDuration::from_secs(60)).to_string();
        older
            .conn
            .execute("UPDATE hub SET listed_at = ?1", [listed])
            .expect("age the list");
        store
            .record_hub_contact("m_mini", "mini", true, &both)
            .expect("record");
        assert_eq!(since(), Some(earlier));
        store
            .connect_hub("m_mini", "mini", true, &both)
            .expect("the same connection");
        assert_eq!(since(), Some(earlier));

        both[0].without_live_since = None;
        store
            .record_hub_contact("m_mini", "mini", true, &both)
            .expect("record");
        assert_eq!(since(), None);
    }

    #[test]
    fn a_connection_of_an_older_database_goes_on() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let both = [machine("air", true), machine("mini", true)];
        store
            .connect_hub("m_mini", "mini", true, &both)
            .expect("connect");
        // As v49 left it.
        store
            .conn
            .execute_batch(
                "ALTER TABLE machine DROP COLUMN without_live_since; PRAGMA user_version = 49;",
            )
            .expect("v49");
        drop(store);

        let store = Store::open(&path).expect("upgrade");
        assert_eq!(store.hub().unwrap().unwrap().machines, both);
    }

    /// A step of the Background Timer may still wait for the Hub at that time.
    #[test]
    fn an_answer_to_an_earlier_connection_changes_nothing() {
        let mut store = store();
        let late = [machine("old", true)];
        let recorded = store.record_hub_contact("m_old", "old", true, &late);
        assert!(!recorded.expect("no connection"));
        assert_eq!(store.hub().expect("hub"), None);

        let now = [machine("mini", true)];
        store
            .connect_hub("m_mini", "mini", false, &now)
            .expect("connect");
        store
            .stop_hub("m_old", &HubStop::Revoked, "0.4.0 (test)")
            .expect("stop");
        let recorded = store.record_hub_contact("m_old", "old", true, &late);
        assert!(!recorded.expect("another connection"));
        let link = store.hub().expect("hub").expect("a connection");
        assert_eq!((link.stopped, link.machines), (None, now.to_vec()));
    }
}
