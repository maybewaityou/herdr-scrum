//! `item prompt`, `item focus` and the changes of an item whose agent works on another machine:
//! two computers with a state directory each, and a stand-in for the hub between them.

use std::fs::{self, File};
use std::thread::sleep;
use std::time::Duration;

use jiff::SignedDuration;
use rusqlite::Connection;
use serde_json::Value;

use crate::common::{git_init, start, wait_until, write_script};
use crate::screen::Screen;
use crate::test_dispatch::{AGENT, TestDispatch, dispatched, received};
use crate::test_hub::TestHub;
use crate::watch::Home;

/// The agent of the item. It takes down what it gets, and the test decides what goes wrong
/// with files:
///
/// - `answer`: Herdr says this instead of handing it over.
/// - `kill-before` and `kill-after`: whoever has called Herdr is killed before or after the
///   agent has the text, and hears no answer.
/// - `slow`: Herdr waits until the file is gone.
const HERDR: &str = r#"#!/bin/sh
home=$(dirname "$0")/..
[ "$1 $2" = "agent list" ] && {
  echo '{"id":"cli:agent:list","result":{"type":"agent_list","agents":[{"agent":"claude","name":"scrum-demo-s-1","pane_id":"w1:p1","agent_status":"idle","agent_session":{"value":"mini-session"}}]}}'
  exit 0
}
[ "$1 $2" = "agent prompt" ] || exec "$home/bin/other-herdr" "$@"
# Between that process and this one there is a shell.
caller=$(ps -o ppid= -p $PPID)
echo $caller $PPID $$ > "$home/processes"
echo "$4" >> "$home/asked"
[ -f "$home/kill-before" ] && kill -9 $caller
while [ -f "$home/slow" ] && @TEST_RUNS@; do sleep 0.02; done
if [ -f "$home/answer" ]; then
  cat "$home/answer" >&2
  exit 1
fi
echo "$3: $4" >> "$home/got"
[ -f "$home/kill-after" ] && kill -9 $caller
echo '{"id":"cli:agent","result":{"agent":{"agent":"claude","name":"dev"}}}'
"#;

const EXITED: &str = r#"{"error":{"code":"agent_not_found","message":"agent target not found"}}"#;

struct Pair {
    hub: TestHub,
    /// The main machine, whose item S-1 is at `mini`.
    mac: Home,
    mini: Home,
    dispatch: TestDispatch,
}

fn database(home: &Home) -> Connection {
    let database = Connection::open(home.path("state/scrum.db")).expect("open database");
    let wait = database.busy_timeout(Duration::from_secs(30));
    wait.expect("wait for others");
    database
}

impl Pair {
    fn new() -> Self {
        let hub = TestHub::start();
        let mac = Home::new();
        mac.ok(&["hub", "connect", &hub.first_code("mac")]);
        git_init(&mac.path("demo"));
        mac.ok(&["boards", "share"]);
        let invited = mac.ok(&["hub", "invite", "mini"]);
        let mini = Home::new();
        mini.ok(&["hub", "connect", invited.trim()]);
        hub.join("demo", "mini");
        fs::rename(mini.path("bin/herdr"), mini.path("bin/other-herdr")).expect("rename");
        let test_runs = crate::common::while_test_runs(&mini.path(""));
        write_script(
            mini.path("bin/herdr"),
            HERDR.replace("@TEST_RUNS@", &test_runs),
        );
        for home in [&mac, &mini] {
            home.ok(&["watch", "install"]);
            home.ok(&["item", "new", "work"]);
            home.ok(&["item", "move", "S-1", "ready"]);
        }
        let dispatch = dispatched(&database(&mac), "S-1", "mini");
        received(&database(&mini), &dispatch);
        // So that `mac` knows how `mini` is.
        mac.tick();
        Self {
            hub,
            mac,
            mini,
            dispatch,
        }
    }

    fn prompt(&self, text: &str) -> String {
        self.mac.ok(&["item", "prompt", "S-1", text])
    }

    /// What is on its way arrives and has its effect, and so do the answers.
    fn pass_on(&self) {
        self.mac.tick();
        self.mini.tick();
        wait_until("handed over", || {
            // What was interrupted goes on with the next step.
            self.waiting() == 0 || {
                self.mini.tick();
                false
            }
        });
        self.mini.tick();
        self.mac.tick();
    }

    /// How many texts `mini` has that the agent has not got yet.
    fn waiting(&self) -> i64 {
        let count = "SELECT count(*) FROM received_prompt";
        let count = database(&self.mini).query_row(count, [], |row| row.get(0));
        count.expect("the table")
    }

    /// Have a file on `mini` that its Herdr looks for.
    fn set(&self, name: &str, content: &str) {
        fs::write(self.mini.path(name), content).expect("write");
    }

    fn unset(&self, name: &str) {
        fs::remove_file(self.mini.path(name)).expect("remove");
    }

    fn lines(&self, name: &str) -> Vec<String> {
        let text = fs::read_to_string(self.mini.path(name)).unwrap_or_default();
        text.lines().map(str::to_string).collect()
    }

    /// What the agent has got, in this order.
    fn got(&self) -> Vec<String> {
        self.lines("got")
    }
}

/// The notes of all events of this kind in the history of S-1.
fn notes(home: &Home, kind: &str) -> Vec<String> {
    let shown = home.ok(&["item", "show", "S-1", "--json"]);
    let shown: Value = serde_json::from_str(&shown).expect("json");
    let events = shown["events"].as_array().expect("events").iter();
    let events = events.filter(|event| event["kind"] == kind);
    let notes = events.map(|event| event["note"].as_str().unwrap_or_default().to_string());
    notes.collect()
}

fn refused(home: &Home, args: &[&str]) -> String {
    let output = home.run(args);
    assert!(!output.status.success(), "{args:?}");
    String::from_utf8(output.stderr).expect("utf-8")
}

fn to_the_agent(texts: &[&str]) -> Vec<String> {
    let texts = texts.iter().map(|text| format!("{AGENT}: {text}"));
    texts.collect()
}

#[test]
fn messages_get_to_the_agent_on_the_other_machine_in_their_order() {
    let pair = Pair::new();
    let texts = ["先提交再继续", "and then: it's \"done\" $HOME", "-n"];
    let expected = "sent to mini, where the agent of S-1 works\n";
    for text in &texts[..2] {
        assert_eq!(pair.prompt(text), expected);
    }
    // A text that begins like an option.
    pair.mac.ok(&["item", "prompt", "S-1", "--", texts[2]]);
    assert_eq!(notes(&pair.mac, "prompted"), texts);
    assert!(pair.got().is_empty(), "it does not wait for the other one");
    pair.pass_on();
    assert_eq!(pair.got(), to_the_agent(&texts));
    assert_eq!(
        notes(&pair.mini, "prompted"),
        texts,
        "as for a message there"
    );

    pair.pass_on();
    assert_eq!(pair.got().len(), 3);
    assert_eq!(notes(&pair.mac, "prompt_not_delivered"), [""; 0]);
    let left: Vec<_> = fs::read_dir(pair.mini.path("state"))
        .expect("list")
        .collect();
    let left = left
        .iter()
        .map(|it| it.as_ref().expect("a file").file_name());
    let left: Vec<_> = left
        .filter(|it| it.to_string_lossy().contains("prompt"))
        .collect();
    assert!(left.is_empty(), "{left:?}");

    let sent = pair
        .mac
        .ok(&["item", "prompt", "S-1", "go on", "--json", "--capture"]);
    let sent: Value = serde_json::from_str(&sent).expect("json");
    assert_eq!(sent["machine"], "mini");
    assert_eq!(
        (&sent["online"], &sent["event"]),
        (&true.into(), &"prompted".into())
    );
    assert_eq!((&sent["agent"], &sent["chars"]), (&AGENT.into(), &5.into()));
    let why = "the agent is on mini, and its output stays there";
    assert_eq!(sent["capture_error"], why);
}

/// Before the agent has the text, after that and before anybody knows of it, for one text after
/// the other.
#[test]
fn an_agent_gets_each_message_once_although_whoever_hands_it_over_is_killed() {
    for kill in ["kill-before", "kill-after"] {
        let pair = Pair::new();
        let texts = ["one", "two", "three"];
        for text in texts {
            pair.prompt(text);
        }
        pair.set(kill, "");
        pair.pass_on();
        assert_eq!(pair.lines("asked"), texts, "{kill}");
        assert_eq!(pair.got(), to_the_agent(&texts), "{kill}");
        assert_eq!(notes(&pair.mini, "prompted"), texts, "{kill}");
        assert_eq!(notes(&pair.mac, "prompt_not_delivered"), [""; 0], "{kill}");
    }
}

/// At any other moment.
#[test]
fn an_agent_gets_each_message_once_whenever_a_process_is_killed() {
    let pair = Pair::new();
    let texts: Vec<String> = (0..8).map(|number| format!("text {number}")).collect();
    for text in &texts {
        pair.prompt(text);
    }
    pair.mac.tick();
    let item: i64 = {
        let select = "SELECT id FROM item WHERE key = 'S-1'";
        let item = database(&pair.mini).query_row(select, [], |row| row.get(0));
        let item = item.expect("S-1");
        // As if somebody was handing them over, so that nobody begins before the test does.
        let lock = pair.mini.path(&format!("state/scrum.prompt-{item}.lock"));
        let lock = File::create(lock).expect("create");
        lock.try_lock().expect("lock");
        pair.mini.tick();
        assert_eq!(pair.waiting(), 8);
        item
    };
    assert!(pair.got().is_empty());

    let deliver = ["hub", "deliver", &item.to_string()];
    let mut kills = 0_u64;
    while pair.waiting() > 0 {
        let mut process = pair.mini.command(&deliver).spawn().expect("start");
        // It takes some of them to get anywhere, and the time for that differs a lot. Where
        // none has got through in the usual time, the later ones have more of it.
        let more = (kills / 22 + 1).next_power_of_two();
        sleep(Duration::from_millis(kills * 7 % 150 * more));
        process.kill().expect("kill");
        let status = process.wait().expect("wait");
        kills += u64::from(!status.success());
        assert!(kills < 1000, "{:?}", pair.got());
    }
    assert!(kills > 0);
    pair.pass_on();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    assert_eq!(pair.got(), to_the_agent(&texts));
    assert_eq!(notes(&pair.mini, "prompted"), texts);
    assert_eq!(notes(&pair.mac, "prompt_not_delivered"), [""; 0]);
}

/// A process that is killed after the hub has the message or before that, on either side.
#[test]
fn no_message_is_lost_or_doubled_on_its_way() {
    let pair = Pair::new();
    for (number, is_done) in [(0, false), (1, true)] {
        let text = format!("text {number}");
        pair.prompt(&text);
        for home in [&pair.mac, &pair.mini] {
            for count in 0..4 {
                pair.hub.cut_off(Some((count, is_done)));
                home.tick();
                pair.hub.cut_off(None);
            }
        }
    }
    // What was tried in vain is tried again after a while.
    let earlier = "UPDATE outgoing_message SET retry_at = failed_at";
    for home in [&pair.mac, &pair.mini] {
        database(home).execute(earlier, []).expect("backdate");
    }
    pair.pass_on();
    assert_eq!(pair.got(), to_the_agent(&["text 0", "text 1"]));
}

#[test]
fn a_message_for_a_machine_that_is_offline_waits_for_it() {
    let pair = Pair::new();
    pair.hub.last_seen("mini", SignedDuration::from_mins(200));
    let list = "UPDATE hub SET listed_at = '2026-12-01T00:00:00Z'";
    database(&pair.mac).execute(list, []).expect("backdate");
    let said = pair.prompt("first");
    let expected = "kept for mini, where the agent of S-1 works; this computer has not heard";
    assert!(said.starts_with(expected), "{said}");

    pair.mac.tick();
    let said = pair.prompt("second");
    let expected = "sent to mini, which has been offline for 3h 20m; the agent of S-1 gets it once \
                    that machine is back\n";
    assert_eq!(said, expected);
    let sent = pair.mac.ok(&["item", "prompt", "S-1", "third", "--json"]);
    let sent: Value = serde_json::from_str(&sent).expect("json");
    assert_eq!(sent["online"], false);
    pair.mac.tick();
    assert!(pair.got().is_empty());

    pair.pass_on();
    assert_eq!(pair.got(), to_the_agent(&["first", "second", "third"]));
}

#[test]
fn the_human_hears_what_was_not_delivered_and_why_and_nobody_sends_it_again() {
    let pair = Pair::new();
    pair.mac.configure("enabled = true");
    for (answer, note) in [
        (
            r#"{"error":{"code":"agent_blocked","message":"agent is waiting for input"}}"#,
            "not delivered by mini, the agent is Waiting for Approval: 先提交再继续",
        ),
        (
            EXITED,
            "not delivered by mini, the agent has exited: 先提交再继续",
        ),
        (
            r#"{"error":{"code":"server_not_running","message":"start herdr first"}}"#,
            "not delivered by mini, the Herdr session does not run: 先提交再继续",
        ),
    ] {
        pair.set("answer", answer);
        pair.prompt("先提交再继续");
        pair.pass_on();
        assert_eq!(
            notes(&pair.mac, "prompt_not_delivered").last().unwrap(),
            note
        );
        let told = pair.mac.notifications();
        let told: Vec<&str> = told.lines().collect();
        assert_eq!(
            told.last(),
            Some(&&*format!("herdr-scrum · demo|S-1: {note}"))
        );
        let status = pair.mac.ok(&["hub", "status"]);
        assert!(status.contains(note), "{status}");
    }
    assert!(notes(&pair.mini, "prompted").is_empty());

    pair.unset("answer");
    pair.pass_on();
    assert_eq!(pair.lines("asked").len(), 3);
    assert_eq!(notes(&pair.mac, "prompt_not_delivered").len(), 3);
    let told = pair.mac.notifications();
    assert_eq!(told.matches("not delivered").count(), 3, "{told}");
    pair.prompt("now");
    pair.pass_on();
    assert_eq!(pair.got(), to_the_agent(&["now"]));
}

/// Nobody can say whether the agent has it if Herdr was killed as well.
#[test]
fn a_message_that_may_have_arrived_is_not_sent_again() {
    let pair = Pair::new();
    pair.set("slow", "");
    pair.prompt("one");
    pair.mac.tick();
    pair.mini.tick();
    wait_until("asked", || pair.lines("asked").len() == 1);
    // As when the computer is switched off: none of the three is left.
    let processes = pair.lines("processes").concat();
    let killed = start("kill")
        .arg("-9")
        .args(processes.split_whitespace())
        .status();
    assert!(killed.expect("kill").success(), "{processes}");

    pair.unset("slow");
    pair.pass_on();
    assert_eq!(pair.lines("asked"), ["one"]);
    let note = "maybe not delivered by mini, which was interrupted: one";
    assert_eq!(notes(&pair.mac, "prompt_not_delivered"), [note]);
    pair.prompt("two");
    pair.pass_on();
    assert_eq!(pair.got(), to_the_agent(&["two"]));
}

#[test]
fn an_agent_that_does_not_work_there_gets_no_message() {
    let pair = Pair::new();
    let mac = database(&pair.mac);
    let prompt = ["item", "prompt", "S-1", "go on"];
    let starting = "UPDATE dispatch SET started_at = NULL";
    mac.execute(starting, []).expect("on its way");
    let why = refused(&pair.mac, &prompt);
    let expected = "S-1 has been dispatched to mini, where its agent has not started yet";
    assert!(why.contains(expected), "{why}");

    let started = "UPDATE dispatch SET started_at = dispatched_at";
    mac.execute(started, []).expect("started");
    assert!(refused(&pair.mac, &["item", "prompt", "S-1", "  "]).contains("must not be empty"));
    pair.mac.ok(&["item", "move", "S-1", "cancelled"]);
    let why = refused(&pair.mac, &prompt);
    let expected = "S-1 is not worked on at mini any more: its dispatch is over";
    assert!(why.contains(expected), "{why}");
    assert!(notes(&pair.mac, "prompted").is_empty());
    let sent = pair.hub.messages();
    assert!(sent.iter().all(|message| message.kind != "prompt"));
}

/// What the main machine has ended, nobody has to hear of any more.
#[test]
fn what_arrives_for_an_earlier_dispatch_has_no_effect() {
    let pair = Pair::new();
    pair.prompt("too late");
    pair.mac.tick();
    let over = "UPDATE received_dispatch SET step = 'ended', stop_reason = 'done' WHERE id = ?1";
    let ended = database(&pair.mini).execute(over, [&pair.dispatch.id]);
    assert_eq!(ended.expect("end"), 1);
    pair.pass_on();
    assert!(pair.lines("asked").is_empty());
    assert_eq!(pair.waiting(), 0);
}

/// How it goes when somebody can be asked is in `focus_elsewhere.rs`.
#[test]
fn the_main_machine_does_not_wait_for_a_machine_that_is_offline() {
    let pair = Pair::new();
    pair.hub.last_seen("mini", SignedDuration::from_mins(200));
    pair.mac.tick();
    let why = refused(&pair.mac, &["item", "focus", "S-1"]);
    let expected = "Error: the agent of S-1 is on mini, which has been offline for 3h 20m\n";
    assert_eq!(why, expected, "and it is not looked for here");
}

#[test]
fn a_message_from_the_board_gets_there_or_comes_back() {
    let pair = Pair::new();
    let mut command = pair.mac.command(&["board"]);
    command.env("TERM", "xterm-256color");
    let mut board = Screen::show(command, pair.mac.temp.path());
    board.wait_to_see("S-1");
    pair.set("answer", EXITED);
    // From the first column to In Progress.
    board.send("ll");
    board.send("p");
    board.wait_to_see("Prompt S-1");
    board.send("try it\r");
    board.wait_to_see("sent to mini, where the agent of S-1 works");
    pair.pass_on();
    board.wait_to_see("S-1: not delivered by mini, the agent has exited: try it");
    assert!(pair.got().is_empty());

    pair.unset("answer");
    board.send("p");
    board.wait_to_see("try it_");
    board.send(" again\r");
    board.wait_until("closed", |shown| !shown.contains("Prompt S-1"));
    wait_until("written", || notes(&pair.mac, "prompted").len() == 2);
    pair.pass_on();
    assert_eq!(pair.got(), to_the_agent(&["try it again"]));
}
