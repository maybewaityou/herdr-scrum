//! What the agent of a dispatched item does at the other machine, as the board of the Main
//! Machine shows it. Each of the two computers has a directory of its own, and a stand-in for
//! the hub is between them. `received` has the same with an agent that was started by a message.

use std::fs;
use std::process::Stdio;

use serde_json::{Value, json};

use crate::common::{list_agents, wait_until};
use crate::dispatches::{database, has_handled_all, item};
use crate::joined_boards::{LiveConnection, Machines};
use crate::reports_from_machines;
use crate::test_dispatch::{AGENT, PANE, dispatched, received};
use crate::test_hub::Message;
use crate::watch::Home;

/// S-1 of `mac` is at `mini`. Its agent has been at work there for so long that nobody doubts
/// what Herdr says about it. Neither computer has a live connection yet.
fn at_mini() -> Machines {
    let machines = Machines::new();
    let Machines { hub, mac, mini } = &machines;
    hub.join("demo", "mini");
    // Without the Facilitator, the human is told at once that an agent waits.
    mac.configure("enabled = true");
    mac.ok(&["item", "move", "S-1", "ready"]);
    let dispatch = dispatched(&database(mac), "S-1", "mini");
    mini.ok(&["item", "new", "first on mac"]);
    mini.ok(&["item", "move", "S-1", "ready"]);
    received(&database(mini), &dispatch);
    for home in [mac, mini] {
        age(home);
    }
    machines
}

fn age(home: &Home) {
    let age = "UPDATE item SET updated_at = '2026-12-01T00:00:00Z'";
    database(home).execute(age, []).expect("age");
}

/// Run a command as the agent at `mini` does.
fn as_the_agent(mini: &Home, args: &[&str]) {
    let mut command = mini.command(args);
    let command = command.env("HERDR_PANE_ID", PANE);
    let output = command.env("FAKE_HERDR_LOG", mini.path("herdr.log"));
    let output = output.output().expect("run herdr-scrum");
    assert!(output.status.success(), "{args:?}: {output:?}");
}

/// The agent at `mini` is like this from now on, or has exited, and Herdr has said so to its
/// plugins.
fn agent_is(mini: &Home, status: Option<&str>) {
    let agent = status.map(|status| (AGENT, PANE, status));
    list_agents(&mini.path("herdr.log"), agent.as_slice());
    as_the_agent(mini, &["sync"]);
}

fn status(mac: &Home) -> String {
    item(mac, "S-1")["status"].as_str().expect("text").into()
}

#[track_caller]
fn wait_for_status(mac: &Home, expected: &str) {
    wait_until(expected, || status(mac) == expected);
}

/// What `boards` counts for the human.
fn numbers(mac: &Home) -> [u64; 3] {
    let boards = mac.ok(&["boards", "--json"]);
    let boards: Value = serde_json::from_str(&boards).expect("json");
    let board = boards.as_array().expect("a list").iter();
    let mut board = board.filter(|board| board["slug"] == "demo");
    let board = board.next().expect("the board");
    ["in_progress", "blocked", "your_turn"].map(|name| board[name].as_u64().expect("a number"))
}

/// The kinds and the payloads of what `mini` has sent about the item.
fn sent(machines: &Machines) -> Vec<Message> {
    let mini = machines.hub.machine_id("mini");
    let messages = machines.hub.messages().into_iter();
    messages.filter(|message| message.from == mini).collect()
}

fn wait_until_all_is_handled(machines: &Machines) {
    wait_until("all is handled", || {
        sent(machines).iter().all(|message| message.is_done) && has_handled_all(&machines.mac)
    });
}

#[test]
fn a_notification_at_another_machine_shows_the_alias() {
    let machines = at_mini();
    let Machines { mac, mini, .. } = &machines;
    mac.configure("enabled = true\n[machines.mini]\nalias = \"M6 主机\"\n");
    let _live = [mac, mini].map(LiveConnection::of);

    agent_is(mini, Some("blocked"));
    wait_for_status(mac, "blocked");
    wait_until("the notification with the alias", || {
        mac.notifications()
            .contains("S-1 needs you: its agent on M6 主机 is Waiting for Approval")
    });
    let told = mac.notifications();
    assert!(!told.contains("its agent on mini"), "{told}");
    // History and commands keep the real name.
    let shown = mac.ok(&["item", "show", "S-1"]);
    assert!(
        shown.contains("machine:      mini") || shown.contains("mini"),
        "{shown}"
    );
    assert!(!shown.contains("M6 主机"), "{shown}");
}

#[test]
fn the_main_board_shows_within_seconds_what_the_agent_does_at_another_machine() {
    let machines = at_mini();
    let Machines { mac, mini, .. } = &machines;
    // The live connections do not wait for the next minute: it is an hour away here.
    let _live = [mac, mini].map(LiveConnection::of);

    agent_is(mini, Some("blocked"));
    wait_for_status(mac, "blocked");
    assert_eq!(item(mac, "S-1")["blocked_by"], "agent");
    assert_eq!(numbers(mac), [0, 1, 1]);
    let standup = mac.ok(&["standup"]);
    assert!(standup.contains(&format!("{AGENT}:blocked")), "{standup}");
    // Nothing on `mac` has run a sync.
    let waits = "S-1 needs you: its agent on mini is Waiting for Approval";
    wait_until("the notification", || mac.notifications().contains(waits));

    agent_is(mini, Some("working"));
    wait_for_status(mac, "in_progress");
    assert_eq!(numbers(mac), [1, 0, 0]);
    let standup = mac.ok(&["standup"]);
    assert!(standup.contains(&format!("{AGENT}:working")), "{standup}");

    as_the_agent(mini, &["item", "block", "S-1", "--reason", "no key"]);
    wait_for_status(mac, "blocked");
    assert_eq!(item(mac, "S-1")["blocked_by"], "human");
    assert_eq!(numbers(mac), [0, 1, 1]);
    let standup = mac.ok(&["standup"]);
    assert!(standup.contains("no key"), "{standup}");
    wait_until("the notification", || {
        mac.notifications()
            .contains("S-1 needs you: blocked (on mini) · no key")
    });

    as_the_agent(mini, &["item", "unblock", "S-1", "--note", "found it"]);
    wait_for_status(mac, "in_progress");
    // The human of `mini` hears of none of this.
    assert!(!mini.notifications().contains("S-1"));
}

#[test]
fn an_agent_that_has_exited_there_is_like_one_that_has_exited_here() {
    let machines = at_mini();
    let Machines { mac, mini, .. } = &machines;
    for args in [
        &["item", "move", "S-2", "ready"][..],
        &["item", "move", "S-2", "in-progress"],
        &["item", "link", "S-2", "--pane", "w5:p1", "--agent", "dev"],
    ] {
        mac.ok(args);
    }
    agent_is(mini, Some("working"));
    let _live = [mac, mini].map(LiveConnection::of);
    wait_until("the message", || !sent(&machines).is_empty());
    wait_until_all_is_handled(&machines);

    // No agent runs on `mac`. That says nothing about the one at `mini`.
    age(mac);
    let shown = mac.ok(&["sync"]);
    assert!(
        shown.contains("S-2: ") && !shown.contains("S-1: "),
        "{shown}"
    );
    assert_eq!(status(mac), "in_progress");
    assert_eq!(item(mac, "S-2")["status"], "review");

    age(mini);
    agent_is(mini, None);
    wait_for_status(mac, "review");
    let left = |key: &str, agent: &str| {
        let shown = mac.ok(&["item", "show", key, "--json"]);
        let shown: Value = serde_json::from_str(&shown).expect("json");
        let events = shown["events"].as_array().expect("the history");
        let last = events.last().expect("an event");
        let note = last["note"].as_str().map(|it| it.replace(agent, "AGENT"));
        let fields = ["kind", "from_status", "to_status"].map(|name| last[name].clone());
        (fields, note, shown["completion_reports"].clone())
    };
    assert_eq!(left("S-1", AGENT), left("S-2", "dev"));
    wait_until("the notification", || {
        let told = mac.notifications();
        let line = told.lines().find(|line| line.contains("|S-1 needs you: "));
        line.is_some_and(|line| line.ends_with("(on mini)"))
    });
}

#[test]
fn an_offline_machine_leaves_the_item_as_it_is_until_it_is_back() {
    let machines = at_mini();
    let Machines { mac, mini, .. } = &machines;
    let _mac = LiveConnection::of(mac);
    let connection = LiveConnection::of(mini);
    agent_is(mini, Some("working"));
    wait_until("the message", || !sent(&machines).is_empty());
    drop(connection);

    // Neither can reach the other, and both go on.
    for status in ["blocked", "working", "blocked"] {
        agent_is(mini, Some(status));
    }
    as_the_agent(mini, &["item", "block", "S-1", "--reason", "no key"]);
    as_the_agent(mini, &["item", "unblock", "S-1"]);
    age(mini);
    agent_is(mini, Some("idle"));
    age(mac);
    mac.ok(&["sync"]);
    assert_eq!(sent(&machines).len(), 1);
    assert_eq!(status(mac), "in_progress");
    assert_eq!(item(mini, "S-1")["status"], "review");

    let _mini = LiveConnection::of(mini);
    wait_for_status(mac, "review");
    wait_until("all is sent", || sent(&machines).len() == 7);
    wait_until_all_is_handled(&machines);
    assert_eq!(status(mac), "review");
}

#[test]
fn messages_in_any_order_and_twice_lead_to_the_latest_state() {
    let machines = at_mini();
    let Machines { hub, mac, mini } = &machines;
    let _mini = LiveConnection::of(mini);
    agent_is(mini, Some("working"));
    as_the_agent(mini, &["item", "block", "S-1", "--reason", "no key"]);
    as_the_agent(mini, &["item", "unblock", "S-1"]);
    agent_is(mini, Some("blocked"));
    wait_until("all is sent", || sent(&machines).len() == 4);

    // The hub passes them on the wrong way round.
    let reversed = |of: Vec<Message>| {
        let mut of = of.into_iter().rev();
        hub.change_messages(|message| {
            let seq = message.seq;
            *message = Message {
                seq,
                is_taken: false,
                is_done: false,
                ..of.next().expect("as many as before")
            };
        });
    };
    reversed(hub.messages());
    let _mac = LiveConnection::of(mac);
    wait_until_all_is_handled(&machines);
    assert_eq!(status(mac), "blocked");
    assert_eq!(item(mac, "S-1")["blocked_by"], "agent");
    let events = |home: &Home| {
        let shown = home.ok(&["item", "show", "S-1", "--json"]);
        let shown: Value = serde_json::from_str(&shown).expect("json");
        shown["events"].as_array().expect("the history").len()
    };

    // It passes all of them on again, together with a new one.
    let before = events(mac);
    hub.change_messages(|message| {
        message.is_taken = false;
        message.is_done = false;
    });
    agent_is(mini, Some("working"));
    wait_for_status(mac, "in_progress");
    wait_until("all is sent", || sent(&machines).len() == 5);
    wait_until_all_is_handled(&machines);
    assert_eq!(status(mac), "in_progress");
    assert_eq!(events(mac), before + 1);
}

/// A shell command that goes on while `hold` is in the home directory.
fn slow() -> String {
    let tests = std::process::id();
    format!(
        "touch \"$HOME/begun\"; while test -f \"$HOME/hold\" && kill -0 {tests} 2>/dev/null; \
         do sleep 0.02; done"
    )
}

#[test]
fn an_agent_that_waits_for_its_checks_there_has_not_stopped() {
    let machines = reports_from_machines::Machines::new(1, "");
    let checks = json!([{ "text": "tests pass", "check": slow() }]);
    let set = "UPDATE received_dispatch
               SET payload = json_set(payload, '$.definition_of_done', json(?1))";
    let set = database(&machines.mini).execute(set, [checks.to_string()]);
    assert_eq!(set.expect("the checks"), 1);
    let ended = "UPDATE item_check SET finished_at = '2026-12-01T00:00:00Z'";
    assert_waits_there(&machines, &["item", "check", "S-1"], ended);
}

#[test]
fn an_agent_that_waits_for_its_own_command_there_has_not_stopped() {
    let machines = reports_from_machines::Machines::new(1, "");
    let test = ["item", "test", "S-1", "--", "sh", "-c", &slow()];
    let ended = "UPDATE finalizer_test SET ended_at = '2026-12-01T00:00:00Z'";
    assert_waits_there(&machines, &test, ended);
}

/// The agent at `mini` runs this, which goes on as [`slow`] does, and `mac` has no way to know that.
/// The statement says that it has ended long ago.
fn assert_waits_there(machines: &reports_from_machines::Machines, command: &[&str], ended: &str) {
    let (mac, mini) = (&machines.mac, &machines.mini);
    fs::write(mini.path("hold"), "").expect("hold the command");
    // A sync at `mini` sees the agent like this, and `mac` hears of it.
    let agent_is = |status: &str| {
        age(mini);
        list_agents(&mini.path("herdr.log"), &[(AGENT, PANE, status)]);
        mini.ok(&["sync"]);
        machines.pass_on();
    };
    let both = || [mini, mac].map(status);
    let told = || {
        let messages = machines.hub.messages().into_iter();
        let agent = messages.filter(|message| message.kind == "agent");
        let status = |message: Message| {
            let payload: Value = serde_json::from_str(&message.payload).expect("json");
            payload["status"].as_str().expect("a status").to_string()
        };
        agent.map(status).collect::<Vec<_>>()
    };
    agent_is("working");

    let mut slow = mini.command(command);
    let slow = slow.current_dir(machines.worktree(1));
    let slow = slow.env("HERDR_PANE_ID", PANE).stdout(Stdio::null());
    let mut slow = slow.spawn().expect("start the command");
    wait_until("the command runs", || mini.path("begun").exists());
    agent_is("done");
    assert_eq!(both(), ["in_progress", "in_progress"]);
    assert_eq!(told(), ["working"]);
    let standup = mac.ok(&["standup"]);
    assert!(standup.contains(&format!("{AGENT}:working")), "{standup}");

    fs::remove_file(mini.path("hold")).expect("let it end");
    assert!(slow.wait().expect("wait").success());
    agent_is("idle");
    assert_eq!(both(), ["in_progress", "in_progress"]);
    assert_eq!(database(mini).execute(ended, []).expect("age"), 1);
    agent_is("idle");
    assert_eq!(both(), ["review", "review"]);
    assert_eq!(told(), ["working", "idle"]);
}
