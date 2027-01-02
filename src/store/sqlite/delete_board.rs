//! Deleting a board with all that belongs to it alone.

use rusqlite::Connection;

use super::Store;
use super::boards::is_there;
use super::error::StoreError;
use super::joined_boards::guard_not_joined;
use super::shared_boards::shared_board;
use crate::domain::Board;

const ON_THE_BOARD: &str = "board_id = ?1";
const ON_AN_ITEM: &str = "item_id IN (SELECT id FROM item WHERE board_id = ?1)";
const OF_AN_ITEM_OR_ROUND: &str = "item_id IN (SELECT id FROM item WHERE board_id = ?1)
     OR review_id IN (SELECT r.id FROM item_review r
     JOIN item i ON i.id = r.item_id WHERE i.board_id = ?1)
     OR finalize_id IN (SELECT f.id FROM item_finalize f
     JOIN item i ON i.id = f.item_id WHERE i.board_id = ?1)";
const ABOUT_A_RECEIVED_ONE: &str = "dispatch IN (SELECT r.id FROM received_dispatch r
     JOIN item i ON i.id = r.item_id WHERE i.board_id = ?1)";

/// Every table with rows of a board, and which of them are those of the board `?1`.
/// A row comes before the one that it refers to.
pub(super) const ROWS_OF_A_BOARD: &[(&str, &str)] = &[
    ("auto_review", ON_AN_ITEM),
    ("finalizer_test", OF_AN_ITEM_OR_ROUND),
    ("item_review", ON_AN_ITEM),
    ("merge_ahead", ON_AN_ITEM),
    ("item_finalize", ON_AN_ITEM),
    ("item_check", ON_AN_ITEM),
    ("hand_over", ON_AN_ITEM),
    ("queued_start", ON_AN_ITEM),
    ("dispatch", ON_AN_ITEM),
    ("saved_progress", ON_AN_ITEM),
    ("sent_progress", ABOUT_A_RECEIVED_ONE),
    ("progress_message", ABOUT_A_RECEIVED_ONE),
    // One that has no item here yet belongs to no board of this computer.
    ("received_dispatch", ON_AN_ITEM),
    ("report_attempt", ON_AN_ITEM),
    ("received_prompt", ON_AN_ITEM),
    ("item_event", ON_AN_ITEM),
    ("follow_up", ON_AN_ITEM),
    ("item_steps", ON_AN_ITEM),
    ("seen_agent", ON_AN_ITEM),
    ("shown_agent", ON_AN_ITEM),
    ("shown_acceptance", ON_AN_ITEM),
    (
        "item_dependency",
        "blocked_id IN (SELECT id FROM item WHERE board_id = ?1)",
    ),
    ("item", ON_THE_BOARD),
    (
        "sprint_snapshot",
        "sprint_id IN (SELECT id FROM sprint WHERE board_id = ?1)",
    ),
    ("sprint", ON_THE_BOARD),
    ("product_goal", ON_THE_BOARD),
    ("facilitator_mark", ON_THE_BOARD),
    ("board_workspace", ON_THE_BOARD),
    ("shared_board", ON_THE_BOARD),
    ("joined_board", ON_THE_BOARD),
    ("board", "id = ?1"),
];

/// Refuse to delete a board while somebody works on its items, while other Machines see it or
/// it shows the board of one, or if it is gone.
fn guard_unused(conn: &Connection, board: &Board) -> Result<(), StoreError> {
    if !is_there(conn, board)? {
        return Err(StoreError::BoardNotFound(board.slug.clone()));
    }
    // Nobody could tell the Hub any more to delete what it has of the board.
    if shared_board(conn, board.id)?.is_some() {
        return Err(StoreError::BoardShared(board.slug.clone()));
    }
    guard_not_joined(conn, board.id)?;
    // A step of Automatic Review is named only if no round says more about it.
    let mut stmt = conn.prepare(
        "WITH open_round (item_id, what) AS (
           SELECT item_id, 'being reviewed by ' || reviewer_agent
           FROM item_review WHERE state = 'pending'
           UNION ALL
           SELECT item_id, 'its DoD checks are running'
           FROM item_check WHERE state IN ('pending', 'running')
           UNION ALL
           SELECT item_id, 'being merged by ' || agent
           FROM item_finalize WHERE state = 'pending'
           UNION ALL
           SELECT item_id, 'accepted and waits to be merged'
           FROM item_finalize WHERE state = 'queued'
           UNION ALL
           SELECT item_id, 'its agent is being started'
           FROM queued_start WHERE state = 'queued' AND opened_at IS NOT NULL
           UNION ALL
           SELECT item_id, 'dispatched to ' || machine
           FROM dispatch WHERE ended_at IS NULL
           UNION ALL
           SELECT item_id, 'dispatched to this computer'
           FROM received_dispatch
           WHERE superseded_at IS NULL AND step NOT IN ('not_started', 'ended')
         ), in_use (item_id, what) AS (
           SELECT id, 'linked to ' || COALESCE(agent_name, pane_id, tab_id, workspace_id)
           FROM item
           WHERE COALESCE(agent_name, pane_id, tab_id, workspace_id) IS NOT NULL
           UNION ALL
           SELECT item_id, what FROM open_round
           UNION ALL
           SELECT item_id, 'in Automatic Review'
           FROM auto_review
           WHERE superseded_at IS NULL AND step NOT IN ('approved', 'stopped')
             AND item_id NOT IN (SELECT item_id FROM open_round)
         )
         SELECT i.key || ': ' || group_concat(u.what, ', ' ORDER BY u.what)
         FROM in_use u JOIN item i ON i.id = u.item_id
         WHERE i.board_id = ?1
         GROUP BY i.id
         ORDER BY i.id",
    )?;
    let items = stmt
        .query_map([board.id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    if items.is_empty() {
        return Ok(());
    }
    Err(StoreError::BoardInUse {
        board: board.slug.clone(),
        items,
    })
}

impl Store {
    /// Whether [`Self::delete_board`] would refuse to delete the board as it is now.
    pub fn guard_board_unused(&self, board: &Board) -> Result<(), StoreError> {
        guard_unused(&self.conn, board)
    }

    /// Delete a board with all that belongs to it alone, in one transaction. Refused
    /// while an item is linked to an agent, is at another Machine, is here for one, is being
    /// checked, reviewed or merged, or waits to be merged, and while the board is shared.
    ///
    /// Returns `false` and deletes nothing if another process has written anything since
    /// the store was at `version` (see [`Self::data_version`]). What the caller has read
    /// since then, such as a backup, is therefore exactly what is deleted.
    pub fn delete_board(&mut self, board: &Board, version: i64) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let now: i64 = tx.query_row("PRAGMA data_version", [], |row| row.get(0))?;
        if now != version {
            return Ok(false);
        }
        guard_unused(&tx, board)?;
        delete_rows(&tx, board.id)?;
        tx.commit()?;
        Ok(true)
    }
}

/// Delete all that belongs to the board alone, and the board itself.
pub(super) fn delete_rows(conn: &Connection, board_id: i64) -> rusqlite::Result<()> {
    for (table, condition) in ROWS_OF_A_BOARD {
        let delete = format!("DELETE FROM {table} WHERE {condition}");
        conn.execute(&delete, [board_id])?;
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::domain::Status;
    use crate::store::sqlite::test_support::*;
    use crate::store::{FirstStep, NewMerge, NewQueuedStart, NewReport};

    /// The tables whose rows are not those of a board. Deleting one leaves them alone.
    /// The messages are named after the board as the Hub knows it, and go when that is unshared,
    /// which has to come first.
    pub(in super::super) const OF_NO_BOARD: [&str; 18] = [
        "allowed_machine",
        "asked_change",
        "asked_focus",
        "away_machine",
        "herdr_run",
        "hub",
        "incoming_message",
        "machine",
        "machine_alias",
        "machine_color",
        "machine_commits",
        "outgoing_message",
        "received_base",
        "received_change",
        "received_focus",
        "said_away",
        "sent_base",
        "unreachable_session",
    ];

    /// A board with at least one row in every table that has any. The foreign keys show which rows
    /// belong to it, so the ids need not be told from those of other boards.
    pub(in super::super) fn board_with_everything(store: &mut Store, slug: &str) -> Board {
        let board = store
            .get_or_create_board(slug, slug, None)
            .expect("a board");
        let id = board.id;
        store
            .conn
            .execute_batch(&format!(
                "INSERT INTO sprint (board_id, name, starts_on, ends_on, state, created_at)
                   VALUES ({id}, 's1', '', '', 'closed', '');
                 CREATE TEMP TABLE new_sprint AS SELECT last_insert_rowid() AS id;
                 INSERT INTO sprint_snapshot SELECT id, '2026-12-27', 3, 2 FROM new_sprint;
                 INSERT INTO item (board_id, key, kind, title, status, sprint_id,
                                   created_at, updated_at)
                   SELECT {id}, 'S-1', 'story', 'parent', 'done', id, '', '' FROM new_sprint;
                 CREATE TEMP TABLE new_item AS SELECT last_insert_rowid() AS id;
                 INSERT INTO item (board_id, key, kind, title, status, parent_id,
                                   created_at, updated_at, archived_at)
                   SELECT {id}, 'S-2', 'task', 'child', 'backlog', id, '', '', '' FROM new_item;
                 INSERT INTO item_dependency (blocker_id, blocked_id, created_at)
                   SELECT id, last_insert_rowid(), '' FROM new_item;
                 INSERT INTO follow_up (item_id, text, source, created_at, state, filed_id)
                   SELECT id, 'later', 'reviewer', '', 'filed',
                          (SELECT id FROM item WHERE board_id = {id} AND key = 'S-2')
                   FROM new_item;
                 INSERT INTO item_event (item_id, at, kind) SELECT id, '', 'moved' FROM new_item;
                 INSERT INTO item_steps SELECT id, 2, 5 FROM new_item;
                 INSERT INTO finalizer_test (item_id) SELECT id FROM new_item;
                 INSERT INTO seen_agent SELECT id, 1, 'socket', 'working' FROM new_item;
                 INSERT INTO shown_agent SELECT id, 1, 'working', '', 1 FROM new_item;
                 INSERT INTO shown_acceptance SELECT id, 2, '' FROM new_item;
                 INSERT INTO item_check (item_id, requested_at, state)
                   SELECT id, '', 'passed' FROM new_item;
                 INSERT INTO item_finalize (item_id, agent, token, requested_at, state)
                   SELECT id, 'merger', 'secret-merge', '', 'completed' FROM new_item;
                 INSERT INTO finalizer_test (finalize_id) VALUES (last_insert_rowid());
                 INSERT INTO merge_ahead (item_id, finalize_id, after_id, started_from, built_on,
                                          checkout, state, started_at, token)
                   SELECT f.item_id, f.id, f.id, '', '', '', 'void', '', 'secret-ahead'
                   FROM item_finalize f JOIN new_item ON new_item.id = f.item_id;
                 INSERT INTO item_review (item_id, reviewer_agent, token, requested_at, state)
                   SELECT id, 'reviewer', 'secret-review', '', 'approved' FROM new_item;
                 INSERT INTO finalizer_test (review_id)
                   SELECT r.id FROM item_review r JOIN new_item ON new_item.id = r.item_id;
                 INSERT INTO auto_review (item_id, requested_at, step, review_id)
                   SELECT r.item_id, '', 'approved', r.id
                   FROM item_review r JOIN new_item ON new_item.id = r.item_id;
                 INSERT INTO queued_start (item_id, agent_kind, herdr_socket, queued_at, state)
                   SELECT id, 'claude', 'socket', '', 'started' FROM new_item;
                 INSERT INTO dispatch (id, item_id, machine_id, machine, base_branch, base_commit,
                                       dispatched_at, ended_at, outcome)
                   SELECT 'd-{slug}', id, 'm_air', 'air', 'main', '', '', '', 'done'
                   FROM new_item;
                 INSERT INTO hand_over (turn, item_id, dispatch, at, waits_until)
                   SELECT q.id, q.item_id, 'd-{slug}', '', ''
                   FROM queued_start q JOIN new_item ON new_item.id = q.item_id;
                 INSERT INTO received_dispatch (id, hub_board_id, main_machine, key, payload,
                                                item_id, step, stop_reason, received_at)
                   SELECT 'd-{slug}', 'b_of_{slug}', 'm_mac', 'S-1', '{{}}', id, 'ended', 'done', ''
                   FROM new_item;
                 INSERT INTO report_attempt (item_id, message, begun_at, ended_at, tab_id)
                   SELECT id, 'm-{slug}', '', '', 'w9:t2' FROM new_item;
                 INSERT INTO received_prompt (id, dispatch, item_id, text, received_at)
                   SELECT 'p-{slug}', 'd-{slug}', id, 'go on', '' FROM new_item;
                 INSERT INTO saved_progress (item_id, state, dispatch, commit_id, left_out, at, last)
                   SELECT id, 'over', 'd-{slug}', '', 0, '', 0 FROM new_item;
                 INSERT INTO sent_progress (dispatch) VALUES ('d-{slug}');
                 INSERT INTO progress_message (id, dispatch) VALUES ('w-{slug}', 'd-{slug}');
                 INSERT INTO product_goal (board_id, text, created_at) VALUES ({id}, 'win', '');
                 INSERT INTO facilitator_mark VALUES ({id}, 'standup', 'today', '');
                 INSERT INTO board_workspace VALUES ({id}, 'socket', 'w9');
                 INSERT INTO shared_board (board_id, hub_board_id) VALUES ({id}, 'b_{slug}');
                 INSERT INTO joined_board VALUES ({id}, 'j_{slug}', 'there', 'm_mac', 'mac', 0);
                 DROP TABLE new_sprint;
                 DROP TABLE new_item;"
            ))
            .expect("rows in every table");
        board
    }

    /// Every row of every table, as text.
    pub(in super::super) fn contents(store: &Store) -> BTreeMap<String, Vec<String>> {
        let strings = |sql: &str| -> Vec<String> {
            let mut stmt = store.conn.prepare(sql).expect(sql);
            let columns = stmt.column_count();
            let rows = stmt.query_map([], |row| {
                let values = (0..columns).map(|column| match row.get_ref(column)? {
                    rusqlite::types::ValueRef::Text(text) => {
                        Ok(String::from_utf8_lossy(text).into_owned())
                    }
                    value => Ok(format!("{value:?}")),
                });
                Ok(values.collect::<rusqlite::Result<Vec<_>>>()?.join("|"))
            });
            rows.expect(sql).collect::<Result<_, _>>().expect(sql)
        };
        let tables = strings(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        );
        let rows = |table: String| {
            let rows = strings(&format!("SELECT * FROM {table}"));
            (table, rows)
        };
        tables.into_iter().map(rows).collect()
    }

    fn delete(store: &mut Store, board: &Board) -> Result<bool, StoreError> {
        store.unshare_board(board.id)?;
        store.leave_board(board.id)?;
        let version = store.data_version()?;
        store.delete_board(board, version)
    }

    /// A new table fails this test until it is dealt with: see the message.
    #[test]
    fn nothing_of_a_deleted_board_is_left_and_other_boards_stay_as_they_are() {
        let mut store = store();
        connect_to_sample_hub(&mut store);
        board_with_everything(&mut store, "other");
        let before = contents(&store);
        let board = board_with_everything(&mut store, "demo");
        for (table, rows) in contents(&store) {
            assert!(
                rows.len() > before[&table].len() || OF_NO_BOARD.contains(&table.as_str()),
                "`board_with_everything` has no row in the table {table}: add one, and add \
                 the table to `ROWS_OF_A_BOARD`; if it has no rows of a board, add it to \
                 `OF_NO_BOARD` instead"
            );
        }

        assert!(delete(&mut store, &board).expect("delete"));

        assert_eq!(contents(&store), before);
    }

    /// The Hub would go on showing it to the other Machines.
    #[test]
    fn a_shared_board_is_not_deleted() {
        let mut store = store();
        let board = board_with_everything(&mut store, "demo");
        let before = contents(&store);
        let version = store.data_version().expect("version");
        for refused in [
            store.guard_board_unused(&board),
            store.delete_board(&board, version).map(|_| ()),
        ] {
            let is_shared =
                matches!(&refused, Err(StoreError::BoardShared(slug)) if slug == "demo");
            assert!(is_shared, "{refused:?}");
        }
        assert_eq!(contents(&store), before);
        assert!(delete(&mut store, &board).expect("delete"));
    }

    #[test]
    fn a_board_in_use_is_not_deleted_and_the_error_names_the_items() {
        let mut store = store();
        let board = board(&mut store);
        let id = board.id;
        let unlinked = |store: &mut Store| {
            let item = item_in_review(store, id, "work");
            store.unlink_item(id, &item.key).expect("unlink")
        };
        // Whatever becomes of these two, nobody works on them now.
        let done = store.create_item(id, &new_item("done", None), None);
        walk_to_done(&mut store, id, &done.expect("item").key);
        let stopped = unlinked(&mut store);
        store
            .start_auto_review(stopped.id, None, FirstStep::Asking)
            .expect("start");
        store
            .conn
            .execute("UPDATE auto_review SET step = 'stopped'", [])
            .expect("stop");
        store.guard_board_unused(&board).expect("not in use");

        item_in_review(&mut store, id, "linked");
        let reviewed = item_in_review(&mut store, id, "linked and reviewed");
        start_test_review(&mut store, id, &reviewed.key);
        let checked = unlinked(&mut store);
        store.request_check(id, &checked.key, None).expect("check");
        let merged = unlinked(&mut store);
        start_test_finalize(&mut store, id, &merged.key);
        let automatic = unlinked(&mut store);
        store
            .start_auto_review(automatic.id, None, FirstStep::Asking)
            .expect("start");
        // The second one only waits, and nobody has begun with it.
        let queued = [ready_item(&mut store, id), ready_item(&mut store, id)];
        let request = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: Some(1),
        };
        store.queue_starts(id, &queued, request).expect("queue");
        let accepted = unlinked(&mut store);
        let merge = NewMerge {
            board_id: id,
            key: &accepted.key,
            base_ref: Some("main"),
            head_ref: Some("scrum/demo/s-10"),
            worktree_path: Some("/tmp/wt-s-10"),
            source_checkout: Some("/tmp/repo"),
            accepted_commit: None,
            auto_review: None,
            chosen_agent: None,
        };
        let round = store.queue_finalize(merge).expect("accept");
        assert_eq!(round.ahead, Some(1), "S-6 is before it");
        let before = contents(&store);

        let expected = [
            "S-3: linked to scrum-s-1",
            "S-4: being reviewed by review-s-1, linked to scrum-s-1",
            "S-5: its DoD checks are running",
            "S-6: being merged by finalize-s-1",
            "S-7: in Automatic Review",
            "S-8: its agent is being started",
            "S-10: accepted and waits to be merged",
        ];
        for refused in [
            store.guard_board_unused(&board),
            delete(&mut store, &board).map(|_| ()),
        ] {
            let Err(StoreError::BoardInUse { board, items }) = refused else {
                panic!("not refused: {refused:?}");
            };
            assert_eq!(
                (board.as_str(), items),
                ("demo", expected.map(String::from).to_vec())
            );
        }
        assert_eq!(contents(&store), before);

        // It does not matter that other boards are in use.
        let other = board_with_everything(&mut store, "other");
        assert!(delete(&mut store, &other).expect("delete"));
        // Once the work is over, the board can go as well.
        for key in ["S-3", "S-4", "S-5", "S-6", "S-7", "S-10"] {
            store.unlink_item(id, key).expect("unlink");
            store.move_item(id, key, Status::InProgress).expect("move");
        }
        store
            .move_item(id, &queued[0], Status::Backlog)
            .expect("move");
        assert!(delete(&mut store, &board).expect("delete"));
    }

    #[test]
    fn nothing_is_deleted_that_the_caller_has_not_seen() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("open");
        let board = board_with_everything(&mut store, "demo");
        let version = store.data_version().expect("version");
        // What this store writes itself is no surprise.
        store.rename_board(board.id, "renamed").expect("rename");

        let mut other = Store::open(&path).expect("open again");
        let report = NewReport {
            summary: "news",
            follow_ups: &[],
        };
        let late = other.create_item(board.id, &new_item("late", None), None);
        let late = late.expect("item").key;
        for status in [Status::Ready, Status::InProgress] {
            other.move_item(board.id, &late, status).expect("move");
        }
        other
            .report_completion(board.id, &late, report, None)
            .expect("report");
        let before = contents(&store);

        assert!(!store.delete_board(&board, version).expect("refused"));
        assert_eq!(contents(&store), before);
        assert!(delete(&mut store, &board).expect("delete"));
    }

    #[test]
    fn a_new_board_with_the_id_of_a_deleted_one_is_not_deleted_in_its_place() {
        let mut store = store();
        let board = board(&mut store);
        assert!(delete(&mut store, &board).expect("delete"));
        let new = store.get_or_create_board("new", "New", None).expect("new");
        assert_eq!(new.id, board.id);

        let error = delete(&mut store, &board).expect_err("it is gone");

        assert!(matches!(error, StoreError::BoardNotFound(slug) if slug == "demo"));
        assert!(store.has_board(&new).expect("look up"));
    }

    #[test]
    fn a_board_is_told_from_a_newer_one_in_its_place_but_not_by_its_name() {
        let mut store = store();
        let board = board(&mut store);
        store.rename_board(board.id, "Renamed").expect("rename");
        let renamed = store.archive_board(board.id).expect("archive");
        assert!(store.has_board(&board).expect("look up") && renamed.is_same(&board));

        assert!(delete(&mut store, &board).expect("delete"));
        assert!(!store.has_board(&board).expect("look up"));
        // The repository gets a new board at once, with the same id and slug, again and
        // again. Most of them are from the same second.
        let mut gone = vec![board];
        for _ in 0..20 {
            let new = store.get_or_create_board("demo", "Demo", None);
            let new = new.expect("new");
            for old in &gone {
                assert_eq!((new.id, &new.slug), (old.id, &old.slug));
                assert!(!store.has_board(old).expect("look up") && !new.is_same(old));
                assert!(delete(&mut store, old).is_err());
            }
            assert!(store.has_board(&new).expect("look up"));
            assert!(delete(&mut store, &new).expect("delete"));
            gone.push(new);
        }
    }
}
