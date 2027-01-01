//! The keys of the board on an item whose agent is in another Herdr session, or was in
//! one that has ended. There, its ids are those of somebody else.

use std::fs;
use std::os::unix::net::UnixListener;
use std::path::Path;

use crossterm::event::{KeyCode, KeyModifiers};

use super::agents::accepted;
use super::forms::NoteAction;
use super::item_moves::UndoMove;
use super::test_support::*;
use super::{App, SpawnKind, StartResult, WorkerUpdate};
use crate::config::Config;
use crate::domain::Status;
use crate::herdr::Herdr;
use crate::service::{MoveOptions, MoveOutcome, StartOutcome, move_one, release_items};
use crate::store::link_in_session;
use crate::tui::ui;

const HINT: [&str; 2] = [
    "the tab of S-1 stays open in the Herdr session work",
    "S-1 的标签页留在 Herdr 会话 work 里，没有关闭",
];

/// What the human does on the board.
type Keys<'a> = &'a dyn Fn(&mut App);

/// Where the agent of S-1 was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Session {
    This,
    /// Another one, `work`.
    Work,
    /// The same, which does not exist any more.
    WorkUntilItEnded,
}

impl Session {
    /// Its socket, if it is not this one. The session exists for as long as the listener.
    fn open(self, dir: &Path) -> (Option<String>, Option<UnixListener>) {
        if self == Self::This {
            return (None, None);
        }
        let socket = dir.join("sessions/work/herdr.sock");
        fs::create_dir_all(socket.parent().expect("a directory")).expect("mkdir");
        let _ = fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).expect("listen");
        let socket = socket.to_string_lossy().into_owned();
        (Some(socket), (self == Self::Work).then_some(listener))
    }
}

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
fn said(session: Session, act: impl Fn(&mut App)) -> ([String; 2], [bool; 2]) {
    let (texts, calls) = said_and_called(session, act);
    let is_called = ["tab close w7:t3", "report-metadata w7"].map(|call| calls.contains(call));
    (texts, is_called)
}

/// The same with everything that Herdr was told.
fn said_and_called(session: Session, act: impl Fn(&mut App)) -> ([String; 2], String) {
    let dir = tempfile::tempdir().expect("dir");
    let (socket, _listener) = session.open(dir.path());
    let log = dir.path().join("log");
    // Without a pane of the board in it, a tab can be closed.
    let no_panes = r#"echo '{"result":{"panes":[]}}'"#;
    let herdr = format!("echo \"$*\" >> '{}'; {no_panes}", log.display());
    let say = || {
        herdr_running(dir.path(), &herdr);
        let mut app = board(socket.as_deref());
        act(&mut app);
        app.view.status.to_string()
    };
    let texts = [say(), ui::in_chinese(say)];
    (texts, fs::read_to_string(&log).unwrap_or_default())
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
    let update = accepted(
        "S-1".to_string(),
        moved,
        &app.view.machine_aliases,
        &app.view.keymap,
    );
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
        let (texts, is_called) = said(Session::Work, act);
        for (text, hint) in texts.iter().zip(HINT) {
            assert!(text.contains(hint), "{name}: {text}");
            assert_eq!(text.matches("work").count(), 1, "{name}: {text}");
        }
        assert_eq!(is_called, [false, false], "{name}");

        for (session, closes) in [(Session::This, true), (Session::WorkUntilItEnded, false)] {
            let (texts, is_called) = said(session, act);
            for (text, hint) in texts.iter().zip(HINT) {
                assert!(!text.is_empty() && !text.contains(hint), "{name}: {text}");
            }
            assert_eq!(is_called, [closes, closes], "{name} {session:?}");
        }
    }
}

fn mark(app: &mut App) {
    let marked = app.store.set_always_worktree(app.board.id, "S-1", true);
    marked.expect("mark");
    load_all_items(app);
}

/// Its workspace belongs to its worktree, which the human may want to keep.
#[test]
fn an_item_that_always_has_a_worktree_keeps_its_tab_on_a_shared_board() {
    use KeyCode::Char;
    let ways: [(&str, Keys); 6] = [
        ("move", &move_to_ready),
        ("batch move", &|app| {
            app.submit_batch_move(vec!["S-1".to_string()], Status::Ready);
        }),
        ("unlink", &|app| press(app, &[Char('U'), Char('y')])),
        ("archive", &|app| {
            press(app, &[Char(' '), Char('A'), Char('y')]);
        }),
        ("close the sprint", &|app| app.confirm_close_sprint()),
        ("reload", &reload_overdue),
    ];
    for (name, act) in ways {
        let (_, [is_closed, _]) = said(Session::This, act);
        assert!(is_closed, "{name}: as the board says");
        let (_, is_called) = said(Session::This, |app| {
            mark(app);
            act(app);
        });
        assert_eq!(is_called, [false, true], "{name}");
    }
}

/// The workspace of another item on a shared board only has the summary.
#[test]
fn an_item_that_always_has_a_worktree_shows_on_its_workspace() {
    let ways: [(&str, Keys); 3] = [
        ("link", &|app| {
            app.select_item("S-1");
            app.open_link_form();
            app.submit_link();
        }),
        ("block", &|app| {
            app.select_item("S-1");
            app.open_note_form(NoteAction::Block);
            app.submit_note();
        }),
        // Only what the board does once the worker has accepted it.
        ("accept", &|app| {
            let moved = Ok(MoveOutcome::default());
            let update = accepted(
                "S-1".to_string(),
                moved,
                &app.view.machine_aliases,
                &app.view.keymap,
            );
            app.start_tx.send(update).expect("send");
            app.poll_start_results();
        }),
    ];
    for (name, act) in ways {
        for is_marked in [false, true] {
            let (texts, calls) = said_and_called(Session::This, |app| {
                if is_marked {
                    mark(app);
                }
                act(app);
            });
            assert!(calls.contains("pane report-metadata w7:p3 "), "{texts:?}");
            let shows = calls.contains("workspace report-metadata w7 ");
            assert_eq!(shows, is_marked, "{name}: {calls}");
        }
    }
}

/// A start or a rework from here takes the item over.
#[test]
fn a_new_agent_leaves_the_tab_of_the_old_one_open() {
    let (texts, _) = said(Session::Work, |app| {
        let item = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
        let started = StartOutcome {
            left_open: release_items(&Herdr::new(), &app.store, &app.board, &[item], &app.config),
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
    let (texts, _) = said(Session::Work, focus);
    assert_eq!(
        texts,
        [
            "S-1 is worked on in the Herdr session work",
            "S-1 的 Agent 在 Herdr 会话 work 里",
        ]
    );
    let (texts, _) = said(Session::WorkUntilItEnded, focus);
    assert_eq!(
        texts,
        [
            "S-1: its Herdr session work has ended, and it has no worktree",
            "S-1 所在的 Herdr 会话 work 已结束，它也没有 worktree",
        ]
    );
}

/// The numbers of its tab and its workspace are those of somebody else by now.
#[test]
fn the_focus_goes_to_the_worktree_of_an_item_whose_session_has_ended() {
    let dir = tempfile::tempdir().expect("dir");
    let (socket, _) = Session::WorkUntilItEnded.open(dir.path());
    let log = dir.path().join("log");
    let worktree = r#"{"path":"/wt","branch":"scrum/demo/s-1","is_linked_worktree":true}"#;
    let source = r#"{"source_workspace_id":"w1"}"#;
    let herdr = format!(
        "echo \"$*\" >> '{}'
         echo '{{\"result\":{{\"source\":{source},\"worktrees\":[{worktree}]}}}}'",
        log.display()
    );
    herdr_running(dir.path(), &herdr);
    let mut app = board(socket.as_deref());
    app.board.repo_root = Some(dir.path().to_string_lossy().into_owned());

    press(&mut app, &[KeyCode::Char('f')]);

    let text = "S-1: its agent is not running; reopened its worktree";
    assert_eq!(app.view.status, text);
    let calls = fs::read_to_string(&log).expect("calls");
    let focused: Vec<&str> = calls.lines().filter(|it| it.contains("focus")).collect();
    assert!(
        matches!(focused[..], [call] if call.starts_with("worktree open ")
            && call.contains(" --path /wt ")),
        "{calls}"
    );
}

#[test]
fn a_message_is_refused_with_what_to_do_instead() {
    let prompt = |app: &mut App| {
        let result = crate::service::prompt_item(&mut app.store, &app.board, "S-1", "go on", None);
        let key = "S-1".to_string();
        app.start_tx
            .send(WorkerUpdate::Prompted { key, result })
            .expect("send");
        app.poll_start_results();
    };
    let (texts, _) = said(Session::Work, prompt);
    assert_eq!(
        texts,
        [
            "prompt S-1: the agent of S-1 is in the Herdr session work; go on there",
            "S-1 的消息：S-1 的 Agent 在 Herdr 会话 work 里；请到那里操作",
        ]
    );
    let (texts, _) = said(Session::WorkUntilItEnded, prompt);
    assert_eq!(
        texts,
        [
            "prompt S-1: the agent of S-1 is gone: its Herdr session work has ended; \
             move it to Ready (m), then s starts a new one",
            "S-1 的消息：S-1 的 Agent 已经不在：它所在的 Herdr 会话 work 已结束；\
             请先把它移到“就绪”（m），再按 s 启动新的 Agent",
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

/// How the agent of an item is doing, as its card, its details and the standup say it.
fn agent_states(app: &mut App, agent: &str) -> [Option<String>; 3] {
    let after = |app: &App, label: &str, end: &str| {
        let shown = shown(app);
        let (_, rest) = shown.split_once(label)?;
        rest.split(end).next().map(String::from)
    };
    let card = after(app, "✳ claude", "  ");
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    let details = after(app, &format!("pane=w7:p3 agent={agent} ("), ")");
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
    app.handle_key(KeyCode::Char('t'), KeyModifiers::NONE);
    let standup = after(app, &format!(" · {agent}"), " ");
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
    [card, details, standup]
}

const WAITING: [Option<&str>; 3] = [
    Some(" · blocked"),
    Some("✳ claude · blocked"),
    Some(":blocked"),
];
/// Nobody here knows more about the agent than of what kind it is.
const UNKNOWN: [Option<&str>; 3] = [Some(""), Some("✳ claude"), Some("")];

/// An agent of this session waits for approval in a pane with the number of the one that
/// S-1 has.
#[test]
fn only_an_item_of_this_session_shows_how_its_agent_is_doing() {
    for (session, states) in [
        (Session::This, WAITING),
        (Session::Work, UNKNOWN),
        (Session::WorkUntilItEnded, UNKNOWN),
    ] {
        let dir = tempfile::tempdir().expect("dir");
        let (socket, _listener) = session.open(dir.path());
        herdr_listing(dir.path(), "w7:p3", "blocked");
        let mut app = board(socket.as_deref());
        app.reload();
        app.select_item("S-1");
        let shown = agent_states(&mut app, "dev");
        assert_eq!(
            shown.each_ref().map(Option::as_deref),
            states,
            "{session:?}"
        );
    }
}

/// An older version did not record the session.
#[test]
fn an_item_without_a_session_shows_how_the_agent_in_its_pane_is_doing() {
    let dir = tempfile::tempdir().expect("dir");
    herdr_listing(dir.path(), "w7:p3", "blocked");
    let mut app = board(None);
    let item = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
    link_in_session(&app.store, item.id, None);
    app.reload();
    app.select_item("S-1");
    let shown = agent_states(&mut app, "dev");
    assert_eq!(shown.each_ref().map(Option::as_deref), WAITING);
}

#[test]
fn an_item_that_came_to_review_with_the_end_of_its_session_shows_no_status() {
    let dir = tempfile::tempdir().expect("dir");
    let (socket, _) = Session::WorkUntilItEnded.open(dir.path());
    let socket = socket.expect("a socket");
    herdr_listing(dir.path(), "w7:p3", "blocked");
    let mut app = board(Some(&socket));
    let board = app.board.id;
    app.store
        .backdate_item(board, "S-1", "2026-01-01T00:00:00Z")
        .expect("backdate");
    let moved = app
        .store
        .apply_gone_session(board, &socket, crate::domain::DEFAULT_TEST_LIMIT)
        .expect("sync");
    assert_eq!(moved[0].to, Status::Review);

    app.reload();

    app.select_item("S-1");
    assert!(shown(&app).contains("no report"), "{}", shown(&app));
    let shown = agent_states(&mut app, "dev");
    assert_eq!(shown.each_ref().map(Option::as_deref), UNKNOWN);
}

#[test]
fn of_two_items_with_the_same_pane_only_the_one_of_this_session_shows_its_agent() {
    let dir = tempfile::tempdir().expect("dir");
    let (socket, _listener) = Session::Work.open(dir.path());
    herdr_listing(dir.path(), "w7:p3", "blocked");
    let mut app = board(socket.as_deref());
    let board = app.board.id;
    let item = app.store.create_item(board, &sample_new_item("mine"), None);
    let key = item.expect("item").key;
    app.store
        .move_item(board, &key, Status::Ready)
        .expect("move");
    app.store
        .start_item_link(board, &key, "w7", "w7:p3", Some("w7:t3"), "mate")
        .expect("start");
    app.reload();

    for (text, count) in [("✳ claude", 2), ("✳ claude · blocked", 1)] {
        let shown = shown(&app);
        assert_eq!(shown.matches(text).count(), count, "{text}: {shown}");
    }
    for (key, agent, states) in [("S-1", "dev", UNKNOWN), (&*key, "mate", WAITING)] {
        app.select_item(key);
        let [_, details, standup] = agent_states(&mut app, agent);
        assert_eq!(
            [details.as_deref(), standup.as_deref()],
            states[1..],
            "{key}"
        );
    }
}
