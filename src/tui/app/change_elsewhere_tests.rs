//! The keys on the board of another Machine that lets this computer change it: what is sent, what
//! the human sees until there is an answer, and what they see then.

use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};
use jiff::{SignedDuration, Timestamp};
use ratatui::layout::{Position, Rect};
use serde_json::json;

use super::joined_tests::open_here;
use super::test_support::*;
use super::view::{Modal, SprintView};
use super::{App, KeyAction, Keymap, Target};
use crate::config::Config;
use crate::domain::{CHANGE, ChangeAction, ChangeProblem, Message, NextStep, Status};
use crate::service::change_elsewhere::{NotDone, samples};
use crate::service::joined_boards::tests::{Joining, facts};
use crate::test_hub::Fault;
use crate::tui::ui::{StatusText, in_chinese, joined_label};

/// Two computers, and the board of `mac` on the screen of `mini`.
pub(super) struct Desk {
    pub both: Joining,
    /// That of `mac`.
    pub config: Config,
    pub app: App,
}

impl Desk {
    pub fn new() -> Self {
        Self::with_settings("[machines.mini]\nmay_change = true\n")
    }

    pub fn with_settings(settings: &str) -> Self {
        let config: Config = toml::from_str(settings).expect("config");
        let both = Joining::with_work(&config);
        herdr_running(both.mac.dir.path(), "exit 1");
        // Without the Background Timer, the board would say that it is missing.
        let run = json!({ "at": Timestamp::now().to_string(), "result": "ok" });
        let watch = both.mini.dir.path().join("watch");
        fs::create_dir_all(&watch).expect("mkdir");
        fs::write(watch.join("last-run.json"), run.to_string()).expect("write");
        let mut app = open_here(&both, Config::default());
        app.view.show_archived = true;
        app.view.show_sprint_view(SprintView::All);
        app.reload();
        Self { both, config, app }
    }

    pub fn press(&mut self, code: KeyCode) {
        self.app.handle_key(code, KeyModifiers::NONE);
    }

    pub fn type_in(&mut self, keys: &str) {
        for key in keys.chars() {
            self.press(KeyCode::Char(key));
        }
    }

    /// Press the keys with this item selected.
    pub fn on(&mut self, key: &str, keys: &str) {
        self.app.select_item(key);
        let selected = self.app.view.selected_item().map(|item| item.key.clone());
        assert_eq!(selected.as_deref(), Some(key));
        self.type_in(keys);
    }

    /// `m`, and the entry for this status.
    pub fn open_move(&mut self, key: &str, to: Status) {
        self.on(key, "m");
        let picker = self.app.view.move_picker.as_mut().expect("the list");
        let place = picker.options.iter().position(|it| *it == to);
        picker.selected = place.expect("the status");
    }

    pub fn move_to(&mut self, key: &str, to: Status) {
        self.open_move(key, to);
        self.press(KeyCode::Enter);
    }

    /// Have `mac` do what it was asked for, until this board knows about it all.
    pub fn get_answers(&mut self) {
        let begun = Instant::now();
        while !self.app.starting.is_empty() {
            self.both.exchange_with(&self.config);
            self.app.poll_start_results();
            assert!(begun.elapsed() < Duration::from_secs(20), "no answer");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(self.app.view.pending.is_empty());
    }

    pub fn get_copy(&mut self) {
        self.both.check_in_with(&self.config);
        self.app.reload();
    }

    pub fn said(&self) -> (String, bool) {
        let view = &self.app.view;
        (view.status.to_string(), view.status_is_error)
    }

    /// What the status line says is going on.
    pub fn sent(&self) -> Vec<String> {
        let pending = self.app.view.pending.values();
        let sent = pending.filter_map(|it| Some(it.sent.as_ref()?.what.to_string()));
        let mut sent: Vec<String> = sent.collect();
        sent.sort_unstable();
        sent
    }

    /// The status of an item on the screen, and that on the board of `mac`.
    pub fn statuses(&self, key: &str) -> [Status; 2] {
        let here = self.app.view.items.iter().find(|item| item.key == key);
        let there = self.both.mac.store.get_item(self.both.demo.id, key);
        let there = there.expect("read").expect("there");
        [here.expect("here").status, there.status]
    }

    pub fn requests(&self) -> usize {
        let messages = self.both.hub.messages();
        messages.iter().filter(|it| it.kind == CHANGE).count()
    }

    /// Nothing has gone out, and nothing will.
    pub fn assert_nothing_is_sent(&self) {
        assert!(self.app.starting.is_empty() && self.app.view.pending.is_empty());
        assert_eq!(self.both.mini.store.outgoing_messages().expect("read"), []);
        assert_eq!(self.requests(), 0);
    }
}

pub(super) fn error(text: &str) -> (String, bool) {
    (text.to_string(), true)
}

pub(super) fn info(text: &str) -> (String, bool) {
    (text.to_string(), false)
}

/// Until the next copy comes, the item stays where it is, and only the card says more.
#[test]
fn a_key_asks_the_main_machine_and_the_item_moves_with_the_next_copy() {
    use Status::{Backlog, Ready};

    let mut desk = Desk::new();
    desk.move_to("S-1", Ready);
    assert_eq!(desk.sent(), ["move S-1 to Ready: sent to mac…"]);
    assert_eq!(desk.said(), info(""));
    assert!(shown(&desk.app).contains("sent to mac…"));
    assert_eq!(desk.statuses("S-1"), [Backlog, Backlog]);

    desk.get_answers();
    assert_eq!(desk.said(), info("S-1 -> Ready"));
    assert_eq!(desk.statuses("S-1"), [Backlog, Ready]);
    desk.get_copy();
    assert_eq!(desk.statuses("S-1"), [Ready, Ready]);

    let mut desk = Desk::new();
    desk.on("S-6", "d");
    assert!(shown(&desk.app).contains("mac checks and merges it as its settings say."));
    desk.type_in("y");
    assert_eq!(desk.sent(), ["accept S-6: sent to mac…"]);
    desk.get_answers();
    assert_eq!(desk.said(), info("S-6 accepted as Done"));
    assert_eq!(desk.statuses("S-6"), [Status::Review, Status::Done]);
}

/// The same keys as on the Main Machine, which then has the change.
#[test]
fn every_key_that_needs_no_long_text_works() {
    let mut desk = Desk::new();
    desk.on("S-4", "bno key");
    desk.press(KeyCode::Enter);
    desk.on("S-5", "u");
    desk.press(KeyCode::Enter);
    desk.on("S-1", "P");
    desk.on("S-3", "P");
    desk.on("S-2", "[");
    desk.on("S-8", " A");
    let sent = [
        "block S-4: sent to mac…",
        "put S-1 into m3: sent to mac…",
        "reorder S-2: sent to mac…",
        "restore S-8: sent to mac…",
        "take S-3 out of m3: sent to mac…",
        "unblock S-5: sent to mac…",
    ];
    assert_eq!(desk.sent(), sent);
    desk.get_answers();
    assert!(desk.app.view.marked.is_empty());

    desk.on("S-2", "a");
    desk.type_in(" ");
    let message = |desk: &Desk| {
        let picker = desk.app.view.dependency_picker.as_ref();
        let message = picker.and_then(|picker| picker.message.as_ref());
        message.map(|(text, is_error)| (text.to_string(), *is_error))
    };
    let sent = "let S-2 no longer depend on S-1: sent to mac…";
    assert_eq!(message(&desk), Some(info(sent)));
    desk.type_in(" ");
    let again = "S-2 was not changed again: mac has not answered yet";
    assert_eq!(message(&desk), Some(error(again)));
    desk.get_answers();
    assert_eq!(
        message(&desk),
        Some(info("S-2 no longer depends on S-1")),
        "where the human is looking"
    );
    desk.press(KeyCode::Esc);

    desk.get_copy();
    let board = desk.both.demo.id;
    let item = |key: &str| {
        let item = desk.both.mac.store.get_item(board, key).expect("read");
        item.expect("an item")
    };
    assert_eq!(item("S-4").status, Status::Blocked);
    assert_eq!(item("S-5").status, Status::InProgress);
    assert!(item("S-1").sprint_id.is_some() && item("S-3").sprint_id.is_none());
    assert!(item("S-2").rank < item("S-1").rank);
    assert!(item("S-8").archived_at.is_none());
    let blockers = desk.both.mac.store.dependencies_for_item(board, "S-2");
    assert!(blockers.expect("read").0.is_empty());
    let reasons = desk.both.mac.store.blocked_reasons(board).expect("read");
    assert!(
        reasons
            .values()
            .any(|event| event.note.as_deref() == Some("no key"))
    );
}

/// The human goes on with other items meanwhile.
#[test]
fn an_item_that_waits_gets_no_second_request_and_another_one_does() {
    let mut desk = Desk::new();
    desk.move_to("S-1", Status::Ready);
    let again = "S-1 was not changed again: mac has not answered yet";
    for key in ["m", "P", "a", "]"] {
        desk.on("S-1", key);
        assert_eq!(desk.said(), error(again));
        assert_eq!(
            desk.app.view.active_modal(),
            None,
            "no question for nothing"
        );
    }
    in_chinese(|| desk.on("S-1", "P"));
    assert_eq!(desk.said(), error("S-1 没有再次修改：mac 还没有回答"));

    desk.move_to("S-4", Status::Review);
    let sent = [
        "move S-1 to Ready: sent to mac…",
        "move S-4 to Review: sent to mac…",
    ];
    assert_eq!(desk.sent(), sent);
    desk.get_answers();
    assert_eq!(desk.requests(), 2);
    assert_eq!(desk.statuses("S-1")[1], Status::Ready);
    assert_eq!(desk.statuses("S-4")[1], Status::Review);

    // It has an answer, so the next one may go.
    desk.get_copy();
    desk.on("S-1", "P");
    assert_eq!(desk.sent(), ["put S-1 into m3: sent to mac…"]);
}

/// Somebody else was faster. The human hears how it is now, and decides again.
#[test]
fn what_has_changed_meanwhile_is_not_done_over() {
    let mut desk = Desk::new();
    let board = desk.both.demo.id;
    desk.open_move("S-4", Status::Review);
    let store = &mut desk.both.mac.store;
    let blocked = store.block_item(board, "S-4", Some("a key"), None);
    blocked.expect("block");
    // A new copy while the human still decides changes nothing about what they have looked at.
    desk.get_copy();
    desk.press(KeyCode::Enter);
    desk.get_answers();
    assert_eq!(
        desk.said(),
        error("nothing was changed: S-4 is Blocked now")
    );
    assert_eq!(desk.requests(), 1, "it is not tried again");
    assert_eq!(desk.statuses("S-4"), [Status::Blocked; 2]);
}

/// The Main Machine says why, in the words of its own board.
#[test]
fn the_reason_of_the_main_machine_is_shown_and_a_text_is_not_lost() {
    let mut desk = Desk::new();
    let board = desk.both.demo.id;
    in_chinese(|| {
        desk.on("S-4", "bwaits for a key");
        desk.press(KeyCode::Enter);
    });
    assert_eq!(desk.app.view.active_modal(), None);
    assert_eq!(desk.sent(), ["阻塞 S-4：已发给 mac…"]);
    let text = in_chinese(|| shown(&desk.app)).replace(' ', "");
    assert!(text.contains("已发给mac…"), "{text}");

    desk.config = Config::default();
    in_chinese(|| desk.get_answers());
    let refused = "S-4 没有修改：mac 的设置不允许这台电脑修改；请在那里设置 may_change = true";
    assert_eq!(desk.said(), error(refused));
    // No other item has to find that out again.
    desk.on("S-3", "m");
    let read_only = "this board is read-only here; change it on its main machine mac";
    assert_eq!(desk.said(), error(read_only));
    assert_eq!(header(&desk.app), "read-only");

    // The next copy knows that as well, and a later one says that it is allowed again.
    desk.get_copy();
    assert_eq!(header(&desk.app), "read-only");
    desk.config = toml::from_str("[machines.mini]\nmay_change = true\n").expect("config");
    desk.get_copy();
    assert_eq!(header(&desk.app), "editable");
    desk.on("S-4", "b");
    let form = desk.app.view.note_form.as_ref().expect("the form");
    assert_eq!(form.text, "waits for a key");
    desk.press(KeyCode::Enter);
    desk.get_answers();
    assert_eq!(desk.said(), info("S-4 blocked"));
    desk.get_copy();
    desk.on("S-4", "u");
    desk.press(KeyCode::Enter);
    desk.get_answers();
    desk.get_copy();
    desk.on("S-4", "b");
    let form = desk.app.view.note_form.as_ref().expect("the form");
    assert_eq!(form.text, "", "that one was used");
    desk.press(KeyCode::Esc);

    // What this computer cannot know: an item waits for another one there by now.
    let store = &mut desk.both.mac.store;
    store.add_dependency(board, "S-3", "S-1").expect("wait");
    desk.move_to("S-3", Status::InProgress);
    in_chinese(|| desk.get_answers());
    assert_eq!(desk.said(), error("S-3 依赖的 S-1 还没有完成"));
}

fn header(app: &App) -> String {
    let joined = app.view.joined.as_ref().expect("joined");
    let label = joined_label(&app.view, joined, Timestamp::now());
    label.texts.last().expect("the shortest").clone()
}

#[test]
fn nothing_is_sent_to_a_machine_that_is_away_and_the_form_stays_open() {
    let mut desk = Desk::new();
    desk.both
        .hub
        .last_seen("mac", SignedDuration::from_hours(3));
    desk.both.mini.check_in().expect("check in");
    desk.move_to("S-1", Status::Ready);
    let offline = "S-1 was not changed: mac has been offline for 3h";
    assert_eq!(desk.said(), error(offline));
    desk.on("S-4", "bno key");
    in_chinese(|| desk.press(KeyCode::Enter));
    let form = desk.app.view.note_form.as_ref().expect("the form");
    assert_eq!(form.text, "no key");
    let text = in_chinese(|| shown(&desk.app)).replace(' ', "");
    assert!(text.contains("S-4没有修改：mac已离线3小时"), "{text}");
    desk.assert_nothing_is_sent();
}

/// The header above it says the same.
#[test]
fn the_time_offline_is_in_the_language_and_the_units_of_the_header() {
    let mut desk = Desk::new();
    let minutes = |minutes| SignedDuration::from_mins(minutes);
    for (ago, english, chinese) in [(minutes(2), "2m", "2分钟"), (minutes(200), "3h", "3小时")]
    {
        // Not on the edge of the next minute, and long enough for the Hub to call it offline.
        let ago = ago + SignedDuration::from_secs(40);
        desk.both.hub.last_seen("mac", ago);
        desk.both.mini.check_in().expect("check in");
        desk.app.reload();
        desk.app.view.now = Timestamp::now();
        let label = |desk: &Desk| {
            let joined = desk.app.view.joined.as_ref().expect("joined");
            joined_label(&desk.app.view, joined, desk.app.view.now).texts[0].clone()
        };
        desk.move_to("S-1", Status::Ready);
        let said = format!("S-1 was not changed: mac has been offline for {english}");
        assert_eq!(desk.said(), error(&said));
        let header = label(&desk);
        assert!(
            header.contains(&format!("mac offline {english} ·")),
            "{header}"
        );

        in_chinese(|| desk.move_to("S-1", Status::Ready));
        let said = format!("S-1 没有修改：mac 已离线 {chinese}");
        assert_eq!(desk.said(), error(&said));
        let header = in_chinese(|| label(&desk));
        assert!(
            header.contains(&format!("mac 离线 {chinese} ·")),
            "{header}"
        );
    }
    desk.assert_nothing_is_sent();
}

/// In the first minute, `0m` would look as if it was not away.
#[test]
fn a_machine_that_has_just_gone_offline_is_away_for_seconds() {
    let app = test_app();
    let message = |seconds| {
        let lasted = SignedDuration::from_secs(seconds).into();
        Message::parts(
            "{}: {} has been offline for {}",
            vec!["S-1".into(), "mac".into(), lasted],
        )
    };
    for (seconds, english, chinese) in [(0, "0s", "0秒"), (59, "59s", "59秒"), (60, "1m", "1分钟")]
    {
        let message = message(seconds);
        let say = || StatusText::in_board(&app.view, &message).to_string();
        let said = format!("S-1: mac has been offline for {english}");
        assert_eq!(say(), said);
        assert_eq!(
            message.to_string(),
            said,
            "the commands say it like that as well"
        );
        assert_eq!(in_chinese(say), format!("S-1：mac 已离线 {chinese}"));
    }
}

/// This computer finds out while it tries, and takes it back.
#[test]
fn nothing_is_left_of_a_request_if_the_hub_cannot_be_reached() {
    let mut desk = Desk::new();
    desk.both.hub.fail(Some(Fault::Disconnect));
    desk.move_to("S-1", Status::Ready);
    let begun = Instant::now();
    while !desk.app.poll_start_results() {
        assert!(begun.elapsed() < Duration::from_secs(20));
        thread::sleep(Duration::from_millis(5));
    }
    let away = "S-1 was not changed: the hub cannot be reached";
    assert_eq!(desk.said(), error(away));
    desk.both.hub.fail(None);
    desk.both.check_in_with(&desk.config);
    desk.assert_nothing_is_sent();
}

/// Nobody knows how it has ended, until an answer comes that says so.
#[test]
fn a_late_answer_takes_the_place_of_no_answer() {
    let mut desk = Desk::new();
    let accept = || samples::actions().remove(0);
    let asking = samples::asking(accept());
    let unknown = "no answer from mac: whether S-12 was changed shows in the next copy";
    let no_answer = |desk: &mut Desk| {
        let app = &mut desk.app;
        app.finish_change(&asking, Err(samples::no_answer().into()));
    };
    let answer = |desk: &mut Desk| {
        let done = samples::done(accept(), None, &[]);
        desk.app.finish_late_change(&asking, Ok(done));
    };
    no_answer(&mut desk);
    assert_eq!(desk.said(), error(unknown));
    answer(&mut desk);
    assert_eq!(desk.said(), info("S-12 accepted as Done"));

    // It waits for the overlay to close, as the other text did.
    desk.on("S-1", "m");
    no_answer(&mut desk);
    answer(&mut desk);
    assert_eq!(desk.said(), info(""));
    desk.press(KeyCode::Esc);
    desk.app.show_waiting_reports();
    assert_eq!(desk.said(), info("move cancelled · S-12 accepted as Done"));

    // The human has gone on, and the next copy shows it.
    desk.type_in("j");
    no_answer(&mut desk);
    desk.type_in("j");
    answer(&mut desk);
    assert_eq!(desk.said(), info(""));
}

#[test]
fn every_other_key_says_where_it_works() {
    let mut desk = Desk::new();
    let only_there = [
        "this can only be done on the main machine mac",
        "这只能在主机 mac 上做",
    ];
    for (_, action) in Keymap::configurable() {
        // These have more to say, see `joined_tests.rs`.
        let says_more = matches!(
            action,
            KeyAction::Focus | KeyAction::Assign | KeyAction::Diff
        );
        if action.only_shows() || action.can_be_asked_for() || says_more {
            continue;
        }
        let key = desk.app.view.keymap.get(*action).to_string();
        desk.on("S-6", &key);
        assert_eq!(desk.said(), error(only_there[0]), "{action:?}");
        in_chinese(|| desk.on("S-6", &key));
        assert_eq!(desk.said(), error(only_there[1]), "{action:?}");
        assert_eq!(desk.app.view.active_modal(), None, "{action:?}");
    }

    let undo = |desk: &mut Desk| {
        let app = &mut desk.app;
        app.handle_key(KeyCode::Char('z'), KeyModifiers::CONTROL);
        desk.said()
    };
    let no_undo = [
        "a move on the board of another machine cannot be undone; move the item back instead",
        "在另一台机器的看板上，移动不能撤销；请把工作项移回去",
    ];
    assert_eq!(undo(&mut desk), error(no_undo[0]));
    assert_eq!(in_chinese(|| undo(&mut desk)), error(no_undo[1]));
    desk.assert_nothing_is_sent();
}

/// One marked item is as good as a selected one.
#[test]
fn several_marked_items_are_changed_on_the_main_machine() {
    let mut desk = Desk::new();
    desk.on("S-1", " ");
    desk.on("S-2", " ");
    let one = [
        "only one item at a time can be changed from here; change several on the main machine mac",
        "从这里一次只能修改一项；要修改多项，请到主机 mac 上做",
    ];
    for key in ["m", "P", "A"] {
        desk.on("S-3", key);
        assert_eq!(desk.said(), error(one[0]), "{key}");
        in_chinese(|| desk.on("S-3", key));
        assert_eq!(desk.said(), error(one[1]), "{key}");
        assert_eq!(desk.app.view.active_modal(), None, "{key}");
    }
    assert_eq!(desk.app.view.marked.len(), 2);
    desk.assert_nothing_is_sent();
    let hints = hints_on(&desk.app, Rect::new(0, 0, 200, 40));
    let is_there = |does: &str| hints.iter().any(|hint| hint.does == does);
    assert!(!is_there("Move") && !is_there("Archive") && !is_there("Start"));

    desk.on("S-2", " ");
    desk.move_to("S-3", Status::Ready);
    assert_eq!(desk.sent(), ["move S-1 to Ready: sent to mac…"]);
    desk.get_answers();
    desk.get_copy();
    desk.on("S-1", " P");
    assert_eq!(desk.sent(), ["put S-1 into m3: sent to mac…"]);
    desk.get_answers();
    desk.on("S-4", " A");
    assert_eq!(desk.app.view.active_modal(), Some(Modal::PendingArchive));
    desk.type_in("y");
    assert_eq!(desk.sent(), ["archive S-4: sent to mac…"]);
    in_chinese(|| desk.get_answers());
    let archived = "已归档 1 个工作项 · S-4 原来处于“进行中”状态；归档之后，冲刺统计里不再有它";
    assert_eq!(desk.said(), info(archived));
}

/// The board of a version that has never heard of requests says what would help.
#[test]
fn an_old_main_machine_makes_the_board_read_only() {
    let mut desk = Desk::new();
    let database = desk.both.database();
    let key = desk.both.mac.key();
    let later = Timestamp::now() + SignedDuration::from_mins(1);
    desk.both.hand_over(&database, facts(later, 80), &key);
    desk.both.mini.check_in().expect("check in");
    desk.app.reload();
    assert_eq!(header(&desk.app), "read-only");
    assert_eq!(in_chinese(|| header(&desk.app)), "只读");
    desk.on("S-1", "m");
    let too_old = "this board is read-only here; change it on its main machine mac, or update \
                   herdr-scrum there to do it from here";
    assert_eq!(desk.said(), error(too_old));
    in_chinese(|| desk.on("S-1", "m"));
    let too_old =
        "这里只能查看，请在主机 mac 上修改；更新那里的 herdr-scrum 之后，也可以在这里修改";
    assert_eq!(desk.said(), error(too_old));
    desk.assert_nothing_is_sent();
}

const TABLET: Rect = Rect::new(0, 0, 40, 12);

/// A finger on the small screen of somebody without a keyboard.
struct Finger {
    desk: Desk,
    now: Instant,
}

impl Finger {
    fn tap_at(&mut self, at: Position) {
        self.now += Duration::from_secs(1);
        click_on(&mut self.desk.app, TABLET, at.into(), self.now);
    }

    fn tap_hint(&mut self, does: &str) {
        let hints = hints_on(&self.desk.app, TABLET);
        let hint = hints.iter().find(|hint| hint.does == does);
        let x = hint.unwrap_or_else(|| panic!("{does}: {hints:?}")).middle();
        self.tap_at(Position::new(x, TABLET.height - 1));
    }

    fn place_of(&self, target: Target) -> Position {
        let screen = shown_on(&self.desk.app, TABLET);
        let targets = self.desk.app.view.targets.borrow();
        let mut at = TABLET.positions();
        let at = at.find(|at| targets.at(at.x, at.y) == Some(target));
        at.unwrap_or_else(|| panic!("no {target:?} on\n{screen}"))
    }

    fn tap(&mut self, target: Target) {
        self.tap_at(self.place_of(target));
    }

    fn answer_yes(&mut self) {
        self.tap(Target::Key(KeyCode::Char('y'), KeyModifiers::NONE));
    }

    fn screen(&self) -> String {
        shown_on(&self.desk.app, TABLET)
    }
}

/// Every move asks first, because nobody can take it back.
#[test]
fn taps_on_a_small_screen_are_enough() {
    let mut finger = Finger {
        desk: Desk::new(),
        now: Instant::now(),
    };
    finger.desk.app.select_item("S-1");
    finger.tap_hint("Move");
    let picker = finger.desk.app.view.move_picker.as_ref().expect("the list");
    let ready = picker.options.iter().position(|it| *it == Status::Ready);
    let ready = Target::Entry(ready.expect("Ready"));
    finger.tap(ready);
    finger.tap_hint("Move");
    let question = finger.desk.app.view.click_question.as_ref();
    let question = question.map(|it| it.text.to_string());
    assert_eq!(question.as_deref(), Some("Move S-1 to Ready?"));
    finger.desk.assert_nothing_is_sent();
    finger.answer_yes();
    assert_eq!(finger.desk.sent(), ["move S-1 to Ready: sent to mac…"]);
    let screen = finger.screen();
    assert!(screen.contains("sent to mac…"), "{screen}");
    finger.desk.get_answers();
    assert!(finger.screen().contains("S-1 -> Ready"));

    finger.desk.app.select_item("S-6");
    finger.tap_hint("Accept");
    assert!(finger.screen().contains("Accept S-6 as Done?"));
    finger.answer_yes();
    assert_eq!(finger.desk.sent(), ["accept S-6: sent to mac…"]);
    finger.desk.get_answers();
    assert!(finger.screen().contains("S-6 accepted as Done"));

    finger.desk.app.select_item("S-5");
    finger.tap_hint("Unblock");
    finger.tap(Target::Key(KeyCode::Enter, KeyModifiers::NONE));
    finger.answer_yes();
    let screen = finger.screen();
    let sent = finger.desk.sent();
    assert_eq!(sent, ["unblock S-5: sent to mac…"], "{screen}");
}

/// What a human reads in the end, in both languages.
#[test]
fn every_ending_has_its_words_in_both_languages() {
    let app = test_app();
    let say = |message: &Message| StatusText::in_board(&app.view, message).to_string();
    let both = |message: &Message| [say(message), in_chinese(|| say(message))];

    let expected = [
        ["accept S-12: sent to mac…", "接受 S-12：已发给 mac…"],
        ["return S-12: sent to mac…", "退回 S-12：已发给 mac…"],
        [
            "move S-12 to Review: sent to mac…",
            "把 S-12 移到“评审”：已发给 mac…",
        ],
        ["block S-12: sent to mac…", "阻塞 S-12：已发给 mac…"],
        [
            "unblock S-12: sent to mac…",
            "解除 S-12 的阻塞：已发给 mac…",
        ],
        [
            "put S-12 into m3: sent to mac…",
            "把 S-12 加入 m3：已发给 mac…",
        ],
        [
            "take S-12 out of m3: sent to mac…",
            "把 S-12 移出 m3：已发给 mac…",
        ],
        [
            "reorder S-12: sent to mac…",
            "调整 S-12 的顺序：已发给 mac…",
        ],
        ["archive S-12: sent to mac…", "归档 S-12：已发给 mac…"],
        ["restore S-12: sent to mac…", "恢复 S-12：已发给 mac…"],
        ["edit S-12: sent to mac…", "编辑 S-12：已发给 mac…"],
        [
            "create the new item: sent to mac…",
            "新建工作项：已发给 mac…",
        ],
        [
            "let S-12 depend on S-3: sent to mac…",
            "让 S-12 依赖 S-3：已发给 mac…",
        ],
        [
            "let S-12 no longer depend on S-3: sent to mac…",
            "让 S-12 不再依赖 S-3：已发给 mac…",
        ],
    ];
    let actions = samples::actions();
    let asked = actions
        .iter()
        .map(|it| samples::asking(it.clone()).message());
    assert_eq!(asked.map(|it| both(&it)).collect::<Vec<_>>(), expected);

    let done = |action: ChangeAction, next| {
        let done = samples::done(action, next, &[]).messages();
        both(&done[0])
    };
    let expected = [
        ["S-12 accepted as Done", "已接受 S-12，并移到“完成”"],
        ["S-12 returned for a Rework", "已退回 S-12 返工"],
        ["S-12 -> Review", "S-12 已移到“评审”"],
        ["S-12 blocked", "已阻塞 S-12"],
        ["S-12 unblocked", "已解除 S-12 的阻塞"],
        ["S-12 planned into m3", "已把 S-12 加入 m3"],
        ["S-12 returned to backlog", "S-12 已返回 Backlog"],
        ["S-12 moved", "已移动 S-12"],
        ["archived 1 item(s)", "已归档 1 个工作项"],
        ["restored 1 item(s)", "已恢复 1 个工作项"],
        ["S-12 updated", "已更新 S-12"],
        ["created S-12", "已创建 S-12"],
        ["S-12 now depends on S-3", "S-12 现在依赖 S-3"],
        ["S-12 no longer depends on S-3", "S-12 不再依赖 S-3"],
    ];
    let texts = actions.iter().map(|it| done(it.clone(), None));
    assert_eq!(texts.collect::<Vec<_>>(), expected);
    for (next, expected) in [
        (
            NextStep::Checking,
            [
                "S-12 accepted; it is being checked",
                "已接受 S-12，正在校验",
            ],
        ),
        (
            NextStep::Merging,
            ["S-12 accepted; it is being merged", "已接受 S-12，正在合并"],
        ),
    ] {
        assert_eq!(done(actions[0].clone(), Some(next)), expected);
    }

    let words = |why: &NotDone| both(&why.message());
    let expected = [
        [
            "S-12 was not changed: this computer has no connection to mac",
            "S-12 没有修改：这台电脑和 mac 没有连接",
        ],
        [
            "S-12 was not changed again: mac has not answered yet",
            "S-12 没有再次修改：mac 还没有回答",
        ],
        [
            "S-12 was not changed: mac has been offline for 3h",
            "S-12 没有修改：mac 已离线 3小时",
        ],
        [
            "S-12 was not changed: the hub cannot be reached",
            "S-12 没有修改：连不上同步服务",
        ],
        [
            "S-12 was not changed: this is too long to be sent to another machine: 300 KB, and at \
             most 256 KB are possible; shorten it by 44 KB",
            "S-12 没有修改：内容太长，不能发给另一台机器：300 KB，最多 256 KB；请缩短 44 KB",
        ],
        [
            "S-12 was not changed: mac has no live connection and did not notice in time",
            "S-12 没有修改：mac 没有实时连接，没能及时看到",
        ],
        [
            "S-12 was not changed: mac did not react in time",
            "S-12 没有修改：mac 没有及时处理",
        ],
        [
            "no answer from mac: whether S-12 was changed shows in the next copy",
            "mac 没有回答：不知道 S-12 有没有改成，请看下一份副本",
        ],
        [
            "S-12 was not changed: the hub does not ask mac: it has left the board, or that is not \
             shared any more",
            "S-12 没有修改：同步服务没有转给 mac：它已经离开这块看板，或者看板不再共享",
        ],
        [
            "S-12 was not changed: herdr-scrum on mac is too old; update it there",
            "S-12 没有修改：mac 上的 herdr-scrum 太旧，请在那里更新",
        ],
    ];
    let texts = samples::unanswered().iter().map(words).collect::<Vec<_>>();
    assert_eq!(texts, expected);
    let expected = [
        [
            "no answer from mac: whether the new item was created shows in the next copy, and it \
             is not sent again before that",
            "mac 没有回答：不知道有没有建成，下一份副本会显示；在那之前不会再次发送",
        ],
        [
            "the new item was not created: it is not on the board of mac; send it again if you \
             still want it",
            "没有新建工作项：mac 的看板上没有它；如果还需要，请再次发送",
        ],
    ];
    assert_eq!(samples::new_item().each_ref().map(words), expected);

    for (code, reason, now, expected) in [
        (
            ChangeProblem::NotAllowed,
            "mac does not let mini change this board",
            json!(null),
            [
                "S-12 was not changed: the settings of mac do not let this computer do that; set \
                 may_change = true there",
                "S-12 没有修改：mac 的设置不允许这台电脑修改；请在那里设置 may_change = true",
            ],
        ),
        (
            ChangeProblem::NotSupported,
            "herdr-scrum 0.5.0 on mac does not know fly",
            json!(null),
            [
                "S-12 was not changed: herdr-scrum on mac is too old for that; update it there",
                "S-12 没有修改：mac 上的 herdr-scrum 太旧，做不了这件事；请在那里更新",
            ],
        ),
        (
            ChangeProblem::Refused,
            "S-12 is blocked by S-3, S-4",
            json!(null),
            [
                "S-12 is blocked by S-3, S-4",
                "S-12 依赖的 S-3, S-4 还没有完成",
            ],
        ),
        (
            ChangeProblem::NoItem,
            "item not found: S-12",
            json!(null),
            ["item not found: S-12", "找不到工作项 S-12"],
        ),
        (
            ChangeProblem::Failed,
            "fatal: index file corrupt",
            json!(null),
            [
                "S-12 was not changed: fatal: index file corrupt",
                "S-12 没有修改：fatal: index file corrupt",
            ],
        ),
        (
            ChangeProblem::Stale,
            "S-12 is Review now",
            json!({ "status": "review" }),
            [
                "nothing was changed: S-12 is Review now",
                "没有修改：S-12 现在处于“评审”状态",
            ],
        ),
        (
            ChangeProblem::Stale,
            "S-12 is archived now",
            json!({ "archived": true }),
            [
                "nothing was changed: S-12 is archived now",
                "没有修改：S-12 现在已归档",
            ],
        ),
        (
            ChangeProblem::Stale,
            "m3 is not the active sprint any more",
            json!({ "sprint": "m4" }),
            [
                "nothing was changed: the active sprint is m4 now",
                "没有修改：现在进行中的冲刺是 m4",
            ],
        ),
        (
            ChangeProblem::Stale,
            "m3 is not the active sprint any more",
            json!({ "sprint": null }),
            [
                "nothing was changed: there is no active sprint any more",
                "没有修改：现在没有进行中的冲刺",
            ],
        ),
        (
            ChangeProblem::Stale,
            "S-12 was reported again at 2026-12-31T00:00:00Z",
            json!({ "reported_at": "2026-12-31T00:00:00Z" }),
            [
                "nothing was changed: S-12 was reported again; look at the new report first",
                "没有修改：S-12 又有了新的报告，请先看新的报告",
            ],
        ),
        (
            ChangeProblem::Stale,
            "S-12 has no Completion Report any more",
            json!({ "reported_at": null }),
            [
                "nothing was changed: S-12 has no Completion Report any more",
                "没有修改：S-12 已经没有完工报告",
            ],
        ),
        (
            ChangeProblem::Stale,
            "S-12 came to Review again at 2026-12-31T00:00:00Z",
            json!({ "since": "2026-12-31T00:00:00Z" }),
            [
                "nothing was changed: S-12 came to Review again meanwhile",
                "没有修改：S-12 这期间又一次进入了“评审”",
            ],
        ),
        (
            ChangeProblem::Stale,
            "changed on the board in the meantime: title",
            json!({ "title": "another" }),
            [
                "nothing was changed: changed on the board in the meantime: title",
                "没有修改：看板上这期间改过：title",
            ],
        ),
    ] {
        assert_eq!(words(&samples::answered(code, reason, now)), expected);
    }
}
