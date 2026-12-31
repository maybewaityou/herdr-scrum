//! The order of the columns Ready, In Progress and Blocked. That of Review is in
//! [`review_order_tests`](super::review_order_tests).

use crossterm::event::{KeyCode, KeyModifiers};

use super::test_support::*;
use super::view::BoardColumn;
use super::{App, SpawnKind};
use crate::domain::dispatch::{DispatchEnd, NewDispatch, StartPayload};
use crate::domain::machine_choice::Lack;
use crate::domain::{Message, NewItem, QueuedStart, ReworkBy, Status};
use crate::store::{ItemFilter, NewQueuedStart, NewRework, SprintFilter, connect_to_sample_hub};
use crate::test_dispatch::TestDispatch;

/// Items with these priorities, from S-1 on, that are Ready.
fn ready(priorities: &[u8]) -> App {
    let mut app = test_app();
    let board = app.board.id;
    for priority in priorities {
        let new = NewItem {
            priority: *priority,
            ..sample_new_item("work")
        };
        let item = app.store.create_item(board, &new, None).expect("item");
        app.store
            .move_item(board, &item.key, Status::Ready)
            .expect("ready");
    }
    app.reload();
    app
}

/// Items with these priorities, from S-1 on, that came to this column on these days.
fn since(status: Status, items: &[(u8, u8)]) -> App {
    let priorities: Vec<u8> = items.iter().map(|(priority, _)| *priority).collect();
    let mut app = ready(&priorities);
    for (number, (_, day)) in (1..).zip(items) {
        let key = format!("S-{number}");
        let steps = [Status::InProgress, status].into_iter();
        let steps = steps.take(if status == Status::InProgress { 1 } else { 2 });
        for step in steps {
            app.store.move_item(app.board.id, &key, step).expect("move");
        }
        let at = format!("2020-01-{day:02}T10:00:00Z");
        app.store.backdate_last_event(id(&app, &key), &at);
    }
    app.reload();
    app
}

fn id(app: &App, key: &str) -> i64 {
    let item = app.store.get_item(app.board.id, key).expect("look up");
    item.expect("an item").id
}

/// What the column shows once the board is drawn again.
fn keys(app: &mut App, status: Status) -> Vec<String> {
    app.prepare_frame();
    let items = app.view.items_of(BoardColumn::Status(status)).into_iter();
    items.map(|item| item.key.clone()).collect()
}

fn selected(app: &App) -> &str {
    let item = app.view.selected_item();
    &item.expect("a selected item").key
}

fn press(app: &mut App, key: char) {
    app.handle_key(KeyCode::Char(key), KeyModifiers::NONE);
}

#[test]
fn in_progress_and_blocked_go_by_when_an_item_came() {
    for status in [Status::InProgress, Status::Blocked] {
        let mut app = since(status, &[(3, 3), (1, 4), (2, 1), (3, 2)]);
        assert_eq!(keys(&mut app, status), ["S-3", "S-4", "S-1", "S-2"]);

        // What is the human's turn comes first, and goes by the time as well.
        app.select_item("S-3");
        app.view.your_turns = ["S-1", "S-2"].map(String::from).into();
        let order = ["S-1", "S-2", "S-3", "S-4"];
        assert_eq!(keys(&mut app, status), order);
        assert_eq!(selected(&app), "S-3");

        // It stays there while the human is at it.
        for kind in [SpawnKind::Rework, SpawnKind::Prompt] {
            app.view.pending = [("S-2".to_string(), kind.into())].into();
            assert_eq!(keys(&mut app, status), order);
        }
    }
}

#[test]
fn an_item_whose_agent_asks_the_human_is_on_top_of_blocked() {
    let mut app = ready(&[1, 2, 3]);
    let board = app.board.id;
    // The human has blocked the others.
    for (key, by_agent, day) in [("S-1", false, 4), ("S-2", false, 5), ("S-3", true, 6)] {
        let pane = format!("{key}:p1");
        app.store
            .start_item_link(board, key, "w1", &pane, None, "dev")
            .expect("start");
        app.store
            .block_item(board, key, Some("which key?"), by_agent.then_some(&pane))
            .expect("block");
        let at = format!("2020-01-{day:02}T10:00:00Z");
        app.store.backdate_last_event(id(&app, key), &at);
    }
    app.reload();
    assert_eq!(app.view.turns().collect::<Vec<_>>(), ["S-3"]);
    assert_eq!(keys(&mut app, Status::Blocked), ["S-3", "S-1", "S-2"]);
}

#[test]
fn an_item_that_is_returned_counts_from_its_return() {
    let mut app = since(Status::InProgress, &[(1, 1), (3, 2), (3, 3)]);
    app.select_item("S-1");
    app.store
        .move_item(app.board.id, "S-1", Status::Review)
        .expect("review");
    app.reload();
    assert_eq!(keys(&mut app, Status::InProgress), ["S-2", "S-3"]);

    let rework = NewRework {
        by: ReworkBy::Human,
        reason: "tests are missing",
        commit: None,
        unmerged_base: None,
        kind: None,
        agent_kind: None,
    };
    app.store
        .rework_item(app.board.id, "S-1", rework, None)
        .expect("return it");
    app.reload();
    assert_eq!(keys(&mut app, Status::InProgress), ["S-2", "S-3", "S-1"]);
}

/// Every way in which an item can be Ready. This computer is `mini`; `air` is Online, and
/// `studio` is Offline.
fn queue() -> App {
    let mut app = ready(&[3, 1, 3, 2, 3, 2, 3, 3, 4, 4]);
    let board = app.board.id;
    connect_to_sample_hub(&mut app.store);
    app.store.share_board(board, "b_1").expect("share");
    for (key, machine) in [("S-6", "studio"), ("S-7", "air"), ("S-8", "air")] {
        app.store
            .assign_items(board, &[key.to_string()], Some(machine))
            .expect("assign");
    }
    app.store
        .add_dependency(board, "S-3", "S-2")
        .expect("dependency");
    // S-9 begins at once, and takes the only place.
    for key in ["S-9", "S-3", "S-5", "S-7", "S-4", "S-6"] {
        let request = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: Some(1),
        };
        app.store
            .queue_starts(board, &[key.to_string()], request)
            .expect("queue");
    }
    let start = TestDispatch {
        key: "S-8".to_string(),
        ..TestDispatch::default()
    };
    let start: StartPayload = serde_json::from_value(start.start()).expect("a start");
    let new = NewDispatch {
        board_id: board,
        machine: "air",
        start: &start,
        file: None,
        replaces: None,
        turn: None,
    };
    let dispatched = app.store.in_one_transaction(|it| it.dispatch(new));
    dispatched.expect("dispatch");
    app.reload();
    app.view
        .pending
        .insert("S-10".to_string(), SpawnKind::Start.into());
    app
}

const QUEUE: [&str; 10] = [
    "S-8", "S-9", "S-10", // at air, by the queue, and by this board just now
    "S-5", "S-7", "S-4", // next here, next on air, and 1 ahead
    "S-3", "S-6", // after S-2, and once studio is online
    "S-2", "S-1", // not in the queue
];

#[test]
fn ready_goes_by_what_starts_first() {
    let mut app = queue();
    assert_eq!(keys(&mut app, Status::Ready), QUEUE);
    let ahead = ["S-5", "S-7", "S-4"].map(|key| app.view.queued_starts[&id(&app, key)].ahead);
    assert_eq!(ahead, [0, 0, 1]);

    // One that is on its way to a Machine is starting, too.
    app.view
        .pending
        .insert("S-2".to_string(), SpawnKind::Dispatch.into());
    assert_eq!(keys(&mut app, Status::Ready)[..2], ["S-2", "S-8"]);
}

#[test]
fn an_item_that_the_queue_chooses_a_machine_for_goes_by_whether_there_is_one() {
    let mut app = queue();
    let any = id(&app, "S-5");
    let last = ["S-7", "S-4", "S-3", "S-5", "S-6"];
    for (now, waits_for, order) in [
        (Some("air"), None, &QUEUE[3..8]),
        (None, Some(Lack::Room), &QUEUE[3..8]),
        // The copy of a board does not say why.
        (None, None, &QUEUE[3..8]),
        (None, Some(Lack::Online), &last),
        (None, Some(Lack::Machine), &last),
    ] {
        let queued = app.view.queued_starts.get_mut(&any).expect("in the queue");
        let choice = queued.choice.get_or_insert_default();
        choice.now = now.map(String::from);
        choice.waits_for = waits_for;
        let shown = keys(&mut app, Status::Ready);
        assert_eq!(shown[3..8], *order, "{now:?}, {waits_for:?}");
    }
}

#[test]
fn the_selection_stays_on_its_item_when_the_queue_goes_on() {
    for key in QUEUE {
        let mut app = queue();
        app.prepare_frame();
        app.select_item(key);
        // S-5 is being started now, and S-3 only waits for room.
        let [next, waiting] = ["S-5", "S-3"].map(|key| id(&app, key));
        let queue = &mut app.view.queued_starts;
        let mut queued = |id, change: fn(&mut QueuedStart)| {
            change(queue.get_mut(&id).expect("in the queue"));
        };
        queued(next, |it| {
            it.starting_since = Some("2026-12-27T10:00:00Z".to_string())
        });
        queued(waiting, |it| it.waits_for.clear());
        let order = [
            "S-5", "S-8", "S-9", "S-10", "S-3", "S-7", "S-4", "S-6", "S-2", "S-1",
        ];
        assert_eq!(keys(&mut app, Status::Ready), order);
        assert_eq!(selected(&app), key);
    }
}

/// Put an item in the Start Queue, unless it is there already, and let its start fail.
fn fail_start(app: &mut App, key: &str) {
    if !app.view.queued_starts.contains_key(&id(app, key)) {
        queue_start(app, key);
    }
    let item = app.store.get_item(app.board.id, key).expect("look up");
    let queued = app.store.queued_start(&item.expect("an item"));
    let queued = queued.expect("read").expect("in the queue");
    let failed = app.store.fail_queued_start(queued.id, "setup failed");
    assert!(failed.expect("fail"));
    app.reload();
}

fn queue_start(app: &mut App, key: &str) {
    let request = NewQueuedStart {
        agent: "claude",
        agent_args: None,
        limit: Some(1),
    };
    app.store
        .queue_starts(app.board.id, &[key.to_string()], request)
        .expect("queue");
    app.reload();
}

#[test]
fn what_could_not_be_started_is_on_top_of_ready_until_it_is_started_again() {
    let mut app = queue();
    app.prepare_frame();
    app.select_item("S-6");
    // The last one of the queue, and the last one of the column.
    for key in ["S-6", "S-1"] {
        fail_start(&mut app, key);
    }
    // They go by priority. S-2 has a higher one, but does not need the human. No worker is
    // starting S-10, as the reload finds out.
    let order = [
        "S-6", "S-1", "S-8", "S-9", "S-5", "S-7", "S-4", "S-3", "S-2", "S-10",
    ];
    assert_eq!(keys(&mut app, Status::Ready), order);
    assert_eq!(selected(&app), "S-6");

    // It stays there while the human writes to an agent, but not while it is being started.
    for (kind, first) in [
        (SpawnKind::Prompt, ["S-6", "S-1"]),
        (SpawnKind::Start, ["S-1", "S-6"]),
        (SpawnKind::Dispatch, ["S-1", "S-6"]),
    ] {
        app.view.pending.insert("S-6".to_string(), kind.into());
        let shown = keys(&mut app, Status::Ready);
        assert_eq!(shown[..2], first, "{kind:?}");
        assert_eq!(shown[2..], order[2..], "{kind:?}");
        assert_eq!(selected(&app), "S-6");
    }
    app.view.pending.remove("S-6");
    assert_eq!(keys(&mut app, Status::Ready), order);

    // Back in the queue, it waits for studio again.
    queue_start(&mut app, "S-6");
    let order = [
        "S-1", "S-8", "S-9", "S-5", "S-7", "S-4", "S-3", "S-6", "S-2", "S-10",
    ];
    assert_eq!(keys(&mut app, Status::Ready), order);
    assert_eq!(selected(&app), "S-6");
}

#[test]
fn what_another_machine_could_not_start_is_on_top_of_ready() {
    let mut app = queue();
    app.prepare_frame();
    app.select_item("S-8");
    fail_start(&mut app, "S-6");
    let dispatch = app.store.open_dispatch(id(&app, "S-8")).expect("read");
    let dispatch = dispatch.expect("a dispatch");
    let end = DispatchEnd::NotStarted("setup failed".to_string());
    let note = Message::verbatim("setup failed");
    let failed = app
        .store
        .in_one_transaction(|it| it.dispatch_has_failed(&dispatch, &end, &note));
    failed.expect("fail");
    app.reload();
    assert_eq!(keys(&mut app, Status::Ready)[..3], ["S-6", "S-8", "S-9"]);
    assert_eq!(selected(&app), "S-8");
}

/// What the order depends on is read together with the items.
#[test]
fn a_board_that_is_opened_has_its_first_card_selected() {
    let app = since(Status::InProgress, &[(1, 3), (2, 1), (3, 2)]);
    let mut app = App::for_board(app.store, app.board, app.config);
    app.view.columns = vec![Status::InProgress];
    app.reload();
    assert_eq!(keys(&mut app, Status::InProgress), ["S-2", "S-3", "S-1"]);
    assert_eq!(selected(&app), "S-2");
}

#[test]
fn bracket_keys_move_an_item_among_those_that_are_not_queued() {
    let mut app = ready(&[2, 2, 2, 2]);
    let request = NewQueuedStart {
        agent: "claude",
        agent_args: None,
        limit: Some(0),
    };
    app.store
        .queue_starts(app.board.id, &["S-2".to_string()], request)
        .expect("queue");
    app.reload();
    assert_eq!(keys(&mut app, Status::Ready), ["S-2", "S-1", "S-3", "S-4"]);

    // Among all items of this priority, S-2 is the one below S-1.
    app.select_item("S-1");
    press(&mut app, ']');
    assert!(app.reload_requested && !app.view.status_is_error);
    app.reload();
    assert_eq!(keys(&mut app, Status::Ready), ["S-2", "S-3", "S-1", "S-4"]);
    assert_eq!(selected(&app), "S-1");
    press(&mut app, '[');
    app.reload();
    assert_eq!(keys(&mut app, Status::Ready), ["S-2", "S-1", "S-3", "S-4"]);

    // It is at the top of those that can be moved.
    press(&mut app, '[');
    assert_eq!(
        app.view.status,
        "S-1 is already at the top of its priority group"
    );

    let ranks = |app: &App| {
        let filter = ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: false,
        };
        let items = app.store.list_items(app.board.id, filter).expect("items");
        let ranks = items.into_iter().map(|item| (item.key, item.rank));
        ranks.collect::<Vec<_>>()
    };
    let before = ranks(&app);
    app.reload_requested = false;
    app.select_item("S-2");
    for key in [']', '['] {
        press(&mut app, key);
        assert!(app.view.status_is_error && !app.reload_requested);
    }
    assert_eq!(ranks(&app), before);
}

#[test]
fn bracket_keys_move_an_item_among_those_that_could_not_be_started() {
    let mut app = ready(&[2, 2, 2, 2, 3]);
    for key in ["S-2", "S-4", "S-5"] {
        fail_start(&mut app, key);
    }
    let order = ["S-2", "S-4", "S-5", "S-1", "S-3"];
    assert_eq!(keys(&mut app, Status::Ready), order);

    // Among all items of this priority, S-3 is the one below S-2.
    app.select_item("S-2");
    press(&mut app, ']');
    assert!(app.reload_requested && !app.view.status_is_error);
    app.reload();
    let moved = ["S-4", "S-2", "S-5", "S-1", "S-3"];
    assert_eq!(keys(&mut app, Status::Ready), moved);
    assert_eq!(selected(&app), "S-2");

    // Neither past one of another priority, nor past one that does not need the human.
    for (key, bracket, end) in [("S-2", ']', "bottom"), ("S-1", '[', "top")] {
        app.reload_requested = false;
        app.select_item(key);
        press(&mut app, bracket);
        let status = format!("{key} is already at the {end} of its priority group");
        assert_eq!(app.view.status, status.as_str());
        assert!(!app.reload_requested);
    }

    app.select_item("S-2");
    press(&mut app, '[');
    app.reload();
    assert_eq!(keys(&mut app, Status::Ready), order);
}

#[test]
fn the_swimlanes_have_these_orders_too() {
    let mut failed = queue();
    fail_start(&mut failed, "S-1");
    for (mut app, status) in [
        (queue(), Status::Ready),
        (failed, Status::Ready),
        (
            since(Status::InProgress, &[(1, 3), (2, 1), (3, 2)]),
            Status::InProgress,
        ),
    ] {
        let column = keys(&mut app, status);
        app.open_swimlane();
        let lanes = app.view.swimlane.as_ref().expect("the swimlanes");
        let shown = lanes.items.iter().filter(|item| item.status == status);
        assert!(shown.map(|item| &item.key).eq(&column));
    }
}
