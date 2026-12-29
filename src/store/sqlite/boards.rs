//! Boards: creation, lookup, renaming, archiving and workspace binding.

use std::path::Path;

use jiff::Timestamp;
use rusqlite::types::Null;
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::agents::this_server;
use super::error::StoreError;
use super::joined_boards::{guard_not_joined, guard_repo_not_joined};
use super::{Store, now_rfc3339};
use crate::domain::Board;

/// The columns of `board` for [`map_board`]. `?2` is the Herdr server that the shared
/// workspace has to be on, for which the caller passes [`this_server`].
pub(super) const BOARD_COLUMNS: &str = "id, slug, name, repo_root, created_at, archived_at, \
     (SELECT w.workspace_id FROM board_workspace w \
      WHERE w.board_id = board.id AND w.herdr_socket IN (?2, '') \
      ORDER BY w.herdr_socket DESC LIMIT 1) AS workspace_here";

pub(super) fn map_board(row: &Row<'_>) -> rusqlite::Result<Board> {
    Ok(Board {
        id: row.get("id")?,
        slug: row.get("slug")?,
        name: row.get("name")?,
        repo_root: row.get("repo_root")?,
        workspace_id: row.get("workspace_here")?,
        created_at: row.get("created_at")?,
        archived_at: row.get("archived_at")?,
    })
}

/// The time for `created_at` of a board that is made in this transaction. It tells the
/// board from a deleted one with the same id and slug, which can be from the same second:
/// the next command in the repository makes a new one. In a microsecond, nobody can make a
/// board, delete it and make another. No other time in the database is compared with it.
pub(super) fn creation_time() -> String {
    Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%S%.6fZ")
        .to_string()
}

/// Whether the board has not been deleted. This finds what [`Board::is_same`] accepts.
pub(super) fn is_there(conn: &Connection, board: &Board) -> rusqlite::Result<bool> {
    conn.prepare("SELECT 1 FROM board WHERE id = ?1 AND slug = ?2 AND created_at = ?3")?
        .exists(params![board.id, board.slug, board.created_at])
}

/// `slug`, or with the lowest number that no board has yet.
fn free_slug(conn: &Connection, slug: &str) -> rusqlite::Result<String> {
    let mut taken = conn.prepare("SELECT 1 FROM board WHERE slug = ?1")?;
    let mut free = slug.to_string();
    let mut number = 2;
    while taken.exists([&free])? {
        free = format!("{slug}-{number}");
        number += 1;
    }
    Ok(free)
}

/// Make a board in this transaction. If another board has `slug`, it gets the first free one
/// of `<slug>-2`, `<slug>-3` and so on. Returns its id and its slug.
pub(super) fn new_board(
    conn: &Connection,
    slug: &str,
    name: &str,
    repo_root: Option<&str>,
) -> rusqlite::Result<(i64, String)> {
    let slug = free_slug(conn, slug)?;
    conn.execute(
        "INSERT INTO board (slug, name, repo_root, created_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![slug, name, repo_root, creation_time()],
    )?;
    Ok((conn.last_insert_rowid(), slug))
}

impl Store {
    /// The board recorded for `repo_root`, or a new one. That gets `slug`, or if
    /// another board has it, the first free one of `<slug>-2`, `<slug>-3` and so on.
    ///
    /// Without a `repo_root`, the slug alone says which board is meant.
    pub fn get_or_create_board(
        &mut self,
        slug: &str,
        name: &str,
        repo_root: Option<&Path>,
    ) -> Result<Board, StoreError> {
        let repo_root = repo_root.map(|path| path.to_string_lossy().to_string());
        // In one transaction: two commands may do this at the same time, for one
        // repository or for two with the same name.
        let tx = self.write_tx()?;
        let existing = tx
            .query_row(
                &format!(
                    "SELECT {BOARD_COLUMNS} FROM board
                     WHERE repo_root = ?1 OR (?1 IS NULL AND slug = ?3)
                     ORDER BY id LIMIT 1"
                ),
                params![repo_root, this_server(), slug],
                map_board,
            )
            .optional()?;
        if let Some(board) = existing {
            return Ok(board);
        }

        let (_, slug) = new_board(&tx, slug, name, repo_root.as_deref())?;
        tx.commit()?;

        self.board_by_slug(&slug)?
            .ok_or(StoreError::BoardNotFound(slug))
    }

    /// The board that [`Self::get_or_create_board`] would make, without making it.
    /// No board has its id, so whatever is looked up for it is empty.
    pub fn unsaved_board(
        &self,
        slug: &str,
        name: &str,
        repo_root: &Path,
    ) -> Result<Board, StoreError> {
        Ok(Board {
            id: 0,
            slug: free_slug(&self.conn, slug)?,
            name: name.to_string(),
            repo_root: Some(repo_root.to_string_lossy().to_string()),
            workspace_id: None,
            created_at: now_rfc3339(),
            archived_at: None,
        })
    }

    /// Record that the board's repository is no longer at `from` but at `to`. `false`
    /// if `from` is not what is recorded.
    pub fn move_board_repo(
        &mut self,
        board_id: i64,
        from: &str,
        to: &str,
    ) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE board SET repo_root = ?1 WHERE id = ?2 AND repo_root = ?3",
            params![to, board_id, from],
        )?;
        Ok(changed == 1)
    }

    pub fn board_by_slug(&self, slug: &str) -> Result<Option<Board>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {BOARD_COLUMNS} FROM board WHERE slug = ?1"),
                params![slug, this_server()],
                map_board,
            )
            .optional()?)
    }

    /// Whether the board still exists, and not only a newer one with its id; see
    /// [`Board::is_same`].
    pub fn has_board(&self, board: &Board) -> Result<bool, StoreError> {
        Ok(is_there(&self.conn, board)?)
    }

    /// The board that an item is on. `None` if there is no such item.
    pub fn board_of_item(&self, item_id: i64) -> Result<Option<Board>, StoreError> {
        let select = "SELECT board_id FROM item WHERE id = ?1";
        let board = self.conn.query_row(select, [item_id], |row| row.get(0));
        match board.optional()? {
            Some(board) => self.board_by_id(board),
            None => Ok(None),
        }
    }

    pub fn board_by_id(&self, id: i64) -> Result<Option<Board>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {BOARD_COLUMNS} FROM board WHERE id = ?1"),
                params![id, this_server()],
                map_board,
            )
            .optional()?)
    }

    /// Bind (or clear) the shared workspace that this board uses in this Herdr
    /// session. Those of other sessions stay as they are.
    pub fn set_board_workspace(
        &mut self,
        board_id: i64,
        workspace_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        tx.execute(
            "DELETE FROM board_workspace WHERE board_id = ?1 AND herdr_socket IN (?2, '')",
            params![board_id, this_server()],
        )?;
        if let Some(workspace_id) = workspace_id {
            tx.execute(
                "INSERT INTO board_workspace (board_id, herdr_socket, workspace_id)
                 VALUES (?1, ?2, ?3)",
                params![board_id, this_server(), workspace_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Atomically claim the board's shared workspace slot in this Herdr session.
    /// Returns false when another process won the race, so the caller can close its
    /// extra workspace and reuse the winner's.
    pub fn claim_board_workspace(
        &mut self,
        board_id: i64,
        workspace_id: &str,
    ) -> Result<bool, StoreError> {
        let claim = params![board_id, this_server(), workspace_id];
        let tx = self.write_tx()?;
        // The one that an older version recorded turns out to be in this session.
        tx.execute(
            "UPDATE OR REPLACE board_workspace SET herdr_socket = ?2
             WHERE board_id = ?1 AND herdr_socket = '' AND workspace_id = ?3",
            claim,
        )?;
        tx.execute(
            "INSERT INTO board_workspace (board_id, herdr_socket, workspace_id)
             SELECT ?1, ?2, ?3 WHERE NOT EXISTS (
               SELECT 1 FROM board_workspace
               WHERE board_id = ?1 AND herdr_socket IN (?2, ''))",
            claim,
        )?;
        let is_claimed = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM board_workspace
                            WHERE board_id = ?1 AND herdr_socket = ?2 AND workspace_id = ?3)",
            claim,
            |row| row.get(0),
        )?;
        tx.commit()?;
        Ok(is_claimed)
    }

    pub fn board_by_slug_or_id(&self, value: &str) -> Result<Option<Board>, StoreError> {
        if let Ok(id) = value.parse::<i64>()
            && let Some(board) = self.board_by_id(id)?
        {
            return Ok(Some(board));
        }
        self.board_by_slug(value)
    }

    /// Changes the board's display name. The slug is intentionally left alone
    /// so `--board` lookups and the config `default_board` keep working.
    pub fn rename_board(&mut self, board_id: i64, name: &str) -> Result<Board, StoreError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(StoreError::EmptyBoardName);
        }

        self.conn.execute(
            "UPDATE board SET name = ?1 WHERE id = ?2",
            params![name, board_id],
        )?;

        self.board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(board_id.to_string()))
    }

    /// Hide a board from repository auto-resolution. Its data is untouched. Refused while it
    /// shows the board of another Machine.
    pub fn archive_board(&mut self, board_id: i64) -> Result<Board, StoreError> {
        let board = self
            .board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(board_id.to_string()))?;
        if board.archived_at.is_some() {
            return Ok(board);
        }
        guard_not_joined(&self.conn, board_id)?;
        let now = now_rfc3339();
        self.conn.execute(
            "UPDATE board SET archived_at = ?1 WHERE id = ?2",
            params![now, board_id],
        )?;
        self.board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(board_id.to_string()))
    }

    /// Refused while its repository shows the board of another Machine.
    pub fn unarchive_board(&mut self, board_id: i64) -> Result<Board, StoreError> {
        let board = self
            .board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(board_id.to_string()))?;
        if board.archived_at.is_none() {
            return Ok(board);
        }
        guard_repo_not_joined(&self.conn, board_id)?;
        self.conn.execute(
            "UPDATE board SET archived_at = NULL WHERE id = ?1",
            params![board_id],
        )?;
        self.board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(board_id.to_string()))
    }

    pub fn list_boards(&self) -> Result<Vec<Board>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {BOARD_COLUMNS} FROM board ORDER BY id ASC"
        ))?;
        let rows = stmt.query_map(params![Null, this_server()], map_board)?;
        let mut boards = Vec::new();
        for row in rows {
            boards.push(row?);
        }
        Ok(boards)
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use crate::store::Store;
    use crate::store::sqlite::error::StoreError;
    use crate::store::sqlite::test_support::*;

    /// Record a shared workspace as another session does, or, with an empty
    /// `socket`, as a version before v30 did.
    fn workspace_in(store: &Store, board_id: i64, socket: &str, workspace: &str) {
        store
            .conn
            .execute(
                "INSERT INTO board_workspace (board_id, herdr_socket, workspace_id)
                 VALUES (?1, ?2, ?3)",
                params![board_id, socket, workspace],
            )
            .expect("record a workspace");
    }

    fn workspace(store: &Store, board_id: i64) -> Option<String> {
        let board = store.board_by_id(board_id).unwrap().expect("board");
        let listed = store.list_boards().unwrap().remove(0);
        let by_slug = store.board_by_slug(&board.slug).unwrap().expect("board");
        assert_eq!(listed.workspace_id, board.workspace_id);
        assert_eq!(by_slug.workspace_id, board.workspace_id);
        board.workspace_id
    }

    #[test]
    fn a_board_has_a_shared_workspace_in_each_session() {
        let mut store = store();
        let board = board(&mut store).id;
        let elsewhere = ELSEWHERE.expect("a session");
        workspace_in(&store, board, elsewhere, "w9");
        assert_eq!(workspace(&store, board), None);

        assert!(store.claim_board_workspace(board, "w2").unwrap());
        assert!(!store.claim_board_workspace(board, "w3").unwrap());
        assert_eq!(workspace(&store, board).as_deref(), Some("w2"));
        store.set_board_workspace(board, Some("w4")).unwrap();
        assert_eq!(workspace(&store, board).as_deref(), Some("w4"));
        store.set_board_workspace(board, None).unwrap();
        assert_eq!(workspace(&store, board), None);

        let query = "SELECT herdr_socket, workspace_id FROM board_workspace";
        let left: (String, String) = store
            .conn
            .query_row(query, [], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("only that of the other session");
        assert_eq!(left, (elsewhere.to_string(), "w9".to_string()));
    }

    #[test]
    fn a_workspace_from_before_v30_belongs_to_the_session_that_finds_it() {
        let mut store = store();
        let board = board(&mut store).id;
        workspace_in(&store, board, "", "w9");
        assert_eq!(workspace(&store, board).as_deref(), Some("w9"));
        // Nobody knows yet that it is gone.
        assert!(!store.claim_board_workspace(board, "w2").unwrap());

        let unclaimed = |store: &Store| -> i64 {
            let query = "SELECT count(*) FROM board_workspace WHERE herdr_socket = ''";
            store.conn.query_row(query, [], |row| row.get(0)).unwrap()
        };
        assert_eq!(unclaimed(&store), 1);
        assert!(store.claim_board_workspace(board, "w9").unwrap());
        assert_eq!(unclaimed(&store), 0, "other sessions have none now");
        assert_eq!(workspace(&store, board).as_deref(), Some("w9"));
    }

    #[test]
    fn archives_and_unarchives_boards() {
        let mut store = store();
        let board = board(&mut store);
        let board_id = board.id;

        let archived = store.archive_board(board_id).expect("archive");
        assert!(archived.archived_at.is_some());
        assert!(
            store
                .list_boards()
                .unwrap()
                .iter()
                .any(|candidate| candidate.id == board_id && candidate.archived_at.is_some())
        );

        let unarchived = store.unarchive_board(board.id).expect("unarchive");
        assert!(unarchived.archived_at.is_none());
    }

    #[test]
    fn renames_boards_without_changing_the_slug() {
        let mut store = store();
        let board = board(&mut store);

        let renamed = store
            .rename_board(board.id, "  我的新项目  ")
            .expect("rename board");
        assert_eq!(renamed.name, "我的新项目");
        assert_eq!(renamed.slug, "demo");

        let found = store
            .board_by_slug("demo")
            .expect("lookup")
            .expect("board exists");
        assert_eq!(found.name, "我的新项目");
    }

    #[test]
    fn rejects_blank_board_names() {
        let mut store = store();
        let board = board(&mut store);

        assert!(matches!(
            store.rename_board(board.id, "   "),
            Err(StoreError::EmptyBoardName)
        ));
    }
}
