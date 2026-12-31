//! How this computer, `mini`, leaves, with a stand-in for the Hub. The Main Machine `mac` does its
//! steps only where a test says so.

use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

use super::*;
use crate::domain::Status;
use crate::domain::{Incoming, Outcome};
use crate::service::hub::check_in_with;
use crate::service::messages::{Handler, Handlers};
use crate::service::progress_tests::{Pair, database, worktree};
use crate::service::saved_progress;
use crate::store::{Handling, StoreError};
use crate::test_hub::Fault;

/// More than any machine needs. It is only the limit of a wait for something that has to
/// happen: a busy machine can take long, and a program that does nothing fails instead of
/// waiting forever.
const LONG: Duration = Duration::from_secs(60);

/// It waits for what is going to happen, and does the next step at once.
const PATIENT: Pace = Pace {
    main_machines: LONG,
    sending: LONG,
    hub: LONG,
    step: Duration::from_millis(50),
};

/// It does not wait for the Main Machine.
const HASTY: Pace = Pace {
    main_machines: Duration::ZERO,
    ..PATIENT
};

/// Besides the two there is `air`, which could go on with the item, but is Offline.
fn pair() -> Pair {
    let mut pair = Pair::new();
    hub::invite(&mut pair.mac.store, "air").expect("invite");
    pair.hub.join("demo", "air");
    pair.hub.last_seen("air", SignedDuration::from_hours(1));
    pair.mac.check_in().expect("hear of it");
    pair
}

/// `mac` does not go on with the item itself.
fn config_of_mac() -> Config {
    toml::from_str("[machines.mac]\nassign = false\n").expect("config")
}

fn leave_with(pair: &mut Pair, pace: Pace) -> (Left, Vec<String>) {
    let mut said = Vec::new();
    let say = |line: &str| said.push(line.to_string());
    let left = leave_at(&mut pair.mini.store, &Config::default(), false, pace, say);
    (left.expect("leave"), said)
}

fn only(left: &Left) -> &NotReady {
    assert_eq!(left.handed_over, [""; 0]);
    assert!(!left.can_disconnect());
    let [item] = &left.not_ready[..] else {
        panic!("{left:?}");
    };
    assert_eq!((&*item.name, &*item.main_machine), ("S-1", "mac"));
    item
}

/// Whether the work is said to be saved as of this step that began at `not_before`. The
/// program stores seconds, so a time up to a second before that still counts; a busy machine
/// only makes the program's time later.
fn is_new(saved: Saved, not_before: Timestamp) -> bool {
    let Saved::AsOf(at) = saved else {
        return false;
    };
    at >= not_before - SignedDuration::from_secs(1)
}

/// Act as if everything that `mini` has told until now was sent an hour ago.
fn an_hour_passes(pair: &Pair) {
    let past = "UPDATE progress_message SET at = strftime('%Y-%m-%dT%H:%M:%SZ', at, '-1 hour')";
    database(&pair.mini).execute(past, []).expect("time passes");
}

/// Act as if `mac` came once more a little later, when the Hub has the message for it, and took
/// nothing back.
fn comes_later(pair: &Pair) {
    pair.hub.last_seen("mac", SignedDuration::from_secs(-60));
}

fn is_away(pair: &Pair) -> bool {
    let link = pair.mac.store.hub().expect("read").expect("a connection");
    link.away("mini").is_some()
}

fn payload(pair: &Pair) -> Value {
    let last = pair.messages().pop().expect("a message");
    serde_json::from_str(&last.payload).expect("json")
}

#[test]
fn it_waits_until_the_main_machine_has_taken_everything_and_the_hub_has_the_rest() {
    let mut pair = pair();
    pair.write("draft", "half");
    assert_eq!(pair.tell(), 1);
    pair.pass_on();
    // The next message would have to wait for two minutes.
    pair.write("draft", "nearly");

    let is_over = AtomicBool::new(false);
    let Pair { mac, mini, .. } = &mut pair;
    let (left, said) = thread::scope(|scope| {
        scope.spawn(|| {
            while !is_over.load(Ordering::Relaxed) {
                hub::check_in(&mut mac.store, &config_of_mac()).expect("the step of mac");
                thread::sleep(Duration::from_millis(50));
            }
        });
        let mut said = Vec::new();
        let say = |line: &str| said.push(line.to_string());
        let left = leave_at(&mut mini.store, &Config::default(), false, PATIENT, say);
        is_over.store(true, Ordering::Relaxed);
        (left.expect("leave"), said)
    });

    assert!(left.can_disconnect(), "{left:?}");
    assert_eq!(left.handed_over, ["S-1"]);
    assert_eq!((left.untold, left.problems), (Vec::new(), Vec::new()));
    assert_eq!(
        said.last().map(String::as_str),
        Some("S-1: handed over to mac")
    );
    // `mac` needs nothing more from here.
    assert_eq!(payload(&pair)["last"], true);
    hub::check_in(&mut pair.mac.store, &config_of_mac()).expect("receive");
    saved_progress::keep(&mut pair.mac.store).expect("keep");
    assert_eq!(pair.file("draft"), "nearly");
    assert_eq!(
        (pair.item().status, pair.item().machine),
        (Status::Ready, None)
    );
    assert!(is_away(&pair));

    // There is nothing left to wait for, however long nobody answers.
    let (left, said) = leave_with(&mut pair, PATIENT);
    assert!(left.can_disconnect(), "{left:?}");
    assert_eq!((left.handed_over, said), (Vec::new(), Vec::new()));

    let back = come_back_at(&mut pair.mini.store, &Config::default(), PATIENT).expect("back");
    assert_eq!(
        (back.told, back.untold),
        (vec!["mac".to_string()], Vec::new())
    );
    pair.mac.check_in().expect("receive");
    assert!(!is_away(&pair));
}

#[test]
fn a_main_machine_that_is_offline_gets_the_newest_state_and_goes_on_later() {
    let mut pair = pair();
    pair.write("draft", "half");
    pair.tell();
    pair.pass_on();
    pair.write("draft", "nearly");
    pair.hub.last_seen("mac", SignedDuration::from_mins(12));

    // It does not wait until the time is up.
    let begun = Timestamp::now();
    let (left, said) = leave_with(&mut pair, PATIENT);
    let item = only(&left);
    assert!(
        matches!(item.why, Why::Offline(lasted) if lasted.as_mins() == 12),
        "{item:?}"
    );
    assert_eq!(item.told, Told::Sent);
    assert!(is_new(item.saved, begun), "{item:?}");
    assert_eq!((left.untold, said), (Vec::new(), Vec::new()));
    assert_eq!(payload(&pair)["last"], false);

    // Now this computer is gone, and `mac` gets both messages at once.
    hub::check_in(&mut pair.mac.store, &config_of_mac()).expect("receive");
    saved_progress::keep(&mut pair.mac.store).expect("keep");
    assert!(is_away(&pair));
    assert_eq!(pair.item().status, Status::Ready);
    assert_eq!(pair.file("draft"), "nearly");
}

#[test]
fn a_hub_that_does_not_answer_is_not_waited_for_for_long() {
    let mut pair = pair();
    pair.write("draft", "half");
    pair.tell();
    pair.pass_on();
    an_hour_passes(&pair);
    pair.write("draft", "nearly");
    pair.hub.fail(Some(Fault::Disconnect));

    let pace = Pace {
        hub: Duration::from_millis(50),
        ..PATIENT
    };
    let begun = Timestamp::now();
    let (left, _) = leave_with(&mut pair, pace);
    let item = only(&left);
    let Why::NoHub(problem) = &item.why else {
        panic!("{item:?}");
    };
    assert_eq!(left.hub_problem.as_ref(), Some(problem));
    assert_eq!(
        (&item.told, &left.untold[..]),
        (&Told::NotYet, &["mac".to_string()][..])
    );
    let Saved::AsOf(at) = item.saved else {
        panic!("{item:?}");
    };
    let age = Timestamp::now().duration_since(at);
    assert!(
        age >= SignedDuration::from_mins(59),
        "the newest is not there: {age:#}"
    );
    let back = come_back_at(&mut pair.mini.store, &Config::default(), pace).expect("back");
    assert_eq!(
        (back.told, back.untold),
        (Vec::new(), vec!["mac".to_string()])
    );

    // All of it was written down, and goes to the hub with the next step.
    pair.hub.fail(None);
    pair.mini.check_in().expect("send");
    assert!(is_new(
        Saved::AsOf(
            pair.mini.store.items_here().expect("list")[0]
                .sent_as_of
                .expect("sent")
        ),
        begun
    ));
    // What was said last counts, and the item stays where it is.
    hub::check_in(&mut pair.mac.store, &config_of_mac()).expect("receive");
    assert!(!is_away(&pair));
    assert_eq!(pair.item().status, Status::InProgress);
}

#[test]
fn when_the_time_is_up_it_says_how_much_is_saved() {
    let mut pair = pair();
    comes_later(&pair);
    let (left, _) = leave_with(&mut pair, HASTY);
    assert_eq!(only(&left).why, Why::TimeIsUp);

    // In the middle of a rebase, only the commits can be sent. Nobody can wait for its end.
    pair.write("one", "1");
    let place = worktree(&pair.mini);
    let git = |args: &[&str]| crate::service::bundle::tests::git(&place, args);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "one"]);
    let commit = git(&["rev-parse", "HEAD"]);
    git(&[
        "-c",
        "sequence.editor=sed -i.bak s/^pick/edit/",
        "rebase",
        "-q",
        "-i",
        "HEAD~1",
    ]);
    pair.write("one", "2");
    let begun = Timestamp::now();
    let (left, _) = leave_with(&mut pair, HASTY);
    assert!(is_new(only(&left).saved, begun), "{left:?}");
    assert_eq!(payload(&pair)["commit"], commit);
    assert_eq!(payload(&pair)["changes_left_out"], true);
    let [problem] = &left.problems[..] else {
        panic!("{left:?}");
    };
    assert!(
        problem.starts_with("S-1: what is not committed is only here"),
        "{problem}"
    );
}

#[test]
fn an_item_that_no_other_machine_takes_stays_and_counts_as_not_handed_over() {
    let mut pair = Pair::new();
    let (left, _) = leave_with(&mut pair, HASTY);
    assert!(matches!(only(&left).why, Why::NotHeardOf(_)), "{left:?}");
    hub::check_in(&mut pair.mac.store, &config_of_mac()).expect("receive");
    assert!(is_away(&pair));
    assert_eq!(pair.item().status, Status::InProgress);
    comes_later(&pair);
    let (left, _) = leave_with(&mut pair, HASTY);
    let item = only(&left);
    assert_eq!((&item.why, &item.told), (&Why::TimeIsUp, &Told::Sent));
}

/// The Hub calls a machine Online for some time after it is gone.
#[test]
fn a_main_machine_that_has_just_gone_is_not_said_to_know_of_it() {
    // The clock of this computer does not matter.
    for ahead in [0, 60, -60] {
        let mut pair = pair();
        pair.hub.set_clock_ahead(SignedDuration::from_mins(ahead));
        pair.hub.last_seen("mac", SignedDuration::from_secs(90));
        let gone_at = pair.hub.last_seen_at("mac").expect("a time");
        let (left, _) = leave_with(&mut pair, HASTY);
        let item = only(&left);
        let Why::NotHeardOf(since) = item.why else {
            panic!("{ahead}: {item:?}");
        };
        assert_eq!(since, gone_at, "{ahead}");
        assert_eq!(
            (&item.told, item.why.as_str()),
            (&Told::Sent, "main_machine_offline")
        );

        // It comes, has the message by then, and leaves the item here.
        comes_later(&pair);
        let (left, _) = leave_with(&mut pair, HASTY);
        assert_eq!(only(&left).why, Why::TimeIsUp, "{ahead}");
    }
}

/// The program on `mac` before there was `away`.
struct Older;

impl Handler for Older {
    fn knows(&self, kind: &str, format: u64) -> bool {
        kind != "away" && Handlers.knows(kind, format)
    }

    fn handle(&self, message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
        Handlers.handle(message, handling)
    }
}

#[test]
fn a_main_machine_that_is_too_old_is_not_waited_for() {
    let mut pair = pair();
    let is_over = AtomicBool::new(false);
    let Pair { mac, mini, .. } = &mut pair;
    let left = thread::scope(|scope| {
        scope.spawn(|| {
            while !is_over.load(Ordering::Relaxed) {
                let step = check_in_with(&mut mac.store, &Config::default(), &Older);
                step.expect("the step of mac");
                thread::sleep(Duration::from_millis(50));
            }
        });
        let left = leave_at(&mut mini.store, &Config::default(), false, PATIENT, |_| {});
        is_over.store(true, Ordering::Relaxed);
        left.expect("leave")
    });
    assert_eq!(only(&left).why, Why::TooOld);
    assert!(!is_away(&pair));
    assert_eq!(pair.item().status, Status::InProgress);
    let status = pair.mini.store.message_status().expect("status");
    let (_, problem) = status.last_problem.expect("a problem");
    assert!(
        problem.contains("does not know that a machine can be away"),
        "{problem}"
    );
    // The human has heard of it.
    assert_eq!(pair.mini.store.claim_too_old().expect("look up"), None);
}

#[test]
fn an_agent_that_cannot_be_stopped_keeps_the_last_of_its_work_here() {
    let mut pair = pair();
    pair.write("draft", "half");
    pair.tell();
    pair.pass_on();
    let (left, _) = leave_with(&mut pair, HASTY);
    assert!(matches!(only(&left).why, Why::NotHeardOf(_)), "{left:?}");
    hub::check_in(&mut pair.mac.store, &config_of_mac()).expect("take it back");

    let herdr = pair.mini.dir.path().join("herdr");
    let works = std::fs::read(&herdr).expect("the fake");
    std::fs::write(
        &herdr,
        "#!/bin/sh\necho '{\"error\":{\"code\":\"busy\"}}' >&2; exit 1\n",
    )
    .expect("write");
    let hasty = Pace {
        sending: Duration::ZERO,
        ..HASTY
    };
    let (left, _) = leave_with(&mut pair, hasty);
    let item = only(&left);
    assert_eq!((&item.why, item.is_taken_back), (&Why::NotStopped, true));
    assert!(matches!(item.saved, Saved::AsOf(_)), "{item:?}");

    std::fs::write(&herdr, works).expect("write");
    let (left, _) = leave_with(&mut pair, PATIENT);
    assert!(left.can_disconnect(), "{left:?}");
    assert_eq!(left.handed_over, ["S-1"]);
}

#[test]
fn with_keep_everything_stays_and_nobody_is_waited_for() {
    let mut pair = pair();
    let left = leave_at(
        &mut pair.mini.store,
        &Config::default(),
        true,
        PATIENT,
        |_| {},
    );
    let left = left.expect("leave");
    assert_eq!(left.kept, ["S-1"]);
    assert!(!left.can_disconnect());
    pair.mac.check_in().expect("receive");
    let link = pair.mac.store.hub().expect("read").expect("a connection");
    assert!(link.away("mini").is_some_and(|away| away.keep));
    pair.mini.check_in().expect("nothing comes");
    assert_eq!(pair.item().status, Status::InProgress);
    let here = pair.mini.store.items_here().expect("list");
    assert_eq!(here[0].received.step, ReceivedStep::Started);
}

#[test]
fn what_is_in_review_is_not_waited_for_but_its_report_is() {
    let mut pair = pair();
    let report = "UPDATE received_dispatch SET step = 'reported'";
    database(&pair.mini).execute(report, []).expect("a report");
    let plan = Leaving::of(&pair.mini.store).expect("a plan");
    assert_eq!(
        (plan.unfinished, plan.reported),
        (Vec::new(), vec!["S-1".to_string()])
    );
    let (left, _) = leave_with(&mut pair, PATIENT);
    assert!(left.can_disconnect(), "{left:?}");

    // The hub has yet to get it.
    let unsent = "INSERT INTO outgoing_message (id, hub_board_id, to_machine, kind, key, sent_at,
                                                file, payload)
                  SELECT 'm-1', hub_board_id, main_machine, 'report', key, received_at, 'lost', '{}'
                  FROM received_dispatch";
    database(&pair.mini).execute(unsent, []).expect("a message");
    pair.hub.fail(Some(Fault::Disconnect));
    let pace = Pace {
        hub: Duration::ZERO,
        ..PATIENT
    };
    let (left, _) = leave_with(&mut pair, pace);
    let item = only(&left);
    assert!(matches!(item.why, Why::NotSent(Some(_))), "{item:?}");
    assert!(!item.is_taken_back);
}

#[test]
fn it_is_not_ready_before_the_hub_has_the_last_of_the_work() {
    let mut pair = pair();
    pair.write("draft", "half");
    pair.tell();
    pair.pass_on();
    let (left, _) = leave_with(&mut pair, HASTY);
    assert!(matches!(only(&left).why, Why::NotHeardOf(_)), "{left:?}");
    hub::check_in(&mut pair.mac.store, &config_of_mac()).expect("take it back");
    pair.write("draft", "nearly");

    // Everything gets through but the file with the work.
    let hub = &pair.hub;
    hub.fail_after(0, "blobs.put", Some(Fault::Disconnect));
    let pace = Pace {
        sending: Duration::ZERO,
        ..HASTY
    };
    let (left, said) = leave_with(&mut pair, pace);
    let item = only(&left);
    assert!(matches!(item.why, Why::NotSent(Some(_))), "{item:?}");
    assert!(item.is_taken_back);
    assert_eq!(said, [""; 0]);

    pair.hub.fail_after(0, "blobs.put", None);
    let (left, said) = leave_with(&mut pair, PATIENT);
    assert!(left.can_disconnect(), "{left:?}");
    assert_eq!(
        (left.handed_over, said),
        (
            vec!["S-1".to_string()],
            vec!["S-1: handed over to mac".to_string()]
        )
    );
    assert_eq!(payload(&pair)["last"], true);
}

#[test]
fn a_computer_that_no_other_one_gives_items_to_says_nothing() {
    let mut pair = pair();
    let mac = &mut pair.mac.store;
    let why = leave(mac, &Config::default(), false, |_| {}).expect_err("refused");
    let expected = "mac is the main machine of demo, and has joined no board of another one.";
    assert!(why.to_string().starts_with(expected), "{why}");
    let why = come_back(mac, &Config::default()).expect_err("refused");
    assert!(why.to_string().starts_with(expected), "{why}");
    assert_eq!(mac.outgoing_messages().expect("list"), []);

    let mut alone = Store::open_in_memory().expect("store");
    let why = leave(&mut alone, &Config::default(), false, |_| {}).expect_err("refused");
    assert!(why.to_string().contains("not connected to a hub"), "{why}");
}
