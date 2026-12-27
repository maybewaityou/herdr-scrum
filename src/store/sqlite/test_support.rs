//! Fixtures shared by the store tests.

use std::path::Path;

use rusqlite::Connection;

use super::Store;
use super::finalize::NewFinalize;
use super::reviews::NewReview;
use crate::domain::{Board, Item, ItemFinalize, ItemKind, ItemReview, NewItem, Status};

pub(super) fn store() -> Store {
    Store::open_in_memory().expect("in-memory store")
}

/// Create a database that the first version left behind, with one item.
pub(super) fn v1_database(path: &Path) {
    let conn = Connection::open(path).expect("open v1");
    conn.execute_batch(include_str!("../../../tests/fixtures/scrum-v1.sql"))
        .expect("v1 schema");
}

pub(super) fn board(store: &mut Store) -> Board {
    store
        .get_or_create_board("demo", "Demo", None)
        .expect("board")
}

pub(super) fn new_item(title: &str, points: Option<u32>) -> NewItem {
    NewItem {
        kind: ItemKind::Task,
        title: title.to_string(),
        description: None,
        acceptance: None,
        priority: 3,
        points,
        labels: vec!["test".to_string()],
        external_ref: None,
        workspace_id: None,
        pane_id: None,
        tab_id: None,
        agent_name: None,
        due_on: None,
        estimate_minutes: None,
        spent_minutes: None,
        goal_item: false,
    }
}

pub(super) fn walk_to_done(store: &mut Store, board_id: i64, key: &str) {
    for status in [
        Status::Ready,
        Status::InProgress,
        Status::Review,
        Status::Done,
    ] {
        store.move_item(board_id, key, status).expect("move");
    }
}

pub(super) fn item_in_review(store: &mut Store, board_id: i64, title: &str) -> Item {
    let item = store
        .create_item(board_id, &new_item(title, Some(2)), None)
        .expect("item");
    store.move_item(board_id, &item.key, Status::Ready).unwrap();
    store
        .start_item_link(board_id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
        .expect("start link");
    store
        .move_item(board_id, &item.key, Status::Review)
        .expect("review");
    store.get_item(board_id, &item.key).unwrap().unwrap()
}

/// Pretend that the agent of an item was started in another Herdr session.
pub(super) fn run_in_another_session(store: &Store, item_id: i64) {
    let linked = store
        .conn
        .execute(
            "UPDATE item_event
             SET payload_json = json_object('herdr_socket', '/sessions/other/herdr.sock')
             WHERE item_id = ?1 AND kind IN ('started', 'linked')",
            [item_id],
        )
        .expect("move the link");
    assert!(linked > 0, "nobody is linked");
}

pub(super) fn start_test_review(store: &mut Store, board_id: i64, key: &str) -> ItemReview {
    start_test_review_for(store, board_id, key, None)
}

/// The Reviewer that an Automatic Review starts.
pub(super) fn start_test_review_for(
    store: &mut Store,
    board_id: i64,
    key: &str,
    auto_review: Option<i64>,
) -> ItemReview {
    store
        .start_review(NewReview {
            board_id,
            key,
            reviewer_agent: "review-s-1",
            reviewer_pane: Some("w10:p1"),
            reviewer_workspace: Some("w10"),
            reviewer_tab: Some("w10:t1"),
            token: "secret-token",
            base_ref: None,
            head_ref: None,
            commit: None,
            auto_review,
        })
        .expect("start review")
}

pub(super) fn start_test_finalize(store: &mut Store, board_id: i64, key: &str) -> ItemFinalize {
    store
        .start_finalize(NewFinalize {
            board_id,
            key,
            agent: "finalize-s-1",
            pane_id: Some("w20:p1"),
            workspace_id: Some("w20"),
            tab_id: Some("w20:t1"),
            token: "finalize-token",
            base_ref: Some("main"),
            head_ref: Some("scrum/demo/s-1"),
            worktree_path: Some("/tmp/wt-s-1"),
            source_checkout: Some("/tmp/repo"),
            auto_review: None,
        })
        .expect("start finalize")
}
