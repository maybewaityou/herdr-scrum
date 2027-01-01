//! What the board says about its actions and reloads, in both languages.
//! `refusal_tests` has what it says when a guard refuses something.

use crossterm::event::{KeyCode, KeyModifiers};

use super::App;
use super::test_support::*;
use crate::config::Config;
use crate::domain::{Assignment, Status, Waiting};
use crate::service::auto_review::Notice;
use crate::tui::app::{Keymap, SpawnKind, StartResult, WorkerUpdate};
use crate::tui::ui;

/// A board with S-1 in the backlog, S-2 and S-3 In Progress and S-4 in Review.
fn board() -> App {
    let mut app = test_app();
    let board = app.board.id;
    let statuses = [Status::Ready, Status::InProgress, Status::Review];
    for (index, steps) in [0, 2, 2, 3].into_iter().enumerate() {
        let new = sample_new_item("work");
        app.store.create_item(board, &new, None).expect("item");
        for status in &statuses[..steps] {
            let key = format!("S-{}", index + 1);
            app.store.move_item(board, &key, *status).expect("move");
        }
    }
    load_all_items(&mut app);
    app
}

/// What the board says after `act`, in English and in Chinese, and whether it is an
/// error.
fn said(act: impl Fn(&mut App)) -> ([String; 2], bool) {
    let say = || {
        let mut app = board();
        act(&mut app);
        (app.view.status.to_string(), app.view.status_is_error)
    };
    let (english, is_error) = say();
    let (chinese, _) = ui::in_chinese(say);
    ([english, chinese], is_error)
}

/// Select an item, then press these keys.
fn keys(item: &str, codes: &[KeyCode]) -> impl Fn(&mut App) {
    move |app| {
        app.select_item(item);
        for code in codes {
            app.handle_key(*code, KeyModifiers::NONE);
        }
    }
}

#[test]
fn what_an_action_came_to() {
    use KeyCode::{Char, Enter, Esc};
    let cases: [(&str, &[KeyCode], [&str; 2]); 9] = [
        ("S-1", &[Char('t'), Esc], ["standup closed", "已关闭站会"]),
        ("S-1", &[Enter, Esc], ["details closed", "已关闭详情"]),
        (
            "S-1",
            &[Char('n')],
            ["new item: type a title", "新建工作项：请输入标题"],
        ),
        // The first move that the picker offers.
        (
            "S-1",
            &[Char('m'), Enter],
            ["S-1 -> Ready", "S-1 已移到“就绪”"],
        ),
        (
            "S-1",
            &[Char(' '), Char('A')],
            ["archived 1 item(s)", "已归档 1 个工作项"],
        ),
        (
            "S-1",
            &[Char('[')],
            [
                "S-1 is already at the top of its priority group",
                "S-1 已在同一优先级组的最上面",
            ],
        ),
        (
            "S-2",
            &[Char('b'), Char('x'), Enter],
            ["S-2 blocked", "已阻塞 S-2"],
        ),
        (
            "S-4",
            &[Char('d'), Char('n')],
            ["done cancelled", "已取消接受"],
        ),
        (
            "S-1",
            &[Char('V'), KeyCode::Down, Enter],
            ["viewing: All items", "正在查看：全部工作项"],
        ),
    ];
    for (item, codes, texts) in cases {
        assert_eq!(said(keys(item, codes)), (texts.map(String::from), false));
    }
}

#[test]
fn why_a_key_did_nothing() {
    use KeyCode::{Char, Enter};
    let cases: [(&str, &[KeyCode], [&str; 2]); 5] = [
        (
            "S-1",
            &[Char('d')],
            [
                "S-1 is Backlog; Done can only be accepted from Review",
                "S-1 处于“待办”状态；只有“评审”状态的工作项可以接受为“完成”",
            ],
        ),
        (
            "S-2",
            &[Char('u')],
            [
                "S-2 is In Progress; only Blocked items can be unblocked",
                "S-2 处于“进行中”状态；只有“阻塞”状态的工作项可以解除阻塞",
            ],
        ),
        (
            "S-2",
            &[Char('p')],
            [
                "S-2 has no linked agent; press s to start it or L to link one",
                "S-2 没有关联 Agent；请按 s 启动，或按 L 关联一个",
            ],
        ),
        (
            "S-1",
            &[Char('n'), KeyCode::BackTab, Enter],
            ["new item: title is required", "新建工作项：必须填写标题"],
        ),
        ("S-1", &[Char('X')], ["no active sprint", "无活跃冲刺"]),
    ];
    for (item, codes, texts) in cases {
        assert_eq!(said(keys(item, codes)), (texts.map(String::from), true));
    }
}

/// The CLI and the logs have the same error, so it can be looked up.
#[test]
fn an_error_from_elsewhere_keeps_its_words() {
    let ([english, chinese], is_error) = said(keys("S-1", &[KeyCode::Char('D')]));
    assert!(is_error);
    let error = english.strip_prefix("diff: ").expect("the prefix");
    assert!(error.is_ascii() && !error.is_empty(), "{error}");
    assert_eq!(chinese, format!("改动：{error}"));
}

#[test]
fn a_sync_notice_of_a_waiting_agent_names_the_keys_from_the_config() {
    let mut app = test_app();
    let keys: std::collections::HashMap<String, String> = [("focus", "g"), ("review", "x")]
        .map(|(name, key)| (name.to_string(), key.to_string()))
        .into();
    app.view.keymap = Keymap::from_config(&keys);
    let waiting = Waiting {
        assignment: Assignment::Review,
        agent: "codex".to_string(),
        repo: "~/demo".to_string(),
    };
    let notice = Notice::Stopped {
        key: "S-1".to_string(),
        why: waiting.to_string(),
    };
    let said = app.problem_notices(&[notice]);
    assert_eq!(said.len(), 1);
    assert!(said[0].contains("(`g` on the board)"), "{}", said[0]);
    assert!(said[0].contains("(`x`)"), "{}", said[0]);
    assert!(!said[0].contains("(`f`"), "{}", said[0]);
    let chinese = ui::in_chinese(|| {
        let notice = Notice::Stopped {
            key: "S-1".to_string(),
            why: waiting.to_string(),
        };
        app.problem_notices(&[notice])[0].to_string()
    });
    assert!(chinese.contains("看板上按 `g`"), "{chinese}");
    assert!(chinese.contains("（`x`）"), "{chinese}");
}

#[test]
fn what_a_reload_has_to_say() {
    let notice = |script: &str| {
        // The error has the path of Herdr.
        let dir = tempfile::tempdir().expect("dir");
        let say = || {
            herdr_running(dir.path(), script);
            let mut app = board();
            app.config = toml::from_str::<Config>("[wip_limits]\nin_progress = 1").unwrap();
            app.reload();
            app.view.notice.to_string()
        };
        [say(), ui::in_chinese(say)]
    };

    let idle = r#"echo '{"result":{"agents":[]}}'"#;
    assert_eq!(
        notice(idle),
        ["WIP over: In Progress 2/1", "超过 WIP 上限：进行中 2/1"]
    );

    let [english, chinese] = notice("echo 'no server' >&2; exit 1");
    let error = english.strip_prefix("agents: ").expect("the prefix");
    assert!(error.contains("no server"), "{error}");
    assert_eq!(chinese, format!("读取 Agent：{error}"));
}

/// All items but S-1 are assigned to `mini`, and S-4 goes back from Review.
#[test]
fn too_much_work_on_another_machine_is_said_with_its_name() {
    let dir = tempfile::tempdir().expect("dir");
    let say = || {
        herdr_running(dir.path(), r#"echo '{"result":{"agents":[]}}'"#);
        let mut app = board();
        let limits = "[wip_limits]\nin_progress = 1\nreview = 0\n[wip_limits.machines]\nmini = 2";
        app.config = toml::from_str::<Config>(limits).unwrap();
        let theirs = ["S-2", "S-3", "S-4"].map(String::from);
        let board = app.board.id;
        app.store
            .assign_items(board, &theirs, Some("mini"))
            .unwrap();
        app.reload();
        let before = app.view.notice.to_string();

        app.select_item("S-4");
        app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE);
        let options = &app.view.move_picker.as_ref().expect("picker").options;
        let target = options.iter().position(|to| *to == Status::InProgress);
        app.view.move_picker.as_mut().unwrap().selected = target.expect("a legal move");
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        let moved = app.view.status.to_string();
        app.reload();
        [before, moved, app.view.notice.to_string()]
    };
    assert_eq!(
        say(),
        [
            "WIP over: Review 1/0",
            "S-4 -> In Progress · In Progress has 3 item(s) on mini; the WIP limit there is 2",
            "WIP over: In Progress mini 3/2",
        ]
    );
    assert_eq!(
        ui::in_chinese(say),
        [
            "超过 WIP 上限：评审 1/0",
            "S-4 已移到“进行中” · “进行中”有 3 个工作项在 mini 上；那里的 WIP 上限是 2",
            "超过 WIP 上限：进行中 mini 3/2",
        ]
    );
}

/// The board warns when an agent started by `s` makes it one item too many.
#[test]
fn starting_past_the_limit_warns_in_both_languages() {
    let say = || {
        let mut app = test_app();
        app.config = toml::from_str::<Config>("[wip_limits]\nin_progress = 1").unwrap();
        let board = app.board.id;
        for title in ["first", "second"] {
            app.store
                .create_item(board, &sample_new_item(title), None)
                .unwrap();
        }
        for key in ["S-1", "S-2"] {
            app.store.move_item(board, key, Status::Ready).unwrap();
            app.store.move_item(board, key, Status::InProgress).unwrap();
        }
        app.starting.insert("S-2".to_string(), SpawnKind::Start);
        app.start_tx
            .send(WorkerUpdate::Finished(Box::new(StartResult {
                key: "S-2".to_string(),
                kind: SpawnKind::Start,
                outcome: Ok(Some(outcome("S-2"))),
                warnings: Vec::new(),
            })))
            .unwrap();
        app.poll_start_results();
        (app.view.status.to_string(), app.view.status_is_error)
    };
    let (english, is_error) = say();
    let (chinese, _) = ui::in_chinese(say);
    assert_eq!(
        (english, is_error),
        (
            "started S-2 as scrum-s-1 · In Progress has 2 item(s); the WIP limit is 1".to_string(),
            false
        )
    );
    assert_eq!(
        chinese,
        "已为 S-2 启动 Agent scrum-s-1 · “进行中”有 2 个工作项；WIP 上限是 1"
    );
}

/// The same when `u` returns an item to In Progress.
#[test]
fn unblocking_past_the_limit_warns_in_both_languages() {
    let say = || {
        let mut app = test_app();
        app.config = toml::from_str::<Config>("[wip_limits]\nin_progress = 1").unwrap();
        let board = app.board.id;
        for title in ["first", "second"] {
            app.store
                .create_item(board, &sample_new_item(title), None)
                .unwrap();
        }
        for key in ["S-1", "S-2"] {
            app.store.move_item(board, key, Status::Ready).unwrap();
            app.store.move_item(board, key, Status::InProgress).unwrap();
        }
        app.store.block_item(board, "S-2", None, None).unwrap();
        load_all_items(&mut app);
        app.select_item("S-2");
        for key in ['u', 'x'] {
            app.handle_key(KeyCode::Char(key), KeyModifiers::NONE);
        }
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        (app.view.status.to_string(), app.view.status_is_error)
    };
    let (english, is_error) = say();
    let (chinese, _) = ui::in_chinese(say);
    assert_eq!(
        (english, is_error),
        (
            "S-2 unblocked · In Progress has 2 item(s); the WIP limit is 1".to_string(),
            false
        )
    );
    assert_eq!(
        chinese,
        "已解除 S-2 的阻塞 · “进行中”有 2 个工作项；WIP 上限是 1"
    );
}

/// A machine counts what was dispatched to it on the board as well.
#[test]
fn work_on_its_way_counts_in_the_status_line() {
    use crate::domain::dispatch::{NewDispatch, StartPayload};
    use crate::store::connect_to_sample_hub;
    use crate::test_dispatch::TestDispatch;

    let dir = tempfile::tempdir().expect("dir");
    let say = || {
        herdr_running(dir.path(), r#"echo '{"result":{"agents":[]}}'"#);
        let mut app = board();
        connect_to_sample_hub(&mut app.store);
        let board_id = app.board.id;
        app.store.share_board(board_id, "b_1").unwrap();
        let air = ["S-2", "S-3"].map(String::from);
        app.store.assign_items(board_id, &air, Some("air")).unwrap();
        let mut new = sample_new_item("on its way");
        new.machine = Some("air".to_string());
        let sent = app.store.create_item(board_id, &new, None).unwrap();
        app.store
            .move_item(board_id, &sent.key, Status::Ready)
            .unwrap();
        let start = TestDispatch {
            key: sent.key,
            ..TestDispatch::default()
        };
        let start: StartPayload = serde_json::from_value(start.start()).unwrap();
        app.store
            .in_one_transaction(|handling| {
                handling.dispatch(NewDispatch {
                    board_id,
                    machine: "air",
                    start: &start,
                    file: None,
                    replaces: None,
                    turn: None,
                })
            })
            .expect("dispatch");
        let limits = "[wip_limits]\nin_progress = 5\n[wip_limits.machines]\nair = 2";
        app.config = toml::from_str::<Config>(limits).unwrap();
        app.reload();
        app.view.notice.to_string()
    };
    assert_eq!(say(), "WIP over: In Progress air 3/2");
    assert_eq!(ui::in_chinese(say), "超过 WIP 上限：进行中 air 3/2");
}
