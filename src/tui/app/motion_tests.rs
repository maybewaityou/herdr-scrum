//! Whoever moves an item, its card glides, and the settings and the boards that come and go in
//! the window say whether it does. How it glides is in `ui/glide_tests.rs`.

use crossterm::event::{KeyCode, KeyModifiers};
use jiff::{SignedDuration, Timestamp};

use super::joined_tests::open_here;
use super::test_support::*;
use super::{App, Target};
use crate::config::Config;
use crate::domain::Status;
use crate::service::joined_boards::tests::Joining;
use crate::store::Store;

/// The frame at `ms`, with one turn of the loop that the board runs in before it.
fn frame(app: &mut App, ms: i64) -> String {
    let start: Timestamp = "2026-12-31T12:00:00Z".parse().expect("a time");
    app.reload_if_changed();
    app.view.advance_to(start + SignedDuration::from_millis(ms));
    app.prepare_frame();
    shown(app)
}

/// Whether a card is on its way.
fn glides(frame: &str) -> bool {
    frame.contains('┏')
}

/// Two items that are Ready, in a database that others can open too.
fn two_ready(dir: &std::path::Path) -> (App, Store) {
    herdr_running(dir, "exit 0");
    let path = dir.join("scrum.db");
    let mut store = Store::open(&path).expect("store");
    let board = store.get_or_create_board("demo", "Demo", None);
    let board = board.expect("board");
    for title in ["first", "second"] {
        let item = store.create_item(board.id, &sample_new_item(title), None);
        let key = item.expect("item").key;
        store
            .move_item(board.id, &key, Status::Ready)
            .expect("ready");
    }
    let mut app = App::for_board(store, board, Config::default());
    app.reload();
    app.select_item("S-1");
    (app, Store::open(&path).expect("another connection"))
}

fn press(app: &mut App, code: KeyCode) {
    app.handle_key(code, KeyModifiers::NONE);
}

/// Move the selected item with the picker, as the human does.
fn pick(app: &mut App, status: Status) {
    press(app, KeyCode::Char('m'));
    let picker = app.view.move_picker.as_mut().expect("the picker");
    let option = picker.options.iter().position(|option| *option == status);
    picker.selected = option.expect("a legal move");
    press(app, KeyCode::Enter);
}

#[test]
fn a_card_glides_whether_the_human_or_somebody_else_has_moved_the_item() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut app, mut other) = two_ready(dir.path());
    assert!(!glides(&frame(&mut app, 0)), "the board has just opened");
    pick(&mut app, Status::InProgress);
    assert!(glides(&frame(&mut app, 100)));

    // An agent, Automatic Review or the CLI, while the first card is still on its way.
    let board = app.board.id;
    other
        .move_item(board, "S-1", Status::Review)
        .expect("report");
    other
        .move_item(board, "S-2", Status::InProgress)
        .expect("start");
    let both = frame(&mut app, 200);
    assert_eq!(both.matches('┏').count(), 2, "{both}");
    assert!(!glides(&frame(&mut app, 700)));
    let landed = |app: &App, id| app.view.has_landed(id);
    assert!(landed(&app, 1) && landed(&app, 2));
    frame(&mut app, 1700);
    assert!(!landed(&app, 1) && !landed(&app, 2));
}

#[test]
fn keys_and_clicks_count_at_once_while_a_card_is_on_its_way() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut app, _) = two_ready(dir.path());
    frame(&mut app, 0);
    pick(&mut app, Status::InProgress);
    assert!(glides(&frame(&mut app, 100)));
    // The first cell of its place in In Progress, the third of six columns.
    let place = cells_of(&app, Target::Card(2, 0), 60)[0];
    click_on(&mut app, SCREEN, place, std::time::Instant::now());
    assert_eq!(app.view.selected_item().expect("selected").key, "S-1");
    assert!(glides(&frame(&mut app, 200)));
    // Taken back halfway.
    app.handle_key(KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert!(glides(&frame(&mut app, 300)));
    let item = app.store.get_item(app.board.id, "S-1").expect("read");
    assert_eq!(item.expect("S-1").status, Status::Ready);
    assert!(glides(&frame(&mut app, 700)), "it set out again at 300");
    assert!(!glides(&frame(&mut app, 750)));
}

#[test]
fn a_new_copy_of_the_board_of_another_machine_lets_cards_glide() {
    let mut both = Joining::new();
    let board = both.demo.id;
    let store = &mut both.mac.store;
    let item = store.create_item(board, &sample_new_item("there"), None);
    let key = item.expect("item").key;
    store.move_item(board, &key, Status::Ready).expect("ready");
    both.check_in();
    let mut app = open_here(&both, Config::default());
    assert!(!glides(&frame(&mut app, 0)));

    let store = &mut both.mac.store;
    store
        .move_item(board, &key, Status::InProgress)
        .expect("start");
    both.check_in();
    assert!(glides(&frame(&mut app, 100)));
    assert!(!glides(&frame(&mut app, 100 + 450)));
}

#[test]
fn the_setting_counts_from_the_next_frame_on() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut app, _) = two_ready(dir.path());
    let config = dir.path().join("config.toml");
    app.config_path = Some(config.clone());
    let set = |app: &mut App, text: &str| {
        std::fs::write(&config, text).expect("write");
        app.config_edited(Ok(true));
        assert_eq!(app.view.status.to_string(), "config read again");
    };
    frame(&mut app, 0);
    pick(&mut app, Status::InProgress);
    assert!(glides(&frame(&mut app, 100)));
    set(&mut app, "[ui]\nanimations = false\n");
    assert!(!glides(&frame(&mut app, 200)));
    assert!(!app.view.has_landed(1));
    pick(&mut app, Status::Review);
    assert!(!glides(&frame(&mut app, 300)));

    set(&mut app, "[ui]\nanimations = true\n");
    assert!(!glides(&frame(&mut app, 400)));
    app.handle_key(KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert!(glides(&frame(&mut app, 500)));
}
