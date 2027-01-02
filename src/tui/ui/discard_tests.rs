//! Esc in every overlay that takes text: it closes one without changes, and asks first
//! where something would be lost.

use crossterm::event::{KeyCode, KeyModifiers};

use super::draw;
use super::i18n::{Locale, TEST_LOCALE};
use super::modal_hints::tests::{MODALS, opened};
use super::test_support::*;
use crate::tui::app::test_support::test_app;
use crate::tui::app::{App, Modal};

/// `modal` as it opens, but with the input for feedback in the Sprint Review.
fn app_with(modal: Modal) -> App {
    let mut app = test_app();
    app.view = opened(modal);
    if let Some(review) = &mut app.view.sprint_review {
        review.feedback_input = Some(String::new());
    }
    app
}

fn press(app: &mut App, code: KeyCode) {
    app.handle_key(code, KeyModifiers::NONE);
}

fn is_open(app: &App, modal: Modal) -> bool {
    let review = app.view.sprint_review.as_ref();
    app.view.active_modal() == Some(modal)
        && review.is_none_or(|review| review.feedback_input.is_some())
}

/// Everything on the screen that a key could have changed. Where a click hits something follows
/// from that.
fn state(app: &App) -> String {
    app.view.targets.borrow_mut().clear();
    format!("{:?}", app.view)
}

/// The rows above the footer, and the footer.
fn screen(app: &App) -> (String, String) {
    let cells = screen_cells(80, 24, |frame| draw(frame, &app.view));
    let mut rows: Vec<String> = cells.iter().map(|row| row.concat()).collect();
    let footer = rows.pop().expect("a last row").trim_end().to_string();
    (rows.join("\n"), footer)
}

#[test]
fn every_input_asks_before_what_was_entered_is_lost() {
    for (locale, closes, twice, once, question) in [
        (
            Locale::En,
            ["Esc Cancel", "Esc Close"],
            "• Esc Esc Discard",
            "• Esc Discard",
            "╰ Press again to discard what you entered ─",
        ),
        (
            Locale::Zh,
            ["Esc 取消", "Esc 关闭"],
            "• Esc Esc 放弃",
            "• Esc 放弃",
            "╰ 再按一次放弃已输入的内容 ─",
        ),
    ] {
        TEST_LOCALE.set(Some(locale));
        let mut with_input = Vec::new();
        for modal in MODALS {
            // The Text Box has its buttons where the others ask, and one of them is always there.
            let is_text_box = modal == Modal::TextBox;
            let question = question.replace('╰', if is_text_box { "╭" } else { "╰" });
            let question = question.as_str();
            let closes = if is_text_box { [&once[4..]; 2] } else { closes };
            let mut app = app_with(modal);
            let before = state(&app);
            app.handle_paste("7");
            let written = state(&app);
            if written == before {
                assert!(!app.view.has_unsaved_input(), "{modal:?}");
                continue;
            }
            if modal == Modal::Dependencies {
                // Only a filter: what was chosen is saved.
                assert!(!app.view.has_unsaved_input());
                let (_, footer) = screen(&app);
                assert!(footer.ends_with(closes[1]), "{footer}");
                press(&mut app, KeyCode::Esc);
                assert!(!is_open(&app, modal));
                continue;
            }
            with_input.push(modal);
            let (above, footer) = screen(&app);
            assert!(footer.ends_with(twice), "{modal:?}: {footer}");
            assert!(!above.contains(question), "{modal:?}:\n{above}");

            // The first Esc only asks, and any other key goes on with the text.
            for key in [KeyCode::Char('8'), KeyCode::Backspace] {
                let before = state(&app);
                press(&mut app, KeyCode::Esc);
                assert!(is_open(&app, modal), "{modal:?}");
                let (above, footer) = screen(&app);
                assert!(footer.ends_with(once), "{modal:?}: {footer}");
                assert!(above.contains(question), "{modal:?}:\n{above}");
                assert_eq!(
                    state(&app).replace("discard: true", "discard: false"),
                    before
                );

                press(&mut app, key);
                let (above, footer) = screen(&app);
                assert!(!above.contains(question), "{modal:?}:\n{above}");
                assert!(footer.ends_with(twice), "{modal:?}: {footer}");
                assert!(state(&app) != before, "{modal:?}: {key:?} did nothing");
            }
            press(&mut app, KeyCode::Esc);
            app.handle_paste("9");
            assert!(
                !app.view.asks_to_discard,
                "{modal:?}: a paste goes on as well"
            );

            press(&mut app, KeyCode::Esc);
            press(&mut app, KeyCode::Esc);
            assert!(!is_open(&app, modal), "{modal:?}");
            assert!(!app.view.asks_to_discard && !app.should_quit, "{modal:?}");

            // Nothing to lose: neither at first nor after everything was taken back.
            let mut app = app_with(modal);
            app.handle_paste("7");
            press(&mut app, KeyCode::Backspace);
            for mut app in [app_with(modal), app] {
                let (_, footer) = screen(&app);
                assert!(closes.iter().any(|it| footer.ends_with(it)), "{footer}");
                press(&mut app, KeyCode::Esc);
                assert!(!is_open(&app, modal), "{modal:?}");
            }
        }
        let expected = [
            Modal::TextBox,
            Modal::Planner,
            Modal::SprintReview,
            Modal::MachineForm,
            Modal::Machines,
            Modal::LinkForm,
            Modal::ReworkForm,
            Modal::PromptForm,
            Modal::NoteForm,
            Modal::RenameForm,
            Modal::NewItem,
            Modal::SprintForm,
            Modal::SprintEditForm,
        ];
        assert_eq!(with_input, expected);
    }
}
