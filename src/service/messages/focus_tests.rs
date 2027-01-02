//! Three computers with a database and a Herdr each, and a stand-in for the Hub between them.

use std::path::PathBuf;

use jiff::SignedDuration;
use rusqlite::Connection;
use serde_json::{Value, json};

use super::super::hub::tests::Computer;
use super::super::hub::{self as connection, check_in_with};
use super::super::shared_boards::tests::{add_item, main_machine};
use super::*;
use crate::config::TEST_HERDR_BIN;
use crate::domain::{
    AskedState, Board, FOCUS, FOCUSED, FocusEnd, JoinedBoard, NOT_FOCUSED, Status,
    is_awaited_by_human,
};
use crate::service::focus::Nowhere;
use crate::service::focus_elsewhere::{Asking, NotShown, SeenOn, ask, state_of};
use crate::store::NewReview;
use crate::test_dispatch::{AGENT, TestDispatch, dispatched, received};
use crate::test_fake::write_fake;
use crate::test_hub::{Fault, Message, TestHub};

/// It takes down what it is asked for, except for who is there, and says what is in the file
/// `error`, if there is one.
const HERDR: &str = r#"#!/bin/sh
cd "$(dirname "$0")"
if [ "$1 $2" = "agent list" ]; then
  echo '{"result":{"agents":[]}}'
  exit
fi
echo "$*" >> calls
if [ -f error ]; then
  cat error >&2
  exit 1
fi
echo '{"result":{}}'
"#;

struct Team {
    hub: TestHub,
    computers: [Computer; 3],
    demo: Board,
}

/// The computers of a [`Team`]. The first one is the Main Machine.
const MAC: usize = 0;
const MINI: usize = 1;
const AIR: usize = 2;

impl Team {
    /// S-1 is on the board of `mac`, and nobody works on it.
    fn new() -> Self {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        add_item(&mut mac.store, &demo, "work");
        for status in [Status::Ready, Status::InProgress] {
            let moved = mac.store.move_item(demo.id, "S-1", status);
            moved.expect("move");
        }
        let mut join = |name: &str| {
            let invitation = connection::invite(&mut mac.store, name).expect("invite");
            let mut computer = Computer::new();
            connection::connect(&mut computer.store, &invitation.code).expect("connect");
            hub.join("demo", name);
            computer
        };
        let (mini, air) = (join("mini"), join("air"));
        let computers = [mac, mini, air];
        for computer in &computers {
            write_fake(computer.dir.path().join("herdr"), HERDR);
        }
        let mut team = Self {
            hub,
            computers,
            demo,
        };
        for at in [MAC, MINI, AIR] {
            team.step(at);
        }
        team
    }

    /// The same, but `mini` works on S-1.
    fn with_dispatch() -> (Self, TestDispatch) {
        let mut team = Self::new();
        let ready = team.computers[MAC]
            .store
            .move_item(team.demo.id, "S-1", Status::Ready);
        ready.expect("move");
        let dispatch = dispatched(&team.database(MAC), "S-1", "mini");
        let mini = &mut team.computers[MINI];
        let board = mini.store.get_or_create_board("demo", "demo", None);
        let board = board.expect("a board");
        add_item(&mut mini.store, &board, "work");
        let ready = mini.store.move_item(board.id, "S-1", Status::Ready);
        ready.expect("move");
        received(&team.database(MINI), &dispatch);
        (team, dispatch)
    }

    fn database(&self, at: usize) -> Connection {
        Connection::open(self.computers[at].dir.path().join("scrum.db")).expect("open")
    }

    fn step(&mut self, at: usize) {
        self.step_with(at, &Handlers);
    }

    fn step_with(&mut self, at: usize, handler: &dyn Handler) {
        let computer = &mut self.computers[at];
        let herdr = computer.dir.path().join("herdr");
        TEST_HERDR_BIN.set(herdr.to_string_lossy().into_owned());
        check_in_with(&mut computer.store, &Config::default(), handler).expect("a step");
    }

    /// Have `f` pressed on S-1.
    fn ask(&mut self, at: usize) -> anyhow::Result<Asking> {
        let nowhere = Nowhere::AtMachine {
            key: "S-1".to_string(),
            machine: "mini".to_string(),
            agent: Some(AGENT.to_string()),
        };
        let joined = JoinedBoard {
            board_id: 1,
            hub_id: self.hub.board("demo")[0].clone(),
            slug: "demo".to_string(),
            main_machine_id: self.hub.machine_id("mac"),
            main_machine: "mac".to_string(),
        };
        let seen_on = match at {
            MAC => SeenOn::OwnBoard(&self.demo),
            _ => SeenOn::Copy(&joined),
        };
        ask(&mut self.computers[at].store, seen_on, nowhere)
    }

    fn asks(&mut self, at: usize) -> Asking {
        self.ask(at).expect("there is somebody to ask")
    }

    /// What the human hears, and whether it is what they wanted. `None` as long as there is no
    /// answer.
    fn outcome(&self, at: usize, asking: &Asking) -> Option<Result<String, String>> {
        let state = state_of(&self.computers[at].store, asking).expect("look");
        state.map(|end| match end {
            Ok(shown) => Ok(shown.message().to_string()),
            Err(why) => Err(why.to_string()),
        })
    }

    fn state(&self, at: usize, asking: &Asking) -> AskedState {
        let asked = self.computers[at].store.asked_focus(asking.id());
        asked.expect("look").expect("it was asked").state
    }

    /// What Herdr was asked for on this computer, except for who is there.
    fn calls(&self, at: usize) -> Vec<String> {
        let calls = std::fs::read_to_string(self.computers[at].dir.path().join("calls"));
        let calls = calls.unwrap_or_default();
        calls.lines().map(str::to_string).collect()
    }

    fn herdr_says(&self, at: usize, error: &str) {
        let file: PathBuf = self.computers[at].dir.path().join("error");
        std::fs::write(file, error).expect("write");
    }

    fn sent(&self, kind: &str) -> Vec<Message> {
        let mut messages = self.hub.messages();
        messages.retain(|message| message.kind == kind);
        messages
    }

    fn only(&self, kind: &str) -> Value {
        let sent = self.sent(kind);
        let [message] = &*sent else {
            panic!("{} of {kind}", sent.len());
        };
        serde_json::from_str(&message.payload).expect("json")
    }

    /// The items and their history, on all computers.
    fn items(&self) -> Vec<String> {
        let of = |at| {
            let database = self.database(at);
            let mut rows = Vec::new();
            for table in ["item", "item_event", "dispatch", "received_dispatch"] {
                let mut select = database
                    .prepare(&format!("SELECT * FROM {table}"))
                    .expect("select");
                let columns = select.column_count();
                let found = select.query_map([], |row| {
                    let cells = (0..columns).map(|at| row.get::<_, rusqlite::types::Value>(at));
                    Ok(format!(
                        "{table} {:?}",
                        cells.collect::<Result<Vec<_>, _>>()?
                    ))
                });
                rows.extend(found.expect("rows").map(|row| row.expect("a row")));
            }
            rows
        };
        [MAC, MINI, AIR].into_iter().flat_map(of).collect()
    }

    /// Time passes for the Hub, and the others notice with their next step.
    fn later(&self, by: SignedDuration) {
        self.hub.set_clock_ahead(by);
    }
}

fn focus_on(agent: &str) -> [String; 1] {
    [format!("agent focus {agent}")]
}

#[test]
fn the_other_machine_shows_the_agent_and_the_item_stays_as_it_is() {
    let (mut team, dispatch) = Team::with_dispatch();
    let before = team.items();
    let asking = team.asks(MAC);
    assert_eq!(team.outcome(MAC, &asking), None);
    team.step(MAC);
    team.step(MINI);
    assert_eq!(team.calls(MINI), focus_on(AGENT));
    team.step(MAC);
    let expected = "mini shows the agent of S-1 now; select that machine in the sidebar of Herdr";
    assert_eq!(team.outcome(MAC, &asking), Some(Ok(expected.to_string())));

    let asked = team.only(FOCUS);
    assert_eq!(asked["dispatch"], json!(dispatch.id));
    let answer = json!({
        "format": 1, "key": "S-1", "dispatch": dispatch.id, "message": asking.id(),
        "machine": "mini",
    });
    assert_eq!(team.only(FOCUSED), answer);
    assert!(team.calls(MAC).is_empty());
    assert_eq!(team.items(), before);
    // Everybody is done with all of it.
    for at in [MAC, MINI] {
        team.step(at);
    }
    assert!(team.hub.messages().iter().all(|message| message.is_done));
    assert_eq!(team.calls(MINI).len(), 1);
}

/// The item was dispatched again. Until the start gets to it, the agent from before is still
/// there, and on record.
#[test]
fn the_agent_of_an_earlier_dispatch_is_not_shown_for_a_new_one() {
    let (mut team, _) = Team::with_dispatch();
    let database = team.database(MINI);
    for change in [
        "UPDATE received_dispatch SET step = 'waiting'",
        "UPDATE item SET status = 'ready'",
    ] {
        assert_eq!(database.execute(change, []).expect("dispatch again"), 1);
    }
    let asking = team.asks(MAC);
    for at in [MAC, MINI, MAC] {
        team.step(at);
    }
    let expected = "the agent of S-1 on mini has not started yet";
    assert_eq!(team.outcome(MAC, &asking), Some(Err(expected.to_string())));
    assert_eq!(team.calls(MINI), [""; 0]);
}

/// The one whose turn it is, as for `f` on the Main Machine.
#[test]
fn the_main_machine_shows_its_own_agent() {
    let mut team = Team::new();
    let link = team.computers[MAC].store.link_item(
        team.demo.id,
        "S-1",
        None,
        Some("w1:p1"),
        None,
        Some("dev"),
    );
    link.expect("link");
    let before = team.items();
    let asking = team.asks(MINI);
    for at in [MINI, MAC, MINI] {
        team.step(at);
    }
    let expected = "mac shows the agent of S-1 now; select that machine in the sidebar of Herdr";
    assert_eq!(team.outcome(MINI, &asking), Some(Ok(expected.to_string())));
    assert_eq!(team.calls(MAC), focus_on("dev"));
    assert_eq!(team.only(FOCUS)["dispatch"], Value::Null);
    assert_eq!(team.only(FOCUSED)["dispatch"], Value::Null);
    assert_eq!(team.items(), before);

    let store = &mut team.computers[MAC].store;
    let review = store.move_item(team.demo.id, "S-1", Status::Review);
    review.expect("move");
    let review = store.start_review(NewReview {
        board_id: team.demo.id,
        key: "S-1",
        reviewer_agent: "reviewer",
        agent_kind: "claude",
        instead_of: None,
        reviewer_pane: None,
        reviewer_workspace: None,
        reviewer_tab: None,
        token: "token",
        base_ref: None,
        head_ref: None,
        commit: None,
        auto_review: None,
        settled: &[],
    });
    review.expect("a review");
    let asking = team.asks(AIR);
    for at in [AIR, MAC, AIR] {
        team.step(at);
    }
    assert!(matches!(team.outcome(AIR, &asking), Some(Ok(_))));
    assert_eq!(team.calls(MAC)[1..], focus_on("reviewer"));
}

/// Machines that have joined a board cannot write to each other.
#[test]
fn the_main_machine_passes_a_request_on_to_a_third_machine_and_its_answer_back() {
    let (mut team, dispatch) = Team::with_dispatch();
    let before = team.items();
    let asking = team.asks(AIR);
    for at in [AIR, MAC, MINI, MAC, AIR] {
        team.step(at);
    }
    let expected = "mini shows the agent of S-1 now; select that machine in the sidebar of Herdr";
    assert_eq!(team.outcome(AIR, &asking), Some(Ok(expected.to_string())));
    assert_eq!(team.calls(MINI), focus_on(AGENT));
    assert!(team.calls(MAC).is_empty());

    let ids = ["mac", "mini", "air"].map(|name| team.hub.machine_id(name));
    let [mac, mini, air] = &ids;
    let of = |kind: &str| {
        let sent = team.sent(kind).into_iter().map(|message| {
            let payload: Value = serde_json::from_str(&message.payload).expect("json");
            (message.id, message.from, message.to, payload)
        });
        <[_; 2]>::try_from(sent.collect::<Vec<_>>()).expect("two of them")
    };
    let [first, second] = of(FOCUS);
    assert_eq!((&first.1, &first.2), (air, mac));
    assert_eq!((&second.1, &second.2), (mac, mini));
    assert_eq!(first.3["dispatch"], Value::Null);
    assert_eq!(second.3["dispatch"], json!(dispatch.id));
    assert_eq!(first.3["expires_at"], second.3["expires_at"]);
    let [from_mini, from_mac] = of(FOCUSED);
    assert_eq!((&from_mini.1, &from_mini.2), (mini, mac));
    assert_eq!(from_mini.3["message"], json!(second.0));
    assert_eq!((&from_mac.1, &from_mac.2), (mac, air));
    let answer = json!({
        "format": 1, "key": "S-1", "dispatch": null, "message": first.0, "machine": "mini",
    });
    assert_eq!(from_mac.3, answer);
    assert_eq!(team.items(), before);
}

#[test]
fn whoever_asks_hears_why_there_is_nothing_to_see() {
    let there = "the agent of S-1 is on mini";
    let ends = "UPDATE received_dispatch SET step = 'ended', stop_reason = 'done'";
    let is_unknown = "UPDATE received_dispatch SET id = 'another'";
    let is_returned = "UPDATE received_dispatch SET rework = '{}'";
    let not_found = "{\"error\":{\"code\":\"agent_not_found\",\"message\":\"no\"}}";
    let no_server = "{\"error\":{\"code\":\"server_not_running\",\"message\":\"no\"}}";
    let broken = "{\"error\":{\"code\":\"busy\",\"message\":\"try later\"}}";
    for (change, error, code, expected) in [
        (
            None,
            not_found,
            "agent_gone",
            "the agent of S-1 on mini has exited".to_string(),
        ),
        (
            None,
            no_server,
            "no_session",
            format!("{there}, where Herdr is not running"),
        ),
        (
            None,
            broken,
            "failed",
            "mini could not show the agent of S-1: busy: try later".to_string(),
        ),
        (
            Some(ends),
            "",
            "ended",
            "nobody works on S-1 any more".to_string(),
        ),
        (
            Some(is_unknown),
            "",
            "not_started",
            "the agent of S-1 on mini has not started yet".to_string(),
        ),
        (
            Some(is_returned),
            not_found,
            "not_started",
            "the agent of S-1 on mini has not started yet".to_string(),
        ),
    ] {
        // From the Main Machine, and from a third one.
        for from in [MAC, AIR] {
            let (mut team, _) = Team::with_dispatch();
            if let Some(change) = change {
                team.database(MINI).execute(change, []).expect("change");
            }
            if !error.is_empty() {
                team.herdr_says(MINI, error);
            }
            let asking = team.asks(from);
            for at in [from, MAC, MINI, MAC, from] {
                team.step(at);
            }
            assert_eq!(
                team.outcome(from, &asking),
                Some(Err(expected.clone())),
                "{code}"
            );
            for answer in team.sent(NOT_FOCUSED) {
                let payload: Value = serde_json::from_str(&answer.payload).expect("json");
                assert_eq!(
                    (&payload["code"], &payload["machine"]),
                    (&json!(code), &json!("mini"))
                );
            }
            assert_eq!(team.sent(FOCUSED).len(), 0);
        }
    }
}

#[test]
fn the_main_machine_says_that_nobody_works_on_an_item() {
    for (status, code, expected) in [
        (Status::Ready, "not_started", "S-1 has not been started yet"),
        (Status::Done, "ended", "nobody works on S-1 any more"),
    ] {
        let mut team = Team::new();
        let store = &mut team.computers[MAC].store;
        if status == Status::Done {
            let review = store.move_item(team.demo.id, "S-1", Status::Review);
            review.expect("move");
        }
        store.move_item(team.demo.id, "S-1", status).expect("move");
        let asking = team.asks(AIR);
        for at in [AIR, MAC, AIR] {
            team.step(at);
        }
        assert_eq!(team.outcome(AIR, &asking), Some(Err(expected.to_string())));
        let answer = team.only(NOT_FOCUSED);
        assert_eq!(
            (&answer["code"], &answer["machine"]),
            (&json!(code), &Value::Null)
        );
        assert!(team.calls(MAC).is_empty());
    }
}

#[test]
fn nobody_asks_a_machine_that_is_offline() {
    let (mut team, _) = Team::with_dispatch();
    team.hub.last_seen("mini", SignedDuration::from_mins(200));
    team.step(MAC);
    let error = team.ask(MAC).expect_err("offline");
    let why = error.downcast_ref::<NotShown>().expect("a reason");
    let expected = "the agent of S-1 is on mini, which has been offline for 3h 20m";
    assert_eq!(why.to_string(), expected);

    // The one that asks knows the Main Machine only.
    let asking = team.asks(AIR);
    for at in [AIR, MAC, AIR] {
        team.step(at);
    }
    let expected = "the agent of S-1 is on mini, which is offline";
    assert_eq!(team.outcome(AIR, &asking), Some(Err(expected.to_string())));
    let answer = team.only(NOT_FOCUSED);
    assert_eq!(answer["reason"], json!("mini has been offline for 3h 20m"));
    assert_eq!(team.sent(FOCUS).len(), 1, "it is not passed on");

    team.hub.last_seen("mac", SignedDuration::from_mins(5));
    team.step(AIR);
    let expected = "the agent of S-1 is on mini; mac, which has to pass that on, has been offline \
                    for 5m";
    assert_eq!(team.ask(AIR).expect_err("offline").to_string(), expected);
    assert_eq!(team.sent(FOCUS).len(), 1);
}

/// A version that does not know these messages.
struct Old;

impl Handler for Old {
    fn knows(&self, kind: &str, format: u64) -> bool {
        !is_awaited_by_human(kind) && Handlers.knows(kind, format)
    }

    fn handle(&self, message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
        Handlers.handle(message, handling)
    }
}

#[test]
fn whoever_asks_hears_which_machine_needs_an_update() {
    let (mut team, _) = Team::with_dispatch();
    let before = team.items();
    let too_old = format!(
        "the agent of S-1 is on mini; update herdr-scrum there, or run `herdr agent focus {AGENT}` \
         there"
    );
    let asking = team.asks(MAC);
    team.step(MAC);
    team.step_with(MINI, &Old);
    team.step(MAC);
    assert_eq!(team.outcome(MAC, &asking), Some(Err(too_old.clone())));

    let asking = team.asks(AIR);
    team.step(AIR);
    team.step(MAC);
    team.step_with(MINI, &Old);
    team.step(MAC);
    team.step(AIR);
    assert_eq!(team.only(NOT_FOCUSED)["code"], json!("too_old"));
    assert_eq!(team.outcome(AIR, &asking), Some(Err(too_old)));

    // It is no trouble with the item.
    for at in [MAC, AIR] {
        let status = team.computers[at].store.message_status().expect("status");
        assert_eq!(status.last_problem, None);
    }

    let asking = team.asks(AIR);
    team.step(AIR);
    team.step_with(MAC, &Old);
    team.step(AIR);
    let expected = "the agent of S-1 is on mini; update herdr-scrum on mac, which is too old to \
                    pass that on";
    assert_eq!(team.outcome(AIR, &asking), Some(Err(expected.to_string())));
    let status = team.computers[AIR].store.message_status().expect("status");
    assert_eq!(status.last_problem, None);
    assert_eq!(team.items(), before);
}

#[test]
fn a_request_that_comes_too_late_moves_nothing() {
    let (mut team, _) = Team::with_dispatch();
    let asking = team.asks(MAC);
    team.step(MAC);
    team.later(SignedDuration::from_secs(31));
    team.step(MINI);
    assert!(team.calls(MINI).is_empty());
    assert!(team.hub.messages().iter().all(|message| message.is_done));
    // It was picked up, so the answer may still come.
    team.step(MAC);
    assert_eq!(team.state(MAC, &asking), AskedState::Late);
    assert_eq!(team.outcome(MAC, &asking), None);
    team.later(SignedDuration::from_secs(41));
    team.step(MAC);
    let expected = "the agent of S-1 is on mini; no answer came from mini, where the focus may \
                    have moved";
    assert_eq!(team.outcome(MAC, &asking), Some(Err(expected.to_string())));
    assert_eq!(team.sent(FOCUSED).len() + team.sent(NOT_FOCUSED).len(), 0);
}

/// One that was away would get all of them when it is back.
#[test]
fn a_request_that_nobody_has_picked_up_in_time_is_withdrawn() {
    let (mut team, _) = Team::with_dispatch();
    let direct = team.asks(MAC);
    let passed_on = team.asks(AIR);
    for at in [AIR, MAC] {
        team.step(at);
    }
    team.later(SignedDuration::from_secs(31));
    for at in [MAC, AIR] {
        team.step(at);
    }
    assert_eq!(
        team.state(MAC, &direct),
        AskedState::Over(FocusEnd::NotPickedUp)
    );
    let expected = "the agent of S-1 is on mini; mini has no live connection and did not notice in \
                    time, so nothing has moved";
    assert_eq!(team.outcome(MAC, &direct), Some(Err(expected.to_string())));
    // The Main Machine has got that one, and says nothing.
    assert_eq!(team.state(AIR, &passed_on), AskedState::Late);
    team.step(MINI);
    assert!(team.calls(MINI).is_empty());
    let to_mini = team.hub.machine_id("mini");
    let withdrawn = team.sent(FOCUS).into_iter().filter(|it| it.to == to_mini);
    assert!(withdrawn.clone().count() == 2 && withdrawn.clone().all(|it| it.is_withdrawn));
}

#[test]
fn a_request_is_not_sent_once_it_is_too_late() {
    let (mut team, _) = Team::with_dispatch();
    team.hub.fail(Some(Fault::Disconnect));
    let asking = team.asks(MAC);
    let computer = &mut team.computers[MAC];
    let failed = check_in_with(&mut computer.store, &Config::default(), &Handlers);
    assert!(failed.is_err());
    team.hub.fail(None);
    team.later(SignedDuration::from_secs(31));
    team.step(MAC);
    assert_eq!(
        team.state(MAC, &asking),
        AskedState::Over(FocusEnd::NotSent)
    );
    let expected = "the agent of S-1 is on mini; the hub could not be reached in time to ask for \
                    it";
    assert_eq!(team.outcome(MAC, &asking), Some(Err(expected.to_string())));
    assert!(team.sent(FOCUS).is_empty());
}

/// Neither of the two has the time of the Hub, or that of the other one.
#[test]
fn only_the_clock_of_the_hub_counts() {
    let (mut team, _) = Team::with_dispatch();
    for ahead in [SignedDuration::from_mins(-7), SignedDuration::from_mins(7)] {
        team.later(ahead);
        for at in [MINI, MAC] {
            team.step(at);
        }
        let asking = team.asks(MAC);
        for at in [MAC, MINI, MAC] {
            team.step(at);
        }
        assert!(matches!(team.outcome(MAC, &asking), Some(Ok(_))), "{ahead}");
    }
    // The clock was set while the request was on its way: nobody knows how old it is.
    team.asks(MAC);
    team.step(MAC);
    team.later(SignedDuration::from_mins(5));
    team.step(MINI);
    assert_eq!(team.calls(MINI).len(), 2);
}

#[test]
fn a_request_waits_for_no_other_message_of_its_item_and_none_for_it() {
    let why = Failure {
        text: "not yet".to_string(),
        at: Timestamp::now(),
        retry_at: Timestamp::now() + SignedDuration::from_secs(50),
    };
    for is_request_stuck in [false, true] {
        let (mut team, dispatch) = Team::with_dispatch();
        let mini = team.hub.machine_id("mini");
        let write = |team: &mut Team| {
            let message = NewMessage {
                board: &dispatch.board,
                to: &mini,
                kind: "ping",
                payload: dispatch.payload(),
                file: None,
            };
            send(&mut team.computers[MAC].store, &message).expect("write")
        };
        let stuck = match is_request_stuck {
            true => team.asks(MAC).id().to_string(),
            false => write(&mut team),
        };
        let store = &mut team.computers[MAC].store;
        store.message_is_not_sent(&stuck, &why).expect("record");
        let sent = match is_request_stuck {
            true => write(&mut team),
            false => team.asks(MAC).id().to_string(),
        };
        team.step(MAC);
        let messages = [team.sent(FOCUS), team.sent("ping")].concat();
        let ids: Vec<&str> = messages.iter().map(|message| &*message.id).collect();
        assert_eq!(ids, [&*sent]);
    }

    // Something came before that cannot be handled yet.
    let (mut team, dispatch) = Team::with_dispatch();
    let message = NewMessage {
        board: &dispatch.board,
        to: &team.hub.machine_id("mini"),
        kind: "stop",
        payload: dispatch.payload(),
        file: None,
    };
    let waits = send(&mut team.computers[MAC].store, &message).expect("write");
    struct NotYet;
    impl Handler for NotYet {
        fn knows(&self, _: &str, _: u64) -> bool {
            true
        }

        fn handle(&self, it: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
            match is_awaited_by_human(&it.kind) {
                true => Handlers.handle(it, handling),
                false => Ok(Outcome::Later("not yet".to_string())),
            }
        }

        fn begin_work(&self, store: &mut Store, config: &Config) {
            Handlers.begin_work(store, config);
        }
    }
    team.step(MAC);
    let asking = team.asks(MAC);
    team.step(MAC);
    team.step_with(MINI, &NotYet);
    team.step(MAC);
    assert!(matches!(team.outcome(MAC, &asking), Some(Ok(_))));
    let waiting = team.computers[MINI].store.waiting_messages().expect("list");
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].id, waits);
}

/// The Hub does not take what is for a Machine that has just left the board.
#[test]
fn whoever_asks_hears_that_the_hub_does_not_pass_a_request_on() {
    let (mut team, _) = Team::with_dispatch();
    let asking = team.asks(AIR);
    team.step(AIR);
    team.hub.leave("demo", "mini");
    for at in [MAC, MAC, AIR] {
        team.step(at);
    }
    let answer = team.only(NOT_FOCUSED);
    assert_eq!(
        (&answer["code"], &answer["machine"]),
        (&json!("failed"), &json!("mini"))
    );
    let expected = "mini could not show the agent of S-1: it has left the board, or that is not \
                    shared any more";
    assert_eq!(team.outcome(AIR, &asking), Some(Err(expected.to_string())));
}

/// Answers that nobody waits for any more, or that are from somebody else.
#[test]
fn only_the_answer_that_somebody_waits_for_counts() {
    let (mut team, dispatch) = Team::with_dispatch();
    let asking = team.asks(MAC);
    let (mini, air) = (team.hub.machine_id("mini"), team.hub.machine_id("air"));
    let mut answer = |from: &str, about: &str| {
        let mut payload = dispatch.payload();
        payload["message"] = json!(about);
        payload["machine"] = json!("mini");
        let message = Incoming {
            id: "answer".to_string(),
            board: dispatch.board.clone(),
            from: from.to_string(),
            kind: FOCUSED.to_string(),
            sent_at: Timestamp::now().to_string(),
            payload,
            ..Incoming::default()
        };
        let store = &mut team.computers[MAC].store;
        let outcome = store.in_one_transaction(|handling| Handlers.handle(&message, handling));
        outcome.expect("handle")
    };
    let is_ignored = |outcome| matches!(outcome, Outcome::Ignored(_));
    assert!(is_ignored(answer(&air, asking.id())));
    assert!(is_ignored(answer(&mini, "another")));
    assert_eq!(answer(&mini, asking.id()), Outcome::Done);
    assert!(is_ignored(answer(&mini, asking.id())));
}
