//! A click on each hint in the last line while an overlay is open, and on the buttons of the
//! questions: whatever a click can open can also be closed by one, and nothing that was typed is
//! lost.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::layout::{Position, Rect};

use super::i18n::{Locale, TEST_LOCALE};
use super::keys_behind_more;
use super::modal_hints::modal_hints;
use super::modal_hints::tests::{MODALS, opened};
use crate::tui::app::test_support::{assert_hints_are_hit, click_on, hints_on, test_app};
use crate::tui::app::{App, BoardView, MachineField, Modal, Target};

const ESC: Target = Target::Key(KeyCode::Esc, KeyModifiers::NONE);
const LOCALES: [Locale; 2] = [Locale::En, Locale::Zh];

/// A large window, the usual one, and one that is as narrow as a phone.
fn screens() -> [Rect; 3] {
    [170, 80, 40].map(|width| Rect::new(0, 0, width, 24))
}

/// A finger on the board that `view` shows.
struct Desk {
    app: App,
    screen: Rect,
    now: Instant,
}

impl Desk {
    fn new(view: BoardView, screen: Rect) -> Self {
        let mut app = test_app();
        app.view = view;
        let now = Instant::now();
        Self { app, screen, now }
    }

    /// Tap so many milliseconds after the last time.
    fn tap(&mut self, at: Position, later: u64) -> bool {
        self.now += Duration::from_millis(later);
        click_on(&mut self.app, self.screen, at.into(), self.now)
    }

    /// The middle of the hint for the key that closes what is open.
    fn close(&self) -> Position {
        let hints = hints_on(&self.app, self.screen);
        let x = hints.last().expect("a hint").middle();
        Position::new(x, self.screen.height - 1)
    }

    /// The cells above the last line that hit `target`.
    fn buttons(&self, target: Target) -> Vec<Position> {
        let _ = hints_on(&self.app, self.screen);
        let targets = self.app.view.targets.borrow();
        let above = Rect {
            height: self.screen.height - 1,
            ..self.screen
        };
        let hit = |at: &Position| targets.at(at.x, at.y) == Some(target);
        above.positions().filter(hit).collect()
    }

    /// What is open, and what the human has done there, once it has been drawn.
    fn state(&self) -> String {
        let _ = hints_on(&self.app, self.screen);
        self.app.view.targets.borrow_mut().clear();
        format!("{:?}", self.app.view)
    }
}

/// Every question that the board asks, with what it is called here.
fn questions() -> Vec<(String, Modal, BoardView)> {
    let of = |modal| (format!("{modal:?}"), modal, opened(modal));
    let mut questions: Vec<_> = [
        Modal::ClickQuestion,
        Modal::PlannerPreview,
        Modal::PendingDone,
        Modal::Round,
        Modal::PendingArchive,
        Modal::PendingUnplan,
        Modal::PendingUnlink,
        Modal::EditConflict,
        Modal::Away,
        Modal::TakeBack,
        Modal::PendingCloseSprint,
        Modal::EventPrompt,
    ]
    .into_iter()
    .map(of)
    .collect();
    let mut editor = opened(Modal::ClickQuestion);
    let question = editor.click_question.as_mut().expect("the question");
    (question.yes, question.has_form) = ("Open in editor", true);
    questions.push(("Editor or form".to_string(), Modal::ClickQuestion, editor));
    let mut round = opened(Modal::Round);
    round.round_dialog.as_mut().expect("the round").confirms = true;
    questions.push(("Round, confirms".to_string(), Modal::Round, round));
    for modal in [Modal::SprintReview, Modal::Retro] {
        let mut view = opened(modal);
        let path = || Some("docs/retro/2.md".to_string());
        view.sprint_review
            .iter_mut()
            .for_each(|it| it.existing = path());
        view.retro.iter_mut().for_each(|it| it.existing = path());
        questions.push((format!("{modal:?}, exists"), modal, view));
    }
    let mut discards = opened(Modal::Retro);
    let retro = discards.retro.as_mut().expect("the retrospective");
    retro.asks_to_discard_notes = true;
    questions.push(("Retro, discards".to_string(), Modal::Retro, discards));
    questions
}

#[test]
fn every_hint_of_an_overlay_is_its_key_at_any_width() {
    for locale in LOCALES {
        TEST_LOCALE.set(Some(locale));
        for modal in MODALS {
            for screen in screens() {
                let desk = Desk::new(opened(modal), screen);
                // Only the board that is gone has nothing to go back to.
                assert_hints_are_hit(&desk.app, screen, &["Quit", "退出"]);
            }
        }
    }
}

#[test]
fn whatever_is_open_is_closed_with_a_tap_and_keeps_what_was_typed() {
    let mut typed = 0;
    for (locale, screen) in LOCALES.into_iter().zip([screens()[1], screens()[2]]) {
        TEST_LOCALE.set(Some(locale));
        for modal in MODALS.into_iter().filter(|modal| *modal != Modal::Deleted) {
            let mut desk = Desk::new(opened(modal), screen);
            desk.app.handle_paste("7");
            let before = desk.state();
            let at = desk.close();
            if desk.app.view.has_unsaved_input() {
                typed += 1;
                assert!(desk.tap(at, 0), "{modal:?}");
                let asks = "asks_to_discard: true";
                let after = desk.state();
                assert!(after.contains(asks), "{modal:?}");
                let after = after.replace(asks, "asks_to_discard: false");
                assert_eq!(after, before, "{modal:?}: nothing is lost");
                // However often a finger trembles, it has only tapped once.
                for _ in 0..3 {
                    assert!(!desk.tap(at, 200), "{modal:?}");
                }
                assert!(desk.app.view.has_unsaved_input(), "{modal:?}");
                let at = desk.close();
                desk.tap(at, 1000);
            } else {
                desk.tap(at, 0);
            }
            let open = desk.app.view.open_modals();
            assert!(!open.contains(&modal), "{modal:?}: {open:?}");
            assert!(!desk.app.should_quit, "{modal:?}");
        }
    }
    assert!(typed >= 2 * 10, "{typed}");
}

/// Without a button for it in the overlay, it is behind `⋯`, and there it does what it does as a hint
/// in a wide window. Enter and Tab are a double click on the entry and a click on the field.
#[test]
fn whatever_a_narrow_window_leaves_out_of_an_overlay_is_still_a_tap_away() {
    let fields = [KeyCode::Enter, KeyCode::Tab, KeyCode::BackTab];
    let narrow = Rect::new(0, 0, 34, 24);
    let mut listed = Vec::new();
    for locale in LOCALES {
        TEST_LOCALE.set(Some(locale));
        for modal in MODALS {
            let desk = Desk::new(opened(modal), narrow);
            let (hints, _) = modal_hints(&desk.app.view, modal, true);
            let shown = hints_on(&desk.app, narrow);
            let shown: Vec<Target> = shown.iter().flat_map(|hint| hint.targets()).collect();
            let missed = hints.iter().filter_map(|hint| hint.target);
            let missed = missed.filter(|target| {
                let is_field = matches!(target, Target::Key(key, _) if fields.contains(key));
                !is_field && !shown.contains(target) && desk.buttons(*target).is_empty()
            });
            let missed: Vec<Target> = missed.collect();
            assert_eq!(
                shown.contains(&Target::More),
                !missed.is_empty(),
                "{modal:?}"
            );
            for target in missed {
                listed.push((locale, modal));
                let mut desk = Desk::new(opened(modal), narrow);
                let more = hints_on(&desk.app, narrow);
                let more = more.iter().find(|hint| hint.keys == "⋯").expect("the way");
                assert!(
                    desk.tap(Position::new(more.middle(), 23), 1000),
                    "{modal:?}"
                );
                assert_eq!(desk.app.view.active_modal(), Some(Modal::More));
                let keys = keys_behind_more(&desk.app.view).into_iter();
                let mut keys = keys.map(|(code, modifiers)| Target::Key(code, modifiers));
                let row = keys.position(|key| key == target).expect("its line");
                let line = desk.buttons(Target::Entry(row))[0];
                assert!(desk.tap(line, 1000), "{modal:?}");

                let wide = Rect::new(0, 0, 200, 24);
                let mut hinted = Desk::new(opened(modal), wide);
                let hints = hints_on(&hinted.app, wide);
                let hint = hints.iter().find(|hint| hint.targets().contains(&target));
                let at = Position::new(hint.expect("the hint").middle(), 23);
                assert!(hinted.tap(at, 1000), "{modal:?}");
                let (open, asks) = (desk.app.view.open_modals(), &desk.app.view.click_question);
                assert_eq!(open, hinted.app.view.open_modals(), "{modal:?}, {target:?}");
                assert_eq!(
                    *asks, hinted.app.view.click_question,
                    "{modal:?}, {target:?}"
                );
            }
        }
    }
    listed.dedup();
    let english = listed.iter().filter(|(locale, _)| *locale == Locale::En);
    let english: Vec<Modal> = english.map(|(_, modal)| *modal).collect();
    let expected = [
        Modal::Planner,
        Modal::SprintReview,
        Modal::Retro,
        Modal::FollowUps,
        Modal::Standup,
        Modal::ItemDetail,
    ];
    assert_eq!(english, expected);
}

/// The board is gone, and so is what a click could lead back to.
#[test]
fn a_tap_does_not_quit_where_the_board_is_deleted() {
    let mut desk = Desk::new(opened(Modal::Deleted), screens()[1]);
    let at = desk.close();
    assert!(!desk.tap(at, 0));
    assert!(!desk.app.should_quit);
    desk.app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
    assert!(desk.app.should_quit);
}

#[test]
fn every_answer_to_a_question_has_a_button_at_any_width() {
    for locale in LOCALES {
        TEST_LOCALE.set(Some(locale));
        for (name, modal, view) in questions() {
            let (hints, close) = modal_hints(&view, modal, false);
            let desk = screens().map(|screen| Desk::new(BoardView::default(), screen));
            let mut view = Some(view);
            for mut desk in desk {
                desk.app.view = view.take().expect("the view");
                let place = format!("{name}, {}", desk.screen);
                let mut all: Vec<Position> = Vec::new();
                for hint in hints.iter().chain([&close]) {
                    let target = hint.target.expect("one key");
                    let cells = desk.buttons(target);
                    // The shortest one is "[ No ]", with a blank on both sides.
                    assert!(cells.len() >= 8, "{place}: {hint:?}");
                    assert!(!cells.iter().any(|at| all.contains(at)), "{place}");
                    all.extend(cells);
                }
                view = Some(std::mem::take(&mut desk.app.view));
            }
        }
    }
}

#[test]
fn the_button_that_says_no_leads_out_of_every_question() {
    for (name, modal, view) in questions() {
        let mut desk = Desk::new(view, screens()[2]);
        let before = desk.state();
        let cells = desk.buttons(ESC);
        assert!(desk.tap(cells[cells.len() / 2], 0), "{name}");
        // A question inside an overlay only leads back to that.
        let is_inside = name.contains(',');
        let open = desk.app.view.active_modal() == Some(modal);
        assert_eq!(open, is_inside, "{name}");
        assert_ne!(desk.state(), before, "{name}");
        assert!(!desk.app.should_quit, "{name}");
        // The second tap is at what was below it.
        let after = desk.state();
        assert!(!desk.tap(cells[cells.len() / 2], 200), "{name}");
        assert_eq!(desk.state(), after, "{name}");
    }
}

/// The hint that cancels is where the one that asks for it was.
#[test]
fn many_quick_taps_do_not_answer_the_question_that_the_first_one_has_opened() {
    let mut desk = Desk::new(opened(Modal::Round), screens()[1]);
    let confirms = |desk: &Desk| desk.app.view.round_dialog.as_ref().map(|it| it.confirms);
    let at = Position::new(2, 23);
    assert!(desk.tap(at, 0));
    assert_eq!(confirms(&desk), Some(true));
    for _ in 0..4 {
        assert!(!desk.tap(at, 300));
        assert_eq!(confirms(&desk), Some(true));
    }
    // Once the finger has rested, it means the question.
    assert!(desk.tap(at, 1000));
    assert_eq!(confirms(&desk), None);
}

#[test]
fn the_second_of_two_quick_taps_on_a_hint_is_not_another_key() {
    let mut desk = Desk::new(opened(Modal::NewItem), screens()[0]);
    let field = |desk: &Desk| desk.app.view.new_item.as_ref().map(|form| form.field);
    let first = field(&desk);
    let next = |desk: &Desk| {
        let hints = hints_on(&desk.app, desk.screen);
        let next = hints.iter().find(|hint| hint.does == "Nextfield");
        next.expect("the hint").cells.clone()
    };
    let cells = next(&desk);
    assert!(desk.tap(Position::new(cells.start, 23), 0));
    let second = field(&desk);
    assert_ne!(second, first);
    // Anywhere on the hint, which is wider than a finger trembles.
    assert!(!desk.tap(Position::new(cells.end - 1, 23), 200));
    assert_eq!(field(&desk), second);
    let cells = next(&desk);
    assert!(desk.tap(Position::new(cells.start, 23), 1000));
    assert_ne!(field(&desk), second);
}

/// Enter on that button discards at once, which a finger has not meant.
#[test]
fn a_tap_on_the_hint_for_the_button_cancel_keeps_what_was_typed() {
    let with_text = || {
        let mut view = opened(Modal::MachineForm);
        let form = view.machine_form.as_mut().expect("the form");
        form.alias = "书房".to_string();
        form.field = MachineField::Cancel;
        Desk::new(view, screens()[1])
    };
    let mut desk = with_text();
    let hints = hints_on(&desk.app, desk.screen);
    assert_eq!(
        (hints[0].keys.as_str(), hints[0].does.as_str()),
        ("⏎", "Cancel")
    );
    assert!(desk.tap(Position::new(hints[0].middle(), 23), 0));
    assert!(desk.app.view.asks_to_discard);
    let form = desk.app.view.machine_form.as_ref().expect("still open");
    assert_eq!(form.alias, "书房");

    let mut desk = with_text();
    desk.app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    assert!(desk.app.view.machine_form.is_none(), "the key as ever");
}
