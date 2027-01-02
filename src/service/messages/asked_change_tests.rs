//! Two computers and a stand-in for the Hub: `mini` has joined a board of `mac`, and the human
//! changes it there. What `mac` does with a request is in `change_tests.rs`.

use std::thread;
use std::time::Duration;

use jiff::SignedDuration;
use serde_json::json;

use super::super::change_elsewhere::{
    Asking, NotDone, ask, find_out_if_created, state_of, wait, wait_again, wait_for_late_answer,
};
use super::super::hub::check_in_with;
use super::super::joined_boards::tests::Joining;
use super::super::joined_boards::{MayChange, leave};
use super::change_tests::{Pair, new_item};
use super::*;
use crate::domain::{
    AskedState, CHANGE, CHANGED, ChangeAction, ChangeEnd, ItemEdit, JoinedBoard, LARGEST_PAYLOAD,
    NOT_CHANGED, Place, SeenReport, Status, is_awaited_by_human,
};
use crate::test_hub::Fault;

/// The same with what `mini` knows of the board.
struct Team {
    pair: Pair,
    joined: JoinedBoard,
}

/// What was said in the end, in English. The error says why nothing has changed.
type Said = Result<String, String>;

impl Team {
    fn new() -> Self {
        let pair = Pair::new();
        let joined = JoinedBoard {
            board_id: 1,
            hub_id: pair.hub.board("demo")[0].clone(),
            slug: "demo".to_string(),
            main_machine_id: pair.hub.machine_id("mac"),
            main_machine: "mac".to_string(),
        };
        let mut team = Self { pair, joined };
        team.step();
        team
    }

    /// A step of `mini`.
    fn step(&mut self) {
        let store = &mut self.pair.mini.store;
        check_in_with(store, &Config::default(), &Handlers).expect("a step");
    }

    fn ask(&mut self, key: &str, action: ChangeAction) -> anyhow::Result<Asking> {
        ask(&mut self.pair.mini.store, &self.joined, Some(key), action)
    }

    fn outcome(&self, asking: &Asking) -> Option<Said> {
        state_of(&self.pair.mini.store, asking)
            .expect("read")
            .map(said)
    }

    fn state(&self, asking: &Asking) -> AskedState<ChangeEnd> {
        let asked = self
            .pair
            .mini
            .store
            .asked_change(asking.id())
            .expect("read");
        asked.expect("recorded").state
    }

    /// Ask, and have both computers do their steps.
    fn change(&mut self, key: &str, action: ChangeAction) -> Said {
        let asking = self.ask(key, action).expect("ask");
        assert_eq!(self.outcome(&asking), None);
        self.step();
        self.pair.step();
        self.step();
        self.outcome(&asking).expect("an answer")
    }

    fn sent(&self) -> usize {
        let messages = self.pair.hub.messages();
        messages.iter().filter(|it| it.kind == CHANGE).count()
    }

    fn later(&self, by: SignedDuration) {
        self.pair.hub.set_clock_ahead(by);
    }

    fn seen_review(&self, key: &str) -> SeenReport {
        let store = &self.pair.mac.store;
        let item = store.get_item(self.pair.demo.id, key).expect("read");
        store.seen_report(&item.expect("there")).expect("read")
    }
}

fn said(end: anyhow::Result<super::super::change_elsewhere::Done>) -> Said {
    match end {
        Ok(done) => {
            let texts: Vec<String> = done.messages().iter().map(ToString::to_string).collect();
            Ok(texts.join(" · "))
        }
        Err(error) => Err(why(&error).to_string()),
    }
}

fn why(error: &anyhow::Error) -> &NotDone {
    error.downcast_ref().expect("a reason")
}

fn to_ready() -> ChangeAction {
    ChangeAction::Move {
        to: Status::Ready,
        seen: Status::Backlog,
    }
}

fn block(seen: Status) -> ChangeAction {
    let reason = Some("no key".to_string());
    ChangeAction::Block { reason, seen }
}

#[test]
fn the_main_machine_does_what_the_human_wants_and_they_hear_the_same_as_there() {
    let mut team = Team::new();
    let sprint = || "m3".to_string();
    let accept = ChangeAction::Accept(team.seen_review("S-6"));
    let on = || "S-1".to_string();
    for (key, action, sent, expected) in [
        ("S-6", accept, "accept S-6", "S-6 accepted as Done"),
        ("S-1", to_ready(), "move S-1 to Ready", "S-1 -> Ready"),
        ("S-4", block(Status::InProgress), "block S-4", "S-4 blocked"),
        (
            "S-5",
            ChangeAction::Unblock {
                reason: None,
                seen: Status::Blocked,
            },
            "unblock S-5",
            "S-5 unblocked",
        ),
        (
            "S-2",
            ChangeAction::AddToSprint {
                sprint: sprint(),
                seen: Status::Backlog,
            },
            "put S-2 into m3",
            "S-2 planned into m3",
        ),
        (
            "S-3",
            ChangeAction::RemoveFromSprint {
                sprint: sprint(),
                seen: Status::Ready,
            },
            "take S-3 out of m3",
            "S-3 returned to backlog",
        ),
        (
            "S-3",
            ChangeAction::Rank {
                place: Place::Before("S-1".to_string()),
                seen: Status::Ready,
            },
            "reorder S-3",
            "S-3 moved",
        ),
        (
            "S-7",
            ChangeAction::Archive { seen: Status::Done },
            "archive S-7",
            "archived 1 item(s)",
        ),
        (
            "S-8",
            ChangeAction::Unarchive {
                seen: Status::Backlog,
            },
            "restore S-8",
            "restored 1 item(s)",
        ),
        (
            "S-2",
            ChangeAction::RemoveDependency {
                on: on(),
                seen: Status::Backlog,
            },
            "let S-2 no longer depend on S-1",
            "S-2 no longer depends on S-1",
        ),
        (
            "S-3",
            ChangeAction::AddDependency {
                on: on(),
                seen: Status::Ready,
            },
            "let S-3 depend on S-1",
            "S-3 now depends on S-1",
        ),
    ] {
        let before = team.pair.state();
        let asking = team.ask(key, action).expect("ask");
        assert_eq!(
            asking.message().to_string(),
            format!("{sent}: sent to mac…")
        );
        // Nothing shows as done before that.
        assert_eq!(team.outcome(&asking), None);
        team.step();
        team.pair.step();
        team.step();
        assert_eq!(team.outcome(&asking), Some(Ok(expected.to_string())));
        assert_ne!(team.pair.state(), before, "{sent}");
    }
    let status = team.pair.mini.store.message_status().expect("status");
    assert_eq!(status.last_problem, None);
}

/// What the Main Machine sends keeps the seconds of a Machine that has just been sent away, so
/// the board of this computer can show them.
#[test]
fn a_refusal_keeps_the_seconds_of_a_machine_that_has_just_gone() {
    let mut team = Team::new();
    let mini = team.pair.hub.machine_id("mini");
    team.pair
        .mac
        .store
        .send_away(&mini, true, &[], "claude")
        .expect("away");
    let action = ChangeAction::Edit {
        edit: Box::new(ItemEdit {
            machine: Some(Some("mini".to_string())),
            ..ItemEdit::default()
        }),
        seen: Box::new(ItemEdit {
            machine: Some(None),
            ..ItemEdit::default()
        }),
    };
    let said = team.change("S-1", action);
    let Err(reason) = said else {
        panic!("{said:?}");
    };
    let seconds = reason
        .strip_prefix("mini has been away for ")
        .and_then(|rest| rest.strip_suffix("s and gets no new items"))
        .unwrap_or_else(|| panic!("{reason}"));
    assert!(
        !seconds.is_empty() && seconds.chars().all(|it| it.is_ascii_digit()),
        "{reason}"
    );
    assert!(
        seconds.parse::<u64>().expect("seconds") < 60,
        "not under a minute: {reason}"
    );
}

#[test]
fn the_human_hears_why_the_main_machine_has_changed_nothing() {
    let mut team = Team::new();
    let before = team.pair.state();
    let seen_earlier = SeenReport {
        reported_at: Some("2026-12-28T22:47:03Z".to_string()),
        ..team.seen_review("S-6")
    };
    let to = |to, seen| ChangeAction::Move { to, seen };
    for (key, action, expected) in [
        // As it says itself.
        (
            "S-2",
            to(Status::InProgress, Status::Backlog),
            "S-2 is blocked by S-1",
        ),
        (
            "S-3",
            to(Status::InProgress, Status::Backlog),
            "nothing was changed: S-3 is Ready now",
        ),
        (
            "S-8",
            to(Status::Ready, Status::Backlog),
            "nothing was changed: S-8 is archived now",
        ),
        (
            "S-1",
            ChangeAction::AddToSprint {
                sprint: "m2".to_string(),
                seen: Status::Backlog,
            },
            "nothing was changed: the active sprint is m3 now",
        ),
        (
            "S-6",
            ChangeAction::Accept(seen_earlier),
            "nothing was changed: S-6 was reported again; look at the new report first",
        ),
        ("S-99", to_ready(), "item not found: S-99"),
    ] {
        assert_eq!(team.change(key, action), Err(expected.to_string()));
    }

    team.pair.config = Config::default();
    let asking = team.ask("S-1", to_ready()).expect("ask");
    team.step();
    team.pair.step();
    team.step();
    let end = state_of(&team.pair.mini.store, &asking).expect("read");
    let error = end.expect("an answer").expect_err("not allowed");
    assert_eq!(why(&error).may_change_now(), Some(MayChange::No));
    let expected = "S-1 was not changed: the settings of mac do not let this computer do that; set \
                    may_change = true there";
    assert_eq!(error.to_string(), expected);
    assert_eq!(team.pair.state(), before);
}

/// Before the human has looked at how the first one has ended, the second would be a guess.
#[test]
fn one_item_has_one_request_at_a_time_and_others_do_not_wait_for_it() {
    let mut team = Team::new();
    let first = team.ask("S-1", to_ready()).expect("ask");
    let other = team.ask("S-4", block(Status::InProgress)).expect("ask");
    // The same from another window, which knows nothing of the first.
    let again = team.ask("S-1", block(Status::Backlog)).expect_err("again");
    let expected = "S-1 was not changed again: mac has not answered yet";
    assert_eq!(again.to_string(), expected);
    team.step();
    assert_eq!(team.sent(), 2);
    assert!(team.ask("S-1", to_ready()).is_err(), "it is on its way");
    team.pair.step();
    team.step();
    for asking in [&first, &other] {
        assert!(matches!(team.outcome(asking), Some(Ok(_))));
    }
    let back = ChangeAction::Move {
        to: Status::Backlog,
        seen: Status::Ready,
    };
    assert_eq!(team.change("S-1", back), Ok("S-1 -> Backlog".to_string()));
    assert_eq!(team.sent(), 3);
}

#[test]
fn nothing_is_sent_to_a_machine_that_is_offline_or_if_it_is_known_to_be_useless() {
    let mut team = Team::new();
    team.pair
        .hub
        .last_seen("mac", SignedDuration::from_mins(200));
    team.step();
    let error = team.ask("S-1", to_ready()).expect_err("offline");
    let expected = "S-1 was not changed: mac has been offline for 3h 20m";
    assert_eq!(error.to_string(), expected);
    assert!(why(&error).may_change_now().is_none() && !why(&error).is_unknown());

    team.joined.main_machine = "studio".to_string();
    let error = team.ask("S-1", to_ready()).expect_err("unknown");
    let expected = "S-1 was not changed: this computer has no connection to studio";
    assert_eq!(error.to_string(), expected);
    team.joined.main_machine = "mac".to_string();

    team.pair.hub.last_seen("mac", SignedDuration::from_secs(1));
    team.step();
    let reason = Some("x".repeat(LARGEST_PAYLOAD));
    let seen = Status::InProgress;
    let error = team.ask("S-4", ChangeAction::Block { reason, seen });
    let error = error.expect_err("too long").to_string();
    assert!(
        error.starts_with("S-4 was not changed: this is too long"),
        "{error}"
    );

    let open = team.pair.mini.store.open_requests().expect("read");
    assert!(open.is_empty());
    assert_eq!(team.pair.mini.store.outgoing_messages().expect("read"), []);
    assert_eq!(team.sent(), 0);
}

/// The human hears that within a moment, and nothing is left that would be sent later.
#[test]
fn a_request_is_taken_back_if_the_hub_cannot_be_reached() {
    let mut team = Team::new();
    team.pair.hub.fail(Some(Fault::Disconnect));
    let asking = team.ask("S-1", to_ready()).expect("ask");
    let store = &mut team.pair.mini.store;
    let error = wait(store, &Config::default(), &asking).expect_err("no hub");
    let expected = "S-1 was not changed: the hub cannot be reached";
    assert_eq!(error.to_string(), expected);
    assert_eq!(store.outgoing_messages().expect("read"), []);
    team.pair.hub.fail(None);
    team.step();
    assert_eq!(team.sent(), 0);
    assert_eq!(
        team.change("S-1", to_ready()),
        Ok("S-1 -> Ready".to_string())
    );
}

/// Somebody has to exchange the messages meanwhile, and nobody else does it here.
#[test]
fn whoever_waits_gets_the_answer_without_a_live_connection() {
    let mut team = Team::new();
    let asking = team.ask("S-1", to_ready()).expect("ask");
    let mut store = Store::open(&team.pair.mini.dir.path().join("scrum.db")).expect("open");
    let waiting = thread::spawn(move || said(wait(&mut store, &Config::default(), &asking)));
    while team.sent() == 0 {
        thread::sleep(Duration::from_millis(10));
    }
    team.pair.step();
    let end = waiting.join().expect("the other thread");
    assert_eq!(end, Ok("S-1 -> Ready".to_string()));
}

#[test]
fn a_request_that_nobody_has_picked_up_in_time_is_withdrawn() {
    let mut team = Team::new();
    let before = team.pair.state();
    let asking = team.ask("S-1", to_ready()).expect("ask");
    team.step();
    team.later(SignedDuration::from_secs(31));
    team.step();
    let expected = "S-1 was not changed: mac has no live connection and did not notice in time";
    assert_eq!(team.outcome(&asking), Some(Err(expected.to_string())));
    team.pair.step();
    assert_eq!(team.pair.state(), before);
    let messages = team.pair.hub.messages();
    let request = messages.iter().find(|it| it.kind == CHANGE);
    assert!(request.expect("sent").is_withdrawn);

    // It was never sent: nobody has done a step in time.
    let asking = team.ask("S-1", to_ready()).expect("ask");
    team.later(SignedDuration::from_secs(70));
    team.step();
    let expected = "S-1 was not changed: the hub cannot be reached";
    assert_eq!(team.outcome(&asking), Some(Err(expected.to_string())));
    assert_eq!(team.sent(), 1);
}

#[test]
fn a_late_answer_says_whether_it_was_done_after_all() {
    let mut team = Team::new();
    let asking = team.ask("S-1", to_ready()).expect("ask");
    team.step();
    team.pair.step();
    // The answer is there, but this computer has not asked for it in time.
    let fetch = Some(Fault::Disconnect);
    team.pair.hub.fail(fetch);
    team.later(SignedDuration::from_secs(41));
    let store = &mut team.pair.mini.store;
    store
        .record_clock(SignedDuration::from_secs(-41))
        .expect("record");
    let end = state_of(store, &asking).expect("read").expect("over");
    let error = end.expect_err("unknown");
    assert!(why(&error).is_unknown());
    let expected = "no answer from mac: whether S-1 was changed shows in the next copy";
    assert_eq!(error.to_string(), expected);
    // The human may decide again, now that it can have no effect any more.
    team.pair.hub.fail(None);
    team.step();
    let late = wait_for_late_answer(&team.pair.mini.store, &asking);
    assert_eq!(late.map(said), Some(Ok("S-1 -> Ready".to_string())));
}

/// A new item that `mini` asks for and gets no answer about. Its copy goes on coming.
struct NewItem {
    both: Joining,
    config: Config,
    asking: Asking,
    /// The last item from before.
    last: i64,
}

impl NewItem {
    fn asked() -> Self {
        let config = toml::from_str("[machines.mini]\nmay_change = true\n").expect("config");
        let mut both = Joining::with_work(&config);
        let last = both.mac.store.last_item_id(both.demo.id).expect("read");
        both.hub.hold_back(CHANGED);
        let new = ItemEdit {
            title: Some(" a login ".to_string()),
            ..ItemEdit::default()
        };
        let action = ChangeAction::Create {
            sprint: None,
            new: Box::new(new),
        };
        let asking = ask(&mut both.mini.store, &both.joined, None, action).expect("ask");
        Self {
            both,
            config,
            asking,
            last,
        }
    }

    /// What is found out with `known` once the next copy is here. It would go on for ever without.
    fn becomes(&mut self, known: (i64, &[String])) -> Option<Said> {
        self.both.check_in_with(&self.config);
        let store = &mut self.both.mini.store;
        find_out_if_created(store, &self.asking, &self.both.joined, known).map(said)
    }
}

/// A second one would be created if the human sent it again too early.
#[test]
fn a_new_item_without_an_answer_shows_in_the_next_copy() {
    let mut new = NewItem::asked();
    let last = new.last;
    let created = Some(Ok("created S-9".to_string()));
    assert_eq!(new.becomes((last, &[])), created);
    // Somebody has corrected it since.
    let store = &mut new.both.mac.store;
    let edit = ItemEdit {
        title: Some("log in".to_string()),
        ..ItemEdit::default()
    };
    let edited = store.update_item(new.both.demo.id, "S-9", &edit, None);
    edited.expect("edit");
    assert_eq!(new.becomes((last, &[])), created);

    // That one is known, and this one is from the Main Machine itself. Only a copy from after the
    // request settles that it is not there.
    new.both.hub.set_clock_ahead(SignedDuration::from_secs(60));
    let board = new.both.demo.id;
    let store = &mut new.both.mac.store;
    let own = store.create_item(board, &new_item("a login"), None);
    own.expect("create");
    let not_there = "the new item was not created: it is not on the board of mac; send it again \
                     if you still want it";
    let not_there = Some(Err(not_there.to_string()));
    assert_eq!(new.becomes((last, &["S-9".to_string()])), not_there);
    assert_eq!(new.becomes((last + 1, &[])), not_there);
}

/// It is not worth waiting for a copy then.
#[test]
fn an_answer_that_is_late_says_what_has_become_of_a_new_item() {
    let mut new = NewItem::asked();
    new.both.check_in_with(&new.config);
    new.both.hub.deliver(CHANGED);
    new.both.mini.check_in().expect("check in");
    // It would not be found in the copy with these.
    let known = (i64::MAX, &[][..]);
    assert_eq!(new.becomes(known), Some(Ok("created S-9".to_string())));
}

#[test]
fn nobody_goes_on_looking_for_a_new_item_on_a_board_that_was_left() {
    let mut new = NewItem::asked();
    let store = &mut new.both.mini.store;
    leave(store, &new.both.joined, &Config::default()).expect("leave");
    let found = find_out_if_created(store, &new.asking, &new.both.joined, (0, &[]));
    assert_eq!(found.map(said), None);
}

/// A request that is recorded no more may have been anything.
#[test]
fn whoever_was_closed_in_between_waits_for_the_same_request() {
    let mut new = NewItem::asked();
    let again = Asking::for_new_item(&new.both.joined, new.asking.id(), "a login");
    new.both.check_in_with(&new.config);
    new.both.hub.deliver(CHANGED);
    new.both.mini.check_in().expect("check in");
    let store = &mut new.both.mini.store;
    let end = wait_again(store, &Config::default(), &again);
    assert_eq!(said(end), Ok("created S-9".to_string()));

    let unknown = Asking::for_new_item(&new.both.joined, "msg_gone", "a login");
    let end = wait_again(store, &Config::default(), &unknown);
    assert!(why(&end.expect_err("unknown")).is_unknown());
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

/// The copy here may say that this computer may change the board, and be from a later version.
#[test]
fn the_human_hears_that_the_main_machine_needs_an_update() {
    let mut team = Team::new();
    let asking = team.ask("S-1", to_ready()).expect("ask");
    team.step();
    let config = team.pair.config.clone();
    check_in_with(&mut team.pair.mac.store, &config, &Old).expect("a step");
    team.step();
    let end = state_of(&team.pair.mini.store, &asking).expect("read");
    let error = end.expect("an answer").expect_err("too old");
    assert_eq!(why(&error).may_change_now(), Some(MayChange::MainIsTooOld));
    let expected = "S-1 was not changed: herdr-scrum on mac is too old; update it there";
    assert_eq!(error.to_string(), expected);
    // It is no trouble with the item.
    let status = team.pair.mini.store.message_status().expect("status");
    assert_eq!(status.last_problem, None);
}

#[test]
fn the_human_hears_that_the_hub_does_not_pass_a_request_on() {
    let mut team = Team::new();
    let asking = team.ask("S-1", to_ready()).expect("ask");
    team.pair.hub.leave("demo", "mini");
    team.step();
    let Some(Err(why)) = team.outcome(&asking) else {
        panic!("{:?}", team.state(&asking));
    };
    let expected = "S-1 was not changed: the hub does not ask mac: it has left the board, or that \
                    is not shared any more";
    assert_eq!(why, expected);
}

/// Answers of somebody else, and one that comes twice.
#[test]
fn only_the_main_machine_answers_and_only_once() {
    let mut team = Team::new();
    let asking = team.ask("S-1", to_ready()).expect("ask");
    let board = team.joined.hub_id.clone();
    let (mac, mini) = (
        team.pair.hub.machine_id("mac"),
        team.pair.hub.machine_id("mini"),
    );
    let mut answer = |from: &str, about: &str, kind: &str| {
        let message = Incoming {
            id: "answer".to_string(),
            board: board.clone(),
            from: from.to_string(),
            kind: kind.to_string(),
            sent_at: Timestamp::now().to_string(),
            payload: json!({
                "format": 1, "key": "S-1", "message": about, "status": "ready", "next": null,
                "notes": [], "code": "refused", "reason": "no",
            }),
            ..Incoming::default()
        };
        let store = &mut team.pair.mini.store;
        let outcome = store.in_one_transaction(|handling| Handlers.handle(&message, handling));
        outcome.expect("handle")
    };
    let is_ignored = |outcome| matches!(outcome, Outcome::Ignored(_));
    assert!(is_ignored(answer(&mini, asking.id(), CHANGED)));
    assert!(is_ignored(answer(&mac, "another", CHANGED)));
    assert_eq!(answer(&mac, asking.id(), CHANGED), Outcome::Done);
    assert!(is_ignored(answer(&mac, asking.id(), NOT_CHANGED)));
    assert_eq!(team.outcome(&asking), Some(Ok("S-1 -> Ready".to_string())));
}
