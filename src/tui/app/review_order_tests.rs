//! The order of the Review column: what is dealt with first is on top.

use crossterm::event::{KeyCode, KeyModifiers};

use super::App;
use super::SpawnKind;
use super::test_support::*;
use super::view::BoardColumn;
use crate::domain::{ItemFinalize, NewItem, Status};
use crate::store::{FirstStep, NewFinalize, NewMerge, NewReview};

/// The column of Review.
const REVIEW: usize = 4;

/// S-1 to S-9 in Review. In the order of the store, by priority and then by number, S-7 is
/// the first and none is where it belongs.
fn board() -> App {
    let mut app = test_app();
    app.config = toml::from_str("[review]\nauto = true\n").expect("config");
    for number in 1..=9 {
        let new = NewItem {
            priority: if number == 7 { 1 } else { 3 },
            ..sample_new_item(&format!("item {number}"))
        };
        let board = app.board.id;
        let key = app.store.create_item(board, &new, None).expect("item").key;
        let pane = format!("w{number}:p1");
        app.store
            .move_item(board, &key, Status::Ready)
            .expect("ready");
        app.store
            .start_item_link(board, &key, &format!("w{number}"), &pane, None, "dev")
            .expect("start");
        // Their agents have reported them, and Automatic Review has nothing to begin with, so they
        // wait for the human.
        let moved = match number {
            4 | 7 => app
                .store
                .report_completion(board, &key, "done", Some(&pane)),
            _ => app.store.move_item(board, &key, Status::Review),
        };
        let item = moved.expect("review");
        app.store.settle_due_review(item.id).expect("settle");
    }
    start_review(&mut app, "S-2");
    let first = FirstStep::Checking { commit: None };
    let checked = id(&app, "S-5");
    app.store
        .start_auto_review(checked, None, first)
        .expect("checks");
    for key in ["S-8", "S-6", "S-3"] {
        accept(&mut app, key);
    }
    app.reload();
    // Both have begun just now.
    began(&mut app, "S-5", "2026-12-27T10:00:00Z");
    began(&mut app, "S-2", "2026-12-27T10:05:00Z");
    app.prepare_frame();
    app
}

const ORDER: [&str; 9] = [
    "S-8", // being merged
    "S-7", "S-4", // your turn
    "S-6", "S-3", // in the Merge Queue
    "S-5", "S-2", // checked and reviewed
    "S-1", "S-9", // the rest
];

fn id(app: &App, key: &str) -> i64 {
    let item = app.store.get_item(app.board.id, key).expect("look up");
    item.expect("an item").id
}

fn accept(app: &mut App, key: &str) -> ItemFinalize {
    let merge = NewMerge {
        board_id: app.board.id,
        key,
        base_ref: Some("main"),
        head_ref: Some("scrum/demo/item"),
        worktree_path: None,
        source_checkout: None,
        accepted_commit: None,
        auto_review: None,
        chosen_agent: None,
    };
    app.store.queue_finalize(merge).expect("accept")
}

fn start_review(app: &mut App, key: &str) {
    app.store
        .start_review(NewReview {
            auto_review: None,
            board_id: app.board.id,
            key,
            reviewer_agent: "reviewer",
            agent_kind: "claude",
            instead_of: None,
            reviewer_pane: Some("w9:p9"),
            reviewer_workspace: None,
            reviewer_tab: None,
            token: "t",
            base_ref: None,
            head_ref: None,
            commit: None,
            settled: &[],
        })
        .expect("review");
}

fn start_finalizer(app: &mut App, key: &str, queued: &ItemFinalize) {
    app.store
        .start_finalize(NewFinalize {
            queued: Some(queued.id),
            board_id: app.board.id,
            key,
            agent: "finalizer",
            pane_id: Some("w9:p8"),
            workspace_id: None,
            tab_id: None,
            token: "t",
            base_ref: None,
            head_ref: queued.head_ref.as_deref(),
            worktree_path: None,
            source_checkout: None,
            auto_review: None,
            ahead: None,
        })
        .expect("start the Finalizer");
}

/// Have what goes on for the item have begun at another time.
fn began(app: &mut App, key: &str, at: &str) {
    let id = id(app, key);
    let view = &mut app.view;
    let review = view.reviews.get_mut(&id).map(|it| &mut it.requested_at);
    let checks = view.checks.get_mut(&id).map(|it| &mut it.requested_at);
    let automatic = view.auto_reviews.get_mut(&id);
    let automatic = automatic.map(|it| &mut it.requested_at);
    for requested_at in [review, checks, automatic].into_iter().flatten() {
        *requested_at = at.to_string();
    }
}

fn keys(app: &App) -> Vec<&str> {
    let items = app.view.items_in_column(REVIEW).into_iter();
    items.map(|item| item.key.as_str()).collect()
}

fn keys_of(app: &App, column: BoardColumn) -> Vec<&str> {
    let items = app.view.items_of(column).into_iter();
    items.map(|item| item.key.as_str()).collect()
}

/// The order once the board is drawn again.
fn keys_now(app: &mut App) -> Vec<&str> {
    app.prepare_frame();
    keys(app)
}

fn selected(app: &App) -> &str {
    let item = app.view.selected_item();
    &item.expect("a selected item").key
}

#[test]
fn review_goes_by_what_is_dealt_with_first() {
    let mut app = board();
    assert_eq!(keys(&app), ORDER);
    // It is the same with a filter, and after another look at the database.
    app.view.edit_filter(|filter| filter.push_str("item"));
    assert_eq!(keys(&app), ORDER);
    app.view.clear_filter();

    // The Finalizer is there now, and goes on.
    let queued = app.store.queued_finalize(id(&app, "S-8")).expect("look up");
    start_finalizer(&mut app, "S-8", &queued.expect("a queued round"));
    app.reload();
    began(&mut app, "S-5", "2026-12-27T10:00:00Z");
    began(&mut app, "S-2", "2026-12-27T10:05:00Z");
    assert!(app.view.finalizes[&id(&app, "S-8")].is_pending());
    assert_eq!(keys_now(&mut app), ORDER);
}

/// What goes on for the items makes no difference there.
#[test]
fn backlog_done_cancelled_and_archived_keep_their_order() {
    let by_priority = [
        "S-7", "S-1", "S-2", "S-3", "S-4", "S-5", "S-6", "S-8", "S-9",
    ];
    // S-2 is the last one that was completed or archived, and S-9 the first.
    let latest_first = [
        "S-2", "S-7", "S-1", "S-3", "S-4", "S-5", "S-6", "S-8", "S-9",
    ];
    let mut app = board();
    app.view.toggle_cancelled();
    app.view.toggle_archived();
    for item in &mut app.view.items {
        let hour = match item.key.as_str() {
            "S-2" => 12,
            "S-9" => 10,
            _ => 11,
        };
        item.completed_at = Some(format!("2026-12-27T{hour}:00:00Z"));
    }
    for (status, order) in [
        (Status::Backlog, by_priority),
        (Status::Done, latest_first),
        (Status::Cancelled, by_priority),
    ] {
        for item in &mut app.view.items {
            item.status = status;
        }
        app.prepare_frame();
        assert_eq!(keys_of(&app, BoardColumn::Status(status)), order);
    }
    for item in &mut app.view.items {
        item.status = Status::Review;
        item.archived_at.clone_from(&item.completed_at);
    }
    app.prepare_frame();
    assert_eq!(keys_of(&app, BoardColumn::Archived), latest_first);
}

#[test]
fn what_this_board_has_just_begun_counts_at_once() {
    let mut app = board();
    app.select_item("S-9");

    // Another one is still being merged, so it may have to queue.
    let accepting = SpawnKind::Finalize.into();
    app.view.pending.insert("S-9".to_string(), accepting);
    assert_eq!(selected(&app), "S-9", "also before the next frame");
    assert_eq!(keys_now(&mut app)[..3], ["S-8", "S-9", "S-7"]);
    assert_eq!(selected(&app), "S-9");

    // Otherwise it is the one that is merged.
    app.view.finalizes.clear();
    assert_eq!(keys_now(&mut app)[..2], ["S-9", "S-7"]);
    assert_eq!(selected(&app), "S-9");

    // A review that has just been asked for is the last one that has begun.
    app.view.pending.clear();
    let asking = SpawnKind::Review.into();
    app.view.pending.insert("S-4".to_string(), asking);
    let order = [
        "S-7", "S-5", "S-2", "S-4", "S-1", "S-3", "S-6", "S-8", "S-9",
    ];
    assert_eq!(keys_now(&mut app), order);
}

/// The next one is merged meanwhile, see [`Store::is_merging`](crate::store::Store::is_merging).
#[test]
fn a_finalizer_that_needs_the_human_is_their_turn() {
    let order = [
        "S-6", "S-7", "S-4", "S-8", "S-3", "S-5", "S-2", "S-1", "S-9",
    ];
    for has_stopped in [true, false] {
        let mut app = board();
        let [stopped, next] = ["S-8", "S-6"].map(|key| id(&app, key));
        app.view.your_turns.insert("S-8".to_string());
        let rounds = &mut app.view.finalizes;
        let round = rounds.get_mut(&stopped).expect("the first round");
        round.state = crate::domain::FinalizeState::Pending;
        round.stopped_at = has_stopped.then(|| "2026-12-27T10:10:00Z".to_string());
        let round = rounds.get_mut(&next).expect("the next round");
        round.opened_at = Some("2026-12-27T10:11:00Z".to_string());
        assert_eq!(keys_now(&mut app), order, "has stopped: {has_stopped}");
    }
}

/// It is not among the turns while the human is at it. If it went to the end of the column
/// and came back, it would take the selection along, and the top would be out of sight.
#[test]
fn an_item_stays_where_it_is_while_the_human_deals_with_it() {
    for kind in [SpawnKind::Rework, SpawnKind::Prompt] {
        let mut app = board();
        app.view.pending.insert("S-7".to_string(), kind.into());
        assert!(app.view.turns().all(|key| key != "S-7"));
        assert_eq!(keys_now(&mut app), ORDER);
    }
}

/// The checks belong to the review, so an item does not go down when they are through.
#[test]
fn an_item_keeps_its_place_when_its_review_follows_its_checks() {
    let mut app = board();
    let [checked, reviewed] = ["S-5", "S-2"].map(|key| id(&app, key));
    let mut review = app.view.reviews[&reviewed].clone();
    review.requested_at = "2026-12-27T10:10:00Z".to_string();
    app.view.checks.clear();
    app.view.reviews.insert(checked, review);
    assert!(app.view.auto_reviews.contains_key(&checked));
    assert_eq!(keys_now(&mut app), ORDER);
}

#[test]
fn the_selection_and_y_follow_the_order_on_the_screen() {
    let mut app = board();
    app.select_item("S-1");
    // S-8 is Done, and the next one is merged.
    app.store
        .cancel_finalize(app.board.id, "S-8", None)
        .expect("cancel");
    app.store
        .move_item(app.board.id, "S-8", Status::Done)
        .expect("done");
    let next = app.store.queued_finalize(id(&app, "S-6")).expect("look up");
    let next = next.expect("a queued round");
    assert!(app.store.claim_merge(next.id).expect("claim"));
    start_finalizer(&mut app, "S-6", &next);
    app.reload();

    assert_eq!(keys_now(&mut app)[..4], ["S-6", "S-7", "S-4", "S-3"]);
    assert_eq!(selected(&app), "S-1");

    let mut turns = Vec::new();
    for _ in 0..3 {
        app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);
        turns.push(selected(&app).to_string());
    }
    assert_eq!(turns, ["S-7", "S-4", "S-7"]);
}

#[test]
fn the_swimlanes_have_the_order_of_the_columns() {
    let mut app = board();
    for (key, minute) in [("S-1", 10), ("S-9", 20)] {
        let mut items = app.view.items.iter_mut();
        let item = items.find(|item| item.key == key).expect("an item");
        item.status = Status::Done;
        item.completed_at = Some(format!("2026-12-27T10:{minute}:00Z"));
    }
    app.prepare_frame();
    app.open_swimlane();

    let lanes = app.view.swimlane.as_ref().expect("the swimlanes");
    for status in [Status::Review, Status::Done] {
        let shown = lanes.items.iter().filter(|item| item.status == status);
        let shown: Vec<&str> = shown.map(|item| item.key.as_str()).collect();
        let column = app.view.items_of(BoardColumn::Status(status)).into_iter();
        let column: Vec<&str> = column.map(|item| item.key.as_str()).collect();
        assert_eq!(shown, column);
        match status {
            Status::Done => assert_eq!(shown, ["S-9", "S-1"]),
            _ => assert_eq!(shown, ORDER[..7]),
        }
    }
}
