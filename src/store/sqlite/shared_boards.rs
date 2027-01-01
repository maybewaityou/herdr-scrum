//! Which boards this computer shares, and how it goes with the copies of them.

use std::time::Duration;

use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::error::StoreError;
use super::machine_choice::stay_here;
use super::messages::forget_messages;
use super::shown_agents::forget_seen_agents;
use super::{Store, parse_rfc3339};
use crate::domain::{Failure, SharedBoard};

const SHARED_BOARDS: &str =
    "SELECT s.*, b.slug FROM shared_board s JOIN board b ON b.id = s.board_id";

fn map_shared_board(row: &Row<'_>) -> rusqlite::Result<SharedBoard> {
    let time = |column: &str| -> rusqlite::Result<Option<Timestamp>> {
        let text: Option<String> = row.get(column)?;
        Ok(text.as_deref().and_then(parse_rfc3339))
    };
    let problem: Option<String> = row.get("problem")?;
    let times = time("failed_at")?.zip(time("retry_at")?);
    Ok(SharedBoard {
        board_id: row.get("board_id")?,
        slug: row.get("slug")?,
        hub_id: row.get("hub_board_id")?,
        copied_at: time("copied_at")?,
        copied_sha256: row.get("copied_sha256")?,
        next_copy_at: time("next_copy_at")?,
        problem: problem
            .zip(times)
            .map(|(text, (at, retry_at))| Failure { text, at, retry_at }),
    })
}

pub(super) fn shared_board(
    conn: &Connection,
    board_id: i64,
) -> Result<Option<SharedBoard>, StoreError> {
    let mut stmt = conn.prepare_cached(&format!("{SHARED_BOARDS} WHERE s.board_id = ?1"))?;
    Ok(stmt.query_row([board_id], map_shared_board).optional()?)
}

impl Store {
    /// Those of which this computer is the Main Machine, in the order of their slugs.
    pub fn shared_boards(&self) -> Result<Vec<SharedBoard>, StoreError> {
        let mut stmt = self
            .conn
            .prepare_cached(&format!("{SHARED_BOARDS} ORDER BY b.slug"))?;
        let boards = stmt.query_map([], map_shared_board)?;
        Ok(boards.collect::<rusqlite::Result<_>>()?)
    }

    /// `None` if the board is not shared.
    pub fn shared_board(&self, board_id: i64) -> Result<Option<SharedBoard>, StoreError> {
        shared_board(&self.conn, board_id)
    }

    /// Record that the board is shared, as `hub_id`. What is known about its copies stays
    /// if the Hub knew the board by that id before; otherwise nothing that was to be sent for
    /// it can arrive any more.
    pub fn share_board(&mut self, board_id: i64, hub_id: &str) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        match shared_board(&tx, board_id)? {
            Some(before) if before.hub_id != hub_id => {
                forget_messages(&tx, Some(&before.hub_id))?;
            }
            Some(_) => {}
            // Nobody has looked after them since it was shared last.
            None => forget_seen_agents(&tx, board_id)?,
        }
        tx.execute(
            "INSERT INTO shared_board (board_id, hub_board_id) VALUES (?1, ?2)
             ON CONFLICT (board_id) DO UPDATE SET
               copied_at = CASE WHEN hub_board_id = ?2 THEN copied_at END,
               copied_sha256 = CASE WHEN hub_board_id = ?2 THEN copied_sha256 END,
               next_copy_at = CASE WHEN hub_board_id = ?2 THEN next_copy_at END,
               machine_ids = CASE WHEN hub_board_id = ?2 THEN machine_ids END,
               hub_board_id = ?2, problem = NULL, failed_at = NULL, retry_at = NULL",
            params![board_id, hub_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Record that the board is not shared any more, and forget what was to be sent for it.
    /// `false` if it was not.
    pub fn unshare_board(&mut self, board_id: i64) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let Some(shared) = shared_board(&tx, board_id)? else {
            return Ok(false);
        };
        tx.execute("DELETE FROM shared_board WHERE board_id = ?1", [board_id])?;
        forget_messages(&tx, Some(&shared.hub_id))?;
        stay_here(&tx, Some(board_id))?;
        tx.commit()?;
        Ok(true)
    }

    /// Record that the Hub has a copy of the board from `at`, with this in it, and that the next
    /// one waits for `pause` after that. It does nothing if the board was unshared meanwhile.
    pub fn record_copy(
        &mut self,
        board: &SharedBoard,
        at: Timestamp,
        sha256: &str,
        pause: Duration,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE shared_board
             SET copied_at = ?3, copied_sha256 = ?4, next_copy_at = ?5,
                 problem = NULL, failed_at = NULL, retry_at = NULL
             WHERE board_id = ?1 AND hub_board_id = ?2",
            params![
                board.board_id,
                board.hub_id,
                at.to_string(),
                sha256,
                (at + pause).to_string()
            ],
        )?;
        Ok(())
    }

    /// Record why the Hub has no newer copy of the board, or that this does not matter now.
    pub fn record_copy_problem(
        &mut self,
        board: &SharedBoard,
        problem: Option<&Failure>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE shared_board SET problem = ?3, failed_at = ?4, retry_at = ?5
             WHERE board_id = ?1 AND hub_board_id = ?2",
            params![
                board.board_id,
                board.hub_id,
                problem.map(|problem| &problem.text),
                problem.map(|problem| problem.at.to_string()),
                problem.map(|problem| problem.retry_at.to_string()),
            ],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::store::migrations;
    use crate::store::sqlite::test_support::*;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(1_800_000_000 + second).expect("a time")
    }

    #[test]
    fn a_shared_board_keeps_what_is_known_of_its_copies() {
        let mut store = store();
        let board = board(&mut store);
        let shared = |store: &Store| store.shared_board(board.id).expect("look up");
        assert_eq!(shared(&store), None);
        assert!(!store.unshare_board(board.id).expect("unshare"));

        store.share_board(board.id, "b_1").expect("share");
        let new = SharedBoard {
            board_id: board.id,
            slug: "demo".to_string(),
            hub_id: "b_1".to_string(),
            ..SharedBoard::default()
        };
        assert_eq!(shared(&store), Some(new.clone()));
        assert_eq!(
            store.shared_boards().expect("list"),
            std::slice::from_ref(&new)
        );

        let pause = Duration::from_secs(8);
        store
            .record_copy(&new, at(1), "abc", pause)
            .expect("record");
        let copied = shared(&store).expect("shared");
        assert_eq!(copied.copied_at, Some(at(1)));
        assert_eq!(copied.copied_sha256.as_deref(), Some("abc"));
        assert_eq!(copied.next_copy_at, Some(at(9)));
        let problem = copied.failed(
            at(5),
            "no answer".to_string(),
            crate::domain::FailureKind::Temporary,
        );
        store
            .record_copy_problem(&copied, Some(&problem))
            .expect("record");
        let failed = shared(&store).expect("shared");
        assert_eq!(failed.problem, Some(problem));
        assert_eq!(failed.copied_at, Some(at(1)));
        store.record_copy_problem(&failed, None).expect("record");
        assert_eq!(shared(&store), Some(copied.clone()));

        store.share_board(board.id, "b_1").expect("once more");
        assert_eq!(shared(&store), Some(copied));
        // The Hub has none of the board that it now has in its place.
        store.share_board(board.id, "b_2").expect("again");
        store
            .record_copy(&new, at(9), "late", pause)
            .expect("too late");
        let again = shared(&store).expect("shared");
        assert_eq!((&*again.hub_id, again.copied_at), ("b_2", None));

        assert!(store.unshare_board(board.id).expect("unshare"));
        assert_eq!(shared(&store), None);
    }

    /// Without the token, nothing can be sent for it any more.
    #[test]
    fn a_connection_that_ends_takes_the_shared_boards_along() {
        let mut store = store();
        let board = board(&mut store);
        connect_to_sample_hub(&mut store);
        store.share_board(board.id, "b_1").expect("share");
        // A new code for the same Hub.
        connect_to_sample_hub(&mut store);
        assert_eq!(store.shared_boards().expect("list").len(), 1);
        store.forget_hub().expect("forget");
        assert_eq!(store.shared_boards().expect("list"), []);
    }

    #[test]
    fn migration_v37_gives_a_database_that_was_in_use_its_shared_boards() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("open");
        let board = board(&mut store);
        store
            .conn
            .execute_batch("DROP TABLE shared_board; PRAGMA user_version = 36;")
            .expect("downgrade");
        drop(store);

        let mut store = Store::open(&path).expect("open again");
        store.share_board(board.id, "b_1").expect("share");
        assert_eq!(store.shared_boards().expect("list").len(), 1);
        let version = migrations::schema_version(&store.conn).expect("the version");
        assert!(
            version > 36,
            "it would be upgraded again each time, and without a backup"
        );
    }
}
