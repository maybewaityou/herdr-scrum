//! Messages between machines, against a stand-in for the hub.

use std::collections::BTreeSet;
use std::thread::sleep;
use std::time::Duration;

use jiff::Timestamp;
use ring::hmac;
use serde_json::{Value, json};

use crate::common::{git_init, wait_until};
use crate::hub::secrets;
use crate::live_connection::Process;
use crate::test_hub::{Fault, Message, TestHub};
use crate::watch::Home;

/// A computer that shares the board `demo`, which the machine `mini` has joined.
pub fn main_machine(hub: &TestHub) -> Home {
    let mac = Home::new();
    mac.ok(&["hub", "connect", &hub.first_code("mac")]);
    git_init(&mac.path("demo"));
    mac.ok(&["boards", "share"]);
    mac.ok(&["hub", "invite", "mini"]);
    hub.join("demo", "mini");
    mac
}

/// Have the hub get a message from `mini` for `mac`, with the signature that `mini` would make.
pub fn send(hub: &TestHub, mac: &Home, number: usize, kind: &str, payload: &Value) -> String {
    let id = format!("6f1f7c1e-0000-4000-8000-{number:012}");
    let message = signed(hub, mac, ("mini", "mac"), &id, kind, payload, None);
    hub.put_message(message);
    id
}

/// A message about the board `demo` with the signature of a machine that has the key of `home`.
pub fn signed(
    hub: &TestHub,
    home: &Home,
    (from, to): (&str, &str),
    id: &str,
    kind: &str,
    payload: &Value,
    file: Option<&str>,
) -> Message {
    let mut message = Message {
        seq: 0,
        id: id.to_string(),
        board: hub.board("demo")[0].clone(),
        from: hub.machine_id(from),
        to: hub.machine_id(to),
        kind: kind.to_string(),
        sent_at: Timestamp::now().to_string(),
        file: file.map(str::to_string),
        payload: payload.to_string(),
        signature: String::new(),
        is_taken: false,
        is_done: false,
        is_withdrawn: false,
    };
    let Message {
        id,
        board,
        from,
        to,
        kind,
        sent_at,
        payload,
        ..
    } = &message;
    let file = file.unwrap_or_default();
    let signed = ["1", kind, board, from, to, id, sent_at, file, payload].join("\n");
    let [_, key] = secrets(home);
    let key: Vec<u8> = (0..key.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&key[at..at + 2], 16).expect("hex"))
        .collect();
    let key = hmac::Key::new(hmac::HMAC_SHA256, &key);
    let signature = hmac::sign(&key, signed.as_bytes());
    let signature = signature.as_ref().iter().map(|byte| format!("{byte:02x}"));
    message.signature = signature.collect();
    message
}

fn messages(home: &Home) -> Value {
    let status = home.ok(&["hub", "status", "--json"]);
    let status: Value = serde_json::from_str(&status).expect("json");
    status["messages"].clone()
}

#[test]
fn the_status_shows_what_was_not_sent_yet_and_what_went_wrong() {
    let hub = TestHub::start();
    let mac = main_machine(&hub);
    mac.ok(&["watch", "install"]);
    let nothing = json!({ "unsent": 0, "oldest_unsent_at": null, "last_problem": null });
    assert_eq!(messages(&mac), nothing);

    // This build has to answer that it does not know what it means.
    hub.fail_after(0, "messages.send", Some(Fault::Text(503, "")));
    let payload = json!({ "format": 1, "key": "S-1", "dispatch": null });
    send(&hub, &mac, 1, "from_the_future", &payload);
    mac.tick();
    let shown = mac.ok(&["hub", "status"]);
    let lines: Vec<&str> = shown.lines().collect();
    let line = lines
        .iter()
        .position(|line| line.starts_with("  messages: "));
    let line = line.expect("a line");
    let waits = "  messages: 1 not sent yet, the oldest for ";
    assert!(lines[line].starts_with(waits), "{shown}");
    assert!(lines[line + 1].starts_with("    last problem, "), "{shown}");
    let problem = "the message `not_understood` about S-1 is not sent yet: the hub has an error";
    assert!(lines[line + 1].contains(problem), "{shown}");
    let status = messages(&mac);
    assert_eq!(status["unsent"], 1);
    let is_time = |value: &Value| {
        let text = value.as_str().expect("a time");
        text.parse::<Timestamp>().is_ok()
    };
    assert!(is_time(&status["oldest_unsent_at"]), "{status}");
    assert!(is_time(&status["last_problem"]["at"]), "{status}");

    hub.fail_after(0, "messages.send", None);
    wait_until("sent", || {
        mac.tick();
        messages(&mac)["unsent"] == 0
    });
    let shown = mac.ok(&["hub", "status"]);
    assert!(shown.contains("\n  messages: all sent\n"), "{shown}");
    let problem = "mini has sent the message `from_the_future` about S-1, which this version of \
                   herdr-scrum does not understand; update it";
    assert!(shown.contains(problem), "{shown}");
    assert_eq!(hub.messages().len(), 2);
}

/// Two problems less than a millisecond apart, written with different numbers of fractional
/// digits: text order is not time order, but `hub status` shows the later one.
#[test]
fn the_status_shows_the_latest_problem_by_time_however_it_is_written() {
    let hub = TestHub::start();
    let mac = main_machine(&hub);
    let earlier = "2026-12-30T12:00:00.1234Z";
    let later = "2026-12-30T12:00:00.123456Z";
    let database = rusqlite::Connection::open(mac.path("state/scrum.db")).expect("database");
    for (id, at, note) in [("1", earlier, "from here"), ("2", later, "from there")] {
        database
            .execute(
                "INSERT INTO incoming_message
                   (id, hub_board_id, from_machine, kind, sent_at, state, at, note)
                 VALUES (?1, 'b_1', 'm_mini', 'ping', ?2, 'problem', ?2, ?3)",
                rusqlite::params![id, at, note],
            )
            .expect("insert");
    }
    drop(database);

    let status = messages(&mac);
    assert_eq!(status["last_problem"]["message"], "from there", "{status}");
    assert_eq!(status["last_problem"]["at"], later, "{status}");
    let shown = mac.ok(&["hub", "status"]);
    assert!(shown.contains(": from there"), "{shown}");
}

/// The answer that a message leads to shows how often it was handled.
#[test]
fn each_message_is_handled_once_although_the_process_is_killed_again_and_again() {
    const MESSAGES: usize = 40;
    /// No process gets further than this, however late the test notices what it does.
    const ANSWERS_AT_ONCE: usize = 8;
    let hub = TestHub::start();
    let mac = main_machine(&hub);
    let ids: BTreeSet<String> = (0..MESSAGES)
        .map(|number| {
            let key = format!("S-{}", number % 7);
            let payload = json!({ "format": 1, "key": key, "dispatch": null });
            send(&hub, &mac, number, "from_the_future", &payload)
        })
        .collect();
    let answers = || {
        let messages = hub.messages().into_iter();
        let answers = messages.filter(|message| message.kind == "not_understood");
        answers.map(|answer| {
            let payload: Value = serde_json::from_str(&answer.payload).expect("json");
            payload["message"].as_str().expect("an id").to_string()
        })
    };
    // Each time it gets a little further, and is killed some time after one of its requests.
    let mut in_the_middle = 0;
    for index in 0.. {
        let before = hub.requests().len();
        hub.hold("messages.send");
        for _ in 0..ANSWERS_AT_ONCE {
            hub.let_through("messages.send");
        }
        let process = Process::start(mac.command(&["hub", "run"]));
        wait_until("under way", || {
            let is_there = hub.requests().len() > before + index;
            is_there || hub.holds("messages.send") || answers().count() == MESSAGES
        });
        sleep(Duration::from_millis(index as u64 % 5));
        drop(process);
        hub.stop_holding("messages.send");
        // A real hub sees at once that they are gone. Too many would keep the next one out.
        hub.close_streams();
        match answers().count() {
            0 => {}
            MESSAGES => break,
            _ => in_the_middle += 1,
        }
    }
    assert!(in_the_middle > 2, "{in_the_middle}");
    let _process = Process::start(mac.command(&["hub", "run"]));
    wait_until("all done", || {
        let done = hub.messages().into_iter().filter(|message| message.is_done);
        done.count() == MESSAGES && messages(&mac)["unsent"] == 0
    });
    assert_eq!(answers().count(), MESSAGES);
    assert_eq!(answers().collect::<BTreeSet<_>>(), ids);
}
