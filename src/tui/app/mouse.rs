//! The mouse: a click selects a card, and the wheel scrolls what is under the pointer.
//!
//! The wheel is not a key. It leaves the result of the last action on the screen, and so
//! it does the question whether to discard what was entered.

use std::cell::Cell;
use std::time::{Duration, Instant};

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use super::App;
use super::view::{BoardColumn, BoardList, Modal, scroll_by};
use crate::tui::input::Came;
use crate::tui::ui::{self, BoardPart};

/// Events of the wheel that are closer together than this are one scroll. A trackpad goes
/// on sending them after the fingers have left it.
const PAUSE: Duration = Duration::from_millis(300);

/// A scroll selects at most one card or row in this time. One notch of a wheel is several
/// events at once, and a trackpad sends even more; what is too much is dropped.
const SELECTION_INTERVAL: Duration = Duration::from_millis(50);

/// Everything from the first event of the wheel to the next [`PAUSE`]. It belongs to the
/// place where it began, wherever the pointer goes meanwhile.
#[derive(Debug)]
pub(super) struct Scroll {
    /// `None` once an overlay has opened or closed: what is on the screen since then is not
    /// what the human began to scroll.
    place: Option<Place>,
    last_event: Instant,
    last_selection: Option<Instant>,
    /// The last line of a text that it scrolled: from which offset, and which way.
    last_line: Option<(u16, i16)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Not its index, which changes when another column is shown or hidden.
    Column(BoardColumn),
    Details,
    Overlay(Modal),
}

impl App {
    /// `screen` is the area that the board was drawn in. Returns whether there is anything
    /// new to draw.
    pub fn handle_mouse(&mut self, mouse: MouseEvent, came: Came, screen: Rect) -> bool {
        let (x, y) = (mouse.column, mouse.row);
        let step = match mouse.kind {
            MouseEventKind::ScrollUp => -1,
            MouseEventKind::ScrollDown => 1,
            // Fingers on a trackpad never move quite straight, so these come in between.
            // They are part of the scroll, but there is nothing to scroll sideways.
            MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight => 0,
            MouseEventKind::Down(MouseButton::Left) if !self.has_modal() => {
                return self.click(x, y, screen);
            }
            _ => return false,
        };

        let last = self.scroll.take();
        let goes_on =
            |scroll: &Scroll| came.after.saturating_duration_since(scroll.last_event) < PAUSE;
        let mut scroll = last.filter(goes_on).unwrap_or_else(|| Scroll {
            place: self.place_at(x, y, screen),
            last_event: came.read,
            last_selection: None,
            last_line: None,
        });
        scroll.last_event = came.read;
        let changed = step != 0 && self.go_on_with(&mut scroll, step, came.read);
        self.scroll = Some(scroll);
        changed
    }

    /// An overlay has opened or closed. The rest of the scroll does nothing.
    pub(super) fn let_go_of_scroll(&mut self) {
        if let Some(scroll) = &mut self.scroll {
            scroll.place = None;
        }
    }

    fn click(&mut self, x: u16, y: u16, screen: Rect) -> bool {
        let Some((column, row)) = ui::hit_test(&self.view, screen, x, y) else {
            return false;
        };
        let before = (self.view.selected_col, self.view.selected_row);
        self.view.select(column, row);
        before != (self.view.selected_col, self.view.selected_row)
    }

    fn place_at(&self, x: u16, y: u16, screen: Rect) -> Option<Place> {
        if let Some(modal) = self.view.active_modal() {
            return Some(Place::Overlay(modal));
        }
        let column = match ui::part_at(&self.view, screen, x, y) {
            Some(BoardPart::Details) => return Some(Place::Details),
            Some(BoardPart::Column(column)) => column,
            None => self.view.selected_col,
        };
        let column = self.view.columns().get(column).copied();
        column.map(Place::Column)
    }

    /// Whether nothing covers it. An overlay can also open by itself, such as the question
    /// after a sprint.
    fn is_on_top(&self, place: Place) -> bool {
        match (place, self.view.active_modal()) {
            (Place::Overlay(overlay), Some(modal)) => overlay == modal,
            (Place::Details, None) => self.view.show_details,
            (Place::Column(_), None) => true,
            _ => false,
        }
    }

    /// One event of a scroll, `step` down.
    fn go_on_with(&mut self, scroll: &mut Scroll, step: i8, now: Instant) -> bool {
        let Some(place) = scroll.place.filter(|place| self.is_on_top(*place)) else {
            return false;
        };
        let text = match place {
            Place::Details => {
                self.view.clamp_details_scroll();
                Some((&self.view.details_scroll, step))
            }
            Place::Overlay(overlay) => self.text_of(overlay, step),
            Place::Column(_) => None,
        };
        if let Some((offset, lines)) = text {
            return scroll_line(offset, lines.into(), &mut scroll.last_line);
        }

        let last = scroll.last_selection;
        if last.is_some_and(|last| now.saturating_duration_since(last) < SELECTION_INTERVAL) {
            return false;
        }
        let changed = match place {
            Place::Column(column) => {
                let columns = self.view.columns();
                let index = columns.iter().position(|it| *it == column);
                index.is_some_and(|index| self.view.step_in_column(index, step.into()))
            }
            Place::Overlay(overlay) => self.step_in_list(overlay, step.into()).is_some(),
            Place::Details => false,
        };
        if changed {
            scroll.last_selection = Some(now);
        }
        changed
    }

    /// The offset of the text in an overlay, and by how much it changes for `step` lines
    /// down. `None` for the others.
    fn text_of(&self, overlay: Modal, step: i8) -> Option<(&Cell<u16>, i8)> {
        let view = &self.view;
        let offset = match overlay {
            // The only one that counts from the bottom.
            Modal::Planner => return Some((&view.planner.scroll_back, -step)),
            Modal::PlannerPreview => &view.planner_preview.as_ref()?.scroll,
            Modal::Help => &view.help_scroll,
            Modal::SprintReview => &view.sprint_review.as_ref()?.scroll,
            Modal::Retro => &view.retro.as_ref()?.scroll,
            Modal::Standup => &view.standup.as_ref()?.scroll,
            Modal::ItemDetail => &view.item_detail.as_ref()?.scroll,
            Modal::PendingDone => &view.done_scroll,
            Modal::PromptPreview => &view.prompt_preview.as_ref()?.scroll,
            Modal::ReworkForm => &view.rework_form.as_ref()?.scroll,
            _ => return None,
        };
        Some((offset, step))
    }

    /// Select the row `step` rows down in the list of an overlay. `None` if it has no list,
    /// or if that is past its end: only the keys go on at the other one.
    fn step_in_list(&mut self, overlay: Modal, step: isize) -> Option<()> {
        let next = |row: usize, rows: usize| {
            let next = row.checked_add_signed(step);
            next.filter(|next| *next < rows)
        };
        let view = &mut self.view;
        match overlay {
            Modal::MovePicker => {
                let picker = view.move_picker.as_mut()?;
                picker.selected = next(picker.selected, picker.options.len())?;
            }
            Modal::BatchMove => {
                let picker = view.batch_move.as_mut()?;
                picker.selected = next(picker.selected, picker.options.len())?;
            }
            Modal::Dropdown => {
                let dropdown = view.dropdown.as_mut()?;
                dropdown.selected = next(dropdown.selected, dropdown.options.len())?;
            }
            Modal::Dependencies => {
                let picker = view.dependency_picker.as_mut()?;
                picker.selected = next(picker.selected, picker.shown().len())?;
            }
            Modal::SprintHistory => {
                let views = view.sprint_views();
                let history = view.sprint_history.as_mut()?;
                let row = views.iter().position(|view| *view == history.selected);
                history.selected = views[next(row.unwrap_or(0), views.len())?];
            }
            Modal::Boards => {
                let selected = view.selected_board()?.id();
                let row = view
                    .boards
                    .iter()
                    .position(|board| board.id() == selected)?;
                let selected = view.boards[next(row, view.boards.len())?].id();
                view.board_list = Some(BoardList { selected });
            }
            Modal::FollowUps => {
                next(view.selected_follow_up()?, view.listed_follow_ups().len())?;
                self.select_follow_up(step);
            }
            _ => return None,
        }
        Some(())
    }
}

/// Scroll a text by one line. Returns whether it moves.
///
/// Only drawing knows where the text ends, and brings back an offset past that. So if the
/// last line went the same way from the same offset, that was the end.
fn scroll_line(offset: &Cell<u16>, lines: i16, last_line: &mut Option<(u16, i16)>) -> bool {
    let before = offset.get();
    if last_line.replace((before, lines)) == Some((before, lines)) {
        return false;
    }
    scroll_by(offset, lines);
    offset.get() != before
}

#[cfg(test)]
mod tests {
    use crossterm::event::MouseEventKind::{
        Down, Drag, Moved, ScrollDown, ScrollLeft, ScrollRight, ScrollUp, Up,
    };
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;
    use crate::domain::Status;
    use crate::tui::app::test_support::*;
    use crate::tui::ui::status_text;

    const BACKLOG: usize = 0;
    const READY: usize = 1;
    const REVIEW: usize = 4;
    const DONE: usize = 5;

    const HEADER: (u16, u16) = (80, 1);
    const DETAILS: (u16, u16) = (80, 34);
    const FOOTER: (u16, u16) = (80, 39);

    /// A cell in the middle of a column, with or without a card there.
    fn over(column: usize) -> (u16, u16) {
        (column as u16 * 28 + 14, 20)
    }

    /// A board and a hand on its mouse. The time is in milliseconds.
    struct Desk {
        app: App,
        start: Instant,
    }

    impl Desk {
        /// Three items in Review and four in Done, and nothing in the columns between
        /// them and the Backlog.
        fn new(backlog: usize) -> Self {
            let mut app = test_app();
            let done = [
                Status::Ready,
                Status::InProgress,
                Status::Review,
                Status::Done,
            ];
            for (count, moves) in [(backlog, &done[..0]), (3, &done[..3]), (4, &done[..])] {
                for _ in 0..count {
                    let item = sample_new_item("work");
                    let item = app.store.create_item(app.board.id, &item, None);
                    let key = item.expect("item").key;
                    for status in moves {
                        let moved = app.store.move_item(app.board.id, &key, *status);
                        moved.expect("move");
                    }
                }
            }
            app.reload();
            let start = Instant::now();
            Self { app, start }
        }

        fn mouse(&mut self, kind: MouseEventKind, at: (u16, u16), time: u64) -> bool {
            let time = self.start + Duration::from_millis(time);
            turn_wheel(&mut self.app, kind, at, time)
        }

        fn press(&mut self, code: KeyCode) {
            self.app.handle_key(code, KeyModifiers::NONE);
        }

        /// The column and the row of the selected card.
        fn selected(&self) -> (usize, usize) {
            assert!(self.app.view.selected_item().is_some());
            (self.app.view.selected_col, self.app.view.selected_row)
        }

        fn detail_scroll(&self) -> u16 {
            let detail = self.app.view.item_detail.as_ref();
            detail.expect("the details").scroll.get()
        }
    }

    #[test]
    fn scrolling_in_a_column_never_leaves_it() {
        let mut desk = Desk::new(3);
        desk.app.view.select(DONE, 0);
        let mut time = 0;
        for (way, end) in [(ScrollDown, 3), (ScrollUp, 0)] {
            for _ in 0..20 {
                // As a trackpad sends them for fingers that do not move quite straight.
                for kind in [way, ScrollLeft, way, ScrollRight] {
                    time += 15;
                    let before = desk.selected();
                    let changed = desk.mouse(kind, over(DONE), time);
                    assert_eq!(desk.selected().0, DONE);
                    assert_eq!(changed, desk.selected() != before);
                    assert!(!changed || kind == way, "{kind:?}");
                }
            }
            assert_eq!(desk.selected(), (DONE, end));
        }
    }

    #[test]
    fn the_wheel_scrolls_the_column_under_the_pointer() {
        let mut desk = Desk::new(3);
        desk.app.view.select(BACKLOG, 2);
        assert!(desk.mouse(ScrollDown, over(DONE), 0));
        assert_eq!(desk.selected(), (DONE, 1));
        assert!(desk.mouse(ScrollDown, over(DONE), 50));
        assert_eq!(desk.selected(), (DONE, 2));

        // Each column goes on from the card that was selected there.
        for _ in BACKLOG..DONE {
            desk.press(KeyCode::Char('h'));
        }
        assert_eq!(desk.selected(), (BACKLOG, 2));
        assert!(desk.mouse(ScrollUp, over(DONE), 1000));
        assert_eq!(desk.selected(), (DONE, 1));
        assert!(desk.mouse(ScrollDown, over(BACKLOG), 2000));
        assert_eq!(desk.selected(), (BACKLOG, 2), "it is the last one");
    }

    #[test]
    fn a_scroll_stays_in_the_column_where_it_began() {
        let mut desk = Desk::new(3);
        for (at, time, selected) in [
            (DONE, 0, (DONE, 1)),
            (REVIEW, 100, (DONE, 2)),
            (BACKLOG, 399, (DONE, 3)),
            // At the end it still goes on.
            (REVIEW, 698, (DONE, 3)),
            // After a pause it is another one.
            (REVIEW, 998, (REVIEW, 1)),
            (DONE, 1100, (REVIEW, 2)),
        ] {
            desk.mouse(ScrollDown, over(at), time);
            assert_eq!(desk.selected(), selected, "{time}");
        }

        // What goes sideways is part of it as well.
        desk.mouse(ScrollLeft, over(DONE), 1300);
        desk.mouse(ScrollUp, over(DONE), 1500);
        assert_eq!(desk.selected(), (REVIEW, 1));
    }

    #[test]
    fn a_scroll_ends_with_the_column_where_it_began() {
        let mut desk = Desk::new(3);
        desk.app.view.toggle_cancelled();
        for _ in 0..2 {
            let item = sample_new_item("work");
            let item = desk.app.store.create_item(desk.app.board.id, &item, None);
            let key = item.expect("item").key;
            let moved = desk
                .app
                .store
                .move_item(desk.app.board.id, &key, Status::Cancelled);
            moved.expect("move");
        }
        desk.app.reload();
        assert!(desk.mouse(ScrollDown, (165, 20), 0));
        assert_eq!(desk.selected(), (6, 1));
        desk.press(KeyCode::Char('C'));
        let selected = desk.selected();
        assert_eq!(selected.0, DONE);
        assert!(!desk.mouse(ScrollDown, (165, 20), 100));
        assert_eq!(desk.selected(), selected);
    }

    #[test]
    fn the_rest_of_a_scroll_does_nothing_to_what_has_opened_or_closed() {
        let mut desk = Desk::new(3);
        assert!(desk.mouse(ScrollDown, over(DONE), 0));
        desk.press(KeyCode::Enter);
        for time in [100, 399, 698] {
            assert!(!desk.mouse(ScrollDown, over(DONE), time), "{time}");
        }
        assert_eq!(desk.detail_scroll(), 0);
        for line in 1..=2 {
            assert!(desk.mouse(ScrollDown, over(DONE), 998));
            assert_eq!(desk.detail_scroll(), line);
        }

        // The same kind of overlay again, for another item.
        for key in [KeyCode::Esc, KeyCode::Up, KeyCode::Enter] {
            desk.press(key);
        }
        assert!(!desk.mouse(ScrollDown, over(DONE), 1100));
        assert_eq!(desk.detail_scroll(), 0);

        assert!(desk.mouse(ScrollDown, over(DONE), 2000));
        desk.press(KeyCode::Esc);
        assert!(!desk.mouse(ScrollDown, over(DONE), 2100));
        assert_eq!(desk.selected(), (DONE, 0));
        assert!(desk.mouse(ScrollDown, over(DONE), 2400));
        assert_eq!(desk.selected(), (DONE, 1));

        // Some open by themselves.
        desk.app.view.help_open = true;
        assert!(!desk.mouse(ScrollDown, over(DONE), 2500));
        assert_eq!(desk.app.view.help_scroll.get(), 0);
        assert_eq!(desk.selected(), (DONE, 1));
    }

    #[test]
    fn the_selection_moves_one_card_in_50_ms_at_most() {
        let mut desk = Desk::new(30);
        // One notch of a wheel.
        let notch = [0; 4].map(|time| desk.mouse(ScrollDown, over(BACKLOG), time));
        assert_eq!(notch, [true, false, false, false]);
        assert_eq!(desk.selected(), (BACKLOG, 1));

        let events = (1000..=2000).step_by(8);
        let moves: Vec<u64> = events
            .filter(|time| desk.mouse(ScrollDown, over(BACKLOG), *time))
            .collect();
        assert!(moves.windows(2).all(|it| it[1] - it[0] >= 50), "{moves:?}");
        assert_eq!(desk.selected(), (BACKLOG, 1 + moves.len()));
        // An event comes every 8 ms, so every seventh one is the first after 50 ms.
        assert_eq!(moves.len(), 18, "{moves:?}");

        // Nothing is left over.
        assert!(desk.mouse(ScrollUp, over(BACKLOG), 5000));
        assert_eq!(desk.selected(), (BACKLOG, moves.len()));
    }

    #[test]
    fn what_came_while_the_board_was_busy_still_belongs_to_the_scroll() {
        let mut desk = Desk::new(3);
        let start = desk.start;
        let mut read = |kind, at: (u16, u16), after, read| {
            let mouse = MouseEvent {
                kind,
                column: at.0,
                row: at.1,
                modifiers: KeyModifiers::NONE,
            };
            let came = Came {
                after: start + Duration::from_millis(after),
                read: start + Duration::from_millis(read),
            };
            desk.app.handle_mouse(mouse, came, SCREEN);
            desk.selected()
        };
        assert_eq!(read(ScrollDown, over(DONE), 0, 0), (DONE, 1));
        // A reload took more than a second. What had to wait is not made up for.
        for time in [1200, 1201, 1202] {
            assert_eq!(read(ScrollDown, over(REVIEW), 10, time), (DONE, 2));
        }
        assert_eq!(read(ScrollDown, over(REVIEW), 1300, 1300), (DONE, 3));
        // The human stopped before the board got busy.
        assert_eq!(read(ScrollDown, over(REVIEW), 1600, 2600), (REVIEW, 1));
    }

    #[test]
    fn outside_the_columns_the_wheel_scrolls_the_details_or_the_current_column() {
        let mut desk = Desk::new(3);
        desk.app.view.select(REVIEW, 0);
        desk.press(KeyCode::Char('i'));
        for (at, time) in [(HEADER, 0), (FOOTER, 1000)] {
            assert!(desk.mouse(ScrollDown, at, time));
        }
        assert_eq!(desk.selected(), (REVIEW, 2));

        // All that come at once count, like those over any other text.
        assert!(!desk.mouse(ScrollUp, DETAILS, 2000));
        for scroll in 1..=4 {
            assert!(desk.mouse(ScrollDown, DETAILS, 2000));
            assert_eq!(desk.app.view.details_scroll.get(), scroll);
        }
        // Also once the pointer is over a column.
        assert!(desk.mouse(ScrollUp, over(DONE), 2100));
        assert_eq!(desk.app.view.details_scroll.get(), 3);
        assert_eq!(desk.selected(), (REVIEW, 2));

        // Without the panel there is a column.
        desk.press(KeyCode::Char('i'));
        assert!(!desk.mouse(ScrollUp, DETAILS, 2200), "it is hidden");
        assert!(!desk.mouse(ScrollUp, DETAILS, 3000), "Blocked is empty");
        assert_eq!(desk.app.view.details_scroll.get(), 0);
    }

    #[test]
    fn an_empty_column_leaves_the_selection_where_it_is() {
        let mut desk = Desk::new(3);
        desk.app.view.select(BACKLOG, 1);
        for (kind, time) in [(ScrollDown, 0), (ScrollUp, 100), (ScrollDown, 1000)] {
            assert!(!desk.mouse(kind, over(READY), time));
            assert_eq!(desk.selected(), (BACKLOG, 1));
        }
    }

    #[test]
    fn scrolling_while_typing_a_filter_is_a_choice_of_the_human() {
        let mut desk = Desk::new(3);
        for key in "/s-".chars() {
            desk.press(KeyCode::Char(key));
        }
        assert!(desk.mouse(ScrollDown, over(REVIEW), 0));
        assert_eq!(desk.selected(), (REVIEW, 1));
        assert!(desk.app.view.filter_mode);
        assert_eq!(desk.app.view.filter, "s-");

        // It is what a filter without a match returns to.
        desk.press(KeyCode::Char('x'));
        assert!(desk.app.view.selected_item().is_none());
        assert!(!desk.mouse(ScrollDown, over(DONE), 1000), "nothing is left");
        for _ in 0..2 {
            desk.press(KeyCode::Esc);
        }
        assert_eq!(desk.app.view.filter, "");
        assert_eq!(desk.selected(), (REVIEW, 1));
    }

    #[test]
    fn the_wheel_leaves_the_result_of_the_last_action() {
        let mut desk = Desk::new(3);
        desk.app.view.error(status_text!("no item selected"));
        assert!(desk.mouse(ScrollDown, over(DONE), 0));
        assert_eq!(desk.app.view.status, "no item selected");
        assert!(desk.app.view.status_is_error);
        desk.press(KeyCode::Char('k'));
        assert_eq!(desk.app.view.status, "");
    }

    #[test]
    fn only_what_changes_something_is_drawn() {
        let mut desk = Desk::new(3);
        let left = MouseButton::Left;
        let events = [
            (Moved, over(DONE)),
            (Up(left), over(DONE)),
            (Drag(left), over(DONE)),
            (Down(MouseButton::Right), over(DONE)),
            (ScrollLeft, over(DONE)),
            (ScrollRight, over(DONE)),
            (ScrollUp, over(BACKLOG)),
            // Between the cards and the frame.
            (Down(left), (over(DONE).0, 37)),
        ];
        for (second, (kind, at)) in (0..).zip(events) {
            assert!(!desk.mouse(kind, at, second * 1000), "{kind:?}");
            assert_eq!(desk.selected(), (BACKLOG, 0));
        }
        let first_card = (over(DONE).0, 4);
        assert!(desk.mouse(Down(left), first_card, 0));
        assert_eq!(desk.selected(), (DONE, 0));
        assert!(!desk.mouse(Down(left), first_card, 0), "it is selected");
    }
}
