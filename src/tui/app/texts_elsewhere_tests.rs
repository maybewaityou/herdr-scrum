//! What the human writes for the board of another Machine: a new item, an edit in the editor, the
//! reason of a Rework and the notes of Blocked. Whatever comes of it, the text is there until that
//! Machine has it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};
use jiff::{SignedDuration, Timestamp};
use ratatui::layout::Rect;
use serde_json::json;

use super::change_elsewhere::NEW_ITEM;
use super::change_elsewhere_tests::{Desk, error, info};
use super::joined_tests::open_here;
use super::test_support::*;
use super::view::{BoardList, Modal};
use super::{App, FormField, Keymap, NewItemField, ReworkField, Target};
use crate::config::Config;
use crate::domain::{
    ChangeAction, ChangeProblem, Difficulty, EventKind, Item, ItemEdit, ItemKind, LARGEST_PAYLOAD,
    MachineRule, MachineRules, ReviewVerdict,
};
use crate::service::change_elsewhere::{Asking, samples};
use crate::service::edit_elsewhere::edit_copy;
use crate::service::joined_boards::tests::facts;
use crate::store::migrations::SCHEMA_VERSION;
use crate::store::{EntryVerdicts, ItemFilter, NewQueuedStart, NewReview, SprintFilter, StartAt};
use crate::test_hub::Fault;
use crate::tui::ui::in_chinese;

/// An editor that puts something else in place of the lines that begin with `from`.
fn line(from: &str, to: &str) -> String {
    format!("f() {{ sed 's/^{from}.*$/{to}/' \"$1\" > \"$1.x\" && mv \"$1.x\" \"$1\"; }}; f")
}

/// One that leaves the text as it finds it.
const AS_IT_IS: &str = "true";

impl Desk {
    /// `e`, if that opens the editor, and what the human does in there.
    fn edit(&mut self, key: &str, editor: &str) {
        self.on(key, "e");
        self.in_editor(key, editor);
    }

    fn in_editor(&mut self, key: &str, editor: &str) {
        assert_eq!(self.app.take_edit_request().as_deref(), Some(key));
        let wish = self.app.edit_elsewhere(key, editor);
        self.app.edited_elsewhere(key, wish);
        self.app.reload();
    }

    /// An item as the Main Machine has it.
    fn there(&self, key: &str) -> Item {
        let item = self.both.mac.store.get_item(self.both.demo.id, key);
        item.expect("read").expect("an item")
    }

    fn change_there(&mut self, key: &str, change: impl FnOnce(&mut ItemEdit)) {
        let mut edit = ItemEdit::default();
        change(&mut edit);
        let store = &mut self.both.mac.store;
        let changed = store.update_item(self.both.demo.id, key, &edit, None);
        changed.expect("change");
    }

    /// What is kept of an edit, as the details show it.
    fn kept(&self, key: &str) -> Option<String> {
        let view = &self.app.view;
        let item = view.items.iter().find(|item| item.key == key)?;
        let kept = view.unsaved.get(&item.id)?;
        Some(kept.problem.clone().unwrap_or_default())
    }

    /// `n`, and a form that only has to be sent.
    fn fill_new_item(&mut self, title: &str) {
        self.press(KeyCode::Char('n'));
        self.type_in(title);
        let form = self.app.view.new_item.as_mut().expect("the form");
        form.kind = ItemKind::Bug;
        form.priority = 1;
        form.points = "5".to_string();
        form.difficulty = Some(Difficulty::Hard);
        form.labels = "web, api".to_string();
        form.description = "what\nand why".to_string();
        form.acceptance = "- it works".to_string();
        form.field = NewItemField::Create;
    }

    fn title_in_form(&self) -> Option<&str> {
        let form = self.app.view.new_item.as_ref()?;
        Some(&form.title)
    }

    /// What the form says at its lower end.
    fn in_form(&self, modal: Modal) -> String {
        let view = &self.app.view;
        let waits = view.form_waits(modal).map(ToString::to_string);
        let problem = view.form_problem_text(modal).map(|it| it.to_string());
        waits.or(problem).unwrap_or_default()
    }

    /// Nobody has answered the request for the new item in time.
    fn nobody_answers(&mut self) -> Asking {
        let asking = samples::asking(ChangeAction::Create {
            sprint: None,
            new: Box::default(),
        });
        let [unknown, _] = samples::new_item();
        self.app.finish_change(&asking, Err(unknown.into()));
        asking
    }

    fn titles_there(&self, title: &str) -> usize {
        let all = ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: true,
        };
        let items = self.both.mac.store.list_items(self.both.demo.id, all);
        let items = items.expect("items").into_iter();
        items.filter(|item| item.title == title).count()
    }

    fn open_rework(&mut self, reason: &str) {
        self.on("S-6", "w");
        assert_eq!(self.app.view.active_modal(), Some(Modal::ReworkForm));
        self.type_in(reason);
        self.press(KeyCode::Tab);
    }

    fn reason(&self) -> Option<&str> {
        let form = self.app.view.rework_form.as_ref()?;
        Some(&form.text)
    }
}

const SENT: &str = "create the new item: sent to mac…";
const NO_ANSWER: &str = "no answer from mac: whether the new item was created shows in the next \
                         copy, and it is not sent again before that";

#[test]
fn a_new_item_is_created_on_the_main_machine_and_selected_once_a_copy_has_it() {
    let mut desk = Desk::new();
    desk.app.select_item("S-1");
    desk.fill_new_item("a login");
    desk.press(KeyCode::Enter);
    assert_eq!(desk.sent(), [SENT]);
    assert!(shown(&desk.app).contains(SENT));
    // It waits with what was sent, and only Esc does anything.
    let before = desk.app.view.new_item.clone();
    desk.type_in("xq");
    desk.press(KeyCode::Tab);
    desk.press(KeyCode::Enter);
    desk.app.handle_paste("more");
    assert_eq!(desk.app.view.new_item, before);
    assert_eq!(footer(&desk.app), ["Close"]);

    desk.get_answers();
    assert_eq!(desk.said(), info("created S-9"));
    assert_eq!(desk.app.view.active_modal(), None);
    let item = desk.there("S-9");
    assert_eq!((item.title.as_str(), item.kind), ("a login", ItemKind::Bug));
    assert_eq!((item.priority, item.points), (1, Some(5)));
    assert_eq!(item.difficulty, Some(Difficulty::Hard));
    assert_eq!(item.labels, ["web", "api"]);
    assert_eq!(item.description.as_deref(), Some("what\nand why"));
    assert_eq!(item.acceptance.as_deref(), Some("- it works"));
    assert!(item.sprint_id.is_some(), "the active one, as over there");
    assert_eq!(desk.requests(), 1);

    let selected = |desk: &Desk| desk.app.view.selected_item().map(|it| it.key.clone());
    assert_eq!(selected(&desk).as_deref(), Some("S-1"));
    desk.get_copy();
    assert_eq!(selected(&desk).as_deref(), Some("S-9"));
    // The draft was used, and whoever has gone to another item stays there.
    desk.fill_new_item("a logout");
    desk.press(KeyCode::Enter);
    desk.get_answers();
    desk.app.select_item("S-2");
    desk.get_copy();
    assert_eq!(selected(&desk).as_deref(), Some("S-2"));
    assert_eq!(desk.there("S-10").title, "a logout");
}

/// The names of what the footer offers, without the blanks.
fn footer(app: &App) -> Vec<String> {
    let hints = hints_on(app, Rect::new(0, 0, 200, 40)).into_iter();
    hints.map(|hint| hint.does).collect()
}

#[test]
fn a_new_item_that_is_not_created_stays_in_its_form() {
    let mut desk = Desk::new();
    desk.both
        .hub
        .last_seen("mac", SignedDuration::from_hours(3));
    desk.both.mini.check_in().expect("check in");
    desk.fill_new_item("a login");
    desk.press(KeyCode::Enter);
    let offline = "the new item was not created: mac has been offline for 3h";
    assert_eq!(desk.in_form(Modal::NewItem), offline);
    assert_eq!(desk.title_in_form(), Some("a login"));
    desk.assert_nothing_is_sent();

    // Too long: how much has to go.
    desk.both.hub.last_seen("mac", SignedDuration::from_secs(1));
    desk.both.mini.check_in().expect("check in");
    let form = desk.app.view.new_item.as_mut().expect("the form");
    let description = std::mem::replace(&mut form.description, "x".repeat(LARGEST_PAYLOAD + 2048));
    desk.press(KeyCode::Enter);
    let said = desk.in_form(Modal::NewItem);
    assert!(
        said.ends_with("at most 256 KB are possible; shorten it by 3 KB"),
        "{said}"
    );
    desk.assert_nothing_is_sent();
    let form = desk.app.view.new_item.as_mut().expect("the form");
    form.description = description;

    // The Main Machine says no: its sprint is over, which the copy does not know.
    let board = desk.both.demo.id;
    let store = &mut desk.both.mac.store;
    store.close_sprint(board).expect("close");
    desk.press(KeyCode::Enter);
    assert_eq!(desk.in_form(Modal::NewItem), SENT);
    desk.get_answers();
    let over = "nothing was changed: there is no active sprint any more";
    assert_eq!(desk.in_form(Modal::NewItem), over);
    assert!(shown(&desk.app).contains("a login"));
    // With the next copy it goes to the Backlog.
    desk.get_copy();
    desk.press(KeyCode::Enter);
    desk.get_answers();
    assert_eq!(desk.said(), info("created S-9"));
    assert_eq!(desk.there("S-9").sprint_id, None);
}

/// Otherwise there could be two of it.
#[test]
fn a_new_item_is_not_sent_again_before_it_is_known_what_became_of_it() {
    let mut desk = Desk::new();
    desk.fill_new_item("a login");
    desk.press(KeyCode::Enter);
    let asking = desk.nobody_answers();
    for _ in 0..2 {
        assert_eq!(desk.in_form(Modal::NewItem), NO_ANSWER);
        desk.press(KeyCode::Enter);
        desk.press(KeyCode::Esc);
        assert_eq!(desk.app.view.active_modal(), None);
        desk.press(KeyCode::Char('n'));
        assert_eq!(desk.title_in_form(), Some("a login"));
    }
    desk.app.save_drafts();
    // Whoever waits for the answer may have sent it by now.
    let asked = desk.both.mini.store.open_requests().expect("read");
    assert_eq!(asked.len(), 1);

    // The copy does not have it.
    let [_, not_there] = samples::new_item();
    desk.app.finish_late_change(&asking, Err(not_there.into()));
    let not_there = "the new item was not created: it is not on the board of mac; send it again \
                     if you still want it";
    assert_eq!(desk.in_form(Modal::NewItem), not_there);
    assert!(desk.app.starting.is_empty());

    // Another time, the answer comes while the human does something else.
    desk.press(KeyCode::Enter);
    let asking = desk.nobody_answers();
    desk.press(KeyCode::Esc);
    let [_, again] = samples::new_item();
    desk.app.finish_late_change(&asking, Err(again.into()));
    let said = format!("{not_there} · n goes on with what you wrote");
    assert_eq!(desk.said(), error(&said));
    desk.press(KeyCode::Char('n'));
    assert_eq!(desk.title_in_form(), Some("a login"));
    desk.press(KeyCode::Enter);
    let asking = desk.nobody_answers();
    desk.press(KeyCode::Esc);
    let done = samples::done(asking.action().clone(), None, &[]);
    desk.app.finish_late_change(&asking, Ok(done));
    let said = "closed; what you wrote is kept until mac has answered · created S-12";
    desk.app.show_waiting_reports();
    assert!(said.ends_with(&desk.said().0), "{:?}", desk.said());
    desk.press(KeyCode::Char('n'));
    assert_eq!(desk.title_in_form(), Some(""), "that one was used");
}

/// The form remembers what it has sent off, also in the next window.
#[test]
fn a_board_that_is_opened_again_goes_on_waiting_for_the_new_item() {
    let mut desk = Desk::new();
    desk.fill_new_item("a login");
    desk.press(KeyCode::Enter);
    desk.app = open_here(&desk.both, Config::default());
    assert!(desk.app.starting.is_empty());
    desk.press(KeyCode::Char('n'));
    assert_eq!(desk.title_in_form(), Some("a login"));
    assert_eq!(desk.in_form(Modal::NewItem), SENT);
    assert!(desk.app.starting.contains_key(NEW_ITEM));
    desk.press(KeyCode::Enter);
    desk.get_answers();
    assert_eq!(desk.said(), info("created S-9"));
    assert_eq!(desk.requests(), 1);
    desk.get_copy();
    assert_eq!(desk.titles_there("a login"), 1);
}

/// What only others have changed stays as they have it.
#[test]
fn an_edit_sends_only_what_the_human_has_changed() {
    let mut desk = Desk::new();
    desk.edit("S-4", AS_IT_IS);
    assert_eq!(desk.said(), info("S-4 is as it was, so nothing was sent"));
    desk.assert_nothing_is_sent();

    desk.change_there("S-4", |edit| edit.priority = Some(1));
    desk.edit("S-4", &line("title: ", "title: a better name"));
    assert_eq!(desk.sent(), ["edit S-4: sent to mac…"]);
    assert_eq!(
        desk.kept("S-4"),
        None,
        "the card says that it is on its way"
    );
    desk.get_answers();
    assert_eq!(desk.said(), info("S-4 updated"));
    let item = desk.there("S-4");
    assert_eq!((item.title.as_str(), item.priority), ("a better name", 1));
    desk.app.reload();
    assert_eq!(desk.kept("S-4"), None);
    desk.get_copy();
    desk.edit("S-4", AS_IT_IS);
    assert_eq!(desk.said(), info("S-4 is as it was, so nothing was sent"));
}

/// The rules for Machines and for the Difficulty are those of the Main Machine.
#[test]
fn an_edit_that_is_not_saved_can_be_gone_on_with() {
    let mut desk = Desk::new();
    desk.edit("S-4", &line("points: ", "points: many"));
    let (said, is_error) = desk.said();
    assert!(
        is_error && said.starts_with("S-4 not saved (e continues"),
        "{said}"
    );
    desk.assert_nothing_is_sent();
    assert!(desk.kept("S-4").is_some());
    desk.edit("S-4", &line("points: ", "points: 3"));
    desk.get_answers();
    assert_eq!(desk.there("S-4").points, Some(3));
    desk.get_copy();

    desk.both
        .hub
        .last_seen("mac", SignedDuration::from_hours(3));
    desk.both.mini.check_in().expect("check in");
    desk.edit("S-4", &line("title: ", "title: mine"));
    let offline = "S-4 was not changed: mac has been offline for 3h";
    let way_on = "e goes on with what you wrote";
    assert_eq!(desk.said(), error(&format!("{offline} · {way_on}")));
    assert_eq!(desk.kept("S-4").as_deref(), Some(offline));
    desk.both.hub.last_seen("mac", SignedDuration::from_secs(1));
    desk.both.mini.check_in().expect("check in");

    desk.both.hub.fail(Some(Fault::Disconnect));
    desk.edit("S-4", AS_IT_IS);
    let begun = Instant::now();
    while !desk.app.poll_start_results() {
        assert!(begun.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(5));
    }
    desk.both.hub.fail(None);
    desk.app.reload();
    let away = "S-4 was not changed: the hub cannot be reached";
    assert_eq!(desk.kept("S-4").as_deref(), Some(away));

    desk.both.check_in_with(&desk.config);
    desk.edit("S-4", &line("# Acceptance", "# Acceptance\\\n- mine"));
    desk.get_answers();
    assert_eq!(desk.said(), info("S-4 updated"));
    let item = desk.there("S-4");
    assert_eq!(item.title, "mine");
    assert_eq!(item.acceptance.as_deref(), Some("- mine"));
}

/// The human sees both, and only then decides.
#[test]
fn a_field_that_others_have_changed_too_shows_both_texts() {
    let mut desk = Desk::new();
    desk.change_there("S-4", |edit| {
        edit.title = Some("theirs".to_string());
        edit.points = Some(Some(8));
    });
    desk.edit("S-4", &line("title: ", "title: mine"));
    in_chinese(|| desk.get_answers());
    // The human has waited for it, so it is there at once.
    assert_eq!(desk.app.view.active_modal(), Some(Modal::EditConflict));
    let text = shown(&desk.app);
    for part in [
        "S-4: changed by others too",
        "Nothing was saved. Since you began, this has changed on mac as well:",
        "On mac now:",
        "theirs",
        "Yours:",
        "mine",
    ] {
        assert!(text.contains(part), "{part}:\n{text}");
    }
    assert!(!text.contains("Only you have changed"), "{text}");
    let text = in_chinese(|| shown(&desk.app)).replace(' ', "");
    for part in [
        "S-4：别人也改了",
        "主机mac上现在是：",
        "你写的是：",
        "发送我的内容",
    ] {
        assert!(text.contains(part), "{part}:\n{text}");
    }
    assert_eq!(desk.there("S-4").title, "theirs");

    desk.type_in("y");
    assert_eq!(desk.sent(), ["edit S-4: sent to mac…"]);
    desk.get_answers();
    assert_eq!(desk.said(), info("S-4 updated"));
    let item = desk.there("S-4");
    assert_eq!((item.title.as_str(), item.points), ("mine", Some(8)));
    desk.get_copy();
    assert_eq!(desk.kept("S-4"), None);
    assert_eq!(desk.requests(), 2);
}

/// Who does something else by then finds it with `e`, before and after the next copy.
#[test]
fn a_conflict_waits_until_the_human_has_time() {
    let mut desk = Desk::new();
    desk.change_there("S-4", |edit| edit.title = Some("theirs".to_string()));
    desk.edit("S-4", &line("title: ", "title: mine"));
    desk.type_in("j");
    desk.get_answers();
    assert_eq!(desk.app.view.active_modal(), None);
    let said = "S-4 was not changed: mac has something else by now in title · e shows both";
    assert_eq!(desk.said(), error(said));
    desk.app.reload();
    let why = desk.kept("S-4").expect("kept");
    assert!(why.starts_with("nothing was changed: "), "{why}");

    for has_copy in [false, true] {
        if has_copy {
            desk.get_copy();
        }
        desk.on("S-4", "e");
        assert_eq!(desk.app.view.active_modal(), Some(Modal::EditConflict));
        assert_eq!(desk.app.take_edit_request(), None);
        assert!(shown(&desk.app).contains("theirs"), "copy: {has_copy}");
        desk.press(KeyCode::Esc);
        assert_eq!(
            desk.said(),
            info("S-4: what you wrote is kept; e goes on with it")
        );
    }

    // Go on in the editor, which has the text of the human.
    desk.on("S-4", "ee");
    desk.in_editor("S-4", &line("title: ", "title: both of us"));
    desk.get_answers();
    assert_eq!(desk.there("S-4").title, "both of us");

    // Once it is the same there, nothing is left to decide.
    desk.get_copy();
    desk.change_there("S-4", |edit| edit.title = Some("theirs again".to_string()));
    desk.edit("S-4", &line("title: ", "title: mine"));
    desk.get_answers();
    assert_eq!(desk.app.view.active_modal(), Some(Modal::EditConflict));
    desk.change_there("S-4", |edit| edit.title = Some("mine".to_string()));
    desk.get_copy();
    assert_eq!(desk.app.view.active_modal(), None);
    assert_eq!(desk.kept("S-4"), None);

    desk.change_there("S-4", |edit| edit.title = Some("the last".to_string()));
    desk.edit("S-4", &line("title: ", "title: not this"));
    desk.get_answers();
    desk.type_in("x");
    assert_eq!(desk.said(), info("S-4: what you wrote is discarded"));
    desk.get_copy();
    assert_eq!(
        (desk.kept("S-4"), desk.there("S-4").title.as_str()),
        (None, "the last")
    );
}

/// What does not fit into the answer comes with the copy. Until then nobody has seen it.
#[test]
fn a_text_that_is_too_long_for_the_answer_is_not_replaced_unseen() {
    let mut desk = Desk::new();
    let long = "theirs ".repeat(LARGEST_PAYLOAD / 7);
    desk.change_there("S-4", |edit| edit.description = Some(Some(long)));
    desk.edit("S-4", &line("# Description", "# Description\\\nmine"));
    desk.get_answers();
    assert_eq!(desk.app.view.active_modal(), Some(Modal::EditConflict));
    let text = shown(&desk.app);
    assert!(
        text.contains("too long for the answer; the next copy shows it"),
        "{text}"
    );
    assert!(!footer(&desk.app).contains(&"Sendmine".to_string()));
    desk.type_in("y");
    let wait = "the next copy from mac shows what it has now; decide then";
    assert_eq!(desk.said(), error(wait));
    assert_eq!(desk.requests(), 1);

    desk.get_copy();
    assert!(footer(&desk.app).contains(&"Sendmine".to_string()));
    // A request has both texts, and this one has no room for them.
    desk.type_in("y");
    let (said, _) = desk.said();
    assert!(
        said.contains("at most 256 KB are possible; shorten it by "),
        "{said}"
    );
    assert_eq!(desk.requests(), 1);
    desk.change_there("S-4", |edit| {
        edit.description = Some(Some("theirs".to_string()))
    });
    desk.get_copy();
    desk.on("S-4", "ey");
    desk.get_answers();
    assert_eq!(desk.there("S-4").description.as_deref(), Some("mine"));
}

/// Somebody whose answer got lost can send the same again.
#[test]
fn an_edit_without_an_answer_is_over_once_a_copy_has_it() {
    let mut desk = Desk::new();
    desk.edit("S-4", &line("title: ", "title: mine"));
    desk.get_answers();
    assert_eq!(desk.there("S-4").title, "mine");
    // As if it had not come.
    desk.app.asked_changes.answers.clear();
    let texts = desk.app.texts();
    let here = desk.app.view.items.iter().find(|item| item.key == "S-4");
    let here = here.expect("the item").clone();
    assert_ne!(here.title, "mine", "the copy is from before");
    let editor = line("title: ", "title: mine");
    let wish = edit_copy(&texts, &here, &editor);
    assert!(wish.expect("edit").is_some());
    desk.app.reload();
    assert!(desk.kept("S-4").is_some());
    desk.get_copy();
    assert_eq!(desk.kept("S-4"), None);
}

#[test]
fn a_rework_keeps_its_reason_until_the_main_machine_has_it() {
    let mut desk = Desk::new();
    desk.open_rework("no tests");
    let text = shown(&desk.app);
    assert!(
        text.contains("To: a new agent, with all earlier reasons"),
        "{text}"
    );
    desk.press(KeyCode::Enter);
    assert_eq!(desk.sent(), ["return S-6: sent to mac…"]);
    assert_eq!(desk.in_form(Modal::ReworkForm), "return S-6: sent to mac…");
    desk.type_in("zz");
    assert_eq!(desk.reason(), Some("no tests"));

    // It was reported again in the meantime.
    let asking = samples::asking(samples::actions().remove(1));
    let stale = samples::answered(
        ChangeProblem::Stale,
        "S-6 was reported again",
        json!({ "reported_at": "2026-12-31T00:00:00Z" }),
    );
    let finish = |desk: &mut Desk, result| {
        let asking = Asking::clone(&asking);
        let key = desk
            .app
            .view
            .rework_form
            .as_mut()
            .map(|it| &mut it.item_key);
        // The samples are about this one.
        if let Some(key) = key {
            *key = "S-12".to_string();
        }
        desk.app.finish_change(&asking, result);
    };
    finish(&mut desk, Err(stale.into()));
    assert_eq!(
        desk.in_form(Modal::ReworkForm),
        "nothing was changed: S-12 was reported again; look at the new report first"
    );
    assert_eq!(desk.reason(), Some("no tests"));
    desk.press(KeyCode::Esc);
    assert!(desk.app.view.asks_to_discard, "it would be lost");
    desk.type_in("n");
    finish(
        &mut desk,
        Ok(samples::done(
            asking.action().clone(),
            None,
            &["one remark"],
        )),
    );
    assert_eq!(desk.app.view.active_modal(), None);
    assert_eq!(desk.said(), info("S-12 returned for a Rework · one remark"));
}

#[test]
fn the_reason_of_a_rework_waits_for_who_has_closed_the_form() {
    let mut desk = Desk::new();
    desk.both
        .hub
        .last_seen("mac", SignedDuration::from_hours(3));
    desk.both.mini.check_in().expect("check in");
    desk.open_rework("no tests");
    desk.press(KeyCode::Enter);
    assert_eq!(
        desk.in_form(Modal::ReworkForm),
        "S-6 was not changed: mac has been offline for 3h"
    );
    assert_eq!(desk.reason(), Some("no tests"));
    desk.assert_nothing_is_sent();
    desk.both.hub.last_seen("mac", SignedDuration::from_secs(1));
    desk.both.mini.check_in().expect("check in");

    // The Main Machine says no after the form was closed.
    desk.config = Config::default();
    desk.press(KeyCode::Enter);
    assert_eq!(desk.sent(), ["return S-6: sent to mac…"]);
    desk.press(KeyCode::Esc);
    assert_eq!(
        desk.said(),
        info("closed; what you wrote is kept until mac has answered")
    );
    desk.get_answers();
    let (said, is_error) = desk.said();
    assert!(
        is_error && said.ends_with("w goes on with what you wrote"),
        "{said}"
    );
    desk.get_copy();
    desk.config = toml::from_str("[machines.mini]\nmay_change = true\n").expect("config");
    desk.get_copy();
    desk.on("S-6", "w");
    assert_eq!(desk.reason(), Some("no tests"));
}

const DESCRIPTION: Target = Target::Field(FormField::NewItem(NewItemField::Description));
const ACCEPTANCE: Target = Target::Field(FormField::NewItem(NewItemField::Acceptance));
const CREATE: Target = Target::Field(FormField::NewItem(NewItemField::Create));
const REASON: Target = Target::Field(FormField::Rework(ReworkField::Reason));
const SEND: Target = Target::Field(FormField::Rework(ReworkField::Send));
/// The hint that blocks or unblocks the item, and the answer to what a click on it asks.
const ENTER: Target = Target::Key(KeyCode::Enter, KeyModifiers::NONE);
const YES: Target = Target::Key(KeyCode::Char('y'), KeyModifiers::NONE);
/// The button of the Text Box that goes back to the form.
const DONE: Target = Target::Key(KeyCode::Char('s'), KeyModifiers::CONTROL);

impl Desk {
    /// Where `target` begins on the screen.
    fn place_of(&self, target: Target) -> (u16, u16) {
        shown(&self.app);
        let targets = self.app.view.targets.borrow().clone();
        let mut cells = SCREEN.rows().flat_map(|row| row.columns());
        let found = cells.find(|cell| targets.at(cell.x, cell.y) == Some(target));
        let found = found.unwrap_or_else(|| panic!("no {target:?}"));
        (found.x, found.y)
    }

    /// Tap `target`, so many columns to the right of where it begins.
    fn tap(&mut self, target: Target, column: u16, now: &mut Instant) {
        let (x, y) = self.place_of(target);
        *now += Duration::from_secs(1);
        click_on(&mut self.app, SCREEN, (x + column, y), *now);
    }

    /// The button of a form, which takes two taps.
    fn tap_twice(&mut self, button: Target, now: &mut Instant) {
        self.tap(button, 0, now);
        *now -= Duration::from_millis(900);
        self.tap(button, 0, now);
    }

    /// Write this into the Text Box that a tap on `field` opens, and forget the letter that is the
    /// second one of it at first.
    fn write(&mut self, field: Target, text: &str, now: &mut Instant) {
        self.tap(field, 0, now);
        assert_eq!(self.app.view.active_modal(), Some(Modal::TextBox));
        let forgotten = text.chars().nth(1).expect("a letter");
        for (_, character) in text.chars().enumerate().filter(|(at, _)| *at != 1) {
            self.press(match character {
                '\n' => KeyCode::Enter,
                _ => KeyCode::Char(character),
            });
        }
        let behind_first = if text.is_char_boundary(1) { 1 } else { 2 };
        self.tap(Target::Text, behind_first, now);
        self.press(KeyCode::Char(forgotten));
    }

    /// Nothing that can be tapped opens the Text Box.
    fn assert_waits(&mut self, field: Target, now: &mut Instant) {
        let modal = self.app.view.active_modal();
        self.tap(field, 1, now);
        assert_eq!(self.app.view.active_modal(), modal, "{field:?}");
        self.press(KeyCode::Enter);
        assert!(self.app.take_long_text_request().is_none());
    }
}

/// The form is the same as on the Main Machine, and so is the box over it.
#[test]
fn a_new_item_written_in_the_text_box_is_created_on_the_main_machine() {
    let mut desk = Desk::new();
    let now = &mut Instant::now();
    desk.press(KeyCode::Char('n'));
    desk.type_in("a login");
    desk.write(DESCRIPTION, "what\n和原因", now);
    // The board ends, and is opened again.
    desk.app.keep_texts();
    desk.app = open_here(&desk.both, Config::default());
    desk.press(KeyCode::Char('n'));
    desk.tap(DESCRIPTION, 0, now);
    desk.press(KeyCode::Char('!'));
    desk.tap(DONE, 0, now);
    desk.write(ACCEPTANCE, "- 可以\n- it works", now);
    desk.tap(DONE, 0, now);
    desk.assert_nothing_is_sent();

    desk.tap_twice(CREATE, now);
    assert_eq!(desk.sent(), [SENT]);
    desk.assert_waits(DESCRIPTION, now);
    desk.assert_waits(ACCEPTANCE, now);
    desk.get_answers();
    assert_eq!(desk.app.view.active_modal(), None);
    let item = desk.there("S-9");
    assert_eq!(item.description.as_deref(), Some("what\n和原因!"));
    assert_eq!(item.acceptance.as_deref(), Some("- 可以\n- it works"));
}

#[test]
fn a_reason_written_in_the_text_box_is_sent_to_the_main_machine() {
    let mut desk = Desk::new();
    let now = &mut Instant::now();
    desk.on("S-6", "w");
    desk.write(REASON, "没有测试\nno log", now);
    desk.tap(DONE, 0, now);
    assert_eq!(desk.reason(), Some("没有测试\nno log"));
    desk.tap_twice(SEND, now);
    assert_eq!(desk.sent(), ["return S-6: sent to mac…"]);
    desk.assert_waits(REASON, now);
    desk.get_answers();
    assert_eq!(desk.app.view.active_modal(), None);
    let messages = desk.both.hub.messages().into_iter();
    let asked = messages.rev().find(|message| message.kind == "change");
    let asked = asked.expect("the request").contents();
    assert_eq!(asked["args"]["reason"], "没有测试\nno log");
}

#[test]
fn a_note_written_in_the_text_box_is_sent_to_the_main_machine() {
    let mut desk = Desk::new();
    let now = &mut Instant::now();
    for (key, open, sent, kind) in [
        ("S-4", "b", "block S-4: sent to mac…", "blocked"),
        ("S-5", "u", "unblock S-5: sent to mac…", "unblocked"),
    ] {
        desk.on(key, open);
        desk.write(Target::Input, "等密钥\nno key", now);
        desk.tap(DONE, 0, now);
        assert_eq!(desk.app.view.active_modal(), Some(Modal::NoteForm));
        let place = desk.place_of(Target::Input);
        desk.tap(ENTER, 0, now);
        assert!(desk.app.view.pending.is_empty(), "it asks first");
        desk.tap(YES, 0, now);
        assert_eq!(desk.sent(), [sent]);

        // The form has closed. Until there is an answer, it does not come back, and nothing opens
        // where it was.
        *now += Duration::from_secs(1);
        shown(&desk.app);
        click_on(&mut desk.app, SCREEN, place, *now);
        assert_eq!(desk.app.view.active_modal(), None);
        desk.on(key, open);
        assert_eq!(desk.app.view.active_modal(), None);
        let again = format!("{key} was not changed again: mac has not answered yet");
        assert_eq!(desk.said(), error(&again));
        assert_eq!(desk.sent(), [sent]);

        desk.get_answers();
        let item = desk.there(key);
        let events = desk.both.mac.store.events_for_item(item.id);
        let mut events = events.expect("events").into_iter();
        let noted = events.rfind(|event| event.kind == kind);
        let noted = noted.expect("an event").note;
        assert_eq!(noted.as_deref(), Some("等密钥\nno key"), "{key}");
        desk.get_copy();
    }
}

/// The form says why, and a tap on the text goes on with it.
#[test]
fn a_note_that_was_not_sent_can_be_changed_in_the_text_box() {
    let mut desk = Desk::new();
    let now = &mut Instant::now();
    let away = SignedDuration::from_hours(3);
    desk.both.hub.last_seen("mac", away);
    desk.both.mini.check_in().expect("check in");
    desk.on("S-4", "b");
    desk.write(Target::Input, "等密钥\nno key", now);
    desk.tap(DONE, 0, now);
    desk.tap(ENTER, 0, now);
    desk.tap(YES, 0, now);
    let offline = "S-4 was not changed: mac has been offline for 3h";
    assert_eq!(desk.in_form(Modal::NoteForm), offline);
    desk.assert_nothing_is_sent();

    desk.tap(Target::Input, 0, now);
    desk.press(KeyCode::Char('!'));
    desk.tap(DONE, 0, now);
    let form = desk.app.view.note_form.as_ref().expect("the form");
    assert_eq!(form.text, "等密钥\nno key!");
    assert_eq!(desk.in_form(Modal::NoteForm), "");
}

/// As long as nobody knows how the request has ended, the human can write the reason again. Once
/// it turns out that the Main Machine has it, nothing of that is left for the next item.
#[test]
fn a_late_answer_also_closes_the_text_box() {
    let mut desk = Desk::new();
    let now = &mut Instant::now();
    let asking = samples::asking(samples::actions().remove(1));
    desk.on("S-6", "w");
    let form = desk.app.view.rework_form.as_mut();
    form.expect("the form").item_key = "S-12".to_string();
    let unknown = Err(samples::no_answer().into());
    desk.app.finish_change(&asking, unknown);
    desk.write(REASON, "and more", now);
    let done = samples::done(asking.action().clone(), None, &[]);
    desk.app.finish_late_change(&asking, Ok(done));
    assert_eq!(desk.app.view.active_modal(), None);
    desk.on("S-6", "w");
    assert_eq!(desk.app.view.active_modal(), Some(Modal::ReworkForm));
    assert_eq!(desk.reason(), Some(""));
}

/// A Rework whose item was archived on the Main Machine meanwhile says to restore it first, and
/// what was written is sent once the item is restored.
#[test]
fn a_rework_of_an_archived_item_says_to_restore_it_first() {
    let mut desk = Desk::new();
    let board = desk.both.demo.id;
    desk.open_rework("no tests");
    desk.press(KeyCode::Enter);
    assert_eq!(desk.sent(), ["return S-6: sent to mac…"]);
    desk.both
        .mac
        .store
        .archive_item(board, "S-6")
        .expect("archive");
    desk.get_answers();
    let said = "nothing was changed: S-6 is archived now · keep this form open, restore the item \
                on the main machine mac, then send it again with [ Return for rework ]";
    assert_eq!(desk.in_form(Modal::ReworkForm), said);
    assert_eq!(desk.said(), error(said));
    assert_eq!(desk.reason(), Some("no tests"));

    // The form is still open when the copy has the archived item, and when that is restored.
    desk.get_copy();
    assert_eq!(desk.in_form(Modal::ReworkForm), said);
    desk.both
        .mac
        .store
        .unarchive_item(board, "S-6")
        .expect("restore");
    // It goes out at once, also if no copy says yet that the item is restored.
    assert_eq!(desk.reason(), Some("no tests"));
    desk.press(KeyCode::Enter);
    assert_eq!(desk.sent(), ["return S-6: sent to mac…"]);
    let asked = desk
        .both
        .hub
        .messages()
        .into_iter()
        .rfind(|message| message.kind == "change")
        .expect("the request");
    assert_eq!(asked.contents()["args"]["reason"], "no tests");
    desk.get_answers();
    assert_eq!(desk.app.view.active_modal(), None);
}

/// The same in Chinese.
#[test]
fn a_rework_of_an_archived_item_says_in_chinese_to_restore_it_first() {
    let mut desk = Desk::new();
    let board = desk.both.demo.id;
    desk.open_rework("没有测试");
    desk.press(KeyCode::Enter);
    desk.both
        .mac
        .store
        .archive_item(board, "S-6")
        .expect("archive");
    in_chinese(|| desk.get_answers());
    let said = "没有修改：S-6 现在已归档 · 请让表单开着，先在主机 mac 上恢复它，再用 \
                [ 退回返工 ] 重新发送";
    assert_eq!(desk.in_form(Modal::ReworkForm), said);
    assert_eq!(desk.said(), error(said));
    assert_eq!(desk.reason(), Some("没有测试"));
}

/// Whoever has closed the form while it waited has the keys of the board again.
#[test]
fn a_closed_rework_of_an_archived_item_names_the_keys_of_the_board() {
    let mut desk = Desk::new();
    let board = desk.both.demo.id;
    let mut close_and_archive = |keys: Keymap| {
        desk.app.view.keymap = keys;
        desk.open_rework("no tests");
        desk.press(KeyCode::Enter);
        desk.press(KeyCode::Esc);
        let store = &mut desk.both.mac.store;
        store.archive_item(board, "S-6").expect("archive");
        desk.get_answers();
        let said = desk.said();
        let store = &mut desk.both.mac.store;
        store.unarchive_item(board, "S-6").expect("restore");
        desk.get_copy();
        said
    };
    let (said, is_error) = close_and_archive(Keymap::default());
    let way_on = "restore it first (Space · A), then w goes on with what you wrote";
    assert!(is_error && said.ends_with(way_on), "{said}");
    let (said, is_error) = in_chinese(|| close_and_archive(other_keys()));
    let way_on = "请先恢复它（x · Z），然后再按 w 从你写的内容继续";
    assert!(is_error && said.ends_with(way_on), "{said}");
}

/// The form starts with what speaks against the work, as on the Main Machine.
#[test]
fn the_form_for_a_rework_has_the_verdict_of_the_reviewer() {
    let mut desk = Desk::new();
    let board = desk.both.demo.id;
    let store = &mut desk.both.mac.store;
    let started = store.start_review(NewReview {
        auto_review: None,
        board_id: board,
        key: "S-6",
        reviewer_agent: "review-demo-s-6",
        agent_kind: "claude",
        instead_of: None,
        reviewer_pane: None,
        reviewer_workspace: None,
        reviewer_tab: None,
        token: "t",
        base_ref: None,
        head_ref: None,
        commit: None,
        settled: &[],
    });
    started.expect("start");
    let (verdict, note) = (ReviewVerdict::Rejected, Some("the tests are missing"));
    let entries = EntryVerdicts::default();
    let rejected = store.finish_review(board, "S-6", verdict, note, "t", false, entries);
    rejected.expect("reject");
    desk.get_copy();
    desk.on("S-6", "w");
    let reason = desk.reason().expect("the form");
    assert!(reason.contains("the tests are missing"), "{reason}");
}

#[test]
fn taps_are_enough_to_decide_about_both_texts() {
    let screen = Rect::new(0, 0, 40, 14);
    let mut desk = Desk::new();
    desk.change_there("S-4", |edit| edit.title = Some("theirs".to_string()));
    desk.edit("S-4", &line("title: ", "title: mine"));
    desk.get_answers();
    let mut now = Instant::now();
    let mut tap = |desk: &mut Desk, key: char| {
        now += Duration::from_secs(1);
        let text = shown_on(&desk.app, screen);
        let target = Target::Key(KeyCode::Char(key), KeyModifiers::NONE);
        let targets = desk.app.view.targets.borrow().clone();
        let at = screen
            .positions()
            .find(|at| targets.at(at.x, at.y) == Some(target));
        let at = at.unwrap_or_else(|| panic!("no {key} on\n{text}"));
        click_on(&mut desk.app, screen, at.into(), now);
        let question = desk.app.view.click_question.as_ref();
        question.map(|it| it.text.to_string())
    };
    let question = tap(&mut desk, 'x');
    assert_eq!(
        question.as_deref(),
        Some("Discard what you wrote about S-4?")
    );
    desk.press(KeyCode::Char('n'));
    let question = tap(&mut desk, 'e').expect("a question");
    assert!(
        question.starts_with("Edit S-4? The editor is "),
        "{question}"
    );
    desk.press(KeyCode::Char('n'));
    assert_eq!(tap(&mut desk, 'y'), None, "it says what it does");
    desk.get_answers();
    assert_eq!(desk.there("S-4").title, "mine");
}

/// What the board calls each value, as the cards and the details do, in both languages.
#[test]
fn a_conflict_shows_values_as_the_cards_and_the_details_do() {
    let mut desk = Desk::with_settings("[machines.mini]\nmay_change = true\nalias = \"M6\"\n");
    desk.change_there("S-4", |edit| edit.machine = Some(Some("mac".to_string())));
    desk.get_copy();
    desk.change_there("S-4", |edit| {
        edit.kind = Some(ItemKind::Bug);
        edit.difficulty = Some(Some(Difficulty::Hard));
        edit.priority = Some(1);
        edit.points = Some(Some(8));
        edit.estimate_minutes = Some(Some(90));
        edit.machine = Some(Some("mini".to_string()));
    });
    let editor = "f() { sed -e 's/^kind:.*$/kind: story/' -e 's/^difficulty:.*$/difficulty: easy/' \
                  -e 's/^priority:.*$/priority: 2/' -e 's/^points:.*$/points: 3/' \
                  -e 's/^estimate_minutes:.*$/estimate_minutes: 30/' \
                  -e 's/^machine:.*$/machine:/' \"$1\" > \"$1.x\" && mv \"$1.x\" \"$1\"; }; f";
    desk.edit("S-4", editor);
    desk.get_answers();
    assert_eq!(desk.app.view.active_modal(), Some(Modal::EditConflict));

    let english = shown(&desk.app);
    for part in [
        "fix",
        "feature",
        "P1",
        "P2",
        "8pt",
        "3pt",
        "▲ hard",
        "▽ easy",
        "90 min",
        "30 min",
        "M6",
        "(nothing)",
    ] {
        assert!(english.contains(part), "{part}:\n{english}");
    }
    let chinese = in_chinese(|| shown(&desk.app)).replace(' ', "");
    for part in [
        "修复",
        "功能",
        "P1",
        "P2",
        "8点",
        "3点",
        "▲困难",
        "▽简单",
        "90分钟",
        "30分钟",
        "M6",
        "（空）",
    ] {
        assert!(chinese.contains(part), "{part}:\n{chinese}");
    }
    for raw in ["bug", "story", "hard", "easy"] {
        assert!(!chinese.contains(raw), "{raw}:\n{chinese}");
    }
}

/// An edit that comes too late because the item was archived says to restore it first, and what
/// the human wrote is there again once it is restored.
#[test]
fn an_edit_of_an_archived_item_says_to_restore_it_first() {
    let mut desk = Desk::new();
    let board = desk.both.demo.id;
    desk.edit("S-4", &line("title: ", "title: mine"));
    desk.both
        .mac
        .store
        .archive_item(board, "S-4")
        .expect("archive");
    desk.get_answers();
    let said = "nothing was changed: S-4 is archived now · restore it first (Space · A), then e \
                goes on with what you wrote";
    assert_eq!(desk.said(), error(said));
    desk.app.reload();
    assert!(desk.kept("S-4").is_some());
    assert_eq!(desk.app.view.active_modal(), None);

    // The copy brings the archived item, and the human restores it, as the message says.
    desk.get_copy();
    desk.on("S-4", " A");
    assert_eq!(desk.sent(), ["restore S-4: sent to mac…"]);
    desk.get_answers();
    desk.get_copy();
    assert!(desk.there("S-4").archived_at.is_none());

    // `e` opens the kept text, and saving it without changes sends it.
    desk.on("S-4", "e");
    desk.in_editor("S-4", AS_IT_IS);
    desk.get_answers();
    assert_eq!(desk.there("S-4").title, "mine");

    // The same in Chinese.
    desk.edit("S-5", &line("title: ", "title: 我的"));
    desk.both
        .mac
        .store
        .archive_item(board, "S-5")
        .expect("archive");
    in_chinese(|| desk.get_answers());
    let said = "没有修改：S-5 现在已归档 · 请先恢复它（Space · A），然后再按 e 从你写的内容继续";
    assert_eq!(desk.said(), error(said));
}

/// The item is archived while the human decides about both texts. Whoever sends their own hears of
/// that, and does not get the same question once more.
#[test]
fn a_conflict_about_an_archived_item_says_to_restore_it_first() {
    let mut desk = Desk::new();
    let board = desk.both.demo.id;
    desk.change_there("S-4", |edit| edit.title = Some("theirs".to_string()));
    desk.edit("S-4", &line("title: ", "title: mine"));
    desk.get_answers();
    assert_eq!(desk.app.view.active_modal(), Some(Modal::EditConflict));
    let store = &mut desk.both.mac.store;
    store.archive_item(board, "S-4").expect("archive");
    desk.type_in("y");
    desk.get_answers();
    assert_eq!(desk.app.view.active_modal(), None);
    let said = "nothing was changed: S-4 is archived now · restore it first (Space · A), then e \
                goes on with what you wrote";
    assert_eq!(desk.said(), error(said));
    desk.app.reload();
    assert!(desk.kept("S-4").is_some());

    // As it says: restore the item, and go on with the text.
    desk.get_copy();
    desk.on("S-4", " A");
    desk.get_answers();
    desk.get_copy();
    desk.on("S-4", "e");
    assert_eq!(desk.app.view.active_modal(), Some(Modal::EditConflict));
    assert!(shown(&desk.app).contains("mine"));
    desk.type_in("y");
    desk.get_answers();
    assert_eq!(desk.there("S-4").title, "mine");
}

/// The same for every other reason, such as a Main Machine that takes no changes any more.
#[test]
fn a_conflict_does_not_hide_why_the_text_was_not_saved() {
    let mut desk = Desk::new();
    desk.change_there("S-4", |edit| edit.title = Some("theirs".to_string()));
    desk.edit("S-4", &line("title: ", "title: mine"));
    desk.get_answers();
    assert_eq!(desk.app.view.active_modal(), Some(Modal::EditConflict));
    desk.config = Config::default();
    desk.type_in("y");
    desk.get_answers();
    assert_eq!(desk.app.view.active_modal(), None);
    let (said, is_error) = desk.said();
    let why = "S-4 was not changed: the settings of mac do not let this computer do that";
    assert!(is_error && said.starts_with(why), "{said}");
    desk.app.reload();
    assert!(desk.kept("S-4").is_some());
}

/// `mark` and `archive` on other keys than usual.
fn other_keys() -> Keymap {
    let keys = [("mark", "x"), ("archive", "Z")];
    let keys = keys.map(|(name, key)| (name.to_string(), key.to_string()));
    Keymap::from_config(&HashMap::from(keys))
}

/// The status line and the details name the keys that restore the item as they are bound now.
#[test]
fn an_archived_item_is_restored_with_the_keys_of_the_human() {
    let mut desk = Desk::new();
    desk.app.view.keymap = other_keys();
    let board = desk.both.demo.id;
    desk.edit("S-4", &line("title: ", "title: mine"));
    let store = &mut desk.both.mac.store;
    store.archive_item(board, "S-4").expect("archive");
    desk.get_answers();
    let said = "nothing was changed: S-4 is archived now · restore it first (x · Z), then e goes \
                on with what you wrote";
    assert_eq!(desk.said(), error(said));
    desk.get_copy();
    desk.app.select_item("S-4");
    desk.app.view.show_details = true;
    let without_blanks = |desk: &Desk| shown(&desk.app).replace([' ', '\n', '│'], "");
    let details = without_blanks(&desk);
    for part in [
        "restoreitfirst(x·Z),thenegoesonfromyourtextin",
        "yes·x+Zrestores",
    ] {
        assert!(details.contains(part), "{part}: {details}");
    }
    let details = in_chinese(|| without_blanks(&desk));
    for part in ["请先恢复它（x·Z），然后再按e从你写的内容继续", "按x+Z恢复"]
    {
        assert!(details.contains(part), "{part}: {details}");
    }
    desk.on("S-4", "e");
    let said = "S-4 is archived; restore it first (x · Z)";
    assert_eq!(desk.said(), error(said));
    in_chinese(|| desk.on("S-4", "e"));
    assert_eq!(desk.said(), error("S-4 已归档；请先恢复它（x · Z）"));

    // They do what the texts say.
    desk.on("S-4", "xZ");
    assert_eq!(desk.sent(), ["restore S-4: sent to mac…"]);
    desk.get_answers();
    desk.get_copy();
    desk.on("S-4", "e");
    desk.in_editor("S-4", AS_IT_IS);
    in_chinese(|| desk.get_answers());
    assert_eq!(desk.there("S-4").title, "mine");

    desk.edit("S-5", &line("title: ", "title: 我的"));
    let store = &mut desk.both.mac.store;
    store.archive_item(board, "S-5").expect("archive");
    in_chinese(|| desk.get_answers());
    let said = "没有修改：S-5 现在已归档 · 请先恢复它（x · Z），然后再按 e 从你写的内容继续";
    assert_eq!(desk.said(), error(said));
}

/// The reason of kept text in the details names the fields as the conflict dialog and the status
/// line do, in the language of the board.
#[test]
fn the_reason_of_kept_text_names_fields_in_the_language_of_the_board() {
    let mut desk = Desk::new();
    desk.change_there("S-4", |edit| edit.title = Some("theirs".to_string()));
    desk.edit("S-4", &line("title: ", "title: mine"));
    desk.type_in("j");
    desk.get_answers();
    desk.app.reload();
    assert_eq!(
        desk.kept("S-4").as_deref(),
        Some("nothing was changed: changed on the board in the meantime: title")
    );

    desk.change_there("S-5", |edit| edit.title = Some("他们的".to_string()));
    desk.edit("S-5", &line("title: ", "title: 我的"));
    desk.type_in("j");
    in_chinese(|| desk.get_answers());
    desk.app.reload();
    assert_eq!(
        desk.kept("S-5").as_deref(),
        Some("没有修改：看板上这期间改过：标题")
    );
    desk.app.select_item("S-5");
    desk.app.view.show_details = true;
    let details = in_chinese(|| shown(&desk.app)).replace(' ', "");
    assert!(details.contains("看板上这期间改过：标题"), "{details}");
}

impl Desk {
    /// A click on the hint for `e`, and the answer that opens the form on this board.
    fn open_edit_form(&mut self, key: &str) {
        self.on(key, "");
        self.app.click_key(KeyCode::Char('e'), KeyModifiers::NONE);
        self.in_form_on_board();
    }

    fn in_form_on_board(&mut self) {
        let question = self.app.view.click_question.as_ref().expect("a question");
        assert!(question.has_form);
        self.type_in("b");
        assert_eq!(self.app.view.active_modal(), Some(Modal::NewItem));
        assert_eq!(self.app.take_edit_request(), None);
    }

    /// Write this title into the form, and save it.
    fn save_title(&mut self, title: &str) {
        let form = self.app.view.new_item.as_mut().expect("the form");
        form.title = title.to_string();
        form.field = NewItemField::Create;
        self.press(KeyCode::Enter);
    }
}

#[test]
fn an_item_can_be_edited_in_the_form_on_the_board_of_another_machine() {
    let mut desk = Desk::new();
    desk.open_edit_form("S-4");
    desk.app.view.new_item.as_mut().expect("the form").field = NewItemField::Create;
    desk.press(KeyCode::Enter);
    assert_eq!(desk.said(), info("S-4 is as it was, so nothing was sent"));
    desk.assert_nothing_is_sent();

    let now = &mut Instant::now();
    desk.change_there("S-4", |edit| edit.priority = Some(1));
    desk.open_edit_form("S-4");
    desk.write(DESCRIPTION, "what\n和原因", now);
    desk.tap(DONE, 0, now);
    desk.save_title("a better name");
    assert_eq!(desk.app.view.active_modal(), None);
    assert_eq!(desk.sent(), ["edit S-4: sent to mac…"]);
    desk.get_answers();
    assert_eq!(desk.said(), info("S-4 updated"));
    let item = desk.there("S-4");
    assert_eq!((item.title.as_str(), item.priority), ("a better name", 1));
    assert_eq!(item.description.as_deref(), Some("what\n和原因"));
    let messages = desk.both.hub.messages().into_iter();
    let asked = messages.rev().find(|message| message.kind == "change");
    let asked = asked.expect("the request").contents();
    let edit = asked["args"]["fields"].as_object().expect("the edit");
    assert_eq!(edit.keys().collect::<Vec<_>>(), ["description", "title"]);
    desk.get_copy();
    assert_eq!(desk.kept("S-4"), None);
}

#[test]
fn an_edit_in_the_form_shows_both_texts_if_others_have_changed_the_same() {
    let mut desk = Desk::new();
    desk.change_there("S-4", |edit| edit.title = Some("theirs".to_string()));
    desk.open_edit_form("S-4");
    desk.save_title("mine");
    desk.get_answers();
    assert_eq!(desk.app.view.active_modal(), Some(Modal::EditConflict));
    assert!(shown(&desk.app).contains("theirs"));
    assert_eq!(desk.there("S-4").title, "theirs");

    // To go on with it is possible on the board as well.
    desk.app.click_key(KeyCode::Char('e'), KeyModifiers::NONE);
    desk.in_form_on_board();
    assert_eq!(desk.title_in_form(), Some("mine"));
    let said = desk.in_form(Modal::NewItem);
    assert!(said.contains("since you started: title. Saving"), "{said}");
    desk.save_title("both of us");
    desk.get_answers();
    assert_eq!(desk.there("S-4").title, "both of us");

    // Or it goes out as it is.
    desk.get_copy();
    desk.change_there("S-4", |edit| edit.title = Some("theirs again".to_string()));
    desk.open_edit_form("S-4");
    desk.save_title("mine after all");
    desk.get_answers();
    desk.type_in("y");
    desk.get_answers();
    assert_eq!(desk.there("S-4").title, "mine after all");
    desk.get_copy();
    assert_eq!(desk.kept("S-4"), None);
}

#[test]
fn an_edit_that_cannot_be_sent_stays_in_the_form() {
    let mut desk = Desk::new();
    desk.open_edit_form("S-4");
    desk.both
        .hub
        .last_seen("mac", SignedDuration::from_hours(3));
    desk.both.mini.check_in().expect("check in");
    desk.save_title("mine");
    let offline = "S-4 was not changed: mac has been offline for 3h";
    assert_eq!(desk.in_form(Modal::NewItem), offline);
    assert_eq!(desk.title_in_form(), Some("mine"));
    desk.app.reload();
    assert_eq!(desk.kept("S-4").as_deref(), Some(offline));
    desk.assert_nothing_is_sent();

    desk.both.hub.last_seen("mac", SignedDuration::from_secs(1));
    desk.both.mini.check_in().expect("check in");
    desk.press(KeyCode::Enter);
    desk.get_answers();
    assert_eq!(desk.there("S-4").title, "mine");
}

/// The two ways to edit an item.
#[derive(Debug, Clone, Copy)]
enum EditedIn {
    Editor,
    Form,
}

impl Desk {
    /// Give S-4 this title, from `e` until `mac` has answered. No copy comes meanwhile.
    fn change_title(&mut self, way: EditedIn, title: &str) {
        match way {
            EditedIn::Editor => self.edit("S-4", &line("title: ", &format!("title: {title}"))),
            EditedIn::Form => {
                self.open_edit_form("S-4");
                self.save_title(title);
                self.app.reload();
            }
        }
        assert_eq!(self.sent(), ["edit S-4: sent to mac…"], "{title}");
        self.get_answers();
        self.app.reload();
    }

    /// The title with which the human begins to edit S-4.
    fn title_to_edit(&self) -> String {
        self.app.item_there("S-4").expect("the item").0.title
    }

    fn title_in_copy(&self) -> &str {
        let mut items = self.app.view.items.iter();
        &items.find(|item| item.key == "S-4").expect("here").title
    }

    fn assert_saved(&self, title: &str) {
        assert_eq!(self.app.view.active_modal(), None, "{title}");
        assert_eq!(self.said(), info("S-4 updated"), "{title}");
        assert_eq!(self.there("S-4").title, title);
        assert_eq!(self.kept("S-4"), None, "{title}");
    }
}

/// The answer comes before the copy that has the edit. What was saved from here is not what others
/// have changed.
fn edit_again_before_the_next_copy(way: EditedIn) {
    let mut desk = Desk::new();
    let before = desk.title_in_copy().to_string();
    for title in ["one", "two", &before] {
        desk.change_title(way, title);
        desk.assert_saved(title);
        assert_eq!(desk.title_in_copy(), before, "no copy has come");
    }
}

#[test]
fn what_was_just_saved_can_be_edited_again_in_the_editor() {
    edit_again_before_the_next_copy(EditedIn::Editor);
}

#[test]
fn what_was_just_saved_can_be_edited_again_in_the_form() {
    edit_again_before_the_next_copy(EditedIn::Form);
}

/// What others have changed after that is still for the human to decide about.
fn others_change_what_was_just_saved(way: EditedIn) {
    let mut desk = Desk::new();
    desk.change_title(way, "one");
    desk.change_there("S-4", |edit| edit.title = Some("theirs".to_string()));
    desk.change_title(way, "two");
    assert_eq!(desk.app.view.active_modal(), Some(Modal::EditConflict));
    let text = shown(&desk.app);
    assert!(text.contains("theirs") && text.contains("two"), "{text}");
    assert_eq!(desk.there("S-4").title, "theirs");
    // The human has seen that, so it is as good as in the copy.
    assert_eq!(desk.title_to_edit(), "theirs");

    desk.type_in("y");
    desk.get_answers();
    desk.app.reload();
    desk.assert_saved("two");
    desk.change_title(way, "three");
    desk.assert_saved("three");
    assert_eq!(desk.requests(), 4);
}

#[test]
fn what_others_change_after_an_edit_in_the_editor_still_shows_both_texts() {
    others_change_what_was_just_saved(EditedIn::Editor);
}

#[test]
fn what_others_change_after_an_edit_in_the_form_still_shows_both_texts() {
    others_change_what_was_just_saved(EditedIn::Form);
}

/// Also if that is the same as before the edit, which the title alone does not tell.
#[test]
fn a_copy_counts_as_soon_as_it_has_the_edit() {
    let mut desk = Desk::new();
    let before = desk.title_in_copy().to_string();
    desk.change_title(EditedIn::Editor, "mine");
    assert_eq!(desk.title_to_edit(), "mine");
    desk.change_there("S-4", |edit| edit.title = Some(before.clone()));
    desk.get_copy();
    assert_eq!(desk.title_to_edit(), before);
    desk.change_title(EditedIn::Editor, "mine again");
    desk.assert_saved("mine again");
}

/// The copy has the same as before then, which the title alone does not tell either.
#[test]
fn a_conflict_is_over_once_others_have_taken_theirs_back() {
    let mut desk = Desk::new();
    let before = desk.title_in_copy().to_string();
    desk.change_there("S-4", |edit| edit.title = Some("theirs".to_string()));
    desk.change_title(EditedIn::Editor, "mine");
    assert_eq!(desk.app.view.active_modal(), Some(Modal::EditConflict));
    desk.change_there("S-4", |edit| edit.title = Some(before.clone()));
    desk.get_copy();
    assert_eq!(desk.app.view.active_modal(), None);
    assert_eq!(desk.title_to_edit(), before);

    // What the human wrote is still there.
    desk.on("S-4", "e");
    desk.in_editor("S-4", AS_IT_IS);
    desk.get_answers();
    desk.app.reload();
    desk.assert_saved("mine");
}

#[test]
fn an_answer_after_the_copy_does_not_hide_what_the_next_copy_says() {
    let mut desk = Desk::new();
    desk.edit("S-4", &line("title: ", "title: mine"));
    desk.get_copy();
    assert_eq!(desk.title_in_copy(), "mine");
    desk.get_answers();
    desk.change_there("S-4", |edit| edit.title = Some("theirs".to_string()));
    desk.get_copy();
    assert_eq!(desk.title_to_edit(), "theirs");
}

/// That copy is from before the edit, and nobody else has given the item to another Machine.
#[test]
fn a_copy_with_only_a_new_order_leaves_an_edit_of_the_machine_alone() {
    let mut desk = Desk::new();
    desk.change_there("S-2", |edit| edit.machine = Some(Some("mac".to_string())));
    desk.get_copy();
    desk.on("S-2", "[");
    desk.get_answers();
    desk.both.make_copy_with(&desk.config);

    desk.edit("S-2", &line("machine:", "machine: mini"));
    desk.both.mini.check_in().expect("check in");
    desk.app.reload();
    let on_screen = |key: &str| {
        let item = desk.app.view.items.iter().find(|item| item.key == key);
        item.expect("here").clone()
    };
    assert!(on_screen("S-2").rank < on_screen("S-1").rank);
    assert_eq!(on_screen("S-2").machine.as_deref(), Some("mac"));

    desk.get_answers();
    desk.app.reload();
    assert_eq!(desk.there("S-2").machine.as_deref(), Some("mini"));
    let (to_edit, _) = desk.app.item_there("S-2").expect("the item");
    assert_eq!(to_edit.machine.as_deref(), Some("mini"));
    desk.edit("S-2", &line("machine:", "machine:"));
    desk.get_answers();
    assert_eq!(desk.app.view.active_modal(), None);
    assert_eq!(desk.said(), info("S-2 updated"));
    assert_eq!(desk.there("S-2").machine, None);
}

/// Of what is in the copy, nothing says that the Main Machine has it.
#[test]
fn a_text_that_is_as_in_the_old_copy_is_kept_until_it_is_saved() {
    let mut desk = Desk::new();
    let before = desk.title_in_copy().to_string();
    desk.change_title(EditedIn::Editor, "mine");
    desk.both
        .hub
        .last_seen("mac", SignedDuration::from_hours(3));
    desk.both.mini.check_in().expect("check in");
    desk.edit("S-4", &line("title: ", &format!("title: {before}")));
    let offline = "S-4 was not changed: mac has been offline for 3h";
    assert_eq!(desk.kept("S-4").as_deref(), Some(offline));

    desk.both.hub.last_seen("mac", SignedDuration::from_secs(1));
    desk.both.mini.check_in().expect("check in");
    desk.edit("S-4", AS_IT_IS);
    desk.get_answers();
    desk.app.reload();
    desk.assert_saved(&before);
}

/// The database of a copy, and when it was made.
type Then = (Vec<u8>, Timestamp);

impl Desk {
    fn change_title_there(&mut self, title: &str) {
        self.change_there("S-4", |edit| edit.title = Some(title.to_string()));
    }

    fn take_copy(&self) -> Then {
        (self.both.database(), Timestamp::now())
    }

    /// A copy from `then` arrives only now.
    fn get_late_copy(&mut self, (database, then): &Then) {
        let key = self.both.mac.key();
        let facts = facts(*then, SCHEMA_VERSION);
        self.both.hand_over(database, facts, &key);
        self.both.mini.check_in().expect("check in");
        self.app.reload();
    }

    /// [`Self::get_answers`] from a Main Machine whose version does not number them.
    fn get_answers_as_before(&mut self) {
        let begun = Instant::now();
        while !self.app.starting.is_empty() {
            self.both.exchange_as_before(&self.config);
            self.app.poll_start_results();
            assert!(begun.elapsed() < Duration::from_secs(20), "no answer");
            std::thread::sleep(Duration::from_millis(5));
        }
        self.app.reload();
    }

    /// Write this title for S-4 while `mac` is Offline, so that it is not sent.
    fn write_in_vain(&mut self, title: &str) {
        let away = |desk: &mut Self, lasted| {
            desk.both.hub.last_seen("mac", lasted);
            desk.both.mini.check_in().expect("check in");
        };
        away(self, SignedDuration::from_hours(3));
        self.edit("S-4", &line("title: ", &format!("title: {title}")));
        assert_eq!(self.kept("S-4").as_deref(), Some(OFFLINE));
        away(self, SignedDuration::from_secs(1));
    }
}

const OFFLINE: &str = "S-4 was not changed: mac has been offline for 3h";

/// That copy is from before the last edit, and the main machine does not have the text any more.
fn keeps_what_an_older_copy_has_too(get_answers: fn(&mut Desk)) {
    let mut desk = Desk::new();
    let before = desk.title_in_copy().to_string();
    desk.change_title_there("theirs");
    desk.change_title_there(&before);
    let late = desk.take_copy();
    desk.edit("S-4", &line("title: ", "title: mine"));
    get_answers(&mut desk);
    assert_eq!(desk.there("S-4").title, "mine");
    desk.write_in_vain(&before);

    desk.get_late_copy(&late);
    assert_eq!(desk.title_in_copy(), before);
    assert_eq!(desk.kept("S-4").as_deref(), Some(OFFLINE));
    desk.get_copy();
    assert_eq!(desk.title_in_copy(), "mine");
    assert_eq!(desk.kept("S-4").as_deref(), Some(OFFLINE));
    desk.edit("S-4", AS_IT_IS);
    get_answers(&mut desk);
    desk.app.reload();
    desk.assert_saved(&before);
}

#[test]
fn a_text_that_was_not_sent_is_kept_if_an_older_copy_has_the_same() {
    keeps_what_an_older_copy_has_too(Desk::get_answers);
}

#[test]
fn such_a_text_is_also_kept_if_the_main_machine_has_an_older_version() {
    keeps_what_an_older_copy_has_too(Desk::get_answers_as_before);
}

/// Each time, the history says that the Machine was chosen, but the item only gets it with its
/// start. Such a copy is from before the edit, and comes before the answer.
#[test]
fn a_machine_that_the_start_queue_has_chosen_in_vain_does_not_hide_an_edit() {
    let mut desk = Desk::new();
    let (board, keys) = (desk.both.demo.id, ["S-3".to_string()]);
    let here = MachineRule {
        name: "mac".to_string(),
        rank: 1,
        limit: None,
        max_difficulty: None,
    };
    let rules = MachineRules {
        machines: vec![here],
        ..MachineRules::default()
    };
    let claude = NewQueuedStart {
        agent: "claude",
        agent_args: None,
        limit: None,
    };
    for _ in 0..2 {
        let store = &mut desk.both.mac.store;
        let queued = store.queue_starts_at(board, &keys, StartAt::Chosen, &rules, claude);
        let turn = queued.expect("queue")[0].1.id;
        assert!(store.fail_queued_start(turn, "no Herdr").expect("fail"));
    }
    let item = desk.there("S-3");
    let history = desk.both.mac.store.events_for_item(item.id);
    let history = history.expect("history").into_iter();
    let chosen = history.filter(|event| event.is(EventKind::MachineChanged));
    assert_eq!((item.machine, chosen.count()), (None, 2));
    let late = desk.take_copy();

    // The text has no line for a Machine if there is none.
    desk.edit("S-3", &line("title: ", "title: work 3\\\nmachine: mini"));
    assert_eq!(desk.sent(), ["edit S-3: sent to mac…"]);
    desk.get_late_copy(&late);
    desk.get_answers();
    assert_eq!(desk.said(), info("S-3 updated"));
    desk.app.reload();
    let (to_edit, _) = desk.app.item_there("S-3").expect("the item");
    assert_eq!(to_edit.machine.as_deref(), Some("mini"));
    desk.edit("S-3", &line("machine:", "machine: mac"));
    desk.get_answers();
    assert_eq!(desk.app.view.active_modal(), None);
    assert_eq!(desk.said(), info("S-3 updated"));
    assert_eq!(desk.there("S-3").machine.as_deref(), Some("mac"));
}

impl Desk {
    /// Go to the board with this name in the list of all boards.
    fn go_to(&mut self, label: &str) {
        self.press(KeyCode::Char('o'));
        let boards = self.app.view.boards.iter();
        let mut named = boards.filter(|board| board.label == label);
        let selected = named.next().expect("the board").id();
        self.app.view.board_list = Some(BoardList { selected });
        self.press(KeyCode::Enter);
        assert_eq!(self.app.view.board_name, label);
    }
}

/// The board stays as it was left, also if the answer comes while another one is on the screen.
#[test]
fn what_was_just_saved_can_be_edited_again_after_another_board() {
    let mut desk = Desk::new();
    let store = &mut desk.both.mini.store;
    let other = store.get_or_create_board("other", "other", None);
    other.expect("another board");
    let (before, here) = (
        desk.title_in_copy().to_string(),
        desk.app.view.board_name.clone(),
    );
    desk.change_title(EditedIn::Editor, "one");
    desk.go_to("other");
    desk.go_to(&here);
    assert_eq!(desk.title_to_edit(), "one");

    desk.edit("S-4", &line("title: ", "title: two"));
    desk.go_to("other");
    let begun = Instant::now();
    while !desk.app.poll_left_boards() {
        desk.both.exchange_with(&desk.config);
        assert!(begun.elapsed() < Duration::from_secs(20), "no answer");
        std::thread::sleep(Duration::from_millis(5));
    }
    desk.go_to(&here);
    assert_eq!(desk.title_in_copy(), before, "no copy has come");
    assert_eq!(desk.title_to_edit(), "two");
    desk.change_title(EditedIn::Editor, "three");
    desk.assert_saved("three");
}

const COPY_TO_COME: &str =
    "S-4 has changed on mac since this copy; edit it once the next one is here";

impl Desk {
    /// Close the board, and open it again.
    fn open_again(&mut self) {
        self.app = open_here(&self.both, Config::default());
        assert!(self.app.asked_changes.answers.is_empty());
    }

    /// Neither `e` nor a click on it opens anything.
    fn assert_waits_for_copy(&mut self) {
        self.on("S-4", "e");
        assert_eq!(self.app.take_edit_request(), None);
        assert_eq!(self.said(), error(COPY_TO_COME));
        self.app.click_key(KeyCode::Char('e'), KeyModifiers::NONE);
        assert_eq!(self.app.view.click_question, None);
        assert_eq!(self.app.view.active_modal(), None);
    }
}

/// The answer is still known then, but not what it was about.
#[test]
fn a_board_that_is_opened_again_waits_for_the_copy_with_the_last_edit() {
    let mut desk = Desk::new();
    desk.change_title(EditedIn::Editor, "one");
    // The answer to this one comes while nobody looks at the board.
    desk.edit("S-5", &line("title: ", "title: other"));
    desk.open_again();
    desk.both.exchange_with(&desk.config);
    desk.assert_waits_for_copy();
    in_chinese(|| desk.on("S-5", "e"));
    let said = "S-5 在 mac 上改过，这份副本里还没有；等下一份副本到了再编辑";
    assert_eq!(desk.said(), error(said));
    // Nothing else has to wait, and what this window has asked for itself is known.
    desk.edit("S-3", &line("title: ", "title: this one"));
    desk.get_answers();
    assert_eq!(desk.said(), info("S-3 updated"));
    desk.edit("S-3", AS_IT_IS);
    assert_eq!(desk.said(), info("S-3 is as it was, so nothing was sent"));

    desk.get_copy();
    assert_eq!(desk.kept("S-5"), None);
    desk.change_title(EditedIn::Editor, "two");
    desk.assert_saved("two");
}

/// What the old copy has says nothing about a text that was not sent.
#[test]
fn a_board_that_is_opened_again_keeps_what_was_not_sent() {
    for get_answers in [Desk::get_answers, Desk::get_answers_as_before] {
        let mut desk = Desk::new();
        let before = desk.title_in_copy().to_string();
        desk.edit("S-4", &line("title: ", "title: mine"));
        get_answers(&mut desk);
        desk.write_in_vain(&before);
        desk.open_again();
        assert_eq!(desk.kept("S-4").as_deref(), Some(OFFLINE));
        desk.get_copy();
        assert_eq!(desk.title_in_copy(), "mine");
        assert_eq!(desk.kept("S-4").as_deref(), Some(OFFLINE));
        desk.edit("S-4", AS_IT_IS);
        get_answers(&mut desk);
        desk.app.reload();
        desk.assert_saved(&before);
    }
}

/// At worst the human sees what they have saved themselves as the text of somebody else, and is
/// asked once more.
#[test]
fn a_main_machine_with_an_older_version_loses_nothing_that_was_written() {
    let mut desk = Desk::new();
    for title in ["one", "two"] {
        desk.edit("S-4", &line("title: ", &format!("title: {title}")));
        desk.get_answers_as_before();
        desk.assert_saved(title);
        assert_eq!(desk.title_to_edit(), title, "no copy has come");
    }
    desk.change_title_there("theirs");
    desk.get_copy();
    assert_eq!(desk.title_to_edit(), "theirs");

    // The answer comes after a copy that is even newer.
    desk.both.hub.hold_back("changed");
    desk.edit("S-4", &line("title: ", "title: three"));
    desk.both.exchange_with(&desk.config);
    desk.change_title_there("theirs again");
    desk.get_copy();
    desk.get_answers_as_before();
    assert_eq!(desk.title_in_copy(), "theirs again");
    desk.edit("S-4", &line("title: ", "title: four"));
    desk.get_answers_as_before();
    assert_eq!(desk.app.view.active_modal(), Some(Modal::EditConflict));
    let text = shown(&desk.app);
    assert!(
        text.contains("theirs again") && text.contains("four"),
        "{text}"
    );
    desk.type_in("y");
    desk.get_answers_as_before();
    desk.assert_saved("four");
}

/// The form is the same one, but the answer is about another item.
#[test]
fn an_answer_about_a_new_item_leaves_the_form_of_an_edit_alone() {
    let mut desk = Desk::new();
    desk.fill_new_item("a login");
    desk.press(KeyCode::Enter);
    desk.press(KeyCode::Esc);
    desk.open_edit_form("S-4");
    desk.app.view.new_item.as_mut().expect("the form").title = "mine".to_string();
    assert!(desk.app.view.form_waits(Modal::NewItem).is_none());
    desk.get_answers();
    assert_eq!(desk.titles_there("a login"), 1);
    assert_eq!(desk.title_in_form(), Some("mine"));
    desk.save_title("mine");
    desk.get_answers();
    assert_eq!(desk.there("S-4").title, "mine");
}

/// Where the Main Machine takes no changes, the click says the same as the key.
#[test]
fn there_is_no_form_where_the_board_cannot_be_changed() {
    let mut desk = Desk::with_settings("");
    desk.on("S-4", "e");
    let (said, is_error) = desk.said();
    assert!(is_error && said.contains("read-only here"), "{said}");
    desk.app.click_key(KeyCode::Char('e'), KeyModifiers::NONE);
    assert_eq!(desk.app.view.click_question, None);
    assert_eq!(desk.said(), (said, true));
}
