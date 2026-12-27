//! The keys of the board on an item whose agent is in another Herdr session. There,
//! its ids are those of somebody else.

use std::fs;

use crossterm::event::{KeyCode, KeyModifiers};

use super::agents::accepted;
use super::item_moves::UndoMove;
use super::test_support::*;
use super::{App, SpawnKind, StartResult, WorkerUpdate};
use crate::config::Config;
use crate::domain::Status;
use crate::herdr::Herdr;
use crate::service::{MoveOptions, StartOutcome, move_one, release_items};
use crate::store::link_in_session;
use crate::tui::ui;

const HINT: [&str; 2] = [
    "the tab of S-1 stays open in the Herdr session work",
    "S-1 的标签页留在 Herdr 会话 work 里，没有关闭",
];

/// What the human does on the board.
type Keys<'a> = &'a dyn Fn(&mut App);

/// A board with S-1 in progress, in an active sprint.
fn board(socket: Option<&str>) -> App {
    let mut app = test_app();
    let board = app.board.id;
    let sprint = app.store.start_sprint(board, "s1", 14, None);
    let sprint = Some(sprint.expect("sprint").id);
    let new = sample_new_item("work");
    let item = app.store.create_item(board, &new, sprint).expect("item");
    app.store
        .move_item(board, "S-1", Status::Ready)
        .expect("move");
    app.store
        .start_item_link(board, "S-1", "w7", "w7:p3", Some("w7:t3"), "dev")
        .expect("start");
    if socket.is_some() {
        link_in_session(&app.store, item.id, socket);
    }
    load_all_items(&mut app);
    app
}

/// What the board says after `act`, in English and in Chinese, and whether Herdr was
/// told to close the tab of S-1 or to change its badges.
fn said(socket: Option<&str>, act: impl Fn(&mut App)) -> ([String; 2], [bool; 2]) {
    let dir = tempfile::tempdir().expect("dir");
    let log = dir.path().join("log");
    // Without a pane of the board in it, a tab can be closed.
    let no_panes = r#"echo '{"result":{"panes":[]}}'"#;
    let herdr = format!("echo \"$*\" >> '{}'; {no_panes}", log.display());
    let say = || {
        herdr_running(dir.path(), &herdr);
        let mut app = board(socket);
        act(&mut app);
        app.view.status.to_string()
    };
    let texts = [say(), ui::in_chinese(say)];
    let calls = fs::read_to_string(&log).unwrap_or_default();
    let is_called = ["tab close w7:t3", "report-metadata w7"].map(|call| calls.contains(call));
    (texts, is_called)
}

fn press(app: &mut App, codes: &[KeyCode]) {
    app.select_item("S-1");
    for code in codes {
        app.handle_key(*code, KeyModifiers::NONE);
    }
}

fn move_to_ready(app: &mut App) {
    press(app, &[KeyCode::Char('m')]);
    let picker = app.view.move_picker.as_mut().expect("the picker");
    let ready = picker.options.iter().position(|it| *it == Status::Ready);
    picker.selected = ready.expect("a legal move");
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
}

fn undo(app: &mut App) {
    app.last_move = Some(UndoMove {
        key: "S-1".to_string(),
        from: Status::Ready,
        to: Status::InProgress,
    });
    app.undo_last_move();
}

/// As the worker behind `d` does, which opens a database of its own.
fn accept(app: &mut App) {
    let (board, config) = (app.board.clone(), app.config.clone());
    app.store
        .move_item(board.id, "S-1", Status::Review)
        .expect("review");
    let options = MoveOptions::default();
    let done = Status::Done;
    let moved = move_one(&mut app.store, &board, &config, "S-1", done, options);
    let update = accepted("S-1".to_string(), moved, &app.view.keymap);
    app.start_tx.send(update).expect("send");
    app.poll_start_results();
}

/// A reload closes the overdue sprint. What came of it is shown after the question
/// about its Sprint Review.
fn reload_overdue(app: &mut App) {
    app.config = toml::from_str::<Config>("[sprint]\nauto_close = true").expect("config");
    let sprint = app.store.current_sprint(app.board.id).expect("query");
    let sprint = sprint.expect("the sprint").id;
    app.store
        .backdate_sprint(sprint, "2026-01-01", "2026-01-02")
        .expect("overdue");
    app.reload();
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
    app.show_waiting_reports();
}

#[test]
fn what_ends_the_work_says_where_the_tab_stays_open() {
    use KeyCode::Char;
    let ways: [(&str, Keys); 8] = [
        ("move", &move_to_ready),
        ("batch move", &|app| {
            app.submit_batch_move(vec!["S-1".to_string()], Status::Ready);
        }),
        ("undo", &undo),
        ("accept", &accept),
        ("unlink", &|app| press(app, &[Char('U'), Char('y')])),
        ("archive", &|app| {
            press(app, &[Char(' '), Char('A'), Char('y')]);
        }),
        ("close the sprint", &|app| app.confirm_close_sprint()),
        ("reload", &reload_overdue),
    ];
    for (name, act) in ways {
        let (texts, is_called) = said(Some("/sessions/work/herdr.sock"), act);
        for (text, hint) in texts.iter().zip(HINT) {
            assert!(text.contains(hint), "{name}: {text}");
            assert_eq!(text.matches("work").count(), 1, "{name}: {text}");
        }
        assert_eq!(is_called, [false, false], "{name}");

        let (texts, is_called) = said(None, act);
        for (text, hint) in texts.iter().zip(HINT) {
            assert!(!text.contains(hint), "{name}: {text}");
        }
        assert_eq!(is_called, [true, true], "{name}");
    }
}

/// A start or a rework from here takes the item over.
#[test]
fn a_new_agent_leaves_the_tab_of_the_old_one_open() {
    let (texts, _) = said(Some("/sessions/work/herdr.sock"), |app| {
        let item = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
        let mode = app.workspace_mode();
        let started = StartOutcome {
            left_open: release_items(&Herdr::new(), &app.store, &[item], mode),
            ..outcome("S-1")
        };
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        let result = StartResult {
            key: "S-1".to_string(),
            kind: SpawnKind::Start,
            outcome: Ok(Some(started)),
            warnings: Vec::new(),
        };
        let update = WorkerUpdate::Finished(Box::new(result));
        app.start_tx.send(update).expect("send");
        app.poll_start_results();
    });
    for (text, hint) in texts.iter().zip(HINT) {
        assert!(text.contains(hint), "{text}");
    }
}

#[test]
fn the_focus_does_not_go_to_somebody_else() {
    let focus = |app: &mut App| press(app, &[KeyCode::Char('f')]);
    let (texts, _) = said(Some("/sessions/work/herdr.sock"), focus);
    assert_eq!(
        texts,
        [
            "S-1 is worked on in the Herdr session work",
            "S-1 的 Agent 在 Herdr 会话 work 里",
        ]
    );
}

#[test]
fn a_message_is_refused_with_the_session_to_go_to() {
    let prompt = |app: &mut App| {
        let result = crate::service::prompt_item(&mut app.store, &app.board, "S-1", "go on", None);
        let key = "S-1".to_string();
        app.start_tx
            .send(WorkerUpdate::Prompted { key, result })
            .expect("send");
        app.poll_start_results();
    };
    let (texts, _) = said(Some("/sessions/work/herdr.sock"), prompt);
    assert_eq!(
        texts,
        [
            "prompt S-1: the agent of S-1 is in the Herdr session work; go on there",
            "S-1 的消息：S-1 的 Agent 在 Herdr 会话 work 里；请到那里操作",
        ]
    );
}

/// It links to what is here, where the ids of the other session mean nothing.
#[test]
fn the_link_form_does_not_offer_the_ids_of_another_session() {
    for (socket, known) in [
        (None, ["w7", "w7:t3", "w7:p3", "dev"]),
        (Some("/sessions/work/herdr.sock"), [""; 4]),
    ] {
        let mut app = board(socket);
        press(&mut app, &[KeyCode::Char('L')]);
        let form = app.view.link_form.clone().expect("the form");
        assert_eq!([form.workspace, form.tab, form.pane, form.agent], known);
        // Nothing was entered yet, so there is nothing to ask about.
        press(&mut app, &[KeyCode::Esc]);
        assert!(app.view.link_form.is_none(), "{socket:?}");
    }
}
