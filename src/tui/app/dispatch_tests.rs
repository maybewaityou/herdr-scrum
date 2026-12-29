//! `s` for items that are assigned to another Machine, up to the confirmation. What comes
//! after that needs a Hub: `tests/integration/dispatching.rs` goes on from there.

use crossterm::event::{KeyCode, KeyModifiers};
use jiff::Timestamp;

use super::App;
use super::test_support::*;
use crate::config::Config;
use crate::domain::dispatch::{DispatchEnd, NewDispatch, StartPayload};
use crate::domain::{Message, Status, event_note};
use crate::service::DispatchOutcome;
use crate::store::{NewQueuedStart, connect_to_sample_hub};
use crate::test_dispatch::TestDispatch;
use crate::tui::app::{PlannedOutcome, SpawnKind, StartResult, WorkerUpdate};
use crate::tui::ui::{self, StatusText};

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
        handling.record_dispatch(&dispatched, &start)?;
        Ok(dispatched)
    });
    let id = dispatched.expect("dispatch").id;
    app.reload();
    app.select_item("S-1");
    id
}

/// Press the button of the form.
fn confirm(app: &mut App) {
    press(app, KeyCode::Tab);
    press(app, KeyCode::Tab);
    press(app, KeyCode::Enter);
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

/// What the card of the item says about its start.
fn start_of(app: &App, key: &str) -> String {
    let queue = app.store.start_queue(app.board.id).expect("queue");
    let queued = queue.into_iter().find(|(queued, _)| queued == key);
    queued.map_or_else(String::new, |(_, queued)| queued.standing().to_string())
}

/// `studio` is Offline. That is nothing that the human has to deal with now.
#[test]
fn an_item_for_a_machine_that_is_offline_waits_until_it_is_back() {
    let mut app = board();
    app.view.show_details = true;
    assign(&mut app, &["S-2"], "studio");
    app.select_item("S-2");
    press(&mut app, KeyCode::Char('s'));
    assert_shown(&app, &["waits until studio is online", "[ Queue ]"]);
    ui::in_chinese(|| assert_shown(&app, &["等 studio 上线", "[ 排队 ]"]));
    confirm(&mut app);
    assert!(app.view.start_form.is_none() && !app.view.status_is_error);
    let status = app.view.status.to_string();
    assert_eq!(status, "queued to start by itself: S-2");
    app.reload();
    app.select_item("S-2");
    let waits = "queued to start on studio · waits until it is online";
    assert_shown(&app, &["once studio is online", waits]);
    assert!(!shown(&app).contains("your turn"));
    ui::in_chinese(|| assert_shown(&app, &["排队等待在 studio 上启动 · 等它上线"]));

    // It says so again, and can be taken out. It still belongs to that machine then.
    press(&mut app, KeyCode::Char('s'));
    let dialog = "every dependency is Done";
    assert_shown(&app, &["Waiting to be started", "Machine", dialog]);
    ui::in_chinese(|| {
        let dialog = "所有依赖完成，并且 studio 在线、有空位以后";
        assert_shown(&app, &["等待启动", dialog, "仍然分配给 studio"]);
    });
    press(&mut app, KeyCode::Char('c'));
    press(&mut app, KeyCode::Char('y'));
    let status = app.view.status.to_string();
    assert_eq!(status, "S-2: taken out of the queue; it stays Ready");
    assert_eq!(start_of(&app, "S-2"), "");
    let item = app.store.get_item(app.board.id, "S-2").unwrap().unwrap();
    assert_eq!(item.machine.as_deref(), Some("studio"));
}

/// Whoever is not there yet cannot get anything, and waiting may never end.
#[test]
fn an_item_that_no_machine_could_get_is_refused() {
    let mut app = board();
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

/// The items were assigned before the human excluded their Machine. `mini` is this computer.
#[test]
fn an_item_does_not_start_on_an_excluded_machine() {
    let mut app = board();
    assign(&mut app, &["S-3"], "mini");
    let settings = "[machines.air]\nassign = false\n[machines.mini]\nassign = false\n";
    app.config = toml::from_str(settings).expect("config");
    let english = |key: &str, machine: &str| {
        format!(
            "{key} cannot be started on {machine}, which gets no new items: `[machines.{machine}] \
             assign = false` in config.toml; press M to choose another machine"
        )
    };
    let chinese = |key: &str, machine: &str| {
        format!(
            "{key} 不能在 {machine} 上启动，不给它分配新的工作项：配置里写了 \
             `[machines.{machine}] assign = false`；按 M 可以换一台机器"
        )
    };
    for (key, machine) in [("S-1", "air"), ("S-3", "mini")] {
        app.select_item(key);
        let texts = both(&mut app, |app| {
            press(app, KeyCode::Char('s'));
            app.view.status.to_string()
        });
        assert_eq!(texts, [english(key, machine), chinese(key, machine)]);
        assert!(app.view.status_is_error && app.view.start_form.is_none());
    }

    // It is excluded while the form is open.
    app.config = Config::default();
    app.select_item("S-1");
    press(&mut app, KeyCode::Char('s'));
    assert!(app.view.start_form.is_some());
    app.config = toml::from_str(settings).expect("config");
    confirm(&mut app);
    let status = app.view.status.to_string();
    assert_eq!(status, format!("start: {}", english("S-1", "air")));
    assert_eq!(start_of(&app, "S-1"), "");
}

/// Nobody has said where it is to start, and it cannot be here.
#[test]
fn the_queue_chooses_for_an_item_without_a_machine_if_this_computer_is_excluded() {
    let mut app = board();
    let joined = ["m_air".to_string()];
    app.store.keep_machines("b_1", &joined).expect("joined");
    app.config = toml::from_str("[machines.mini]\nassign = false\n").expect("config");
    app.select_item("S-3");
    press(&mut app, KeyCode::Char('s'));
    let form = app.view.start_form.as_ref().expect("the form");
    let PlannedOutcome::Queued(queued) = &form.plan[0].outcome else {
        panic!("{:?}", form.plan);
    };
    let chosen = queued.chosen().expect("up to the queue").to_string();
    assert_eq!(chosen, "air, chosen by the queue");
}

/// S-1 is assigned to `air`, and S-3 is for this computer, `mini`. Nobody has said how hard they are.
#[test]
fn an_item_does_not_start_on_a_machine_that_only_takes_easier_ones() {
    let mut app = board();
    let settings =
        "[machines.air]\nmax_difficulty = \"easy\"\n[machines.mini]\nmax_difficulty = \"easy\"\n";
    app.config = toml::from_str(settings).expect("config");
    for (key, machine) in [("S-1", "air"), ("S-3", "mini")] {
        app.select_item(key);
        let texts = both(&mut app, |app| {
            press(app, KeyCode::Char('s'));
            app.view.status.to_string()
        });
        let setting = format!("`[machines.{machine}] max_difficulty = \"easy\"`");
        assert_eq!(
            texts,
            [
                format!(
                    "{key} is medium by default, and {machine} only takes items up to easy: \
                     {setting} in config.toml; change the difficulty of the item or this setting, \
                     or choose another machine"
                ),
                format!(
                    "{key} 的难度是中等（没有标明），超过了 {machine} 的难度上限（简单）：配置里写了 \
                     {setting}；可以改工作项的难度或这项设置，也可以换一台机器"
                ),
            ]
        );
        assert!(app.view.status_is_error && app.view.start_form.is_none());
    }
}

#[test]
fn an_item_that_starts_elsewhere_says_so_and_cannot_be_started_again() {
    let mut app = board();
    app.view.show_details = true;
    let id = dispatch(&mut app);
    assert_shown(&app, &["▣ air · starting", "starting on air"]);
    ui::in_chinese(|| assert_shown(&app, &["▣ air · 启动中", "正在 air 上启动"]));

    press(&mut app, KeyCode::Char('s'));
    assert!(app.view.start_form.is_none());
    let cancel = "the item stays Ready and assigned to air";
    assert_shown(&app, &["Starting on another machine", "Machine", cancel]);
    ui::in_chinese(|| assert_shown(&app, &["正在另一台机器上启动", "仍然分配给 air"]));
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.view.status.to_string(), "S-1: the start goes on");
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

fn dispatched(key: &str, warning: Option<&str>) -> (String, Result<DispatchOutcome, String>) {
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
        earlier_work: None,
        warning: warning.map(str::to_string),
    };
    (key.to_string(), Ok(outcome))
}

#[test]
fn the_board_says_what_has_become_of_the_dispatches() {
    let mut app = board();
    let failed = ("S-3".to_string(), Err("no such\nbranch".to_string()));
    let mut told = |results: Vec<_>| {
        let texts = both(&mut app, |app| {
            let (results, warnings) = (results.clone(), Vec::new());
            let update = WorkerUpdate::Dispatched {
                results,
                waiting: Vec::new(),
                warnings,
            };
            app.start_tx.send(update).expect("send");
            app.poll_start_results();
            app.view.status.to_string()
        });
        (texts, app.view.status_is_error)
    };
    assert_eq!(
        told(vec![
            dispatched("S-1", None),
            dispatched("S-2", Some("a note"))
        ]),
        (
            [
                "dispatched to air: S-1, S-2 · a note".to_string(),
                "已派发给 air：S-1, S-2 · a note".to_string(),
            ],
            false
        )
    );
    let (texts, is_error) = told(vec![dispatched("S-1", None), failed]);
    assert!(is_error);
    assert!(texts[0].starts_with("start S-3: no such"), "{}", texts[0]);
    assert!(
        texts[0].ends_with(" · dispatched to air: S-1"),
        "{}",
        texts[0]
    );
}

/// S-1 and S-2 go to `air`, and the agent of S-3 starts on this computer. Neither result hides
/// the other one.
#[test]
fn starts_here_and_elsewhere_are_reported_together() {
    let begin = || {
        let mut app = board();
        for (key, kind) in [
            ("S-1", SpawnKind::Dispatch),
            ("S-2", SpawnKind::Dispatch),
            ("S-3", SpawnKind::Start),
        ] {
            app.starting.insert(key.to_string(), kind);
        }
        app.view.info(StatusText::verbatim("starting"));
        app
    };
    let tell = |app: &mut App, update| {
        app.start_tx.send(update).expect("send");
        app.poll_start_results();
        (app.view.status.to_string(), app.view.status_is_error)
    };
    let elsewhere = || {
        let failed = ("S-2".to_string(), Err("no such branch".to_string()));
        WorkerUpdate::Dispatched {
            results: vec![dispatched("S-1", None), failed],
            waiting: Vec::new(),
            warnings: Vec::new(),
        }
    };
    let here = |outcome| {
        WorkerUpdate::Finished(Box::new(StartResult {
            key: "S-3".to_string(),
            kind: SpawnKind::Start,
            outcome,
            warnings: Vec::new(),
        }))
    };
    let started = || here(Ok(Some(outcome("S-3"))));
    let first = "start S-2: no such branch · dispatched to air: S-1";
    let all = format!("{first} · started S-3 as scrum-s-1");

    // A setup here can take minutes.
    let mut app = begin();
    assert_eq!(tell(&mut app, elsewhere()), (first.to_string(), true));
    assert_eq!(tell(&mut app, started()), (all.clone(), true));

    let mut app = begin();
    assert_eq!(tell(&mut app, started()), ("starting".to_string(), false));
    assert_eq!(tell(&mut app, elsewhere()), (all.clone(), true));

    // Whoever has something open sees it once, after that.
    let mut app = begin();
    app.view.help_open = true;
    tell(&mut app, elsewhere());
    tell(&mut app, started());
    app.view.help_open = false;
    app.view.info(StatusText::verbatim(""));
    app.show_waiting_reports();
    assert_eq!(app.view.status.to_string(), all);

    // It was cancelled, and the status line says so already.
    let mut app = begin();
    let update = WorkerUpdate::Dispatched {
        results: vec![dispatched("S-1", None), dispatched("S-2", None)],
        waiting: Vec::new(),
        warnings: Vec::new(),
    };
    let told = tell(&mut app, update);
    assert_eq!(told, ("dispatched to air: S-1, S-2".to_string(), false));
    app.view.info(StatusText::verbatim("S-3 is cancelled"));
    let told = tell(&mut app, here(Ok(None)));
    assert_eq!(told, ("S-3 is cancelled".to_string(), false));
}

#[test]
fn a_start_on_another_machine_can_be_called_off_until_its_agent_works() {
    let mut app = board();
    let id = dispatch(&mut app);
    press(&mut app, KeyCode::Char('s'));
    press(&mut app, KeyCode::Char('c'));
    assert_shown(&app, &["Cancel the start?"]);
    press(&mut app, KeyCode::Char('y'));
    let status = app.view.status.to_string();
    let cancelled = "S-1: start cancelled; it stays Ready and assigned to air";
    assert_eq!(status, cancelled);
    assert!(app.store.starting_dispatches().expect("look up").is_empty());
    app.reload();
    app.select_item("S-1");
    assert_shown(&app, &["▣ air"]);
    assert!(!shown(&app).contains("starting"));
    // It can be started once more, and that is another Dispatch.
    let again = dispatch(&mut app);
    assert_ne!(again, id);

    // The agent starts while the dialog is open.
    press(&mut app, KeyCode::Char('s'));
    press(&mut app, KeyCode::Char('c'));
    let started = app
        .store
        .in_one_transaction(|handling| handling.dispatch_started(&again));
    started.expect("started");
    app.reload();
    assert_shown(&app, &["The start is over", "its agent works on air"]);
    press(&mut app, KeyCode::Char('y'));
    assert!(app.view.round_dialog.is_some(), "nothing is asked any more");
    let item = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
    assert!(app.store.open_dispatch(item.id).expect("look up").is_some());
}

/// S-1 is dispatched from the queue while the human looks at its place there.
#[test]
fn an_item_that_leaves_the_queue_for_its_machine_is_followed_there() {
    let mut app = board();
    let queue = |app: &mut App| {
        let request = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: None,
        };
        let keys = ["S-1".to_string()];
        let queued = app.store.queue_starts(app.board.id, &keys, request);
        let id = queued.expect("queue")[0].1.id;
        app.reload();
        app.select_item("S-1");
        id
    };
    let send = |app: &mut App, turn: i64| {
        let start: StartPayload = serde_json::from_value(TestDispatch::default().start()).unwrap();
        let new = NewDispatch {
            board_id: app.board.id,
            machine: "air",
            start: &start,
            file: None,
            replaces: None,
            turn: Some(turn),
        };
        let sent = app.store.in_one_transaction(|it| it.dispatch(new));
        sent.expect("dispatch")
    };
    let turn = queue(&mut app);
    assert_shown(&app, &["next on air"]);
    ui::in_chinese(|| assert_shown(&app, &["air 有空位就启动"]));
    press(&mut app, KeyCode::Char('s'));
    press(&mut app, KeyCode::Char('c'));
    send(&mut app, turn);
    app.reload();
    assert_shown(&app, &["Starting on another machine"]);
    // They were asked about the queue.
    let dialog = app.view.round_dialog.as_ref().expect("the dialog");
    assert!(!dialog.confirms);
    press(&mut app, KeyCode::Char('c'));
    press(&mut app, KeyCode::Char('y'));
    assert!(app.store.starting_dispatches().expect("look up").is_empty());

    // The same in the moment in which they press `y`.
    let turn = queue(&mut app);
    press(&mut app, KeyCode::Char('s'));
    press(&mut app, KeyCode::Char('c'));
    send(&mut app, turn);
    press(&mut app, KeyCode::Char('y'));
    assert!(app.store.starting_dispatches().expect("look up").is_empty());
    let status = app.view.status.to_string();
    assert_eq!(status, "S-1: taken out of the queue; it stays Ready");
}

/// The list of the Machines is a minute old at times, so pressing the key again helps.
#[test]
fn a_machine_that_nobody_has_connected_gets_nothing() {
    let mut app = board();
    assign(&mut app, &["S-1"], "vps");
    let link = app.store.hub().expect("hub").expect("connected");
    let vps = link.presence("vps", Timestamp::now());
    assert_eq!(vps, crate::domain::Presence::NeverConnected);
    app.select_item("S-1");
    let texts = both(&mut app, |app| {
        press(app, KeyCode::Char('s'));
        assert!(app.view.status_is_error && app.view.start_form.is_none());
        app.view.status.to_string()
    });
    assert_eq!(
        texts,
        [
            "S-1 cannot be started on vps: nobody has used its connection code yet",
            "S-1 不能在 vps 上启动：它的连接码还没有人用过",
        ]
    );
}

/// `s` for another Machine warns once for it when what it gives it goes past its limit.
#[test]
fn dispatching_past_the_limit_warns_once_for_that_machine() {
    let say = || {
        let mut app = board();
        app.config = toml::from_str::<Config>("[wip_limits]\nin_progress = 1").unwrap();
        let board_id = app.board.id;
        for key in ["S-1", "S-2"] {
            let dispatch = TestDispatch {
                key: key.to_string(),
                ..TestDispatch::default()
            };
            let start: StartPayload = serde_json::from_value(dispatch.start()).unwrap();
            let new = NewDispatch {
                board_id,
                machine: "air",
                start: &start,
                file: None,
                replaces: None,
                turn: None,
            };
            let dispatched = app
                .store
                .in_one_transaction(|handling| handling.dispatch(new));
            dispatched.expect("dispatch");
        }
        for key in ["S-1", "S-2"] {
            app.starting.insert(key.to_string(), SpawnKind::Dispatch);
        }
        app.start_tx
            .send(WorkerUpdate::Dispatched {
                results: vec![dispatched("S-1", None), dispatched("S-2", None)],
                waiting: Vec::new(),
                warnings: Vec::new(),
            })
            .unwrap();
        app.poll_start_results();
        (app.view.status.to_string(), app.view.status_is_error)
    };
    let (english, is_error) = say();
    let (chinese, _) = ui::in_chinese(say);
    assert_eq!(
        (english, is_error),
        (
            "dispatched to air: S-1, S-2 · air has 2 item(s) In Progress or on their way; \
             the WIP limit there is 1"
                .to_string(),
            false
        )
    );
    assert_eq!(
        chinese,
        "已派发给 air：S-1, S-2 · air 上有 2 个工作项在进行中或已派出；那里的 WIP 上限是 1"
    );
}
