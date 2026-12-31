//! `p`, `f`, `D` and `w` on an item that another machine works on.

use crossterm::event::{KeyCode, KeyModifiers};
use jiff::{SignedDuration, Timestamp};

use super::test_support::*;
use super::{App, WorkerUpdate};
use crate::domain::dispatch::{DispatchEnd, StopReason};
use crate::domain::{Machine, Presence, Status, Undeliverable};
use crate::service::focus_elsewhere::ShownElsewhere;
use crate::service::{PassedOn, Recipient};
use crate::store::dispatched_to_mini;
use crate::test_dispatch::TestDispatch;
use crate::tui::ui;

/// The board of the Main Machine, with an item at `mini`.
fn board() -> (App, TestDispatch) {
    let mut app = test_app();
    let dispatch = dispatched_to_mini(&mut app.store, &app.board);
    show(&mut app);
    (app, dispatch)
}

fn show(app: &mut App) {
    load_all_items(app);
    app.select_item("S-1");
}

fn press(app: &mut App, key: char) {
    app.handle_key(KeyCode::Char(key), KeyModifiers::NONE);
}

/// What the status line says after a key, in English and in Chinese.
fn refused(app: &mut App, key: char) -> [String; 2] {
    let say = |app: &mut App| {
        app.view.clear_status();
        press(app, key);
        assert!(app.view.prompt_form.is_none());
        assert!(app.view.status_is_error, "{}", app.view.status);
        app.view.status.to_string()
    };
    [say(app), ui::in_chinese(|| say(app))]
}

#[test]
fn the_keys_say_where_the_agent_and_its_code_are() {
    let (mut app, _) = board();
    assert_eq!(
        refused(&mut app, 'f'),
        [
            "the agent of S-1 is on mini; run `herdr agent focus scrum-demo-s-1` there",
            "S-1 的 Agent 在机器 mini 上；请到那里运行 `herdr agent focus scrum-demo-s-1`",
        ]
    );
    app.board.repo_root = Some("/nowhere".to_string());
    assert_eq!(
        refused(&mut app, 'D'),
        [
            "the code of S-1 is still on mini; its commits come here with the Completion Report",
            "S-1 的代码还在机器 mini 上；报告完工时，提交才会送到这里",
        ]
    );
}

#[test]
fn an_item_is_returned_to_the_machine_that_has_worked_on_it() {
    let (mut app, _) = board();
    let review = app.store.move_item(app.board.id, "S-1", Status::Review);
    review.expect("move");
    show(&mut app);
    press(&mut app, 'w');
    let form = app.view.rework_form.as_ref().expect("the form");
    assert_eq!(form.recipient, Recipient::Elsewhere("mini".to_string()));
}

#[test]
fn an_agent_that_is_not_at_work_there_gets_no_message() {
    let (mut app, dispatch) = board();
    app.store.unlink_item(app.board.id, "S-1").expect("unlink");
    show(&mut app);
    press(&mut app, 'p');
    assert!(
        app.view.prompt_form.take().is_some(),
        "it is there all the same"
    );
    assert_eq!(
        refused(&mut app, 'f'),
        ["the agent of S-1 is on mini", "S-1 的 Agent 在机器 mini 上"]
    );

    let end = DispatchEnd::Stopped(StopReason::TakenBack);
    let ended = app
        .store
        .in_one_transaction(|handling| handling.end_dispatch(&dispatch.id, &end));
    ended.expect("end");
    show(&mut app);
    assert_eq!(
        refused(&mut app, 'p'),
        [
            "S-1 is not worked on at mini any more: its dispatch is over",
            "S-1 已经不在机器 mini 上做：它的派发已经结束",
        ]
    );
}

#[test]
fn a_message_is_on_its_way_and_comes_back_if_the_agent_does_not_get_it() {
    let (mut app, dispatch) = board();
    app.reload();
    app.select_item("S-1");
    press(&mut app, 'p');
    let form = app.view.prompt_form.take().expect("the form");
    assert_eq!(form.text, "");

    let text = "先提交再继续";
    app.prompt_drafts
        .insert("S-1".to_string(), text.to_string());
    let sent = PassedOn {
        key: "S-1".to_string(),
        agent_name: None,
        machine: "mini".to_string(),
        presence: Presence::Online,
        chars: 6,
        preview: text.to_string(),
    };
    app.start_tx
        .send(WorkerUpdate::PassedOn(sent))
        .expect("send");
    app.poll_start_results();
    assert_eq!(
        app.view.status,
        "sent to mini, where the agent of S-1 works"
    );
    assert!(!app.view.status_is_error && app.prompt_drafts.is_empty());

    let id = app.store.in_one_transaction(|handling| {
        let item = app.view.selected_item().expect("S-1");
        let open = handling.open_dispatch(item.id)?.expect("the dispatch");
        handling.send_prompt(item, &open, text, text)
    });
    id.expect("send");
    let id = app.store.outgoing_messages().expect("list")[0].id.clone();
    app.reload();
    assert_eq!(
        app.view.status,
        "sent to mini, where the agent of S-1 works"
    );
    let recorded = app.store.in_one_transaction(|handling| {
        handling.prompt_not_delivered(&dispatch.id, &id, &Undeliverable::Exited)
    });
    assert!(recorded.expect("record").is_some());
    ui::in_chinese(|| app.reload());
    assert_eq!(
        app.view.status,
        "S-1：机器 mini 没能送到，Agent 已经退出：先提交再继续"
    );
    assert!(app.view.status_is_error);

    // Said once, and the text is there to be sent again.
    app.view.clear_status();
    app.reload();
    assert_eq!(app.view.status, "");
    app.select_item("S-1");
    press(&mut app, 'p');
    assert_eq!(app.view.prompt_form.take().expect("the form").text, text);

    // Whoever opens the board later finds it in the history.
    app.last_undelivered = None;
    app.view.clear_status();
    app.reload();
    assert_eq!(app.view.status, "");
}

/// `mini` was heard from `ago`.
fn hear_from_mini(app: &mut App, ago: SignedDuration) {
    let now = Timestamp::now();
    let machines = ["mac", "mini"].map(|name| Machine {
        id: format!("m_{name}"),
        name: name.to_string(),
        online: ago < SignedDuration::from_mins(2),
        last_seen_at: Some(now - ago),
        ..Machine::default()
    });
    let heard = app
        .store
        .record_hub_contact("m_mac", "mac", true, &machines);
    assert!(heard.expect("record"));
}

/// What the other Machine does is in `tests/integration/focus_elsewhere.rs`.
#[test]
fn the_other_machine_is_asked_once_and_the_board_goes_on_until_it_answers() {
    let (mut app, _) = board();
    hear_from_mini(&mut app, SignedDuration::from_mins(200));
    assert_eq!(
        refused(&mut app, 'f'),
        [
            "the agent of S-1 is on mini, which has been offline for 3h 20m",
            "S-1 的 Agent 在机器 mini 上，它已离线 3h 20m",
        ]
    );
    assert!(app.store.outgoing_messages().expect("list").is_empty());

    hear_from_mini(&mut app, SignedDuration::ZERO);
    let asked = |app: &App| app.store.outgoing_messages().expect("list").len();
    let mut results = vec![
        Err(anyhow::anyhow!("no such table")),
        Ok(ShownElsewhere {
            key: "S-1".to_string(),
            machine: "mini".to_string(),
        }),
    ];
    for (count, text, is_error) in [
        (
            1,
            "机器 mini 已经跳到 S-1 的 Agent；请在 Herdr 的侧边栏选择这台机器",
            false,
        ),
        (2, "跳转：no such table", true),
    ] {
        for _ in 0..2 {
            app.view.clear_status();
            press(&mut app, 'f');
            assert_eq!(app.view.status, "asking mini to show the agent of S-1…");
            assert!(!app.view.status_is_error);
            assert_eq!(asked(&app), count);
        }
        // The item is as free as before.
        assert!(!app.guard_busy("S-1"));
        let update = WorkerUpdate::FocusedElsewhere {
            key: "S-1".to_string(),
            result: results.pop().expect("a result"),
        };
        app.start_tx.send(update).expect("send");
        ui::in_chinese(|| app.poll_start_results());
        assert_eq!(app.view.status, text);
        assert_eq!(app.view.status_is_error, is_error);
    }
}
