//! Attempts to take in the Completion Reports that other Machines have sent for items of this
//! computer. Each report waits as a message until an attempt has succeeded, see
//! [`Store::handle_message`], and later messages about the same item wait for it.

use rusqlite::{Connection, OptionalExtension, params};

use super::agents::this_server;
use super::error::StoreError;
use super::items::query_item;
use super::messages::Handling;
use super::{Store, UnusedTab, now_rfc3339};
use crate::domain::{EventKind, Incoming, Item};

/// A process that takes in a report, or a tab in which one is about to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportAttempt {
    pub id: i64,
    /// The id of the message with the report.
    pub message: String,
    pub begun_at: String,
}

/// The item that a message to the Main Machine is about, whether or not the message still counts.
fn item_of_message(conn: &Connection, message: &Incoming) -> Result<Option<Item>, StoreError> {
    let shared = "SELECT board_id FROM shared_board WHERE hub_board_id = ?1";
    let board: Option<i64> = conn
        .query_row(shared, [&message.board], |row| row.get(0))
        .optional()?;
    match (board, message.key()) {
        (Some(board), Some(key)) => Ok(query_item(conn, board, key)?),
        _ => Ok(None),
    }
}

impl Handling<'_> {
    pub fn item_of_message(&self, message: &Incoming) -> Result<Option<Item>, StoreError> {
        item_of_message(&self.0, message)
    }

    /// Put on record that a report has no effect on the item, for the reason in `note`.
    pub fn report_is_not_used(&self, item_id: i64, note: &str) -> Result<(), StoreError> {
        let kind = EventKind::ReportNotUsed.as_str();
        self.0.execute(
            "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
            params![item_id, now_rfc3339(), kind, note],
        )?;
        Ok(())
    }
}

impl Store {
    pub fn item_of_message(&self, message: &Incoming) -> Result<Option<Item>, StoreError> {
        item_of_message(&self.conn, message)
    }

    /// Get to be the only process that takes in the report of the item in `message`. `None` if
    /// another one is at it, or the message does not wait any more.
    pub fn begin_report_attempt(
        &mut self,
        item_id: i64,
        message: &str,
    ) -> Result<Option<i64>, StoreError> {
        let begun = self.conn.execute(
            "INSERT INTO report_attempt (item_id, message, begun_at)
             SELECT ?1, id, ?3 FROM incoming_message WHERE id = ?2 AND state = 'waiting'
             ON CONFLICT DO NOTHING",
            params![item_id, message, now_rfc3339()],
        )?;
        Ok((begun == 1).then(|| self.conn.last_insert_rowid()))
    }

    /// The one attempt for an item that has not ended.
    pub fn report_attempt(&self, item_id: i64) -> Result<Option<ReportAttempt>, StoreError> {
        let open = self.conn.query_row(
            "SELECT id, message, begun_at FROM report_attempt
             WHERE item_id = ?1 AND ended_at IS NULL",
            [item_id],
            |row| {
                Ok(ReportAttempt {
                    id: row.get("id")?,
                    message: row.get("message")?,
                    begun_at: row.get("begun_at")?,
                })
            },
        );
        Ok(open.optional()?)
    }

    pub fn set_report_attempt_tab(
        &self,
        id: i64,
        workspace_id: &str,
        tab_id: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE report_attempt SET workspace_id = ?2, tab_id = ?3, herdr_socket = ?4
             WHERE id = ?1",
            params![id, workspace_id, tab_id, this_server()],
        )?;
        Ok(())
    }

    /// The attempt is over, however it went. Its tab has to be closed.
    pub fn end_report_attempt(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE report_attempt SET ended_at = COALESCE(ended_at, ?2) WHERE id = ?1",
            params![id, now_rfc3339()],
        )?;
        self.conn.execute(
            "DELETE FROM report_attempt WHERE id = ?1 AND tab_id IS NULL",
            [id],
        )?;
        Ok(())
    }

    /// The tabs in this Herdr session of the attempts that are over: the attempt, its
    /// workspace and the tab.
    pub fn unused_report_tabs(&self, board_id: i64) -> Result<Vec<UnusedTab>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT a.id, a.item_id, a.workspace_id, a.tab_id FROM report_attempt a
             JOIN item i ON i.id = a.item_id
             WHERE i.board_id = ?1 AND a.tab_id IS NOT NULL AND a.ended_at IS NOT NULL
               AND a.herdr_socket = ?2
             ORDER BY a.id",
        )?;
        let rows = stmt.query_map(params![board_id, this_server()], |row| {
            Ok(UnusedTab {
                id: row.get(0)?,
                item_id: row.get(1)?,
                workspace_id: row.get(2)?,
                tab_id: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Forget an attempt whose tab was closed, or was already gone.
    pub fn forget_report_attempt(&self, id: i64) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM report_attempt WHERE id = ?1", [id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    use crate::domain::{Outcome, REPORT};
    use crate::store::sqlite::test_support::*;

    #[test]
    fn only_one_process_takes_in_a_report_that_still_waits() {
        let mut store = store();
        let board = board(&mut store);
        let dispatch = dispatched_to_mini(&mut store, &board);
        let item = store.get_item(board.id, &dispatch.key).unwrap().unwrap();
        let message = |id: &str| Incoming {
            id: id.to_string(),
            board: dispatch.board.clone(),
            from: "m_mini".to_string(),
            kind: REPORT.to_string(),
            payload: json!({ "key": dispatch.key }),
            ..Incoming::default()
        };
        store
            .take_in_messages(&[message("1"), message("2")])
            .expect("arrive");

        let begin = |store: &mut Store, message| {
            let begun = store.begin_report_attempt(item.id, message);
            begun.expect("begin")
        };
        assert_eq!(begin(&mut store, "3"), None, "there is no such message");
        let first = begin(&mut store, "1").expect("the first");
        assert_eq!(begin(&mut store, "1"), None);
        assert_eq!(begin(&mut store, "2"), None, "one after the other");
        let open = store.report_attempt(item.id).expect("query").expect("open");
        assert_eq!((open.id, open.message.as_str()), (first, "1"));

        // It has failed, and its tab is still there when the next one begins.
        store
            .set_report_attempt_tab(first, "w8", Some("w8:t1"))
            .expect("tab");
        assert_eq!(store.unused_report_tabs(board.id).expect("tabs"), []);
        store.end_report_attempt(first).expect("end");
        let tab = UnusedTab {
            id: first,
            item_id: item.id,
            workspace_id: Some("w8".to_string()),
            tab_id: "w8:t1".to_string(),
        };
        let second = begin(&mut store, "1").expect("again");
        assert_eq!(store.unused_report_tabs(board.id).expect("tabs"), [tab]);
        store.forget_report_attempt(first).expect("forget");
        assert_eq!(store.unused_report_tabs(board.id).expect("tabs"), []);

        // Without a tab, nothing is left to do once it has ended.
        store
            .handle_message("1", |_| Ok(Outcome::Done))
            .expect("done");
        store.end_report_attempt(second).expect("end");
        assert_eq!(store.report_attempt(item.id).expect("query"), None);
        assert_eq!(begin(&mut store, "1"), None, "it is done");
        assert!(begin(&mut store, "2").is_some());
    }
}
