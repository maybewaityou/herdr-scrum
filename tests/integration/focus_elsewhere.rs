//! `f` and `item focus` on an item whose agent works on another machine: that one has its Herdr show
//! the agent. Each computer has a state directory and a Herdr of its own, and there is a stand-in
//! for the hub between them.

use std::fs;
use std::process::{Child, Output, Stdio};

use serde_json::{Value, json};

use crate::auto_review::succeeded;
use crate::common::*;
use crate::dispatches::database;
use crate::joined_boards::{LiveConnection, Machines, json_of, open_board};
use crate::test_dispatch::{AGENT, PANE, dispatched, received};
use crate::watch::Home;

/// The agent of S-2 on `mac`.
const DEV: &str = "dev";

/// What the test decides with files:
///
/// - `slow`: Herdr waits with the focus until the file is gone.
/// - `kill`: whoever has it move the focus is killed, and hears no answer.
const HERDR: &str = r#"#!/bin/sh
home=$(dirname "$0")/..
export FAKE_HERDR_LOG="$home/herdr.log"
if [ "$1 $2" = "agent focus" ]; then
  while [ -f "$home/slow" ] && @TEST_RUNS@; do sleep 0.02; done
  # Between that process and this one there may be a shell.
  if [ -f "$home/kill" ]; then
    echo "$*" >> "$FAKE_HERDR_LOG"
    kill -9 $(ps -o ppid= -p $PPID) $PPID
    exit 1
  fi
fi
exec "$home/bin/other-herdr" "$@"
"#;

/// The agent that `mini` was given works on S-1, and one on `mac` on S-2.
fn at_work(machines: &Machines) {
    let Machines { mac, mini, .. } = machines;
    for home in [mac, mini] {
        has_own_herdr(home);
    }
    for key in ["S-1", "S-2"] {
        mac.ok(&["item", "move", key, "ready"]);
    }
    let dispatch = dispatched(&database(mac), "S-1", "mini");
    let local = database(mini);
    let add = "INSERT INTO item (board_id, key, kind, title, status, created_at, updated_at)
               SELECT board_id, ?1, 'task', 'work', 'ready', '', '' FROM joined_board";
    local.execute(add, [&dispatch.key]).expect("the item");
    received(&local, &dispatch);
    list_agent(&mini.path("herdr.log"), AGENT, PANE, "working");

    mac.ok(&["item", "move", "S-2", "in-progress"]);
    mac.ok(&["item", "link", "S-2", "--agent", DEV, "--pane", "w1:p2"]);
    list_agent(&mac.path("herdr.log"), DEV, "w1:p2", "working");
}

fn has_own_herdr(home: &Home) {
    fs::rename(home.path("bin/herdr"), home.path("bin/other-herdr")).expect("rename");
    let test_runs = while_test_runs(&home.path(""));
    write_script(
        home.path("bin/herdr"),
        HERDR.replace("@TEST_RUNS@", &test_runs),
    );
}

/// Wait until the copy of the board that this computer gets has both agents.
fn has_copy(home: &Home) {
    wait_until("the copy has the agents", || {
        ["S-1", "S-2"].iter().all(|key| {
            let shown = json_of(home, &["item", "show", key, "--json"]);
            shown["item"]["agent_name"].is_string()
        })
    });
}

/// The agents that have got the focus on this computer, in this order.
fn focused(home: &Home) -> Vec<String> {
    let log = fs::read_to_string(home.path("herdr.log")).unwrap_or_default();
    let focused = log.lines().filter(|call| call.contains(" focus "));
    focused.map(str::to_string).collect()
}

fn on(agent: &str) -> String {
    format!("agent focus {agent}")
}

fn success(machine: &str, key: &str) -> String {
    format!("{machine} shows the agent of {key} now; select that machine in the sidebar of Herdr")
}

/// What the item looks like, and all that has happened to it.
fn everything(home: &Home) -> [Value; 2] {
    ["S-1", "S-2"].map(|key| {
        let mut shown = json_of(home, &["item", "show", key, "--json"]);
        // How long ago something was, for example.
        for changing in ["hub", "machine", "as_of"] {
            shown.as_object_mut().expect("an object").remove(changing);
        }
        shown
    })
}

fn error(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Ask for an agent in a process that goes on.
fn begin_to_ask(home: &Home, key: &str, valid_for_ms: u32) -> Child {
    let mut command = home.command(&["item", "focus", key]);
    command.env("HERDR_SCRUM_TEST_ASK_MS", valid_for_ms.to_string());
    let command = command.stdout(Stdio::piped()).stderr(Stdio::piped());
    command.spawn().expect("start")
}

#[test]
fn each_machine_shows_its_agent_to_the_others_and_nothing_else_happens() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mac, mini } = &machines;
    let air = Home::new();
    air.ok(&["hub", "connect", mac.ok(&["hub", "invite", "air"]).trim()]);
    machines.clone_for(&air, &[]);
    at_work(&machines);
    has_own_herdr(&air);
    let _live_too = LiveConnection::of(&air);
    air.ok(&["boards", "join"]);
    for home in [mini, &air] {
        has_copy(home);
    }
    let before = everything(mac);

    // From the main machine to another one, and back.
    let said = mac.ok(&["item", "focus", "S-1", "--json"]);
    let said: Value = serde_json::from_str(&said).expect("json");
    let expected = json!({ "key": "S-1", "place": "machine", "target": "mini" });
    assert_eq!(said, expected);
    assert_eq!(focused(mini), [on(AGENT)]);
    let said = mini.ok(&["item", "focus", "S-2"]);
    assert_eq!(said.trim(), success("mac", "S-2"));
    assert_eq!(focused(mac), [on(DEV)]);
    // From one to the other through the main machine.
    let said = air.ok(&["item", "focus", "S-1"]);
    assert_eq!(said.trim(), success("mini", "S-1"));
    assert_eq!(focused(mini), [on(AGENT), on(AGENT)]);
    assert_eq!(focused(mac).len(), 1);
    assert_eq!(everything(mac), before);

    // The agent whose turn it is.
    mac.ok(&["item", "move", "S-2", "review"]);
    mac.ok(&["item", "review", "start", "S-2"]);
    let reviewer = "review-demo-s-2";
    list_agent(&mac.path("herdr.log"), reviewer, "w1:p3", "working");
    let said = air.ok(&["item", "focus", "S-2"]);
    assert_eq!(said.trim(), success("mac", "S-2"));
    assert_eq!(focused(mac).last(), Some(&on(reviewer)));

    // It has exited, or its Herdr has nothing to show.
    list_agents(&mini.path("herdr.log"), &[]);
    let why = error(&air.run(&["item", "focus", "S-1"]));
    assert!(why.contains("the agent of S-1 on mini has exited"), "{why}");
    assert!(focused(&air).is_empty());
    wait_until("nothing is left to do", || {
        hub.messages().iter().all(|message| message.is_done)
    });
}

#[test]
fn the_board_goes_on_until_the_other_machine_answers() {
    let (machines, _live) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    at_work(&machines);
    has_copy(mini);
    // In Progress is the third column, and S-1 above S-2.
    for (home, other, keys, key) in [(mac, mini, "ll", "S-1"), (mini, mac, "llj", "S-2")] {
        let mut board = open_board(home);
        board.wait_to_see("S-2");
        fs::write(other.path("slow"), "").expect("write");
        board.send(keys);
        board.send("f");
        let machine = if key == "S-1" { "mini" } else { "mac" };
        board.wait_to_see(&format!("asking {machine} to show the agent of {key}"));
        board.send("?");
        board.wait_to_see("Help · keys and marks");
        fs::remove_file(other.path("slow")).expect("remove");
        wait_until("shown there", || focused(other).len() == 1);
        // The answer waits for the help to be closed.
        board.send("\u{1b}");
        board.wait_to_see(&format!("{machine} shows the agent of {key} now"));
    }
}

#[test]
fn a_request_that_comes_too_late_does_not_move_the_focus_any_more() {
    let (machines, live) = Machines::joined();
    let Machines { hub, mac, mini } = &machines;
    at_work(&machines);
    for home in [mac, mini] {
        home.ok(&["watch", "install"]);
    }
    drop(live);
    mini.tick();
    mac.tick();

    // `mini` looks for messages only once a minute, and that is not now.
    let asking = begin_to_ask(mac, "S-1", 1500);
    let why = error(&asking.wait_with_output().expect("wait"));
    let expected = "the agent of S-1 is on mini; mini has no live connection and did not notice in \
                    time, so nothing has moved";
    assert!(why.contains(expected), "{why}");
    mini.tick();
    let asked = hub.messages();
    let asked = asked.iter().find(|message| message.kind == "focus");
    assert!(asked.expect("a request").is_withdrawn);

    // It gets there too late all the same, and then comes one that is still valid. `mini` does one
    // after the other, so it is done with the first when the second has its answer.
    hub.change_messages(|message| message.is_withdrawn = false);
    mini.tick();
    let mut asking = begin_to_ask(mac, "S-1", 30_000);
    wait_until("answered", || {
        mini.tick();
        asking.try_wait().expect("wait").is_some()
    });
    let said = succeeded(asking.wait_with_output().expect("wait"));
    assert_eq!(said.trim(), success("mini", "S-1"));
    let requests = hub.messages().into_iter().filter(|it| it.kind == "focus");
    let has_arrived: Vec<bool> = requests.map(|request| request.is_done).collect();
    assert_eq!(has_arrived, [true, true]);
    assert_eq!(focused(mini), [on(AGENT)]);
}

/// Nobody can say whether it has moved then, and a second time would come later than wanted.
#[test]
fn the_focus_moves_only_once_even_if_whoever_moves_it_is_killed() {
    let (machines, live) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    at_work(&machines);
    mini.ok(&["watch", "install"]);
    drop(live);
    fs::write(mini.path("kill"), "").expect("write");
    let mut asking = begin_to_ask(mac, "S-1", 30_000);
    wait_until("asked", || {
        mini.tick();
        !focused(mini).is_empty()
    });
    fs::remove_file(mini.path("kill")).expect("remove");
    for _ in 0..3 {
        mini.tick();
    }
    assert_eq!(focused(mini), [on(AGENT)]);
    asking.kill().expect("kill");
    asking.wait().expect("wait");
}
