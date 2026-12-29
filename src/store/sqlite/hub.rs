//! The connection of this computer to the Hub, and the Machines that the Hub knows.

use jiff::{SignedDuration, Timestamp};
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::error::StoreError;
use super::{Store, now_rfc3339, parse_rfc3339};

/// A list of the Machines that has not changed is only written again once the one in the
/// database is that old. Each write has an open board load everything again.
const LIST_IS_FRESH: SignedDuration = SignedDuration::from_secs(45);
use crate::domain::{HubLink, HubStop, Machine};

/// The connection as it was last recorded. `None` if there is none.
pub(super) fn hub_link(conn: &Connection) -> Result<Option<HubLink>, StoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT machine_id, name, can_invite, listed_at, stopped, stopped_protocol FROM hub",
    )?;
    let link = stmt.query_row([], |row| {
        Ok(HubLink {
            machine_id: row.get("machine_id")?,
            name: row.get("name")?,
            can_invite: row.get("can_invite")?,
            listed_at: time(row, "listed_at")?,
            stopped: stop(row)?,
            machines: Vec::new(),
        })
    });
    let Some(mut link) = link.optional()? else {
        return Ok(None);
    };
    let mut stmt = conn.prepare_cached(
        "SELECT id, name, platform, program_version, last_seen_at, online
         FROM machine ORDER BY name, id",
    )?;
    let machines = stmt.query_map([], |row| {
        Ok(Machine {
            id: row.get("id")?,
            name: row.get("name")?,
            platform: row.get("platform")?,
            program_version: row.get("program_version")?,
            last_seen_at: time(row, "last_seen_at")?,
            online: row.get("online")?,
        })
    })?;
    link.machines = machines.collect::<rusqlite::Result<_>>()?;
    Ok(Some(link))
}

fn time(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<Timestamp>> {
    let text: Option<String> = row.get(column)?;
    Ok(text.as_deref().and_then(parse_rfc3339))
}

fn stop(row: &Row<'_>) -> rusqlite::Result<Option<HubStop>> {
    let kind: Option<String> = row.get("stopped")?;
    Ok(match kind.as_deref() {
        None => None,
        Some("revoked") => Some(HubStop::Revoked),
        Some("protocol") => Some(HubStop::Protocol(row.get("stopped_protocol")?)),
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

/// Replace the list of the Machines by the one that the Hub has just sent.
fn write_machines(tx: &rusqlite::Transaction<'_>, machines: &[Machine]) -> Result<(), StoreError> {
    tx.execute("DELETE FROM machine", [])?;
    for machine in machines {
        tx.execute(
            "INSERT INTO machine (id, name, platform, program_version, last_seen_at, online)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                machine.id,
                machine.name,
                machine.platform,
                machine.program_version,
                machine.last_seen_at.map(|at| at.to_string()),
                machine.online,
            ],
        )?;
    }
    Ok(())
}

/// Whether writing down what the Hub has said would tell nobody anything new.
fn is_known(link: &HubLink, name: &str, can_invite: bool, machines: &[Machine]) -> bool {
    // This changes all the time for a Machine that is online, and is only shown for others.
    let shown = |machine: &Machine| Machine {
        last_seen_at: machine.last_seen_at.filter(|_| !machine.online),
        ..machine.clone()
    };
    let is_fresh = |at| Timestamp::now().duration_since(at).abs() < LIST_IS_FRESH;
    link.name == name
        && link.can_invite == can_invite
        && link.stopped.is_none()
        && link.listed_at.is_some_and(is_fresh)
        && link
            .machines
            .iter()
            .map(shown)
            .eq(machines.iter().map(shown))
}

impl Store {
    pub fn hub(&self) -> Result<Option<HubLink>, StoreError> {
        hub_link(&self.conn)
    }

    /// Whether `name` is the Machine that this computer is.
    pub fn is_this_machine(&self, name: &str) -> Result<bool, StoreError> {
        Ok(self.hub()?.is_some_and(|hub| hub.is_this(name)))
    }

    /// Record that this computer is now connected as that Machine, instead of any before.
    pub fn connect_hub(
        &mut self,
        machine_id: &str,
        name: &str,
        can_invite: bool,
        machines: &[Machine],
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        tx.execute(
            "INSERT OR REPLACE INTO hub (id, machine_id, name, can_invite, listed_at)
             VALUES (1, ?1, ?2, ?3, ?4)",
            params![machine_id, name, can_invite, now_rfc3339()],
        )?;
        write_machines(&tx, machines)?;
        tx.commit()?;
        Ok(())
    }

    /// Record what the Hub has said to the Machine `machine_id`, which this computer is.
    /// Whatever kept it from asking is over with that.
    ///
    /// Somebody may have ended the connection while the Hub was asked. Then this does
    /// nothing and returns `false`. If there is nothing new it writes nothing either.
    pub fn record_hub_contact(
        &mut self,
        machine_id: &str,
        name: &str,
        can_invite: bool,
        machines: &[Machine],
    ) -> Result<bool, StoreError> {
        let known = self.hub()?.filter(|link| link.machine_id == machine_id);
        if known.is_some_and(|link| is_known(&link, name, can_invite, machines)) {
            return Ok(true);
        }
        let tx = self.write_tx()?;
        let updated = tx.execute(
            "UPDATE hub SET name = ?2, can_invite = ?3, listed_at = ?4,
                            stopped = NULL, stopped_protocol = NULL
             WHERE machine_id = ?1",
            params![machine_id, name, can_invite, now_rfc3339()],
        )?;
        if updated == 0 {
            return Ok(false);
        }
        write_machines(&tx, machines)?;
        tx.commit()?;
        Ok(true)
    }

    /// Record why the Hub is not asked any more by the Machine `machine_id`.
    pub fn stop_hub(&mut self, machine_id: &str, stop: HubStop) -> Result<(), StoreError> {
        let (kind, protocol) = match stop {
            HubStop::Revoked => ("revoked", None),
            HubStop::Protocol(version) => ("protocol", Some(version)),
        };
        self.conn.execute(
            "UPDATE hub SET stopped = ?2, stopped_protocol = ?3 WHERE machine_id = ?1",
            params![machine_id, kind, protocol],
        )?;
        Ok(())
    }

    /// Forget the connection and all Machines. `false` if there was none.
    pub fn forget_hub(&mut self) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let forgotten = tx.execute("DELETE FROM hub", [])? > 0;
        tx.execute("DELETE FROM machine", [])?;
        tx.commit()?;
        Ok(forgotten)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

        for stop in [HubStop::Revoked, HubStop::Protocol(1)] {
            store.stop_hub("m_mini", stop).expect("stop");
            let link = store.hub().expect("hub").expect("a connection");
            assert_eq!(link.stopped, Some(stop));
            assert_eq!(link.machines.len(), 2, "it keeps what it knows");
        }
        let one = [machine("mini", true)];
        let recorded = store.record_hub_contact("m_mini", "mini", false, &one);
        assert!(recorded.expect("record"));
        let link = store.hub().expect("hub").expect("a connection");
        assert_eq!((link.stopped, link.can_invite), (None, false));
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
        stopped.stop_hub("m_mini", HubStop::Revoked).expect("stop");
        assert!(record(&both[1..]));
        assert_eq!(board.hub().unwrap().unwrap().stopped, None);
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
        store.stop_hub("m_old", HubStop::Revoked).expect("stop");
        let recorded = store.record_hub_contact("m_old", "old", true, &late);
        assert!(!recorded.expect("another connection"));
        let link = store.hub().expect("hub").expect("a connection");
        assert_eq!((link.stopped, link.machines), (None, now.to_vec()));
    }
}
