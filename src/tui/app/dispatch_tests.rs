//! `s` for items that are assigned to another Machine, up to the confirmation. What comes
//! after that needs a Hub: `tests/integration/dispatching.rs` goes on from there.

use crossterm::event::{KeyCode, KeyModifiers};
use jiff::Timestamp;

use super::App;
use super::test_support::*;
use crate::domain::dispatch::{DispatchEnd, NewDispatch, StartPayload};
use crate::domain::{Message, Status, event_note};
use crate::service::DispatchOutcome;
use crate::store::connect_to_sample_hub;
use crate::test_dispatch::TestDispatch;
use crate::tui::app::WorkerUpdate;
use crate::tui::ui;

/// A Shared Board on `mini` whose items S-1 to S-3 are Ready. `air` is Online, and S-1 and S-2
/// are assigned to it. `studio` has been Offline for 12 minutes.
fn board() -> App {
    let mut app = test_app();
    let board = app.board.id;
    connect_to_sample_hub(&mut app.store);
    app.store.share_board(board, "b_1").expect("share");
    for title in ["first", "second", "third"] {
        let item = app.store.create_item(board, &sample_new_item(title), None);
        let key = item.expect("item").key;
        app.store
            .move_item(board, &key, Status::Ready)
            .expect("move");
    }
    assign(&mut app, &["S-1", "S-2"], "air");
    app
}

fn assign(app: &mut App, keys: &[&str], machine: &str) {
    let keys: Vec<String> = keys.iter().map(|key| key.to_string()).collect();
    let assigned = app.store.assign_items(app.board.id, &keys, Some(machine));
    assigned.expect("assign");
    load_all_items(app);
}

/// S-1 has just been dispatched to `air`, as another process does it. Returns the id.
fn dispatch(app: &mut App) -> String {
    let start: StartPayload = serde_json::from_value(TestDispatch::default().start()).unwrap();
    let new = NewDispatch {
        board_id: app.board.id,
        machine: "air",
        start: &start,
        file: None,
        replaces: None,
        turn: None,
    };
    let dispatched = app.store.in_one_transaction(|handling| {
        let dispatched = handling.dispatch(new)?;
        handling.record_dispatch(&dispatched, "claude")?;
        Ok(dispatched)
    });
    let id = dispatched.expect("dispatch").id;
    app.reload();
    app.select_item("S-1");
    id
}

fn press(app: &mut App, code: KeyCode) {
    app.handle_key(code, KeyModifiers::NONE);
}

fn mark(app: &mut App, keys: &[&str]) {
    app.view.marked = keys.iter().map(|key| key.to_string()).collect();
}

/// The same in English and in Chinese.
fn both<T>(app: &mut App, say: impl Fn(&mut App) -> T) -> [T; 2] {
    let english = say(app);
    [english, ui::in_chinese(|| say(app))]
}

/// On the screen there is one after each Chinese character.
fn without_spaces(text: &str) -> String {
    text.replace(' ', "")
}

#[track_caller]
fn assert_shown(app: &App, texts: &[&str]) {
    let screen = without_spaces(&shown(app));
    for text in texts {
        assert!(screen.contains(&without_spaces(text)), "{text}: {screen}");
    }
}

#[test]
fn the_form_says_on_which_machine_each_item_starts() {
    let mut app = board();
    app.select_item("S-1");
    press(&mut app, KeyCode::Char('s'));
    assert_shown(&app, &["starts now on air"]);
    ui::in_chinese(|| assert_shown(&app, &["马上在 air 上启动"]));
    press(&mut app, KeyCode::Esc);

    mark(&mut app, &["S-1", "S-2", "S-3"]);
    // It would wait here, so no agent starts on this computer.
    let blocker = app
        .store
        .create_item(app.board.id, &sample_new_item("fourth"), None);
    let blocker = blocker.expect("item").key;
    let depend = app.store.add_dependency(app.board.id, "S-3", &blocker);
    depend.expect("dependency");
    press(&mut app, KeyCode::Char('s'));
    assert_shown(
        &app,
        &[
            "S-1  starts now on air",
            "S-2  starts now on air",
            "S-3  waits for S-4",
        ],
    );
    // Nothing has happened yet.
    assert!(app.store.starting_dispatches().expect("look up").is_empty());
}

#[test]
fn an_item_for_a_machine_that_is_offline_is_refused() {
    let mut app = board();
    assign(&mut app, &["S-2"], "studio");
    for marked in [&[][..], &["S-1", "S-2", "S-3"]] {
        mark(&mut app, marked);
        app.select_item("S-2");
        let texts = both(&mut app, |app| {
            press(app, KeyCode::Char('s'));
            assert!(app.view.status_is_error && app.view.start_form.is_none());
            app.view.status.to_string()
        });
        assert_eq!(
            texts,
            [
                "S-2 cannot be started on studio, which has been offline for 12m",
                "S-2 不能在 studio 上启动：这台机器已离线 12分钟",
            ]
        );
    }

    mark(&mut app, &[]);
    app.store.unshare_board(app.board.id).expect("unshare");
    app.select_item("S-1");
    let texts = both(&mut app, |app| {
        press(app, KeyCode::Char('s'));
        app.view.status.to_string()
    });
    assert_eq!(
        texts,
        [
            "S-1 is assigned to the machine air, but its board is not shared; run `herdr-scrum \
             boards share` first, or press M to cancel the assignment",
            "S-1 已分配给机器 air，但看板还没有共享；请先运行 `herdr-scrum boards share`，或按 M \
             取消分配",
        ]
    );
}

#[test]
fn an_item_that_starts_elsewhere_says_so_and_cannot_be_started_again() {
    let mut app = board();
    app.view.show_details = true;
    let id = dispatch(&mut app);
    assert_shown(&app, &["▣ air · starting", "starting on air"]);
    ui::in_chinese(|| assert_shown(&app, &["▣ air · 启动中", "正在 air 上启动"]));

    let texts = both(&mut app, |app| {
        press(app, KeyCode::Char('s'));
        assert!(app.view.start_form.is_none());
        app.view.status.to_string()
    });
    assert_eq!(
        texts,
        [
            "S-1 is starting on air already; it goes to In Progress once its agent works",
            "S-1 已经在 air 上启动；Agent 开始工作后进入「进行中」",
        ]
    );
    // Only its Machine knows when it is In Progress. Whoever drops it may do so.
    let moved = app.store.move_item(app.board.id, "S-1", Status::InProgress);
    assert!(moved.is_err());
    let moved = app.store.move_item(app.board.id, "S-1", Status::Backlog);
    assert!(moved.is_err());
    mark(&mut app, &["S-1", "S-2"]);
    press(&mut app, KeyCode::Char('s'));
    assert!(app.view.status_is_error, "{}", app.view.status);
    assert!(app.view.start_form.is_none());

    // It fails: the item is up to the human, who can start it once more.
    let open = app.store.starting_dispatches().expect("look up").remove(0);
    assert_eq!(open.dispatch.id, id);
    let note = Message::new(event_note::NOT_PICKED_UP, ["air".to_string()]);
    let failed = app.store.in_one_transaction(|handling| {
        handling.dispatch_has_failed(&open.dispatch, &DispatchEnd::Withdrawn, &note)
    });
    failed.expect("fail");
    mark(&mut app, &[]);
    app.reload();
    app.select_item("S-1");
    assert!(!shown(&app).contains("starting on air"));
    assert_shown(&app, &["your turn: 1"]);
    // The history says why.
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::PageDown);
    assert_shown(&app, &["air did not pick it up within two minutes"]);
    ui::in_chinese(|| assert_shown(&app, &["air 两分钟内没有取走"]));
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('s'));
    assert_shown(&app, &["starts now on air"]);
}

#[test]
fn an_item_that_is_cancelled_while_it_starts_is_at_no_machine() {
    let mut app = board();
    dispatch(&mut app);
    let moved = app.store.move_item(app.board.id, "S-1", Status::Cancelled);
    moved.expect("cancel");
    assert!(app.store.starting_dispatches().expect("look up").is_empty());
}

#[test]
fn the_board_says_what_has_become_of_the_dispatches() {
    let mut app = board();
    let outcome = |key: &str, warning: Option<&str>| {
        let outcome = DispatchOutcome {
            key: key.to_string(),
            machine: "air".to_string(),
            dispatch: Some("d".to_string()),
            agent: "claude".to_string(),
            branch: format!("scrum/demo/{key}"),
            base_branch: "main".to_string(),
            base_commit: "1f0c5b0".to_string(),
            setup: None,
            dry_run: false,
            warning: warning.map(str::to_string),
        };
        (key.to_string(), Ok(outcome))
    };
    let failed = ("S-3".to_string(), Err("no such\nbranch".to_string()));
    let mut told = |results: Vec<_>| {
        let texts = both(&mut app, |app| {
            let (results, warnings) = (results.clone(), Vec::new());
            let update = WorkerUpdate::Dispatched { results, warnings };
            app.start_tx.send(update).expect("send");
            app.poll_start_results();
            app.view.status.to_string()
        });
        (texts, app.view.status_is_error)
    };
    assert_eq!(
        told(vec![outcome("S-1", None), outcome("S-2", Some("a note"))]),
        (
            [
                "dispatched to air: S-1, S-2 · a note".to_string(),
                "已派发给 air：S-1, S-2 · a note".to_string(),
            ],
            false
        )
    );
    let (texts, is_error) = told(vec![outcome("S-1", None), failed]);
    assert!(is_error);
    assert!(texts[0].starts_with("start S-3: no such"), "{}", texts[0]);
    assert!(
        texts[0].ends_with(" · dispatched to air: S-1"),
        "{}",
        texts[0]
    );
}

/// The list of the Machines is a minute old at times.
#[test]
fn a_machine_that_has_just_connected_is_not_refused_by_the_form() {
    let mut app = board();
    assign(&mut app, &["S-1"], "vps");
    let link = app.store.hub().expect("hub").expect("connected");
    let vps = link.presence("vps", Timestamp::now());
    assert_eq!(vps, crate::domain::Presence::NeverConnected);
    app.select_item("S-1");
    press(&mut app, KeyCode::Char('s'));
    assert_shown(&app, &["starts now on vps"]);
}
