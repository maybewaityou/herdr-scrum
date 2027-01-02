//! The list behind `⋯ More` in the last line, as a finger and a keyboard use it.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers, MouseEventKind};
use ratatui::layout::Rect;

use super::App;
use super::change_elsewhere_tests::Desk;
use super::hint_tests::{WIDE, add, at_a_fixed_moment, marked, outcome, press, with_item};
use super::targets::Target;
use super::test_support::*;
use super::view::Modal;
use crate::domain::Status;
use crate::store::NewReport;
use crate::tui::ui::{in_chinese, keys_behind_more, tr};

/// As narrow as the board gets on a tablet, and with room for a few lines only.
const SMALL: Rect = Rect::new(0, 0, 34, 12);

/// A finger on a board of this size.
struct Finger {
    app: App,
    screen: Rect,
    now: Instant,
}

impl Finger {
    fn new(app: App, screen: Rect) -> Self {
        let now = Instant::now();
        Self { app, screen, now }
    }

    /// Tap so many milliseconds after the last time.
    fn tap_at(&mut self, at: (u16, u16), later: u64) -> bool {
        self.now += Duration::from_millis(later);
        click_on(&mut self.app, self.screen, at, self.now)
    }

    /// The middle of the hint in the last line that does this, if it is there.
    fn hint(&self, does: &str) -> Option<(u16, u16)> {
        let hints = hints_on(&self.app, self.screen);
        let hint = hints.iter().find(|hint| hint.does == does.replace(' ', ""));
        Some((hint?.middle(), self.screen.height - 1))
    }

    /// Tap on `⋯`.
    fn open(&mut self) -> (u16, u16) {
        let at = self.hint(tr("More")).expect("the way to the list");
        assert!(self.tap_at(at, 1000));
        assert_eq!(self.app.view.active_modal(), Some(Modal::More));
        at
    }

    /// The lines of the list on the screen: where each of them is, and its text without the blanks
    /// around it.
    fn lines(&self) -> Vec<((u16, u16), String)> {
        let screen = shown_on(&self.app, self.screen);
        // One character for each cell.
        let rows: Vec<Vec<char>> = screen.lines().map(|row| row.chars().collect()).collect();
        let targets = self.app.view.targets.borrow();
        let lines = (0..self.screen.height).filter_map(|y| {
            let is_line = |x: &u16| matches!(targets.at(*x, y), Some(Target::Entry(_)));
            let cells: Vec<u16> = (0..self.screen.width).filter(is_line).collect();
            let text = cells.iter().map(|x| rows[usize::from(y)][usize::from(*x)]);
            let text = text.collect::<String>().replace('▸', " ");
            Some(((cells.first()? + 4, y), text.trim().to_string()))
        });
        lines.collect()
    }

    /// Where the line for the hint that does this is, after as many pages as it takes.
    fn line(&mut self, does: &str) -> (u16, u16) {
        let does = does.replace(' ', "");
        for _ in 0..20 {
            let lines = self.lines();
            let line = lines.iter().find(|(_, text)| {
                text.split_once("  ")
                    .is_some_and(|(_, it)| it.replace(' ', "") == does)
            });
            if let Some((at, _)) = line {
                return *at;
            }
            let down = Target::Key(KeyCode::PageDown, KeyModifiers::NONE);
            let at = self.place_of(down);
            let at = at.unwrap_or_else(|| panic!("no {does}: {lines:?}"));
            assert!(self.tap_at(at, 1000));
        }
        panic!("no end");
    }

    fn place_of(&self, target: Target) -> Option<(u16, u16)> {
        let _ = shown_on(&self.app, self.screen);
        let targets = self.app.view.targets.borrow();
        let hits = |at: &ratatui::layout::Position| targets.at(at.x, at.y) == Some(target);
        self.screen.positions().find(hits).map(Into::into)
    }

    /// What the human does to have this done: a tap on the hint, or on `⋯` and on the line there.
    fn have_done(&mut self, does: &str) {
        let at = self.hint(does).unwrap_or_else(|| {
            self.open();
            self.line(does)
        });
        assert!(self.tap_at(at, 1000), "{does}");
    }

    fn selected(&self) -> Option<&str> {
        let item = self.app.view.selected_item();
        item.map(|item| item.key.as_str())
    }

    fn status(&self) -> String {
        self.app.view.status.to_string()
    }

    /// What the main loop does before it draws, after something else has changed the board.
    fn reload(&mut self) {
        self.app.reload();
        self.app.prepare_frame();
    }
}

/// S-1 and S-2 in Review, and S-1 selected. Nobody works on them, so nothing here asks Herdr.
fn two_in_review() -> App {
    let mut app = app_in_review("demo");
    let board = app.board.id;
    let created = app.store.create_item(board, &sample_new_item("more"), None);
    created.expect("item");
    for status in [Status::Ready, Status::InProgress, Status::Review] {
        app.store.move_item(board, "S-2", status).expect("move");
    }
    app.reload();
    app.select_item("S-1");
    app
}

#[test]
fn rework_and_accept_are_reached_with_taps_alone_in_a_narrow_window() {
    let check = || {
        for (width, height) in [(34, 12), (40, 12), (50, 12), (34, 40), (40, 40), (50, 40)] {
            let screen = Rect::new(0, 0, width, height);
            for (does, modal) in [
                (tr("Rework"), Modal::ReworkForm),
                (tr("Accept"), Modal::PendingDone),
            ] {
                let mut finger = Finger::new(two_in_review(), screen);
                finger.have_done(does);
                let view = &finger.app.view;
                assert_eq!(view.open_modals(), [modal], "{does}, {screen}");
                let key = match modal {
                    Modal::ReworkForm => view.rework_form.as_ref().map(|form| &form.item_key),
                    _ => view.pending_done.as_ref(),
                };
                assert_eq!(key.map(String::as_str), Some("S-1"), "{does}, {screen}");
            }
        }
    };
    check();
    in_chinese(check);
}

/// Whatever a click can do in a window with room for all hints, it does here as well. In two parts,
/// because each hint takes two boards.
#[test]
fn every_hint_of_a_wide_window_is_reached_in_the_narrowest_one() {
    every_hint_is_reached(&[
        (Status::Backlog, 10),
        (Status::Ready, 11),
        (Status::Review, 14),
    ]);
}

#[test]
fn so_is_every_hint_for_an_item_that_is_being_worked_on() {
    every_hint_is_reached(&[(Status::InProgress, 12), (Status::Blocked, 12)]);
}

/// So many hints that can be clicked has an item with this status, without `Quit`.
fn every_hint_is_reached(hints_of: &[(Status, usize)]) {
    for &(status, count) in hints_of {
        let open = || at_a_fixed_moment(with_item(status));
        let first = open();
        let hints = hints_on(&first, WIDE);
        let can_be_hit = hints.iter().filter(|hint| !hint.targets().is_empty());
        let does: Vec<&str> = can_be_hit.map(|hint| hint.does.as_str()).collect();
        let (quit, does) = does.split_last().expect("hints");
        assert_eq!((*quit, does.len()), ("Quit", count), "{status:?}: {does:?}");
        for does in does {
            let [wide, narrow] = [WIDE, SMALL].map(|screen| {
                let mut finger = Finger::new(open(), screen);
                finger.have_done(does);
                outcome(&finger.app)
            });
            assert_eq!(narrow, wide, "{status:?}, {does}");
        }
    }
}

#[test]
fn the_list_has_every_hint_in_its_order_and_says_what_it_is_about() {
    let mut finger = Finger::new(with_item(Status::Review), Rect::new(0, 0, 40, 24));
    finger.open();
    let lines: Vec<String> = finger.lines().into_iter().map(|(_, text)| text).collect();
    let expected = [
        "D  Changes",
        "w  Rework",
        "v  Agent review",
        "d  Accept",
        "f  Focus",
        "p  Prompt",
        "m  Move",
        "⏎  Full details",
        "i  Details",
        "n  New",
        "/  Filter",
        "r  Reload",
        "z  Expand",
        "?  Help",
    ];
    assert_eq!(lines, expected);
    let screen = shown_on(&finger.app, finger.screen);
    assert!(screen.contains("╭ More · S-1 ─"), "{screen}");
    assert!(!screen.contains(" ↓ "), "{screen}");

    // Marks make some of them about other items.
    let mut finger = Finger::new(marked(Status::Backlog), Rect::new(0, 0, 40, 24));
    finger.open();
    let screen = shown_on(&finger.app, finger.screen);
    assert!(screen.contains("╭ More · 1 marked ─"), "{screen}");
    let archive = finger.line("Archive");
    finger.tap_at(archive, 1000);
    let question = finger.app.view.click_question.as_ref();
    let question = question.map(|it| it.text.to_string());
    assert_eq!(question.as_deref(), Some("Archive S-1?"), "as a tap on it");
}

/// What the main machine does not do for others is not there, and the rest is sent to it.
#[test]
fn the_list_of_a_joined_board_has_what_its_main_machine_allows() {
    let desk = |settings: &str| {
        let mut desk = Desk::with_settings(settings);
        desk.app.select_item("S-6");
        desk
    };
    let listed = |app: App| {
        let mut finger = Finger::new(app, Rect::new(0, 0, 34, 24));
        finger.open();
        let lines = finger.lines().into_iter().map(|(_, text)| text);
        let lines: Vec<String> = lines.collect();
        (finger, lines)
    };
    let Desk { app, both, .. } = desk("[machines.mini]\nmay_change = true\n");
    let (mut finger, lines) = listed(app);
    assert_eq!(
        lines[..6],
        [
            "w  Rework",
            "d  Accept",
            "m  Move",
            "⏎  Full details",
            "i  Details",
            "n  New"
        ]
    );
    for refused in ["Changes", "Agent review", "Focus", "Prompt", "Machines"] {
        assert!(!lines.iter().any(|it| it.ends_with(refused)), "{lines:?}");
    }
    let accept = finger.line("Accept");
    finger.tap_at(accept, 1000);
    assert_eq!(finger.app.view.pending_done.as_deref(), Some("S-6"));
    drop((finger, both));

    let Desk { app, both, .. } = desk("");
    let (mut finger, lines) = listed(app);
    assert_eq!(lines[..2], ["⏎  Full details", "i  Details"]);
    for refused in ["Rework", "Accept", "Move", "New", "Archive"] {
        assert!(!lines.iter().any(|it| it.ends_with(refused)), "{lines:?}");
    }
    // Nor does its key do anything.
    press(&mut finger.app, KeyCode::Char('d'));
    assert_eq!(finger.app.view.open_modals(), [Modal::More]);
    drop(both);
}

/// The agent reports while the list is open. If a column is expanded, the board goes on to the item
/// in Review and so does the list. Otherwise it selects what comes next in the column.
#[test]
fn the_list_follows_the_item_or_closes_once_its_agent_has_reported() {
    for is_expanded in [true, false] {
        let mut app = with_item(Status::InProgress);
        add(&mut app, Status::InProgress);
        app.reload();
        app.select_item("S-1");
        if is_expanded {
            press(&mut app, KeyCode::Char('z'));
        }
        let mut finger = Finger::new(app, Rect::new(0, 0, 40, 24));
        finger.open();
        let has = |finger: &Finger, text: &str| finger.lines().iter().any(|(_, it)| it == text);
        assert!(has(&finger, "b  Block") && !has(&finger, "d  Accept"));
        let board = finger.app.board.id;
        let report = NewReport {
            summary: "done",
            follow_ups: &[],
        };
        let store = &mut finger.app.store;
        let reported = store.report_completion(board, "S-1", report, None);
        reported.expect("report");
        finger.reload();
        if is_expanded {
            assert_eq!(finger.app.view.open_modals(), [Modal::More]);
            assert!(!has(&finger, "b  Block") && has(&finger, "d  Accept"));
            let accept = finger.line("Accept");
            finger.tap_at(accept, 1000);
            assert_eq!(finger.app.view.pending_done.as_deref(), Some("S-1"));
        } else {
            assert_eq!(finger.selected(), Some("S-2"));
            assert_eq!(finger.app.view.open_modals(), []);
            let text = "closed the list: S-1 is no longer selected";
            assert_eq!(finger.status(), text);
        }
    }
}

/// Somebody else has archived the item, and the board selects the next one.
#[test]
fn nothing_is_done_to_another_item_that_is_selected_by_now() {
    let archive_it = |finger: &mut Finger| {
        let board = finger.app.board.id;
        let archived = finger.app.store.archive_item(board, "S-1");
        archived.expect("archive");
        finger.app.reload();
        assert_eq!(finger.selected(), Some("S-2"));
    };
    let text = "closed the list: S-1 is no longer selected";

    // The board notices it before it draws again.
    let mut finger = Finger::new(two_in_review(), SMALL);
    finger.open();
    let accept = finger.line("Accept");
    archive_it(&mut finger);
    finger.app.prepare_frame();
    assert_eq!(finger.app.view.open_modals(), []);
    assert_eq!(finger.status(), text);
    let header = shown_on(&finger.app, Rect::new(0, 0, 80, 24));
    assert!(header.contains(text), "{header}");
    // The finger was on its way already, and hits a card or nothing.
    finger.tap_at(accept, 1000);
    assert_eq!(finger.app.view.open_modals(), []);

    // Even if a tap or a key came before that.
    let by_key = |finger: &mut Finger| press(&mut finger.app, KeyCode::Char('d'));
    let by_enter = |finger: &mut Finger| press(&mut finger.app, KeyCode::Enter);
    let by_tap = |finger: &mut Finger| {
        let accept = finger.line("Accept");
        finger.tap_at(accept, 1000);
    };
    for act in [&by_key as &dyn Fn(&mut Finger), &by_enter, &by_tap] {
        let mut finger = Finger::new(two_in_review(), SMALL);
        finger.open();
        finger.line("Accept");
        press(&mut finger.app, KeyCode::Home);
        for _ in 0..3 {
            press(&mut finger.app, KeyCode::Down);
        }
        archive_it(&mut finger);
        act(&mut finger);
        assert_eq!(finger.app.view.open_modals(), []);
        assert_eq!(finger.status(), text);
        let board = finger.app.board.id;
        let other = finger.app.store.get_item(board, "S-2").expect("read");
        assert_eq!(other.expect("there").status, Status::Review);
    }
}

/// The keys for the marked items are for the selected one once there are no marks.
#[test]
fn nothing_is_done_if_other_items_are_marked_by_now() {
    let mut app = marked(Status::Ready);
    add(&mut app, Status::Ready);
    app.reload();
    app.select_item("S-2");
    let mut finger = Finger::new(app, SMALL);
    finger.open();
    let board = finger.app.board.id;
    let archived = finger.app.store.archive_item(board, "S-1");
    archived.expect("archive");
    finger.reload();
    assert_eq!(finger.selected(), Some("S-2"));
    assert_eq!(finger.app.view.open_modals(), []);
    assert_eq!(
        finger.status(),
        "closed the list: other items are marked by now"
    );
}

/// A sprint can close while the list is open, and then its keys would answer the question about that.
#[test]
fn the_list_closes_if_something_else_opens() {
    let mut finger = Finger::new(marked(Status::Ready), SMALL);
    finger.open();
    let board = finger.app.board.id;
    finger.app.store.close_sprint(board).expect("close");
    finger.reload();
    assert_eq!(finger.app.view.open_modals(), [Modal::EventPrompt]);
    assert_eq!(
        finger.status(),
        "closed the list: something else is open by now"
    );
}

#[test]
fn a_keyboard_goes_through_the_list_and_every_key_in_it_works() {
    let open = || {
        let mut finger = Finger::new(two_in_review(), SMALL);
        finger.open();
        finger
    };
    let row = |finger: &Finger| finger.app.view.lines_of_more().map(|(row, _)| row);
    let mut finger = open();
    let last = keys_behind_more(&finger.app.view).len() - 1;
    for (key, selected) in [
        (KeyCode::Up, last),
        (KeyCode::Down, 0),
        (KeyCode::Char('j'), 1),
        (KeyCode::Char('k'), 0),
        (KeyCode::End, last),
        (KeyCode::Home, 0),
        (KeyCode::Down, 1),
    ] {
        press(&mut finger.app, key);
        assert_eq!(row(&finger), Some(selected), "{key:?}");
        let screen = shown_on(&finger.app, SMALL);
        assert_eq!(screen.matches('▸').count(), 1, "{screen}");
    }
    press(&mut finger.app, KeyCode::Enter);
    assert_eq!(finger.app.view.open_modals(), [Modal::ReworkForm]);

    for (code, modal) in [
        ('d', Some(Modal::PendingDone)),
        ('m', Some(Modal::MovePicker)),
        ('?', Some(Modal::Help)),
        ('q', None),
        // Something that the board does and the list does not have.
        ('B', Some(Modal::More)),
        ('l', Some(Modal::More)),
    ] {
        let mut finger = open();
        press(&mut finger.app, KeyCode::Char(code));
        let open = finger.app.view.active_modal();
        assert_eq!(open, modal, "{code}");
        assert_eq!(finger.selected(), Some("S-1"));
        assert!(!finger.app.should_quit);
    }
    let mut finger = open();
    press(&mut finger.app, KeyCode::Esc);
    assert_eq!(finger.app.view.open_modals(), []);
    assert!(!finger.app.should_quit && finger.status().is_empty());
}

/// Who presses the key has meant it. A tap asks, also one on the hint for Enter.
#[test]
fn a_tap_asks_what_the_hint_asks_and_a_key_does_not() {
    let open = || {
        let mut finger = Finger::new(marked(Status::Backlog), Rect::new(0, 0, 50, 24));
        finger.open();
        let keys = keys_behind_more(&finger.app.view);
        let archive = (KeyCode::Char('A'), KeyModifiers::NONE);
        let row = keys.iter().position(|key| *key == archive);
        let selected = finger.app.view.select_line_of_more(row.expect("its line"));
        selected.expect("selected");
        finger
    };
    let mut finger = open();
    let enter = finger.hint("Select").expect("the hint");
    finger.tap_at(enter, 1000);
    assert_eq!(finger.app.view.open_modals(), [Modal::ClickQuestion]);
    press(&mut finger.app, KeyCode::Char('n'));
    assert_eq!(finger.app.view.marked.len(), 1, "nothing was done");

    for key in [KeyCode::Enter, KeyCode::Char('A')] {
        let mut finger = open();
        press(&mut finger.app, key);
        assert_eq!(finger.app.view.open_modals(), [], "{key:?}");
        assert!(finger.app.view.marked.is_empty(), "{key:?}");
        let board = finger.app.board.id;
        let item = finger.app.store.get_item(board, "S-1").expect("read");
        assert!(item.expect("there").archived_at.is_some(), "{key:?}");
    }
}

/// A finger that trembles has only tapped once, wherever it comes down the second time.
#[test]
fn the_second_of_two_quick_taps_is_none() {
    let mut finger = Finger::new(marked(Status::Backlog), Rect::new(0, 0, 40, 24));
    let hints = hints_on(&finger.app, finger.screen);
    let more = hints.iter().find(|hint| hint.does == "More");
    let cells = more.expect("the hint").cells.clone();
    let y = finger.screen.height - 1;
    assert!(finger.tap_at((cells.start, y), 1000));
    for x in [cells.end - 1, cells.start] {
        assert!(!finger.tap_at((x, y), 200));
        assert_eq!(finger.app.view.open_modals(), [Modal::More]);
    }
    let archive = finger.line("Archive");
    assert!(finger.tap_at(archive, 1000));
    assert_eq!(finger.app.view.open_modals(), [Modal::ClickQuestion]);
    for _ in 0..3 {
        assert!(!finger.tap_at(archive, 200));
        assert_eq!(finger.app.view.open_modals(), [Modal::ClickQuestion]);
    }
    assert_eq!(finger.app.view.marked.len(), 1, "nothing was done");
}

#[test]
fn a_list_that_is_too_long_says_so_and_scrolls_with_taps_and_the_wheel() {
    let mut finger = Finger::new(two_in_review(), SMALL);
    finger.open();
    let all = keys_behind_more(&finger.app.view).len();
    let shown = finger.lines().len();
    assert!(shown < all, "{shown} of {all}");
    let screen = shown_on(&finger.app, SMALL);
    assert!(
        screen.contains(&format!(" ↓ {} ╯", all - shown)),
        "{screen}"
    );
    assert!(!screen.contains(" ↑ "), "{screen}");

    let (down, up) = (KeyCode::PageDown, KeyCode::PageUp);
    let side = |key| Target::Key(key, KeyModifiers::NONE);
    // As fast as the finger can: each tap is another page.
    let at = finger.place_of(side(down)).expect("the lower side");
    assert!(finger.tap_at(at, 1000));
    let lines = finger.lines();
    assert_eq!(lines.last().expect("a line").1, "?  Help");
    let screen = shown_on(&finger.app, SMALL);
    assert!(
        screen.contains(&format!(" ↑ {} ╮", all - shown)),
        "{screen}"
    );
    assert_eq!(finger.place_of(side(down)), None, "{screen}");
    let at = finger.place_of(side(up)).expect("the upper side");
    assert!(finger.tap_at(at, 200));
    assert_eq!(finger.lines()[0].1, "D  Changes");
    // The keys do the same.
    press(&mut finger.app, down);
    assert_eq!(finger.lines().last().expect("a line").1, "?  Help");
    press(&mut finger.app, up);
    assert_eq!(finger.lines()[0].1, "D  Changes");

    for _ in 0..all {
        finger.now += Duration::from_millis(60);
        let kind = MouseEventKind::ScrollDown;
        turn_wheel(&mut finger.app, kind, (3, 3), finger.now);
        shown_on(&finger.app, SMALL);
    }
    assert_eq!(finger.lines().last().expect("a line").1, "?  Help");
}

/// Only what is typed goes into the filter, and the list has the one key for that.
#[test]
fn the_list_has_what_can_be_done_while_a_filter_is_typed() {
    let mut app = with_item(Status::Review);
    for key in "/work".chars() {
        press(&mut app, KeyCode::Char(key));
    }
    let mut finger = Finger::new(app, SMALL);
    finger.open();
    let lines: Vec<String> = finger.lines().into_iter().map(|(_, text)| text).collect();
    assert_eq!(lines, ["Ctrl-U  Clear filter"]);
    press(&mut finger.app, KeyCode::Char('x'));
    assert_eq!(finger.app.view.filter, "work");
    let clear = finger.line("Clear filter");
    finger.tap_at(clear, 1000);
    assert_eq!(finger.app.view.filter, "");
    assert!(finger.app.view.filter_mode);
}

/// What can be done to a Follow-up is about the one that is selected.
#[test]
fn the_list_over_an_overlay_is_about_what_is_selected_there() {
    let open = || {
        let mut app = with_item(Status::InProgress);
        let report = NewReport {
            summary: "done",
            follow_ups: &["a limit".to_string(), "a name".to_string()],
        };
        let reported = app
            .store
            .report_completion(app.board.id, "S-1", report, None);
        reported.expect("report");
        app.reload();
        press(&mut app, KeyCode::Char('O'));
        assert_eq!(app.view.open_modals(), [Modal::FollowUps]);
        let mut finger = Finger::new(app, SMALL);
        finger.open();
        finger
    };
    let mut finger = open();
    let id = |finger: &Finger| {
        let row = finger.app.view.selected_follow_up().expect("one");
        finger.app.view.listed_follow_ups()[row].id
    };
    let first = id(&finger);
    let dismiss = finger.line("Dismiss");
    finger.tap_at(dismiss, 1000);
    assert_eq!(
        finger.app.view.open_modals(),
        [Modal::ClickQuestion, Modal::FollowUps]
    );
    let question = finger.app.view.click_question.as_ref().expect("it");
    assert_eq!(
        question.text.to_string(),
        format!("Dismiss follow-up #{first}?")
    );

    let mut finger = open();
    let first = id(&finger);
    let board = finger.app.board.id;
    let dismissed = finger.app.store.dismiss_follow_up(board, first);
    dismissed.expect("dismiss");
    finger.reload();
    assert_ne!(id(&finger), first);
    assert_eq!(finger.app.view.open_modals(), [Modal::FollowUps]);
    assert_eq!(
        finger.status(),
        "closed the list: something else is selected by now"
    );
}
