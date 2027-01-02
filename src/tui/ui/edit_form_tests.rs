//! Editing an item in the form on the board: with taps, letters, Enter and Backspace alone, and
//! what becomes of the text if it is not saved.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::layout::Rect;

use super::forms::tests::{
    at, choose, double_tap, place, screen, screen_text, scroll_to, show, tap, type_text,
};
use super::i18n::{Locale, TEST_LOCALE};
use crate::domain::{Item, ItemEdit};
use crate::service::unsaved_items;
use crate::tui::app::test_support::{app_in_review, for_the_editor, hints_on, sample_new_item};
use crate::tui::app::{App, Modal, NewItemField};

/// The words on the screen that a finger looks for.
struct Words {
    locale: Locale,
    on_board: &'static str,
    form: &'static str,
    title: &'static str,
    priority: &'static str,
    description: &'static str,
    done: &'static str,
    save: &'static str,
}

const WORDS: [Words; 2] = [
    Words {
        locale: Locale::En,
        on_board: "[ Edit on the board ]",
        form: "Edit S-1",
        title: "Title",
        priority: "Priority",
        description: "Description",
        done: "[ Done ]",
        save: "[ Save ]",
    },
    Words {
        locale: Locale::Zh,
        on_board: "[ 在看板里编辑 ]",
        form: "编辑 S-1",
        title: "标题",
        priority: "优先级",
        description: "描述",
        done: "[ 完成 ]",
        save: "[ 保存 ]",
    },
];

/// The narrowest windows that the board is used in, and a usual one.
const SIZES: [(u16, u16); 3] = [(34, 12), (40, 12), (120, 40)];

fn press(app: &mut App, code: KeyCode) {
    app.handle_key(code, KeyModifiers::NONE);
}

/// A board with S-1, which has a name of its own, because all tests keep their texts in the same
/// place.
fn board(name: &str) -> App {
    let mut app = app_in_review(&format!("s409-{name}-{}", std::process::id()));
    change(&mut app, |edit| {
        edit.description = Some(Some("as it was".to_string()));
        edit.labels = Some(vec!["web".to_string()]);
        edit.due_on = Some(Some("2027-02-01".to_string()));
    });
    app.reload();
    app
}

/// Somebody else changes S-1 on the board.
fn change(app: &mut App, change: impl FnOnce(&mut ItemEdit)) {
    let mut edit = ItemEdit::default();
    change(&mut edit);
    let changed = app.store.update_item(app.board.id, "S-1", &edit, None);
    changed.expect("change");
}

fn item(app: &App) -> Item {
    let item = app.store.get_item(app.board.id, "S-1");
    item.expect("read").expect("the item")
}

/// How many texts about the items of this board are not saved.
fn unsaved(app: &App) -> usize {
    unsaved_items(&crate::config::unsaved_dir(), &app.board, &[item(app)]).len()
}

/// Tap on the hint for `e` in the last line, in which language it may be.
fn tap_hint(app: &mut App, area: Rect, now: &mut Instant) {
    let hints = hints_on(app, area);
    let edit = hints.iter().find(|hint| hint.keys == "e");
    let edit = edit.unwrap_or_else(|| panic!("no hint at {area}: {hints:?}"));
    tap(app, area, (edit.middle(), area.height - 1), now);
    assert!(app.view.click_question.is_some(), "{area}");
}

/// Tap on the hint for `e` in the details of S-1.
fn tap_edit(app: &mut App) {
    press(app, KeyCode::Enter);
    tap_hint(app, screen(120, 40), &mut Instant::now());
}

pub(super) fn open_form(app: &mut App) {
    tap_edit(app);
    press(app, KeyCode::Char('b'));
    assert_eq!(app.view.active_modal(), Some(Modal::NewItem));
}

fn set_title(app: &mut App, title: &str) {
    app.view.new_item.as_mut().expect("the form").title = title.to_string();
}

fn save(app: &mut App) {
    app.view.new_item.as_mut().expect("the form").field = NewItemField::Create;
    press(app, KeyCode::Enter);
}

fn title_in_form(app: &App) -> Option<&str> {
    Some(&app.view.new_item.as_ref()?.title)
}

fn shown(app: &App) -> String {
    screen_text(&show(app, 120, 40))
}

#[test]
fn an_item_can_be_edited_with_taps_alone_in_small_windows() {
    for words in WORDS {
        TEST_LOCALE.set(Some(words.locale));
        for (width, height) in SIZES {
            let case = format!("{width}x{height}, {}", words.save);
            let mut app = board("taps");
            let (area, now) = (screen(width, height), &mut Instant::now());
            // The first two taps expand the column, and the next two open the details, where the
            // hint is for every item and in every window.
            for _ in 0..2 {
                let cells = show(&app, width, height);
                double_tap(&mut app, area, at(&cells, "S-1"), now);
            }
            assert_eq!(app.view.active_modal(), Some(Modal::ItemDetail), "{case}");
            tap_hint(&mut app, area, now);
            let cells = show(&app, width, height);
            tap(&mut app, area, at(&cells, words.on_board), now);
            assert_eq!(for_the_editor(&app), None, "{case}");
            let cells = show(&app, width, height);
            assert!(place(&cells, words.form).is_some(), "{case}");

            tap(&mut app, area, at(&cells, words.title), now);
            for _ in 0..2 {
                press(&mut app, KeyCode::Backspace);
            }
            type_text(&mut app, "rd 词");
            scroll_to(&mut app, width, height, words.priority, now);
            choose(&mut app, width, height, words.priority, 0, now);

            scroll_to(&mut app, width, height, words.description, now);
            let cells = show(&app, width, height);
            tap(&mut app, area, at(&cells, words.description), now);
            press(&mut app, KeyCode::Enter);
            type_text(&mut app, "第二行");
            // A word is missing in the first one.
            let cells = show(&app, width, height);
            tap(&mut app, area, at(&cells, "was"), now);
            type_text(&mut app, "once ");
            let cells = show(&app, width, height);
            tap(&mut app, area, at(&cells, words.done), now);

            let cells = show(&app, width, height);
            double_tap(&mut app, area, at(&cells, words.save), now);
            assert_eq!(app.view.active_modal(), None, "{case}");
            let item = item(&app);
            assert_eq!(item.title, "word 词", "{case}");
            assert_eq!(item.priority, 1, "{case}");
            let description = item.description.as_deref();
            assert_eq!(description, Some("as it once was\n第二行"), "{case}");
            // And nothing else.
            assert_eq!(item.points, Some(3), "{case}");
            assert_eq!(item.labels, ["web"], "{case}");
            assert_eq!(item.due_on.as_deref(), Some("2027-02-01"), "{case}");
            assert_eq!(unsaved(&app), 0, "{case}");
        }
    }
    TEST_LOCALE.set(None);
}

/// The hint is in the last line of the board as well, for an item that nobody has begun.
#[test]
fn the_hint_of_the_board_leads_to_the_form_as_well() {
    for words in WORDS {
        TEST_LOCALE.set(Some(words.locale));
        for (width, height) in [(40, 12), (120, 40)] {
            let mut app = board("hint");
            let created = app
                .store
                .create_item(app.board.id, &sample_new_item("new"), None);
            created.expect("item");
            app.reload();
            let (area, now) = (screen(width, height), &mut Instant::now());
            while place(&show(&app, width, height), "S-2").is_none() {
                press(&mut app, KeyCode::Char('h'));
            }
            let cells = show(&app, width, height);
            tap(&mut app, area, at(&cells, "S-2"), now);
            tap_hint(&mut app, area, now);
            let cells = show(&app, width, height);
            tap(&mut app, area, at(&cells, words.on_board), now);
            let form = app.view.new_item.as_ref().expect("the form");
            assert_eq!(form.title, "new", "{area}");
        }
    }
    TEST_LOCALE.set(None);
}

/// The key does the same in the details as on the board, and where the board has no hint for it,
/// they have none either.
#[test]
fn the_details_of_an_item_lead_to_its_edit() {
    let mut app = board("details");
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('e'));
    assert_eq!(app.view.active_modal(), None);
    assert_eq!(app.take_edit_request().as_deref(), Some("S-1"));

    let area = screen(120, 40);
    let has_hint = |app: &App| hints_on(app, area).iter().any(|hint| hint.keys == "e");
    press(&mut app, KeyCode::Enter);
    assert!(has_hint(&app));
    let detail = app.view.item_detail.as_mut().expect("the details");
    detail.item.archived_at = Some("2027-01-02T00:00:00Z".to_string());
    assert!(!has_hint(&app));

    // Somebody has archived it while the details were open: the key tells.
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Enter);
    let archived = app.store.archive_item(app.board.id, "S-1");
    archived.expect("archive");
    app.reload();
    press(&mut app, KeyCode::Char('e'));
    assert_eq!(app.take_edit_request(), None);
    assert_eq!(app.view.status.to_string(), "S-1 is no longer available");
}

/// Every key that goes on is a button as well, and there is no field for the sprint.
#[test]
fn the_form_has_the_fields_of_the_item_and_its_own_button() {
    TEST_LOCALE.set(Some(Locale::En));
    let mut app = board("fields");
    open_form(&mut app);
    let text = shown(&app);
    for part in ["Edit S-1", "work", "as it was", "web", "[ Save ]"] {
        assert!(text.contains(part), "{part}:\n{text}");
    }
    for part in ["New item", "[ Create item ]", "auto ▾"] {
        assert!(!text.contains(part), "{part}:\n{text}");
    }
    let mut fields = Vec::new();
    for _ in 0..9 {
        fields.push(app.view.new_item.as_ref().expect("the form").field);
        press(&mut app, KeyCode::Tab);
    }
    assert!(!fields.contains(&NewItemField::Sprint), "{fields:?}");
    assert_eq!(fields.last(), Some(&NewItemField::Create));
    assert_eq!(
        app.view.new_item.as_ref().expect("the form").field,
        NewItemField::Title
    );
    for field in fields.iter().rev() {
        press(&mut app, KeyCode::BackTab);
        let now = app.view.new_item.as_ref().expect("the form").field;
        assert_eq!(now, *field);
    }

    // What cannot be right is said before anything is saved.
    set_title(&mut app, " ");
    save(&mut app);
    assert!(shown(&app).contains("edit: title is required"));
    set_title(&mut app, "work");
    app.view.new_item.as_mut().expect("the form").points = "101".to_string();
    save(&mut app);
    assert!(shown(&app).contains("edit: points must be 0..=100"));
    app.view.new_item.as_mut().expect("the form").points = "3".to_string();
    save(&mut app);
    assert_eq!(app.view.status.to_string(), "S-1 is as it was");
    TEST_LOCALE.set(None);
}

#[test]
fn a_field_that_others_have_changed_too_is_not_replaced_unseen() {
    for (locale, now) in [
        (Locale::En, "On the board now: title = “theirs”."),
        (Locale::Zh, "看板上现在是：标题 = “theirs”。"),
    ] {
        TEST_LOCALE.set(Some(locale));
        let mut app = board("conflict");
        open_form(&mut app);
        set_title(&mut app, "mine");
        change(&mut app, |edit| {
            edit.title = Some("theirs".to_string());
            edit.priority = Some(1);
        });
        save(&mut app);
        assert_eq!(title_in_form(&app), Some("mine"));
        let said = app.view.form_problem_text(Modal::NewItem).expect("why");
        assert!(said.to_string().contains(now), "{said}");
        // In a small window as well, where the button stays in sight.
        for (width, height) in SIZES {
            let text = screen_text(&show(&app, width, height));
            let save = if locale == Locale::En {
                "[ Save ]"
            } else {
                "[ 保存 ]"
            };
            assert!(text.contains(save), "{text}");
        }
        assert_eq!(item(&app).title, "theirs");
        assert_eq!(unsaved(&app), 1, "a crash does not lose it");

        save(&mut app);
        let item = item(&app);
        assert_eq!((item.title.as_str(), item.priority), ("mine", 1));
        assert_eq!((app.view.active_modal(), unsaved(&app)), (None, 0));
    }
    TEST_LOCALE.set(None);
}

#[test]
fn what_was_written_in_the_form_is_kept_until_it_is_saved_or_discarded() {
    TEST_LOCALE.set(Some(Locale::En));
    let mut app = board("kept");
    open_form(&mut app);
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.view.status.to_string(), "edit cancelled");
    assert_eq!(unsaved(&app), 0);

    // The board ends while the form is open.
    open_form(&mut app);
    set_title(&mut app, "mine");
    app.save_drafts();
    app.view.new_item = None;
    change(&mut app, |edit| edit.priority = Some(1));
    open_form(&mut app);
    assert_eq!(title_in_form(&app), Some("mine"));
    let text = shown(&app);
    assert!(text.contains("this is what you wrote about S-1 before"));
    assert!(text.contains("since you started: priority. Saving replaces"));

    // Who only looks at it does not lose it, and `e` goes on with it.
    press(&mut app, KeyCode::Esc);
    let said = "S-1: what you wrote is kept; e goes on with it";
    assert_eq!(app.view.status.to_string(), said);
    assert_eq!(unsaved(&app), 1);

    open_form(&mut app);
    set_title(&mut app, "mine!");
    press(&mut app, KeyCode::Esc);
    assert!(app.view.asks_to_discard, "it asks first");
    assert_eq!(title_in_form(&app), Some("mine!"));
    press(&mut app, KeyCode::Esc);
    let said = "S-1: what you wrote is discarded";
    assert_eq!(app.view.status.to_string(), said);
    assert_eq!((unsaved(&app), item(&app).title.as_str()), (0, "work"));
    TEST_LOCALE.set(None);
}

/// The Text Box saves what is in it every second, and that is not the end of it.
#[test]
fn what_the_text_box_has_kept_goes_when_it_is_discarded() {
    let mut app = board("box");
    open_form(&mut app);
    app.view.new_item.as_mut().expect("the form").field = NewItemField::Description;
    let (area, now) = (screen(120, 40), &mut Instant::now());
    let cells = show(&app, 120, 40);
    tap(&mut app, area, at(&cells, "as it was"), now);
    assert_eq!(app.view.active_modal(), Some(Modal::TextBox));
    type_text(&mut app, "!");
    app.keep_texts();
    assert_eq!(unsaved(&app), 1);
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.view.active_modal(), Some(Modal::NewItem));
    app.keep_texts();
    assert_eq!(unsaved(&app), 0);
}

/// Whoever has a keyboard gets the editor, from the key and from the other answer.
#[test]
fn the_key_and_the_other_answer_still_open_the_editor() {
    let mut app = board("editor");
    press(&mut app, KeyCode::Char('e'));
    assert_eq!(app.view.active_modal(), None);
    assert_eq!(app.take_edit_request().as_deref(), Some("S-1"));

    tap_edit(&mut app);
    press(&mut app, KeyCode::Char('y'));
    assert_eq!(app.view.active_modal(), None);
    assert_eq!(app.take_edit_request().as_deref(), Some("S-1"));
}
