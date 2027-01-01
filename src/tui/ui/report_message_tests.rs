//! What the Sprint Review and the Retrospective say about their actions, in small windows too.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyModifiers, MouseEventKind};

use super::form_error_tests::{packed, popup_rows};
use super::i18n::{Locale, TEST_LOCALE};
use super::modal_hints::tests::opened;
use super::test_support::*;
use super::wheel_tests::{Content, content};
use super::{StatusText, draw, status_text};
use crate::tui::app::test_support::{test_app, turn_wheel};
use crate::tui::app::{App, BoardView, Modal};

const SIZES: [(u16, u16); 2] = [(80, 24), (40, 12)];
const REPORTS: [Modal; 2] = [Modal::SprintReview, Modal::Retro];

/// Why a document was not written, why that could not be undone, and what stays on the board.
fn long_error() -> StatusText {
    let error = "write /repo/docs/s1.md: Permission denied (os error 13)\n\
                 could not undo the changes on the board: database error: undo refused\n\
                 left on the board: the Retrospective of sprint s1 is recorded as held, and items \
                 S-1 \"Write more tests\", S-3 \"每天看一遍受阻的工作项，并把原因记在工作项里\" \
                 stay in the Product Backlog";
    status_text!("write: {}", error)
}

/// The report `modal` is open and says `message`.
fn app_saying(modal: Modal, message: Option<StatusText>) -> App {
    let mut app = test_app();
    app.view = opened(modal);
    match modal {
        Modal::SprintReview => app.view.sprint_review.as_mut().expect("it").message = message,
        _ => app.view.retro.as_mut().expect("it").message = message,
    }
    app
}

fn rows(view: &BoardView, (width, height): (u16, u16)) -> Vec<String> {
    let cells = screen_cells(width, height, |frame| draw(frame, view));
    cells.iter().map(|row| row.concat()).collect()
}

/// The rows of the overlay that scroll: all but the last one, which has its questions and input.
fn text_rows(app: &App, (width, height): (u16, u16)) -> Vec<String> {
    let mut rows = popup_rows(app, width, height);
    rows.pop();
    rows
}

#[test]
fn a_long_error_can_be_read_to_its_end_with_the_wheel_in_small_windows() {
    for (locale, close) in [(Locale::En, "q/Esc Close"), (Locale::Zh, "q/Esc 关闭")] {
        TEST_LOCALE.set(Some(locale));
        for (modal, size) in REPORTS
            .into_iter()
            .flat_map(|it| SIZES.map(|size| (it, size)))
        {
            let place = format!("{modal:?} {size:?} {locale:?}");
            let error = packed(&long_error());
            let mut app = app_saying(modal, Some(long_error()));
            let first = text_rows(&app, size).concat();
            let fits = packed(&first).contains(&error);
            assert_eq!(fits, size == (80, 24), "{place}: {first}");

            // Each event brings one more row into sight, until the text is at its end.
            let mut text = first;
            loop {
                let before = content(&app.view, modal);
                turn_wheel(&mut app, MouseEventKind::ScrollDown, (3, 5), Instant::now());
                let rows = text_rows(&app, size);
                if content(&app.view, modal) == before {
                    break;
                }
                text.push_str(rows.last().expect("a row"));
                let footer = self::rows(&app.view, size).pop().expect("a last row");
                assert!(footer.trim_end().ends_with(close), "{place}: {footer}");
            }
            let text = packed(&text);
            let document = text.strip_prefix(&error);
            let document = document.unwrap_or_else(|| panic!("{place}, in pieces: {text}"));
            assert!(
                !document.is_empty(),
                "{place}: the document is out of reach"
            );
        }
    }
}

#[test]
fn a_message_that_fits_takes_one_row_and_leaves_the_rest_as_it_is() {
    for locale in [Locale::En, Locale::Zh] {
        TEST_LOCALE.set(Some(locale));
        for (modal, size) in REPORTS
            .into_iter()
            .flat_map(|it| SIZES.map(|size| (it, size)))
        {
            let place = format!("{modal:?} {size:?} {locale:?}");
            let message = status_text!("wrote {}", "docs/s1.md");
            let quiet = app_saying(modal, None);
            let saying = app_saying(modal, Some(message.clone()));

            let (before, after) = (text_rows(&quiet, size), text_rows(&saying, size));
            assert_eq!(after[0].trim_end(), &*message, "{place}");
            assert_eq!(after[1].trim_end(), "", "{place}");
            assert_eq!(after[2..], before[..before.len() - 2], "{place}");

            // The frame, the line for questions and the keys.
            let (before, after) = (rows(&quiet.view, size), rows(&saying.view, size));
            let lower = before.len() - 4;
            assert_eq!(after[..2], before[..2], "{place}");
            assert_eq!(after[lower..], before[lower..], "{place}");
        }
    }
}

/// As in the forms, where the arrows and letters belong to the input as well.
#[test]
fn page_down_scrolls_why_feedback_was_not_saved_while_its_input_is_open() {
    let press = |app: &mut App, key| app.handle_key(key, KeyModifiers::NONE);
    let size = (40, 12);
    let mut app = app_saying(Modal::SprintReview, Some(long_error()));
    let review = app.view.sprint_review.as_mut().expect("it");
    review.feedback_input = Some("dark mode".to_string());
    let end = packed("stay in the Product Backlog");
    let shown = |app: &App| packed(&text_rows(app, size).concat());
    let first = shown(&app);
    assert!(!first.contains(&end), "{first}");

    let mut pages = 0;
    while !shown(&app).contains(&end) {
        press(&mut app, KeyCode::PageDown);
        pages += 1;
        assert!(pages < 10, "{}", shown(&app));
    }
    for _ in 0..pages {
        press(&mut app, KeyCode::PageUp);
    }
    assert_eq!(content(&app.view, Modal::SprintReview), Content::Text(0));
    assert_eq!(shown(&app), first);
    press(&mut app, KeyCode::Char('s'));
    let review = app.view.sprint_review.as_ref().expect("it");
    assert_eq!(review.feedback_input.as_deref(), Some("dark modes"));
}
