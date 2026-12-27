//! Boards: creation, lookup, renaming, archiving and workspace binding.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::error::StoreError;
use super::{Store, now_rfc3339};
use crate::domain::Board;

pub(super) fn map_board(row: &Row<'_>) -> rusqlite::Result<Board> {
    Ok(Board {
        id: row.get("id")?,
        slug: row.get("slug")?,
        name: row.get("name")?,
        repo_root: row.get("repo_root")?,
        workspace_id: row.get("workspace_id")?,
        created_at: row.get("created_at")?,
        archived_at: row.get("archived_at")?,
    })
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
        let now = now_rfc3339();
        let repo_root = repo_root.map(|path| path.to_string_lossy().to_string());
        // In one transaction: two commands may do this at the same time, for one
        // repository or for two with the same name.
        let tx = self.write_tx()?;
        let existing = tx
            .query_row(
                "SELECT id, slug, name, repo_root, workspace_id, created_at, archived_at
                 FROM board WHERE repo_root = ?1 OR (?1 IS NULL AND slug = ?2)
                 ORDER BY id LIMIT 1",
                params![repo_root, slug],
                map_board,
            )
            .optional()?;
        if let Some(board) = existing {
            return Ok(board);
        }

        let slug = free_slug(&tx, slug)?;
        tx.execute(
            "INSERT INTO board (slug, name, repo_root, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![slug, name, repo_root, now],
        )?;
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
                "SELECT id, slug, name, repo_root, workspace_id, created_at, archived_at
                 FROM board WHERE slug = ?1",
                [slug],
                map_board,
            )
            .optional()?)
    }

    pub fn board_by_id(&self, id: i64) -> Result<Option<Board>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, slug, name, repo_root, workspace_id, created_at, archived_at
                 FROM board WHERE id = ?1",
                [id],
                map_board,
            )
            .optional()?)
    }

    /// Bind (or clear) the shared workspace used by this board.
    pub fn set_board_workspace(
        &mut self,
        board_id: i64,
        workspace_id: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE board SET workspace_id = ?1 WHERE id = ?2",
            params![workspace_id, board_id],
        )?;
        Ok(())
    }

    /// Atomically claim the board's shared workspace slot. Returns false when
    /// another process won the race, so the caller can close its extra
    /// workspace and reuse the winner's.
    pub fn claim_board_workspace(
        &mut self,
        board_id: i64,
        workspace_id: &str,
    ) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE board SET workspace_id = ?1 WHERE id = ?2 AND workspace_id IS NULL",
            params![workspace_id, board_id],
        )?;
        Ok(changed == 1)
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

    /// Hide a board from repository auto-resolution. Its data is untouched.
    pub fn archive_board(&mut self, board_id: i64) -> Result<Board, StoreError> {
        let board = self
            .board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(board_id.to_string()))?;
        if board.archived_at.is_some() {
            return Ok(board);
        }
        let now = now_rfc3339();
        self.conn.execute(
            "UPDATE board SET archived_at = ?1 WHERE id = ?2",
            params![now, board_id],
        )?;
        self.board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(board_id.to_string()))
    }

    pub fn unarchive_board(&mut self, board_id: i64) -> Result<Board, StoreError> {
        let board = self
            .board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(board_id.to_string()))?;
        if board.archived_at.is_none() {
            return Ok(board);
        }
        self.conn.execute(
            "UPDATE board SET archived_at = NULL WHERE id = ?1",
            params![board_id],
        )?;
        self.board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(board_id.to_string()))
    }

    pub fn list_boards(&self) -> Result<Vec<Board>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, slug, name, repo_root, workspace_id, created_at, archived_at
             FROM board ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], map_board)?;
        let mut boards = Vec::new();
        for row in rows {
            boards.push(row?);
        }
        Ok(boards)
    }
}

#[cfg(test)]
mod tests {
    use crate::store::sqlite::error::StoreError;
    use crate::store::sqlite::test_support::*;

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
