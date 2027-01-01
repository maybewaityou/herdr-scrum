//! Two computers with a database each, and a stand-in for the Hub between them.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::{Child, Command};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

use serde_json::Value;

use super::super::hub::tests::{Computer, error};
use super::super::hub::{self as connection, check_in_with};
use super::super::shared_boards::tests::{add_item, git, main_machine};
use super::*;
use crate::config::NotificationsConfig;
use crate::domain::Board;
use crate::hub::sha256;
use crate::process;
use crate::service::live_connection::End;
use crate::test_fake::write_fake;
use crate::test_hub::{Fault, Message, TestHub};
use crate::test_script::for_at_most;

/// More than any machine needs. It is only the limit of a wait for something that has to
/// happen: a busy machine can take long, and a program that does nothing fails instead of
/// waiting forever.
const LONG: Duration = Duration::from_secs(60);

/// `mac` shares the board `demo`, and `mini` has joined it.
struct Pair {
    hub: TestHub,
    mac: Computer,
    mini: Computer,
    demo: Board,
}

impl Pair {
    fn new() -> Self {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        let invitation = connection::invite(&mut mac.store, "mini").expect("invite");
        let mut mini = Computer::new();
        connection::connect(&mut mini.store, &invitation.code).expect("connect");
        hub.join("demo", "mini");
        Self {
            hub,
            mac,
            mini,
            demo,
        }
    }

    /// Have `mac` write a message for `mini` about an item. Returns its id.
    fn write(&mut self, kind: &str, key: &str) -> String {
        self.write_with(kind, key, None)
    }

    /// The same, with a file that has this in it.
    fn write_with(&mut self, kind: &str, key: &str, file: Option<&str>) -> String {
        let name = file.map(|file| {
            let files = Files::of(&self.mac.store).expect("a directory");
            let write = |to: &Path| {
                std::fs::write(to, file)?;
                Ok(((), Some(sha256(file.as_bytes()))))
            };
            let ((), name) = files.keep(write).expect("keep");
            name.expect("a file")
        });
        let message = NewMessage {
            board: &self.hub.board("demo")[0],
            to: &self.hub.machine_id("mini"),
            kind,
            payload: json!({ "format": 1, "key": key, "dispatch": null }),
            file: name.as_deref(),
        };
        send(&mut self.mac.store, &message).expect("write")
    }

    /// The messages of this kind that the Hub has got.
    fn sent(&self, kind: &str) -> Vec<Message> {
        let mut messages = self.hub.messages();
        messages.retain(|message| message.kind == kind);
        messages
    }

    /// The ids of the messages that have taken effect on `mini`, in this order.
    fn effects(&self) -> Vec<String> {
        let mini = self.hub.machine_id("mini");
        let answers = self.sent("pong").into_iter();
        let of = answers
            .filter(|message| message.from == mini)
            .map(|message| text(&payload(&message)["of"]));
        of.collect()
    }

    /// Whether the Hub need not keep any message.
    fn is_all_done(&self) -> bool {
        self.hub.messages().iter().all(|message| message.is_done)
    }

    /// Send a message in the name of `mac`, as only somebody with the key can.
    fn sign(&mut self, id: &str, change: impl Fn(&mut Message)) {
        let (credentials, _) = connection::connection(&mut self.mac.store).expect("connected");
        self.hub.change_messages(|message| {
            if message.id != id {
                return;
            }
            change(message);
            let signed = Signed {
                kind: &message.kind,
                board_id: &message.board,
                from: &message.from,
                to: &message.to,
                id: &message.id,
                sent_at: &message.sent_at,
                file: message.file.as_deref(),
                payload: &message.payload,
            };
            message.signature = signed.sign(&credentials.key).expect("sign");
        });
    }
}

fn payload(message: &Message) -> Value {
    serde_json::from_str(&message.payload).expect("json")
}

fn text(value: &Value) -> String {
    value.as_str().expect("a text").to_string()
}

/// What a message does here is up to the test.
struct Does<F>(F);

impl<F> Handler for Does<F>
where
    F: Fn(&Incoming, &Handling<'_>) -> Result<Outcome, StoreError>,
{
    fn knows(&self, kind: &str, format: u64) -> bool {
        format == MESSAGE_FORMAT && matches!(kind, "ping" | "pong")
    }

    fn handle(&self, message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
        self.0(message, handling)
    }
}

/// Answer, so that the Hub shows how often a message has taken effect.
fn pong(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    if message.kind == "ping" {
        handling.send(&NewMessage {
            board: &message.board,
            to: &message.from,
            kind: "pong",
            payload: json!({ "format": 1, "key": message.key(), "of": message.id }),
            file: None,
        })?;
    }
    Ok(Outcome::Done)
}

fn step(computer: &mut Computer, handler: &dyn Handler) -> anyhow::Result<Option<Duration>> {
    check_in_with(&mut computer.store, &Config::default(), handler)
}

/// Do the step for more than fits into the time of one on a slow computer. It says so then,
/// and is done again.
fn step_to_the_end(computer: &mut Computer, handler: &dyn Handler) {
    let is_through = (0..20).any(|_| step(computer, handler).expect("a step") != Some(SOON));
    assert!(is_through, "it never ends");
}

/// Do the step in a process that starts anew, once the pause that was set for each problem is
/// over.
fn step_later(computer: &mut Computer, handler: &dyn Handler) {
    let path = computer.dir.path().join("scrum.db");
    computer.store = Store::open(&path).expect("open");
    let store = &mut computer.store;
    let earlier = |mut problem: Failure| {
        let pause = problem.retry_at.duration_since(problem.at).unsigned_abs();
        problem.at -= pause;
        problem.retry_at -= pause;
        problem
    };
    for message in store.outgoing_messages().expect("list") {
        if let Some(problem) = message.problem.map(earlier) {
            let recorded = store.message_is_not_sent(&message.id, &problem);
            recorded.expect("record");
        }
    }
    for message in store.waiting_messages().expect("list") {
        if let Some(problem) = message.problem.map(earlier) {
            let recorded = store.message_has_to_wait(&message.id, &problem);
            recorded.expect("record");
        }
    }
    step(computer, handler).expect("a step");
}

fn waiting(computer: &Computer) -> usize {
    computer.store.waiting_messages().expect("list").len()
}

fn problem(computer: &Computer) -> String {
    let status = computer.store.message_status().expect("status");
    status
        .last_problem
        .map(|(_, text)| text)
        .unwrap_or_default()
}

/// Notifications for the human, which the test finds in a file.
struct Notified {
    dir: tempfile::TempDir,
    config: Config,
}

impl Notified {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let notifier = dir.path().join("notifier");
        let calls = dir.path().join("calls");
        write_fake(
            &notifier,
            format!("#!/bin/sh\necho \"$2\" >> '{}'\n", calls.display()),
        );
        let config = Config {
            notifications: NotificationsConfig {
                enabled: true,
                command: Some(notifier.display().to_string()),
            },
            ..Config::default()
        };
        Self { dir, config }
    }

    fn step(&self, computer: &mut Computer, handler: &dyn Handler) {
        check_in_with(&mut computer.store, &self.config, handler).expect("a step");
    }

    fn texts(&self) -> Vec<String> {
        let calls = std::fs::read_to_string(self.dir.path().join("calls"));
        let calls = calls.unwrap_or_default();
        calls.lines().map(str::to_string).collect()
    }
}

/// A process can end at any request, before the Hub has done what it asks for or after that,
/// and between two of them it leaves the same behind.
#[test]
fn a_message_takes_effect_once_wherever_a_process_stops() {
    let file = "a file in three chunks";
    let try_it = |count: usize, is_done: bool| {
        let case = format!("after {count}, {is_done}");
        let mut pair = Pair::new();
        pair.hub.set_chunk_size(8);
        let with_file = pair.write_with("ping", "S-1", Some(file));
        let after_it = pair.write("ping", "S-1");
        let other = pair.write("ping", "S-2");

        let mut was_cut = false;
        for computer in [&mut pair.mac, &mut pair.mini] {
            pair.hub.cut_off(Some((count, is_done)));
            let _ = step(computer, &Does(pong));
            was_cut |= pair.hub.is_cut_off();
            pair.hub.cut_off(None);
            for _ in 0..2 {
                step_later(computer, &Does(pong));
            }
        }
        step_later(&mut pair.mac, &Does(pong));

        let effects = pair.effects();
        assert_eq!(effects.len(), 3, "{case}");
        let place = |id: &String| effects.iter().position(|effect| effect == id);
        assert!(place(&with_file) < place(&after_it), "{case}");
        assert!(place(&other).is_some(), "{case}");
        assert!(pair.is_all_done(), "{case}");
        let files = Files::of(&pair.mini.store).expect("a directory");
        let arrived = files.read(&sha256(file.as_bytes())).expect("read");
        assert_eq!(arrived.as_deref(), Some(file.as_bytes()), "{case}");
        for computer in [&pair.mac, &pair.mini] {
            assert_eq!(waiting(computer), 0, "{case}");
            let status = computer.store.message_status().expect("status");
            assert_eq!(status.unsent, 0, "{case}");
        }
        was_cut
    };
    let next = AtomicUsize::new(0);
    let most = AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let count = next.fetch_add(1, Ordering::Relaxed);
                    let was_cut = [false, true].map(|is_done| try_it(count, is_done));
                    if was_cut == [false; 2] {
                        break;
                    }
                    most.fetch_max(count, Ordering::Relaxed);
                }
            });
        }
    });
    // Sending takes that many requests at least.
    assert!(most.into_inner() > 10);
}

#[test]
fn a_process_that_ends_while_it_handles_a_message_has_done_nothing() {
    let mut pair = Pair::new();
    let id = pair.write("ping", "S-1");
    step(&mut pair.mac, &Handlers).expect("a step");
    let ends = Does(|message: &Incoming, handling: &Handling<'_>| {
        pong(message, handling)?;
        panic!("the end of the process");
    });
    let ended = catch_unwind(AssertUnwindSafe(|| step(&mut pair.mini, &ends)));
    assert!(ended.is_err());
    assert_eq!(waiting(&pair.mini), 1);
    step_later(&mut pair.mini, &Does(pong));
    step_later(&mut pair.mini, &Does(pong));
    assert_eq!(pair.effects(), [id]);
}

/// Run the Live Connection of a computer as another process does, for as long as `test` takes.
fn with_live_connection(computer: &Computer, test: impl FnOnce()) {
    let database = computer.dir.path().join("scrum.db");
    let is_over = AtomicBool::new(false);
    thread::scope(|scope| {
        let live = scope.spawn(|| {
            let mut store = Store::open(&database).expect("open");
            let is_over = || is_over.load(Ordering::Relaxed);
            live_connection::run_in_a_hurry(&mut store, is_over)
        });
        let result = catch_unwind(AssertUnwindSafe(|| {
            wait_until("connected", || {
                live_connection::status(&computer.store).state
                    == live_connection::LiveState::Connected
            });
            test();
        }));
        is_over.store(true, Ordering::Relaxed);
        let end = live.join().expect("no panic").expect("run");
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
        assert_eq!(end, End::Replaced);
    });
}

#[track_caller]
fn wait_until(what: &str, mut is_so: impl FnMut() -> bool) {
    let begun = Instant::now();
    while !is_so() {
        // LONG only keeps a wait for something that never comes from hanging the test.
        assert!(begun.elapsed() < LONG, "not {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_message_is_sent_within_seconds_also_while_a_large_copy_is_on_its_way() {
    let mut pair = Pair::new();
    let database = pair.mac.dir.path().join("scrum.db");
    let mac = Computer {
        dir: tempfile::tempdir().expect("tempdir"),
        store: Store::open(&database).expect("open"),
    };
    // The process belongs to the database of `pair.mac`, which the test writes to.
    let mac = Computer {
        dir: std::mem::replace(&mut pair.mac.dir, mac.dir),
        store: mac.store,
    };
    with_live_connection(&mac, || {
        let is_there = |pair: &Pair, id: &str| {
            let messages = pair.hub.messages();
            messages.iter().any(|message| message.id == id)
        };
        // If they did not wake the process, each would wait for the step of the next minute.
        let mut ids: Vec<String> = Vec::new();
        wait_until("three messages sent, one after the other", || {
            let is_sent = ids.last().is_none_or(|id| is_there(&pair, id));
            if is_sent && ids.len() < 3 {
                ids.push(pair.write("ping", "S-1"));
                return false;
            }
            is_sent
        });

        // So many chunks take longer than the 20 seconds that the step has for them.
        pair.hub.set_chunk_size(16);
        pair.hub.set_slow("blobs.put", Duration::from_millis(300));
        add_item(&mut pair.mac.store, &pair.demo, "something new");
        pair.hub.watch("demo", true);
        let puts = |pair: &Pair| pair.hub.times("blobs.put").len();
        wait_until("a copy on its way", || puts(&pair) > 0);
        let steps = pair.hub.times("machines.checkIn").len();
        let id = pair.write("ping", "S-1");
        wait_until("sent", || is_there(&pair, &id));
        let before = puts(&pair);
        wait_until("the copy goes on", || puts(&pair) > before);
        let no_other = pair.hub.times("machines.checkIn").len() == steps;
        assert!(no_other, "it did not have to wait for the next step");
        assert_eq!(pair.hub.copies("demo"), []);
        // The rest need not take that long.
        pair.hub.set_slow("blobs.put", Duration::ZERO);
    });
}

#[test]
fn what_was_written_without_a_hub_is_sent_in_order_once_it_is_back() {
    let mut pair = Pair::new();
    pair.hub.fail(Some(Fault::Disconnect));
    let ids: Vec<String> = (0..12)
        .map(|index| pair.write("ping", &format!("S-{}", index % 5)))
        .collect();
    let refused = error(step(&mut pair.mac, &Handlers));
    assert!(refused.contains("cannot be reached"), "{refused}");
    let status = pair.mac.store.message_status().expect("status");
    assert_eq!(status.unsent, 12);
    // It is only gone for a part of the messages this time.
    pair.hub.fail(None);
    pair.hub
        .fail_after(3, "messages.send", Some(Fault::Text(503, "")));
    let soon = step(&mut pair.mac, &Handlers).expect("a step");
    assert!(
        soon.is_some_and(|soon| soon <= Duration::from_secs(2)),
        "{soon:?}"
    );
    assert_eq!(pair.sent("ping").len(), 3);
    let asked = pair.hub.times("messages.send").len();
    assert_eq!(asked, 4, "no later one goes before the one that has failed");
    assert!(problem(&pair.mac).contains("is not sent yet: the hub has an error"));

    pair.hub.fail_after(0, "messages.send", None);
    step_later(&mut pair.mac, &Handlers);
    let sent: Vec<String> = pair.sent("ping").into_iter().map(|it| it.id).collect();
    assert_eq!(sent, ids);
    step(&mut pair.mini, &Does(pong)).expect("a step");
    assert_eq!(pair.effects(), ids);
}

#[test]
fn a_message_that_somebody_has_changed_is_dropped_and_announced_once() {
    let mut pair = Pair::new();
    let changes: [fn(&mut Message); 7] = [
        |message| message.payload = message.payload.replace("S-1", "S-2"),
        |message| message.kind = "pong".to_string(),
        |message| message.id = "6f1f7c1e-0000-4000-8000-000000000001".to_string(),
        |message| message.sent_at = Timestamp::now().to_string(),
        |message| message.file = Some(sha256(b"another")),
        |message| message.from = "m_9".to_string(),
        |message| message.signature = "0".repeat(64),
    ];
    let notified = Notified::new();
    for (index, change) in changes.into_iter().enumerate() {
        let id = pair.write("ping", "S-1");
        step(&mut pair.mac, &Handlers).expect("a step");
        pair.hub.change_messages(|message| {
            if message.id == id {
                change(message);
            }
        });
        notified.step(&mut pair.mini, &Does(pong));
        notified.step(&mut pair.mini, &Does(pong));
        assert!(pair.is_all_done(), "{index}");
        assert_eq!(waiting(&pair.mini), 0, "{index}");
        assert_eq!(pair.hub.messages().len(), index + 1, "{index}: no answer");
        // One of them claims to be from somebody else.
        let expected = if index < 5 { 1 } else { 2 };
        assert_eq!(notified.texts().len(), expected, "{index}");
    }
    let texts = notified.texts();
    assert!(texts[0].contains("it is from mac was dropped"), "{texts:?}");
    assert!(texts[1].contains("from an unknown machine"), "{texts:?}");
    assert!(problem(&pair.mini).contains("it is from mac was dropped"));

    let id = pair.write("ping", "S-1");
    step(&mut pair.mac, &Handlers).expect("a step");
    notified.step(&mut pair.mini, &Does(pong));
    assert_eq!(pair.effects(), [id]);
}

#[test]
fn another_file_than_the_one_that_was_sent_is_not_used() {
    let mut pair = Pair::new();
    let notified = Notified::new();
    let file = "as it was sent";
    let name = sha256(file.as_bytes());
    let with_file = pair.write_with("ping", "S-1", Some(file));
    let after_it = pair.write("ping", "S-1");
    let other = pair.write("ping", "S-2");
    step(&mut pair.mac, &Handlers).expect("a step");
    pair.hub.set_file("demo", &name, Some(b"something else"));
    for _ in 0..3 {
        step_later(&mut pair.mini, &Does(pong));
        notified.step(&mut pair.mini, &Does(pong));
    }
    assert_eq!(pair.effects(), [other.as_str()]);
    let of_file = |pair: &Pair| {
        let mut messages = pair.sent("ping").into_iter();
        messages
            .find(|message| message.id == with_file)
            .expect("it")
    };
    assert!(!of_file(&pair).is_done, "the hub would remove the file");
    let said = problem(&pair.mini);
    assert!(
        said.contains("about S-1 from mac has to wait for its file"),
        "{said}"
    );

    pair.hub.set_file("demo", &name, Some(file.as_bytes()));
    step_later(&mut pair.mini, &Does(pong));
    assert_eq!(pair.effects(), [other, with_file.clone(), after_it]);
    assert!(of_file(&pair).is_done);
}

#[test]
fn a_damaged_file_is_announced_once() {
    let mut pair = Pair::new();
    let notified = Notified::new();
    let name = sha256(b"right");
    pair.write_with("ping", "S-1", Some("right"));
    step(&mut pair.mac, &Handlers).expect("a step");
    pair.hub.set_file("demo", &name, Some(b"wrong"));
    for _ in 0..3 {
        notified.step(&mut pair.mini, &Does(pong));
        let store = &mut pair.mini.store;
        let message = store.waiting_messages().expect("list").remove(0);
        let mut problem = message.problem.expect("a problem");
        problem.retry_at = Timestamp::now();
        store
            .message_has_to_wait(&message.id, &problem)
            .expect("record");
    }
    assert_eq!(pair.hub.times("blobs.get").len(), 3);
    let texts = notified.texts();
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts[0].contains("is damaged"), "{texts:?}");
}

#[test]
fn a_damaged_file_is_fetched_again_less_and_less_often() {
    let mut pair = Pair::new();
    let name = sha256(b"right");
    pair.write_with("ping", "S-1", Some("right"));
    step(&mut pair.mac, &Handlers).expect("a step");
    pair.hub.set_file("demo", &name, Some(b"wrong"));
    let mut pauses = Vec::new();
    for _ in 0..8 {
        // Each step is a process that starts anew, and picks up the pause from the database.
        step_later(&mut pair.mini, &Does(pong));
        let message = pair.mini.store.waiting_messages().expect("list").remove(0);
        let problem = message.problem.expect("a problem");
        pauses.push(problem.retry_at.duration_since(problem.at).as_secs() / 60);
    }
    assert_eq!(pauses, [1, 2, 4, 8, 16, 32, 60, 60]);
    assert_eq!(pair.hub.times("blobs.get").len(), 8);
}

#[test]
fn a_damaged_file_that_is_good_again_is_handled() {
    let mut pair = Pair::new();
    let name = sha256(b"right");
    let id = pair.write_with("ping", "S-1", Some("right"));
    step(&mut pair.mac, &Handlers).expect("a step");
    pair.hub.set_file("demo", &name, Some(b"wrong"));
    step_later(&mut pair.mini, &Does(pong));
    step_later(&mut pair.mini, &Does(pong));
    let message = pair.mini.store.waiting_messages().expect("list").remove(0);
    let problem = message.problem.expect("a problem");
    assert_eq!(
        problem.retry_at.duration_since(problem.at).as_secs(),
        2 * 60
    );

    pair.hub.set_file("demo", &name, Some(b"right"));
    step_later(&mut pair.mini, &Does(pong));
    assert_eq!(pair.effects(), [id]);
    assert_eq!(waiting(&pair.mini), 0);
    assert!(pair.sent("ping")[0].is_done);
}

/// The Hub may remove a file once the message is done with, and lose it at any time.
#[test]
fn a_file_that_the_hub_has_lost_is_sent_again_or_given_up() {
    let mut pair = Pair::new();
    let name = sha256(b"file");
    let id = pair.write_with("ping", "S-1", Some("file"));
    pair.hub.fail_after(
        0,
        "messages.send",
        Some(Fault::Error {
            code: "FILE_INCOMPLETE".to_string(),
            status: 412,
            data: Value::Null,
        }),
    );
    let other = pair.write("ping", "S-2");
    step(&mut pair.mac, &Handlers).expect("a step");
    pair.hub.fail_after(0, "messages.send", None);
    pair.hub.set_file("demo", &name, None);
    step_later(&mut pair.mac, &Handlers);
    assert_eq!(pair.sent("ping").len(), 2);
    assert_eq!(pair.hub.file("demo", &name), b"file");
    step(&mut pair.mini, &Does(pong)).expect("a step");
    assert_eq!(pair.effects(), [other, id]);

    let notified = Notified::new();
    pair.write_with("ping", "S-1", Some("lost"));
    let after_it = pair.write("ping", "S-1");
    step(&mut pair.mac, &Handlers).expect("a step");
    pair.hub.set_file("demo", &sha256(b"lost"), None);
    notified.step(&mut pair.mini, &Does(pong));
    assert_eq!(pair.effects().last(), Some(&after_it));
    assert_eq!(pair.effects().len(), 3);
    assert!(pair.sent("ping").iter().all(|message| message.is_done));
    let texts = notified.texts();
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts[0].contains("the hub has lost its file"), "{texts:?}");
}

/// Also if there are more of them than the Hub hands over at once.
#[test]
fn a_message_that_cannot_be_handled_yet_only_holds_up_its_own_item() {
    let mut pair = Pair::new();
    let mut of_one: Vec<String> = Vec::new();
    for _ in 0..MESSAGES_AT_ONCE + 5 {
        of_one.push(pair.write("ping", "S-1"));
    }
    let of_two = [(); 2].map(|()| pair.write("ping", "S-2"));
    step(&mut pair.mac, &Handlers).expect("a step");
    let first = &of_one[0];
    let not_yet = Does(|message: &Incoming, handling: &Handling<'_>| {
        if message.id == *first {
            pong(message, handling)?;
            return Ok(Outcome::Later("the worktree is not there yet".to_string()));
        }
        pong(message, handling)
    });
    for _ in 0..2 {
        step(&mut pair.mini, &not_yet).expect("a step");
        assert_eq!(pair.effects(), of_two);
        assert!(pair.sent("ping").iter().all(|message| message.is_done));
    }
    assert_eq!(
        problem(&pair.mini),
        "the message `ping` about S-1 from mac has to wait: the worktree is not there yet"
    );

    // Such as a database that is busy.
    let fails = Does(|message: &Incoming, handling: &Handling<'_>| {
        if message.id == *first {
            return Err(StoreError::MessageTooLong { size: 300 });
        }
        pong(message, handling)
    });
    step(&mut pair.mini, &fails).expect("a step");
    assert_eq!(pair.effects(), of_two);

    step(&mut pair.mini, &Does(pong)).expect("a step");
    assert_eq!(pair.effects(), [&of_two[..], &of_one[..]].concat());
}

/// The Hub has to keep those until their files are here.
#[test]
fn many_messages_with_files_do_not_keep_others_from_arriving() {
    let mut pair = Pair::new();
    for index in 0..MESSAGES_AT_ONCE + 5 {
        let file = format!("file {index}");
        pair.write_with("ping", &format!("S-{index}"), Some(&file));
    }
    let last = pair.write("ping", "S-1000");
    step_to_the_end(&mut pair.mac, &Handlers);
    // These two never arrive.
    for index in [0, 1] {
        let name = sha256(format!("file {index}").as_bytes());
        pair.hub.set_file("demo", &name, Some(b"damaged"));
    }
    step_to_the_end(&mut pair.mini, &Does(pong));
    let effects = pair.effects();
    assert_eq!(effects.len(), MESSAGES_AT_ONCE + 5 - 2 + 1);
    assert!(effects.contains(&last));
}

/// Starts a process for each `ping` about S-1, as a dispatch does.
struct Slow {
    begun: Mutex<HashMap<String, Child>>,
}

impl Handler for Slow {
    fn knows(&self, _: &str, _: u64) -> bool {
        true
    }

    fn handle(&self, message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
        let key = message.key().expect("an item");
        let is_busy = self.begun.lock().unwrap().get_mut(key).is_some_and(|work| {
            let end = work.try_wait().expect("a process");
            end.is_none()
        });
        if is_busy {
            return Ok(Outcome::Later("it is still being prepared".to_string()));
        }
        if key == "S-1" {
            // Stands for a table with what there is to do.
            handling.record_commits(&message.board, key, &["to do".to_string()], None)?;
        }
        pong(message, handling)
    }

    fn begin_work(&self, store: &mut Store, _: &Config) {
        let board = &store.shared_boards().expect("list");
        assert!(board.is_empty(), "only the main machine shares it");
        let to_do = store.commits_of_machine("b_1", "S-1").expect("read");
        let mut begun = self.begun.lock().unwrap();
        if !to_do.is_empty() && !begun.contains_key("S-1") {
            let slow = for_at_most(300, Path::new("."));
            let mut wait = Command::new("sh");
            wait.args(["-c", &slow]);
            let work = process::spawn(&mut wait);
            begun.insert("S-1".to_string(), work.expect("start"));
        }
    }
}

#[test]
fn work_that_takes_minutes_does_not_hold_up_other_items() {
    let mut pair = Pair::new();
    let slow = Slow {
        begun: Mutex::new(HashMap::new()),
    };
    let first = pair.write("ping", "S-1");
    step(&mut pair.mac, &Handlers).expect("a step");
    let begun = Instant::now();
    step(&mut pair.mini, &slow).expect("a step");
    assert_eq!(slow.begun.lock().unwrap().len(), 1, "it has begun");

    let second = pair.write("ping", "S-1");
    let others = ["S-2", "S-3"].map(|key| pair.write("ping", key));
    step(&mut pair.mac, &Handlers).expect("a step");
    step(&mut pair.mini, &slow).expect("a step");
    let took = begun.elapsed();
    let [other, another] = others;
    let mut expected = vec![first, other, another];
    assert_eq!(pair.effects(), expected);
    // The work of S-1 sleeps for five minutes. A step that waited for it would not end in
    // 120 seconds. A busy computer may take a while for these two steps, but not that long:
    // this limit only keeps a step that waits for the work from holding up the test.
    assert!(took < Duration::from_secs(120), "{took:?}");

    let mut work = slow.begun.lock().unwrap().remove("S-1").expect("a process");
    assert!(
        work.try_wait().expect("a process").is_none(),
        "it still runs"
    );
    work.kill().expect("kill");
    work.wait().expect("wait");
    slow.begun.lock().unwrap().insert("S-1".to_string(), work);
    step(&mut pair.mini, &slow).expect("a step");
    expected.push(second);
    assert_eq!(pair.effects(), expected);
}

#[test]
fn a_message_that_comes_again_is_only_acknowledged() {
    let mut pair = Pair::new();
    let id = pair.write_with("ping", "S-1", Some("file"));
    step(&mut pair.mac, &Handlers).expect("a step");
    step(&mut pair.mini, &Does(pong)).expect("a step");
    pair.hub.change_messages(|message| message.is_done = false);
    let gets = pair.hub.times("blobs.get").len();
    step(&mut pair.mini, &Does(pong)).expect("a step");
    assert_eq!(pair.effects(), [id]);
    assert_eq!(pair.hub.times("blobs.get").len(), gets);
    assert!(pair.sent("ping")[0].is_done);
}

#[test]
fn a_message_from_more_than_30_days_ago_has_no_effect() {
    let mut pair = Pair::new();
    let ids = [31, 29].map(|days: i64| {
        let id = pair.write_with("ping", "S-1", Some("file"));
        step(&mut pair.mac, &Handlers).expect("a step");
        let sent_at = Timestamp::now() - jiff::SignedDuration::from_hours(24 * days);
        pair.sign(&id, |message| message.sent_at = sent_at.to_string());
        id
    });
    step(&mut pair.mini, &Does(pong)).expect("a step");
    assert_eq!(pair.effects(), ids[1..]);
    assert!(pair.sent("ping").iter().all(|message| message.is_done));
    let (id, state, note) = pair.mini.store.message_states().remove(0);
    assert_eq!((&id, &*state), (&ids[0], "ignored"));
    assert_eq!(note.as_deref(), Some("it is older than 30 days"));
}

#[test]
fn what_is_not_understood_is_answered_once_and_both_sides_can_see_it() {
    let mut pair = Pair::new();
    // A kind, a format and a file that this build does not know.
    let kind = pair.write_with("dance", "S-1", Some("not needed"));
    let format = pair.write("not_understood", "S-2");
    let file = pair.write("ping", "S-3");
    step(&mut pair.mac, &Handlers).expect("a step");
    pair.sign(&format, |message| {
        message.kind = "ping".to_string();
        message.payload = message.payload.replace("\"format\":1", "\"format\":2");
    });
    pair.sign(&file, |message| {
        message.file = Some("../scrum.db".to_string())
    });
    for _ in 0..2 {
        step(&mut pair.mini, &Does(pong)).expect("a step");
    }
    assert_eq!(pair.hub.times("blobs.get").len(), 0);
    let answers: Vec<Value> = pair.sent(NOT_UNDERSTOOD).iter().map(payload).collect();
    // The one with a file was sent last.
    let expected = [("S-2", &format), ("S-3", &file), ("S-1", &kind)].map(|(key, id)| {
        json!({
            "format": 1,
            "key": key,
            "dispatch": null,
            "message": id,
            "program_version": env!("CARGO_PKG_VERSION"),
        })
    });
    assert_eq!(answers, expected);
    let said = problem(&pair.mini);
    assert!(
        said.contains("mac has sent the message `dance` about S-1"),
        "{said}"
    );
    assert!(said.contains("does not understand; update it"), "{said}");

    for _ in 0..2 {
        step(&mut pair.mac, &Handlers).expect("a step");
        step(&mut pair.mini, &Does(pong)).expect("a step");
    }
    assert_eq!(pair.hub.messages().len(), 6, "nobody answers to an answer");
    assert!(pair.is_all_done());
    let expected = format!(
        "mini (herdr-scrum {}) does not understand a message from here about S-1; update \
         herdr-scrum on both computers",
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(problem(&pair.mac), expected);
}

#[test]
fn a_message_of_an_earlier_dispatch_is_only_recorded() {
    let mut pair = Pair::new();
    let id = pair.write(NOT_UNDERSTOOD, "S-1");
    step(&mut pair.mac, &Handlers).expect("a step");
    pair.sign(&id, |message| {
        message.payload = message.payload.replace("null", "\"an earlier one\"");
    });
    step(&mut pair.mini, &Handlers).expect("a step");
    assert_eq!(problem(&pair.mini), "");
    let states = pair.mini.store.message_states();
    let note = "it belongs to an earlier dispatch".to_string();
    assert_eq!(states, [(id, "ignored".to_string(), Some(note))]);
    assert!(pair.is_all_done());
}

/// The Hub drops them as well, but has already handed over what waits here.
#[test]
fn nothing_is_left_of_a_machine_that_has_left_the_board() {
    let mut pair = Pair::new();
    let not_yet = |_: &Incoming, _: &Handling<'_>| Ok(Outcome::Later("not yet".to_string()));
    let has_commits = |pair: &mut Pair| {
        let store = &mut pair.mini.store;
        let id = store.send_message(&NewMessage {
            board: &pair.hub.board("demo")[0],
            to: &pair.hub.machine_id("mac"),
            kind: "ping",
            payload: json!({ "format": 1, "key": "S-1" }),
            file: None,
        });
        id.expect("write")
    };
    has_commits(&mut pair);
    step(&mut pair.mini, &Handlers).expect("a step");
    step(&mut pair.mac, &Does(not_yet)).expect("a step");
    assert_eq!(waiting(&pair.mac), 1);
    pair.write("ping", "S-1");
    pair.hub.leave("demo", "mini");
    step(&mut pair.mac, &Does(pong)).expect("a step");
    let (_, state, why) = pair.mac.store.message_states().remove(0);
    assert_eq!(state, "ignored");
    assert!(why.is_some_and(|why| why.contains("has left the board")));
    assert_eq!(pair.hub.messages(), []);
    let status = pair.mac.store.message_status().expect("status");
    assert_eq!(status.unsent, 0, "there is nobody to send it to");
    let said = problem(&pair.mac);
    assert!(
        said.contains("was not sent: mini has left the board"),
        "{said}"
    );
}

/// Without readable settings a step still says that this computer is there and passes messages
/// both ways.
#[test]
fn messages_go_both_ways_and_the_computer_stays_online_without_settings() {
    let mut pair = Pair::new();
    let fallback = Config {
        settings_unreadable: true,
        ..Config::default()
    };
    pair.hub
        .last_seen("mac", jiff::SignedDuration::from_mins(5));
    let id = pair.write("ping", "S-1");
    check_in_with(&mut pair.mac.store, &fallback, &Handlers).expect("a step");
    let seen = pair.hub.last_seen_at("mac").expect("heard");
    assert!(
        Timestamp::now().duration_since(seen) < jiff::SignedDuration::from_mins(1),
        "this computer stays online"
    );
    let sent = pair.sent("ping");
    assert_eq!(sent.len(), 1, "it was sent to the hub");

    step(&mut pair.mini, &Does(pong)).expect("a step");
    assert_eq!(pair.effects(), [id], "it arrived and was handled");
    assert!(pair.sent("ping")[0].is_done);

    check_in_with(&mut pair.mac.store, &fallback, &Does(pong)).expect("a step");
    assert_eq!(pair.sent("pong").len(), 1, "the answer went back");
    assert!(pair.is_all_done(), "the answer arrived as well");
}

#[test]
fn a_message_that_the_hub_does_not_take_is_announced_and_not_sent_again() {
    let mut pair = Pair::new();
    let notified = Notified::new();
    pair.write("Not A Kind", "S-1");
    let other = pair.write("ping", "S-1");
    for _ in 0..2 {
        notified.step(&mut pair.mac, &Handlers);
    }
    assert_eq!(pair.hub.times("messages.send").len(), 2);
    assert_eq!(pair.sent("ping")[0].id, other);
    let texts = notified.texts();
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(
        texts[0].contains("to mini was not sent: the hub refused"),
        "{texts:?}"
    );
    assert_eq!(problem(&pair.mac), texts[0]);
}

/// What a message changes while a copy is on its way is not in that copy.
#[test]
fn a_change_by_a_message_makes_the_copy_old() {
    let mut pair = Pair::new();
    step(&mut pair.mini, &Handlers).expect("a step");
    pair.hub.watch("demo", true);
    pair.hub.set_chunk_size(1024);
    pair.hub.hold("blobs.put");
    let id = pair.mini.store.send_message(&NewMessage {
        board: &pair.hub.board("demo")[0],
        to: &pair.hub.machine_id("mac"),
        kind: "ping",
        payload: json!({ "format": 1, "key": "S-1" }),
        file: None,
    });
    id.expect("write");
    thread::scope(|scope| {
        let (mac, mini, hub) = (&mut pair.mac, &mut pair.mini, &pair.hub);
        let sending = scope.spawn(|| step(mac, &Does(pong)).expect("a step"));
        wait_until("a copy on its way", || hub.holds("blobs.put"));
        step(mini, &Handlers).expect("a step");
        // The Main Machine looks for messages after the first chunk that comes later than this.
        thread::sleep(BETWEEN_CHUNKS);
        hub.stop_holding("blobs.put");
        sending.join().expect("no panic");
    });
    assert_eq!(pair.hub.copies("demo").len(), 1);
    assert_eq!(pair.sent("pong").len(), 1, "it was handled meanwhile");
    let store = &pair.mac.store;
    assert!(store.may_differ_from_copy(pair.demo.id).expect("look"));
}

/// A clone of the repository of `mac` for `mini`, with more commits than are told one by one.
fn clone(pair: &Pair) -> std::path::PathBuf {
    let origin = pair.mac.dir.path().join("demo");
    for index in 0..9 {
        let title = format!("commit {index}");
        git(&origin, &["commit", "-q", "--allow-empty", "-m", &title]);
    }
    let repo = pair.mini.dir.path().join("demo");
    let to = repo.to_str().expect("utf-8");
    git(&origin, &["clone", "-q", ".", to]);
    repo
}

#[test]
fn the_main_machine_learns_which_commits_another_one_has() {
    let mut pair = Pair::new();
    let repo = clone(&pair);
    let board = pair.hub.board("demo")[0].clone();
    let [mac, mini] = ["mac", "mini"].map(|name| pair.hub.machine_id(name));
    let tell = |pair: &mut Pair| {
        let store = &mut pair.mini.store;
        let config = Config::default();
        commits::tell_commits(store, &config, &board, &mac, "demo", &repo).expect("tell");
        step(&mut pair.mini, &Handlers).expect("a step");
        step(&mut pair.mac, &Handlers).expect("a step");
        let commits = pair.mac.store.commits_of_machine(&board, &mini);
        commits.expect("read")
    };
    let at = |commit: &str| git(&repo, &["rev-parse", commit]);
    let expected = ["main", "main~1", "main~2", "main~4", "main~8"].map(at);
    assert_eq!(tell(&mut pair), expected);

    // The human has gone on there, and the Main Machine has sent its own commits.
    let known = at("main~3");
    git(&repo, &["update-ref", "refs/remotes/hub/main", &known]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "only here"]);
    let commits = tell(&mut pair);
    assert_eq!(commits[..3], [at("main"), known, at("main~1")]);
    assert!(pair.is_all_done());
    assert_eq!(problem(&pair.mac), "");

    // This one does not build on what the others have.
    let store = &mut pair.mac.store;
    let states = store.message_states();
    assert!(
        states.iter().all(|(_, state, _)| state == "done"),
        "{states:?}"
    );
}

#[test]
fn only_the_main_machine_wants_to_know_the_commits_of_others() {
    let mut pair = Pair::new();
    let id = pair.write(commits::HAS, "S-1");
    let wrong = pair.write(commits::HAS, "S-2");
    step(&mut pair.mac, &Handlers).expect("a step");
    pair.sign(&id, |message| {
        message.payload = json!({ "format": 1, "commits": ["abc"], "dispatch": null }).to_string();
    });
    pair.sign(&wrong, |message| {
        message.payload = json!({ "format": 1, "commits": [1], "dispatch": null }).to_string();
    });
    step(&mut pair.mini, &Handlers).expect("a step");
    let states = pair.mini.store.message_states();
    let states: Vec<&str> = states.iter().map(|(_, state, _)| state.as_str()).collect();
    assert_eq!(states, ["ignored", "problem"]);
}
