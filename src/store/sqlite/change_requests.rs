//! Change Requests that have arrived here and are still to be done, and which Machines the copies
//! of the boards say may send some.
//!
//! Whoever does one takes it out first, in a transaction of its own. So it is done once at most,
//! wherever a process is killed.

use std::collections::BTreeSet;

use rusqlite::types::Type;
use rusqlite::{Error, OptionalExtension, Row, params};

use super::Store;
use super::copy::tables_of_a_board;
use super::error::StoreError;
use super::events::last_entry;
use super::hub::machine_name;
use super::messages::{Handling, send_in_tx};
use crate::domain::{
    ChangeAnswer, ChangePayload, ChangeProblem, ChangeRequest, EventKind, NewMessage,
};

fn map_request(row: &Row<'_>) -> rusqlite::Result<ChangeRequest> {
    let payload: String = row.get("payload")?;
    // It was read before it was kept.
    let payload = serde_json::from_str::<ChangePayload>(&payload)
        .map_err(|error| Error::FromSqlConversionFailure(4, Type::Text, error.into()))?;
    Ok(ChangeRequest {
        id: row.get("id")?,
        board: row.get("hub_board_id")?,
        from: row.get("from_machine")?,
        payload,
    })
}

impl Handling<'_> {
    /// Keep a request that has arrived until somebody [takes](Self::take_change_request) it.
    /// `payload` is the one that [`ChangePayload`] was read from.
    pub fn keep_change_request(
        &self,
        request: &ChangeRequest,
        payload: &serde_json::Value,
    ) -> Result<(), StoreError> {
        self.0.execute(
            "INSERT OR IGNORE INTO received_change (id, hub_board_id, from_machine, payload)
             VALUES (?1, ?2, ?3, ?4)",
            params![request.id, request.board, request.from, payload.to_string()],
        )?;
        Ok(())
    }

    /// Nobody else does anything for this request from now on. `false` if somebody has taken it
    /// before.
    pub fn take_change_request(&self, request: &ChangeRequest) -> Result<bool, StoreError> {
        let taken = "DELETE FROM received_change WHERE id = ?1";
        Ok(self.0.execute(taken, [&request.id])? > 0)
    }

    /// Say what has become of a request, if the Machine that has sent it is still there. The answer
    /// gets the last entry of the history here, in the same transaction: so that one is never from
    /// before what this request has changed.
    pub fn answer_change_request(
        &self,
        request: &ChangeRequest,
        answer: &ChangeAnswer,
    ) -> Result<(), StoreError> {
        if machine_name(&self.0, &request.from)?.is_none() {
            return Ok(());
        }
        let mut answer = answer.clone();
        let numbered = match &mut answer {
            ChangeAnswer::Changed(it) => Some((&it.key, &mut it.last_entry)),
            ChangeAnswer::NotChanged(it) if it.code == ChangeProblem::Stale => {
                let key = request.payload.key.as_ref();
                key.map(|key| (key, &mut it.last_entry))
            }
            ChangeAnswer::NotChanged(_) => None,
        };
        let board = "SELECT board_id FROM shared_board WHERE hub_board_id = ?1";
        let board = self.0.query_row(board, [&request.board], |row| row.get(0));
        if let (Some((key, last)), Some(board)) = (numbered, board.optional()?) {
            *last = last_entry(&self.0, board, key)?;
        }
        let (kind, payload) = request.answer(&answer);
        let message = NewMessage {
            board: &request.board,
            to: &request.from,
            kind,
            payload,
            file: None,
        };
        send_in_tx(&self.0, &message)?;
        Ok(())
    }
}

impl Store {
    /// The requests that have arrived and that nobody has taken, in the order in which they came.
    pub fn change_requests(&self) -> Result<Vec<ChangeRequest>, StoreError> {
        let select = "SELECT * FROM received_change ORDER BY seq";
        let mut stmt = self.conn.prepare_cached(select)?;
        let requests = stmt.query_map([], map_request)?;
        Ok(requests.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether the Machine with this id had joined the Shared Board when the Hub last said who has.
    /// `None` as long as it has not said anything.
    pub fn has_joined_by_id(
        &self,
        hub_board_id: &str,
        machine_id: &str,
    ) -> Result<Option<bool>, StoreError> {
        let joined = "SELECT EXISTS (SELECT 1 FROM json_each(machine_ids) WHERE value = ?2)
                      FROM shared_board WHERE hub_board_id = ?1 AND machine_ids IS NOT NULL";
        let mut stmt = self.conn.prepare_cached(joined)?;
        let joined = stmt.query_row([hub_board_id, machine_id], |row| row.get(0));
        Ok(joined.optional()?)
    }

    /// Have the next copy of every board say that the Machines with these names may change it. If
    /// the last one said the same, nothing is written: that would only make another copy to be
    /// sent.
    pub fn show_allowed_machines(&mut self, names: &BTreeSet<String>) -> Result<(), StoreError> {
        if self.shown_allowed_machines()? == *names {
            return Ok(());
        }
        let tx = self.write_tx()?;
        tx.execute("DELETE FROM allowed_machine", [])?;
        for name in names {
            tx.execute("INSERT INTO allowed_machine (name) VALUES (?1)", [name])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The names of the Machines that may change the boards of the computer that this database is
    /// from, as it has written them down. For a copy, that is another one.
    pub fn shown_allowed_machines(&self) -> Result<BTreeSet<String>, StoreError> {
        let select = "SELECT name FROM allowed_machine";
        let mut stmt = self.conn.prepare_cached(select)?;
        let names = stmt.query_map([], |row| row.get(0))?;
        Ok(names.collect::<rusqlite::Result<_>>()?)
    }

    /// From now on this store acts for another Machine, and the history says so: of the next events
    /// of these `kinds`, `most` at most, that it writes for the item, or for any if that is to be
    /// created. What follows from them, such as a check, is the doing of this computer.
    ///
    /// It holds for this store only, and for as long as that is open.
    pub fn act_for(
        &mut self,
        machine: &str,
        item_id: Option<i64>,
        kinds: &[EventKind],
        most: u32,
    ) -> Result<(), StoreError> {
        let kinds: Vec<&str> = kinds.iter().map(|kind| kind.as_str()).collect();
        // A trigger takes no parameters, so all of it is in a table.
        self.conn.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS acting_for (
               machine TEXT NOT NULL,
               item_id INTEGER,
               kinds TEXT NOT NULL,
               most INTEGER NOT NULL,
               written INTEGER NOT NULL,
               has_changed INTEGER NOT NULL
             );
             DELETE FROM temp.acting_for;
             CREATE TEMP TRIGGER IF NOT EXISTS says_who_has_asked
             AFTER INSERT ON main.item_event
             WHEN EXISTS (
               SELECT 1 FROM temp.acting_for
               WHERE written < most AND NEW.item_id = COALESCE(item_id, NEW.item_id)
                 AND NEW.kind IN (SELECT value FROM json_each(kinds))
             )
             BEGIN
               UPDATE item_event SET from_machine = (SELECT machine FROM temp.acting_for)
                 WHERE id = NEW.id;
               UPDATE acting_for SET written = written + 1;
             END;",
        )?;
        // Together with what they see they are rolled back.
        for table in tables_of_a_board() {
            for change in ["INSERT", "UPDATE", "DELETE"] {
                self.conn.execute_batch(&format!(
                    "CREATE TEMP TRIGGER IF NOT EXISTS sees_{change}_in_{table}
                     AFTER {change} ON main.{table}
                     BEGIN UPDATE acting_for SET has_changed = 1 WHERE NOT has_changed; END;"
                ))?;
            }
        }
        self.conn.execute(
            "INSERT INTO temp.acting_for (machine, item_id, kinds, most, written, has_changed)
             VALUES (?1, ?2, ?3, ?4, 0, 0)",
            params![machine, item_id, serde_json::to_string(&kinds)?, most],
        )?;
        Ok(())
    }

    /// Whether this store has written anything since [`Self::act_for`] that was asked for.
    pub fn has_acted(&self) -> Result<bool, StoreError> {
        let written = "SELECT written > 0 FROM temp.acting_for";
        Ok(self.conn.query_row(written, [], |row| row.get(0))?)
    }

    /// Whether this store has changed a board in any way since [`Self::act_for`], also by what goes
    /// with the thing that was asked for, such as the end of a review. What was rolled back and
    /// what others write do not count.
    pub fn has_changed_a_board(&self) -> Result<bool, StoreError> {
        let changed = "SELECT has_changed FROM temp.acting_for";
        Ok(self.conn.query_row(changed, [], |row| row.get(0))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{Board, HubLink, Status};
    use crate::store::migrations;
    use crate::store::sqlite::delete_board::tests::{board_with_everything, contents};
    use crate::store::sqlite::test_support::*;

    fn names(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    /// What the copy says to another Machine.
    fn in_a_copy(store: &Store, board: &Board) -> BTreeSet<String> {
        let copy = store.copy_of_board(board.id).expect("copy");
        let copy = Store::open_copy(&copy.database).expect("open");
        copy.shown_allowed_machines().expect("names")
    }

    #[test]
    fn a_copy_says_who_may_change_the_board_and_is_only_written_if_that_changes() {
        let mut store = store();
        let board = board(&mut store);
        assert_eq!(in_a_copy(&store, &board), names(&[]));
        for now in [&["air", "mini"][..], &["mini"], &[]] {
            store.show_allowed_machines(&names(now)).expect("show");
            assert_eq!(in_a_copy(&store, &board), names(now));
            let before = store.own_writes();
            store.show_allowed_machines(&names(now)).expect("show");
            assert_eq!(store.own_writes(), before);
        }
    }

    /// Also the copy that a Main Machine with an older version has made: nobody may change that.
    #[test]
    fn a_database_of_v80_keeps_everything_and_lets_nobody_change_it() {
        let mut store = store();
        connect_to_sample_hub(&mut store);
        let board = board_with_everything(&mut store, "demo");
        let before = contents(&store);
        let as_before = "DROP TABLE received_change;
                         DROP TABLE allowed_machine;
                         ALTER TABLE item_event DROP COLUMN from_machine;
                         ALTER TABLE hub DROP COLUMN code_name;
                         PRAGMA user_version = 80;";
        store.conn.execute_batch(as_before).expect("as before");
        assert_eq!(in_a_copy(&store, &board), names(&[]));

        migrations::migrate(&store.conn).expect("upgrade");
        assert_eq!(contents(&store), before);
        let link: HubLink = store.hub().expect("hub").expect("a connection");
        assert_eq!(code_name(&store), Some(link.name));
    }

    fn code_name(store: &Store) -> Option<String> {
        let select = "SELECT code_name FROM hub";
        store
            .conn
            .query_row(select, [], |row| row.get(0))
            .expect("read")
    }

    /// Whoever controls the Hub could otherwise give a Machine the name of one that is allowed.
    #[test]
    fn what_the_hub_calls_this_computer_later_does_not_change_the_name_of_its_code() {
        let mut store = store();
        let connect = |store: &mut Store, id: &str, name: &str, code: Option<&str>| {
            let connected = store.connect_hub_with(id, name, false, &[], code);
            connected.expect("connect");
        };
        connect(&mut store, "m_1", "air", Some("air"));
        assert_eq!(code_name(&store).as_deref(), Some("air"));
        let recorded = store.record_hub_contact("m_1", "mini", false, &[]);
        assert!(recorded.expect("record"));
        assert_eq!(code_name(&store).as_deref(), Some("air"));
        connect(&mut store, "m_1", "mini", None);
        assert_eq!(code_name(&store).as_deref(), Some("air"));
        // Another code, and then one that nobody has kept.
        connect(&mut store, "m_1", "mini", Some("mini"));
        assert_eq!(code_name(&store).as_deref(), Some("mini"));
        connect(&mut store, "m_2", "pro", None);
        assert_eq!(code_name(&store).as_deref(), Some("pro"));
    }

    #[test]
    fn whatever_is_kept_of_a_board_counts_as_a_change_and_what_is_rolled_back_does_not() {
        let mut store = store();
        connect_to_sample_hub(&mut store);
        let board = board(&mut store);
        let created = store.create_item(board.id, &new_item("one", None), None);
        let item = created.expect("create");
        let act = |store: &mut Store| {
            let acts = store.act_for("mini", Some(item.id), &[EventKind::Moved], 1);
            acts.expect("act");
        };
        let changed = |store: &Store| store.has_changed_a_board().expect("read");
        act(&mut store);
        assert!(!changed(&store));
        let refused = store.move_item(board.id, &item.key, Status::Review);
        refused.expect_err("from the Backlog");
        let none = store.conn.execute("UPDATE item SET rank = 2 WHERE 0", []);
        assert_eq!(none.expect("update"), 0);
        let allowed = names(&["mini"]);
        store.show_allowed_machines(&allowed).expect("no board");
        assert!(!changed(&store));
        let tx = store.write_tx().expect("begin");
        tx.execute("UPDATE item SET rank = 2", []).expect("update");
        drop(tx);
        assert!(!changed(&store));

        for write in [
            "UPDATE item SET rank = 2",
            "INSERT INTO product_goal (board_id, text, created_at) VALUES (1, 'a', 'b')",
            "DELETE FROM product_goal",
        ] {
            act(&mut store);
            assert!(!changed(&store), "{write}");
            let written = store.conn.execute(write, []).expect("write");
            assert!(written > 0 && changed(&store), "{write}");
            assert!(!store.has_acted().expect("read"), "{write}");
        }
    }

    #[test]
    fn only_what_was_asked_for_is_from_the_other_machine() {
        let mut store = store();
        let board = board(&mut store);
        let [(id, one), (_, two)] = ["one", "two"].map(|title| {
            let created = store.create_item(board.id, &new_item(title, None), None);
            let created = created.expect("create");
            (created.id, created.key)
        });
        store
            .act_for("mini", Some(id), &[EventKind::Moved], 1)
            .expect("act");
        assert!(!store.has_acted().expect("read"));
        let changed = store.move_item(board.id, &two, Status::Ready);
        changed.expect("move another one");
        store
            .record_item_event(board.id, &one, EventKind::DodChecked, None)
            .expect("record");
        assert!(!store.has_acted().expect("read"));
        for status in [Status::Ready, Status::InProgress] {
            store.move_item(board.id, &one, status).expect("move");
        }
        assert!(store.has_acted().expect("read"));

        let events = store.events_for_item(id).expect("events").into_iter();
        let from: Vec<_> = events
            .map(|event| (event.kind, event.from_machine))
            .collect();
        let mini = || Some("mini".to_string());
        let expected = [
            ("created", None),
            ("dod_checked", None),
            ("moved", mini()),
            ("moved", None),
        ];
        assert_eq!(from, expected.map(|(kind, from)| (kind.to_string(), from)));

        store
            .act_for("air", None, &[EventKind::Created], 1)
            .expect("act");
        let created = store.create_item(board.id, &new_item("three", None), None);
        let id = created.expect("create").id;
        let events = store.events_for_item(id).expect("events");
        assert_eq!(events[0].from_machine.as_deref(), Some("air"));
    }
}
