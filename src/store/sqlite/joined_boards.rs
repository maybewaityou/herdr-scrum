//! Which boards of other Machines this computer has joined.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::Store;
use super::boards::new_board;
use super::delete_board::delete_rows;
use super::error::StoreError;
use super::items::count_own_items;
use super::messages::forget_messages;
use super::received::start_nothing;
use crate::domain::{JoinedBoard, is_valid_board_slug};

/// A Shared Board that is to be joined, as the Hub lists it. Its `slug` must be one that this
/// program makes, see [`is_valid_board_slug`].
#[derive(Debug, Clone, Copy)]
pub struct NewJoin<'a> {
    pub hub_id: &'a str,
    pub slug: &'a str,
    pub name: &'a str,
    pub main_machine_id: &'a str,
    pub main_machine: &'a str,
}

pub(super) fn map_joined_board(row: &Row<'_>) -> rusqlite::Result<JoinedBoard> {
    Ok(JoinedBoard {
        board_id: row.get("board_id")?,
        hub_id: row.get("hub_board_id")?,
        slug: row.get("slug")?,
        main_machine_id: row.get("main_machine_id")?,
        main_machine: row.get("main_machine")?,
    })
}

/// Refuse what would leave the joined board without its place.
pub(super) fn guard_not_joined(conn: &Connection, board_id: i64) -> Result<(), StoreError> {
    let slug: Option<String> = conn
        .prepare_cached(
            "SELECT b.slug FROM joined_board j JOIN board b ON b.id = j.board_id
             WHERE j.board_id = ?1",
        )?
        .query_row([board_id], |row| row.get(0))
        .optional()?;
    slug.map_or(Ok(()), |slug| Err(StoreError::BoardJoined(slug)))
}

/// Refuse to bring back a board in whose repository another one shows a joined board.
/// The repository would have two then.
pub(super) fn guard_repo_not_joined(conn: &Connection, board_id: i64) -> Result<(), StoreError> {
    let joined: Option<i64> = conn
        .prepare_cached(
            "SELECT j.board_id FROM joined_board j
             JOIN board b ON b.id = j.board_id
             JOIN board other ON other.repo_root = b.repo_root
             WHERE other.id = ?1 AND other.id <> b.id",
        )?
        .query_row([board_id], |row| row.get(0))
        .optional()?;
    joined.map_or(Ok(()), |board_id| guard_not_joined(conn, board_id))
}

/// Leave the board that is joined in place of `board_id`. The own board goes with it if it
/// was made for that and still has nothing in it.
fn leave(conn: &Connection, board_id: i64) -> Result<bool, StoreError> {
    let delete = "DELETE FROM joined_board WHERE board_id = ?1 RETURNING is_new";
    let is_new: Option<bool> = conn
        .query_row(delete, [board_id], |row| row.get(0))
        .optional()?;
    if is_new.is_some() {
        start_nothing(conn, board_id)?;
    }
    let is_empty: bool = conn.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM item WHERE board_id = ?1)
            AND NOT EXISTS (SELECT 1 FROM sprint WHERE board_id = ?1)
            AND NOT EXISTS (SELECT 1 FROM product_goal WHERE board_id = ?1)",
        [board_id],
        |row| row.get(0),
    )?;
    if is_new == Some(true) && is_empty {
        delete_rows(conn, board_id)?;
    }
    Ok(is_new.is_some())
}

/// What the Hub calls the board that is joined in place of `board_id`.
fn hub_id(conn: &Connection, board_id: i64) -> Result<Option<String>, StoreError> {
    let mut stmt =
        conn.prepare_cached("SELECT hub_board_id FROM joined_board WHERE board_id = ?1")?;
    Ok(stmt.query_row([board_id], |row| row.get(0)).optional()?)
}

pub(super) fn leave_all(conn: &Connection) -> Result<(), StoreError> {
    let boards = conn
        .prepare("SELECT board_id FROM joined_board")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    for board_id in boards {
        leave(conn, board_id)?;
    }
    Ok(())
}

impl Store {
    /// In the order of their slugs.
    pub fn joined_boards(&self) -> Result<Vec<JoinedBoard>, StoreError> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT * FROM joined_board ORDER BY slug, board_id")?;
        let boards = stmt.query_map([], map_joined_board)?;
        Ok(boards.collect::<rusqlite::Result<_>>()?)
    }

    /// The board that is joined in place of the own one, if any.
    pub fn joined_board(&self, board_id: i64) -> Result<Option<JoinedBoard>, StoreError> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT * FROM joined_board WHERE board_id = ?1")?;
        Ok(stmt.query_row([board_id], map_joined_board).optional()?)
    }

    /// Record that a board is joined in place of `own`, the board of the repository at `repo`,
    /// or of a new one if the repository has none. Refused if that has items already, or if
    /// the board is joined in another repository.
    pub fn join_board(
        &mut self,
        own: Option<i64>,
        repo: &Path,
        joins: NewJoin<'_>,
    ) -> Result<JoinedBoard, StoreError> {
        if !is_valid_board_slug(joins.slug) {
            return Err(StoreError::InvalidBoardSlug(joins.slug.to_string()));
        }
        let tx = self.write_tx()?;
        let elsewhere: Option<String> = tx
            .query_row(
                "SELECT COALESCE(b.repo_root, b.slug)
                 FROM joined_board j JOIN board b ON b.id = j.board_id
                 WHERE j.hub_board_id = ?1 AND j.board_id IS NOT ?2",
                params![joins.hub_id, own],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(repo) = elsewhere {
            return Err(StoreError::JoinedElsewhere { repo });
        }
        let board_id = match own {
            Some(board_id) => {
                let board: String = tx
                    .query_row("SELECT slug FROM board WHERE id = ?1", [board_id], |row| {
                        row.get(0)
                    })
                    .optional()?
                    .ok_or_else(|| StoreError::BoardNotFound(board_id.to_string()))?;
                let is_joined = tx
                    .prepare("SELECT 1 FROM joined_board WHERE board_id = ?1")?
                    .exists([board_id])?;
                let items = count_own_items(&tx, board_id)?;
                if items > 0 && !is_joined {
                    return Err(StoreError::BoardHasItems { board, items });
                }
                board_id
            }
            None => new_board(&tx, joins.slug, joins.name, Some(&repo.to_string_lossy()))?.0,
        };
        // Its Main Machine has shared the board again, and the Hub calls it by another id now.
        let before = hub_id(&tx, board_id)?;
        if let Some(before) = before.filter(|before| before != joins.hub_id) {
            forget_messages(&tx, Some(&before))?;
        }
        tx.execute(
            "INSERT INTO joined_board
               (board_id, hub_board_id, slug, main_machine_id, main_machine, is_new)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (board_id) DO UPDATE SET
               hub_board_id = ?2, slug = ?3, main_machine_id = ?4, main_machine = ?5",
            params![
                board_id,
                joins.hub_id,
                joins.slug,
                joins.main_machine_id,
                joins.main_machine,
                own.is_none(),
            ],
        )?;
        tx.commit()?;
        Ok(JoinedBoard {
            board_id,
            hub_id: joins.hub_id.to_string(),
            slug: joins.slug.to_string(),
            main_machine_id: joins.main_machine_id.to_string(),
            main_machine: joins.main_machine.to_string(),
        })
    }

    /// Record that no board is joined any more in place of the own board `board_id`, which
    /// goes as well if it was made for that and is empty, and forget what was to be sent for
    /// it. `false` if none was.
    pub fn leave_board(&mut self, board_id: i64) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        if let Some(hub_id) = hub_id(&tx, board_id)? {
            forget_messages(&tx, Some(&hub_id))?;
        }
        let was_joined = leave(&tx, board_id)?;
        tx.commit()?;
        Ok(was_joined)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{HubLink, NewMessage};
    use crate::store::migrations;
    use crate::store::sqlite::delete_board::tests::{board_with_everything, contents};
    use crate::store::sqlite::test_support::*;

    const SHOP: NewJoin<'static> = NewJoin {
        hub_id: "b_1",
        slug: "shop",
        name: "Shop",
        main_machine_id: "m_mac",
        main_machine: "mac",
    };

    fn repo() -> &'static Path {
        Path::new("/code/shop")
    }

    #[test]
    fn a_board_that_was_made_to_join_goes_when_it_is_left() {
        let mut store = store();
        store
            .get_or_create_board("shop", "Another shop", None)
            .expect("board");
        let before = contents(&store);

        let joined = store.join_board(None, repo(), SHOP).expect("join");
        let expected = JoinedBoard {
            board_id: joined.board_id,
            hub_id: "b_1".to_string(),
            slug: "shop".to_string(),
            main_machine_id: "m_mac".to_string(),
            main_machine: "mac".to_string(),
        };
        assert_eq!(joined, expected);
        assert_eq!(
            store.joined_boards().expect("list"),
            std::slice::from_ref(&expected)
        );
        let own = store.board_by_id(joined.board_id).expect("look up");
        let own = own.expect("a board of its own");
        assert_eq!(
            (&*own.slug, own.repo_root.as_deref()),
            ("shop-2", Some("/code/shop"))
        );

        let tell = |store: &mut Store, board: &str| {
            let message = NewMessage {
                board,
                to: SHOP.main_machine_id,
                kind: "has",
                payload: serde_json::json!({}),
                file: None,
            };
            store.send_message(&message).expect("send");
            store.outgoing_messages().expect("list").len()
        };
        assert_eq!(tell(&mut store, "b_1"), 1);

        // Once more, after it was shared anew.
        let again = NewJoin {
            hub_id: "b_2",
            ..SHOP
        };
        let joined = store.join_board(Some(joined.board_id), repo(), again);
        let joined = joined.expect("join");
        let found = store.joined_board(joined.board_id).expect("look up");
        assert_eq!(found.map(|board| board.hub_id).as_deref(), Some("b_2"));
        assert_eq!(tell(&mut store, "b_2"), 1, "nobody wants the other one");

        assert!(store.leave_board(joined.board_id).expect("leave"));
        assert_eq!(contents(&store), before);
        assert!(!store.leave_board(joined.board_id).expect("leave"));
    }

    #[test]
    fn a_board_that_was_there_before_or_is_in_use_since_stays() {
        let mut store = store();
        let own = store.get_or_create_board("shop", "Shop", Some(repo()));
        let own = own.expect("board");
        let before = contents(&store);
        store
            .join_board(Some(own.id), repo(), SHOP)
            .expect("join in place of it");
        assert!(store.leave_board(own.id).expect("leave"));
        assert_eq!(contents(&store), before);

        let new = NewJoin {
            slug: "new",
            ..SHOP
        };
        let joined = store.join_board(None, Path::new("/code/new"), new);
        let id = joined.expect("join").board_id;
        // What the Main Machine has sent here to be done.
        store
            .create_item(id, &new_item("work", None), None)
            .expect("item");
        assert!(store.leave_board(id).expect("leave"));
        assert!(store.has_items(id).expect("look up"));
    }

    #[test]
    fn a_board_with_items_or_that_is_joined_elsewhere_is_refused() {
        let mut store = store();
        let busy = board_with_everything(&mut store, "busy");
        store.leave_board(busy.id).expect("leave");
        let archived = store.archive_item(busy.id, "S-2").expect("archive");
        assert!(archived.archived_at.is_some());
        let before = contents(&store);
        let refused = store.join_board(Some(busy.id), repo(), SHOP);
        assert!(
            matches!(&refused, Err(StoreError::BoardHasItems { board, items: 1 }) if board == "busy"),
            "archived ones count, and those from another Machine do not: {refused:?}"
        );
        assert_eq!(contents(&store), before);

        store.join_board(None, repo(), SHOP).expect("join");
        let before = contents(&store);
        let refused = store.join_board(None, Path::new("/code/clone"), SHOP);
        assert!(
            matches!(&refused, Err(StoreError::JoinedElsewhere { repo }) if repo == "/code/shop"),
            "{refused:?}"
        );
        assert_eq!(contents(&store), before);
    }

    #[test]
    fn a_joined_board_must_have_a_slug_that_this_program_makes() {
        let mut store = store();
        let before = contents(&store);
        for slug in ["Bad_Slug", "bad slug", "bad--slug", "-bad", ""] {
            let joins = NewJoin { slug, ..SHOP };
            let refused = store.join_board(None, repo(), joins);
            assert!(
                matches!(&refused, Err(StoreError::InvalidBoardSlug(value)) if value == slug),
                "{slug}: {refused:?}"
            );
            assert_eq!(contents(&store), before, "{slug}");
        }
    }

    /// The repository would show another board, or none, and the hub would not know.
    #[test]
    fn the_board_in_whose_place_another_is_shown_stays_in_its_place() {
        let mut store = store();
        let old = store.get_or_create_board("old", "Old", Some(repo()));
        let old = old.expect("board");
        store.archive_board(old.id).expect("archive");
        let joined = store.join_board(None, repo(), SHOP).expect("join").board_id;
        let own = store.board_by_id(joined).expect("look up").expect("board");
        for refused in [
            store.archive_board(joined).map(|_| ()),
            store.unarchive_board(old.id).map(|_| ()),
            store.guard_board_unused(&own),
        ] {
            let is_joined =
                matches!(&refused, Err(StoreError::BoardJoined(slug)) if slug == "shop");
            assert!(is_joined, "{refused:?}");
        }
        store.leave_board(joined).expect("leave");
        store.unarchive_board(old.id).expect("unarchive");
    }

    #[test]
    fn a_connection_that_ends_takes_the_joined_boards_along() {
        let mut store = store();
        let before = contents(&store);
        connect_to_sample_hub(&mut store);
        store.join_board(None, repo(), SHOP).expect("join");
        store.forget_hub().expect("forget");
        assert_eq!(contents(&store), before);
    }

    #[test]
    fn a_copy_can_only_be_read_and_has_the_machines_that_it_is_told() {
        let mut store = store();
        let board = board_with_everything(&mut store, "demo");
        let copy = store.copy_of_board(board.id).expect("copy");
        let mut copy = Store::open_copy(&copy.database).expect("open");
        let link = HubLink::sample("2026-12-28T12:00:00Z".parse().expect("a time"));
        copy.show_machines(&link).expect("tell it");
        copy.show_machines(&link).expect("tell it again");
        assert_eq!(copy.hub().expect("hub"), Some(link));
        let found = copy.board_by_slug("demo").expect("look up").expect("board");
        assert_eq!(found.workspace_id, None);

        let before = contents(&copy);
        copy.rename_board(board.id, "New").expect_err("read only");
        copy.create_item(board.id, &new_item("more", None), None)
            .expect_err("read only");
        assert_eq!(contents(&copy), before);
    }

    #[test]
    fn a_copy_from_an_older_version_is_upgraded_and_one_from_a_newer_is_refused() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("v1.db");
        v1_database(&path);
        let old = std::fs::read(&path).expect("read");
        let copy = Store::open_copy(&old).expect("open");
        let board = copy.list_boards().expect("list").remove(0);
        assert!(copy.has_items(board.id).expect("look up"));
        assert_eq!(copy.joined_boards().expect("a new table"), []);
        assert_eq!(std::fs::read(&path).expect("read"), old);

        let mut store = store();
        let board = super::super::test_support::board(&mut store);
        let newer = migrations::SCHEMA_VERSION + 1;
        store
            .conn
            .pragma_update(None, "user_version", newer)
            .expect("a newer version");
        let copy = store.copy_of_board(board.id).expect("copy");
        let refused = Store::open_copy(&copy.database).map(|_| ());
        assert!(matches!(refused, Err(StoreError::NewerCopy(version)) if version == newer));
        for damaged in [&b""[..], b"not a database", &copy.database[..5000]] {
            assert!(Store::open_copy(damaged).is_err());
        }
    }

    #[test]
    fn migration_v40_gives_a_database_that_was_in_use_its_joined_boards() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let store = Store::open(&path).expect("open");
        store
            .conn
            .execute_batch(
                "DROP TABLE joined_board; ALTER TABLE shared_board DROP COLUMN next_copy_at;
                 PRAGMA user_version = 37;",
            )
            .expect("downgrade");
        drop(store);

        let mut store = Store::open(&path).expect("open again");
        store.join_board(None, repo(), SHOP).expect("join");
        assert_eq!(store.joined_boards().expect("list").len(), 1);
    }
}
