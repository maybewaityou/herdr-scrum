//! Commands that read the board of another machine: they get its newest copy first, and say
//! whether there may be a newer one.

use std::cell::Cell;
use std::fs;
use std::process::{Output, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use jiff::SignedDuration;
use rusqlite::Connection;
use serde_json::Value;

use crate::common::{PATIENCE, output_within_at_most, wait_until};
use crate::joined_boards::{
    LiveConnection, Machines, json_of, open_board, problem_until_confirmed,
};
use crate::test_dispatch::{PANE, TestDispatch, received};
use crate::test_hub::{Fault, TestHub};
use crate::watch::Home;

/// Act as if this computer had last asked for a copy long ago.
fn forget_the_last_question(machines: &Machines) {
    machines.hub.watch("demo", false);
    let copies = fs::read_dir(machines.mini.path("state/copies")).expect("the copies");
    for file in copies.map(|file| file.expect("a file").path()) {
        if file.extension().is_some_and(|kind| kind == "asked") {
            fs::remove_file(file).expect("remove");
        }
    }
}

/// How often `mini` has asked for the copy of a board.
fn questions(hub: &TestHub) -> usize {
    hub.times("boards.getCopy").len()
}

fn texts(output: Output) -> [String; 2] {
    assert!(output.status.success(), "{output:?}");
    [output.stdout, output.stderr].map(|text| String::from_utf8(text).expect("utf-8"))
}

#[test]
fn a_command_shows_what_has_just_changed_on_the_main_machine() {
    let (machines, [_mac_live, mini_live]) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    // Nothing on `mini` gets new copies by itself.
    drop(mini_live);
    // A command waits for the main machine for three seconds and polls the hub meanwhile. The
    // tests poll at the pace of a release build, so however often a command has to be run again,
    // it stays below the hub's 600 calls of a minute.
    let run = |command: &[&str]| mini.command(command).output().expect("run herdr-scrum");
    // Have `command` show `shows` right after `change` on the main machine.
    let problem = |change: &[&str], command: &[&str], shows: &str| {
        forget_the_last_question(&machines);
        mac.wait_until_a_copy_may_follow();
        mac.ok(change);
        let begun = Instant::now();
        loop {
            let [shown, says] = texts(run(command));
            let is_right = if command == ["boards"] {
                shown.contains(" · on mac, up to date\n") && says.is_empty()
            } else {
                let note = "note: this is board demo of mac, up to date: nothing has changed there \
                            since ";
                says.starts_with(note) && !says.contains("warning")
            };
            if is_right {
                assert!(shown.contains(shows), "{command:?}: {shown}{says}");
                return;
            }
            // The main machine may be busy and has not said in time whether anything changed.
            // The product says to run the command again, and the test does.
            let again = says.contains("; run the command again in a few seconds");
            // PATIENCE only keeps a main machine that never answers from hanging the test.
            if !again || begun.elapsed() >= PATIENCE {
                panic!("{command:?}: {shown}{says}");
            }
            forget_the_last_question(&machines);
        }
    };
    problem(&["item", "new", "changed"], &["item", "list"], "changed");
    problem(
        &["item", "edit", "S-2", "--title", "renamed"],
        &["item", "show", "S-2"],
        "renamed",
    );
    problem(
        &["sprint", "edit", "--name", "renamed"],
        &["boards"],
        "renamed",
    );
}

/// Only what the main machine has said after a command began counts for it. This does not measure
/// how long a command takes: that would also say how busy the computer is.
#[test]
fn a_command_calls_a_copy_up_to_date_once_the_main_machine_has_confirmed_it() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mini, .. } = &machines;
    let copies = hub.copies("demo").len();
    // Within three seconds, unless the main machine is busy with something else for as long. The
    // second command has no use for what the first one has heard.
    let mut confirmed = 0;
    for _ in 0..10 {
        let begun = Instant::now();
        let [_, says] = texts(mini.run(&["item", "list"]));
        if says.contains(", up to date: ") {
            let last = hub.times("boards.confirmCopy").pop();
            assert!(last.is_some_and(|last| last > begun), "{says}");
            confirmed += 1;
        }
        if confirmed == 2 {
            break;
        }
    }
    assert_eq!(confirmed, 2);
    assert_eq!(hub.copies("demo").len(), copies, "nothing has changed");
}

#[test]
fn a_main_machine_that_is_busy_is_not_said_to_have_no_live_connection() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mini, .. } = &machines;
    // It is in the middle of its step, and goes on listening to the hub.
    hub.hold("boards.list");
    wait_until("a step", || hub.holds("boards.list"));
    // By now, nobody knows of anything that was said before.
    let [shown, says] = texts(mini.run(&["item", "list"]));
    assert!(shown.contains("first on mac"), "{shown}");
    let note = "note: this is board demo of mac only as of ";
    let warning = "\nwarning: there may be newer changes: mac has not said in time whether ";
    assert!(says.starts_with(note) && says.contains(warning), "{says}");
    assert!(!says.contains("live connection"), "{says}");
    assert!(says.contains("; run the command again in a few seconds"));

    // The tests do that, but whatever else is wrong with a run stays wrong.
    let runs = Cell::new(0);
    let is_right = |_: &Output| {
        runs.set(runs.get() + 1);
        false
    };
    let problem = problem_until_confirmed(mini, &["item", "list"], is_right);
    assert!(problem.is_some());
    assert_eq!(runs.get(), 1);
    // The main machine may have given up on its step by now, and here the next one is far away.
    hub.stop_holding("boards.list");
}

#[test]
fn a_command_does_not_wait_when_the_newest_copy_of_an_old_main_machine_is_here() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mac, mini } = &machines;
    hub.forget_times_of_copies();
    let list = &["item", "list"][..];
    // The first one may have to wait until it is clear that nothing has changed.
    mini.ok(list);
    for command in [list, &["boards", "--json"]] {
        let before = questions(hub);
        let [_, says] = texts(mini.run(command));
        assert!(!says.contains("only as of"), "{says}");
        assert_eq!(questions(hub), before + 1, "{command:?}");
    }
    assert_eq!(
        json_of(mini, &["item", "list", "--json"]),
        json_of(mac, &["item", "list", "--json"])
    );

    // While the board is open, the live connection gets every copy at once.
    let mut board = open_board(mini);
    board.wait_to_see("first on");
    let is_silent = || {
        let before = questions(hub);
        let [_, says] = texts(mini.run(list));
        assert!(says.contains(", up to date: "), "{says}");
        questions(hub) == before
    };
    // The live connection itself asks now and then, on a slow computer during many commands.
    assert!((0..50).any(|_| is_silent()), "every command asks");
    board.send("q");
}

#[test]
fn a_command_says_why_there_may_be_newer_changes_and_does_not_wait() {
    let (machines, live) = Machines::joined();
    let Machines { hub, mini, .. } = &machines;
    drop(live);
    let list = &["item", "list"][..];
    let json = mini.ok(&["item", "list", "--json"]);
    // Runs two commands. Each asks only once and says `why`. Returns how many requests they made.
    let run = |why: &str| {
        forget_the_last_question(&machines);
        let before = hub.requests().len();
        for command in [list, &["boards"]] {
            let asked = questions(hub);
            let [shown, says] = texts(mini.run(command));
            // A question that is never answered may get there after the command has given up.
            wait_until("a question", || questions(hub) > asked);
            assert_eq!(questions(hub), asked + 1, "{command:?}: {says}");
            if command == ["boards"] {
                assert!(shown.contains(" · on mac, only as of "), "{shown}");
                let warning = "warning: board demo of mac may have newer changes: ";
                assert!(says.starts_with(&format!("{warning}{why}")), "{says}");
            } else {
                assert!(shown.contains("first on mac"), "{shown}");
                let note = "note: this is board demo of mac only as of ";
                assert!(says.starts_with(note), "{says}");
                let warning = format!("\nwarning: there may be newer changes: {why}");
                assert!(says.contains(&warning), "{says}");
            }
        }
        hub.requests().len() - before
    };

    hub.last_seen("mac", SignedDuration::from_mins(5));
    run("mac has been offline for 5m\n");
    hub.fail(Some(Fault::Disconnect));
    // It is not tried again, unlike by a command that needs the hub.
    assert_eq!(run("the hub cannot be reached: "), 2);
    assert_eq!(mini.ok(&["item", "list", "--json"]), json);
    // That says nothing about the copy, so nobody finds it there later.
    let status = json_of(mini, &["hub", "status", "--json"]);
    assert_eq!(status["joined_boards"][0]["problem"], Value::Null);

    let too_late = "the hub did not answer in time";
    hub.fail(Some(Fault::Silence));
    let begun = Instant::now();
    assert_eq!(run(too_late), 2);
    // It does give the hub its three seconds. This is a lower bound: a busy machine only
    // waits longer.
    assert!(begun.elapsed() >= 2 * Duration::from_secs(3));

    // It waits for less than six, so an answer after that is too late, however fast the computer
    // is. How long the command takes would also say how busy that is.
    hub.fail(None);
    hub.set_slow("boards.getCopy", Duration::from_secs(6));
    for command in [list, &["boards"]] {
        let [_, says] = texts(mini.run(command));
        assert!(says.contains(too_late), "{command:?}: {says}");
    }
}

/// A connected main machine has not said in time whether anything has changed. When the time of
/// the command is up, `get_newest_within`, `seek` and `ask_once` hand `MainHasNotAnswered` back to
/// the command, which tells the human why it stops waiting.
#[test]
fn a_main_machine_that_has_not_answered_in_time_is_told_about() {
    let (machines, live) = Machines::joined();
    let Machines { hub, mini, .. } = &machines;
    // Neither computer keeps the hub busy with a connection of its own.
    drop(live);
    // `mac` has one, and has not said anything for longer than a question waits for it.
    hub.pretend_live("mac", true);
    hub.last_seen("mac", SignedDuration::from_secs(40));
    // At the pace of a release build it would wait out the time of the command. Here the first
    // answer is enough, so that only the product's own limit could hold it up.
    let mut command = mini.command(&["item", "list"]);
    command
        .env("HERDR_SCRUM_TEST_POLL_MS", "60000")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = output_within_at_most(
        command,
        Duration::from_secs(2),
        "a command whose time is up",
    );
    let [shown, says] = texts(output);
    assert!(shown.contains("first on mac"), "{shown}");
    let why = "mac has not said in time whether anything has changed there, and may be busy; \
               run the command again in a few seconds";
    assert!(
        says.contains(&format!("warning: there may be newer changes: {why}")),
        "{says}"
    );
}

#[test]
fn commands_on_an_own_board_or_on_an_item_that_is_here_ask_nobody() {
    let machines = Machines::new();
    let Machines { hub, mac, mini } = &machines;
    let requests = hub.requests().len();
    for command in [&["item", "list"][..], &["item", "show", "S-1"], &["boards"]] {
        let [_, says] = texts(mac.run(command));
        assert_eq!(says, "", "{command:?}");
    }
    assert_eq!(hub.requests().len(), requests, "the board is shared");

    // S-1 came from `mac`, and its agent is at work on `mini`.
    mini.ok(&["item", "new", "work"]);
    mini.ok(&["item", "move", "S-1", "ready"]);
    let [board, ..] = hub.board("demo");
    let dispatch = TestDispatch {
        board,
        main_machine: hub.machine_id("mac"),
        ..TestDispatch::default()
    };
    let database = Connection::open(mini.path("state/scrum.db")).expect("open");
    received(&database, &dispatch);
    fs::remove_dir_all(mini.path("demo")).expect("make room for a clone");
    fs::create_dir(mini.path("demo")).expect("a directory");
    machines.clone_for(mini, &[]);
    let live = LiveConnection::of(mac);
    mini.ok(&["boards", "join"]);
    drop(live);
    // A request of the connection that just ended may still arrive at the Hub.
    let quiet = || {
        let before = hub.requests().len();
        sleep(Duration::from_millis(100));
        hub.requests().len() == before
    };
    wait_until("the live connection to be gone", quiet);
    let requests = hub.requests().len();
    for args in [
        &["item", "show", "S-1"][..],
        &["item", "block", "S-1", "--reason", "a question"],
        &["item", "unblock", "S-1"],
    ] {
        let mut command = mini.command(args);
        let [shown, says] = texts(command.env("HERDR_PANE_ID", PANE).output().expect("run"));
        assert!(!says.contains("note: "), "{args:?}: {shown}{says}");
    }
    assert_eq!(hub.requests().len(), requests, "the agent works on its own");
    // Anybody else sees the board of `mac`.
    let [shown, says] = texts(mini.run(&["item", "show", "S-1"]));
    assert!(shown.contains("first on mac"), "{shown}");
    assert!(
        says.starts_with("note: this is board demo of mac"),
        "{says}"
    );
    assert!(hub.requests().len() > requests);

    let alone = Home::new();
    for command in [&["item", "list"][..], &["boards"]] {
        let [_, says] = texts(alone.run(command));
        assert_eq!(says, "", "{command:?}");
    }
    for file in ["state/copies", "state/scrum.hub-step.lock"] {
        assert!(!alone.path(file).exists(), "{file}");
    }
}
