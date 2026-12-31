//! The mouse: a click selects what is under the pointer, a double click opens the card or
//! expands the column there, and the wheel scrolls what is under the pointer.
//!
//! Neither the wheel nor a single click is a key. They leave the result of the last action on
//! the screen, and the wheel also leaves the question whether to discard what was entered.

use std::cell::Cell;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use super::App;
use super::targets::{FormField, Target, Targets};
use super::view::{BoardColumn, BoardList, BoardView, Modal, SprintView, scroll_by};
use crate::service::retro::ProposedAction;
use crate::tui::input::Came;
use crate::tui::ui::{self, BoardPart};

/// Two clicks at the same place are a double click if they are no further apart than this.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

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

/// A click that selected something. The next one may make it a double click.
#[derive(Debug)]
pub(super) struct Click {
    x: u16,
    y: u16,
    at: Instant,
    target: Target,
    /// What was where when the human clicked. Selecting a card that is cut off at the bottom
    /// scrolls its column, and the second click still means the card that was there before.
    targets: Targets,
    selected: Selected,
}

impl Click {
    /// Whether a click at this place, which did not come before `after`, makes it a double
    /// click. The hand may move by a cell between them, but not to another card or entry.
    fn is_repeated(&self, x: u16, y: u16, after: Instant) -> bool {
        let is_near = self.x.abs_diff(x) <= 1 && self.y.abs_diff(y) <= 1;
        let is_soon = after.saturating_duration_since(self.at) <= DOUBLE_CLICK;
        let is_same = match (self.target, self.targets.at(x, y)) {
            // Just past its edge, where nothing else can be meant.
            (_, None) | (Target::Card(..), Some(Target::Column(_))) => true,
            (target, there) => there == Some(target),
        };
        is_near && is_soon && is_same
    }
}

/// What Enter is for: a card, an entry or a field, and the overlay that it is in. A reload
/// can change the place of an entry, so whatever has an id goes by that.
#[derive(Debug, PartialEq)]
struct Selected(Option<Modal>, Option<Selection>);

#[derive(Debug, PartialEq)]
enum Selection {
    /// The column, and the item in it if it has any.
    Card(usize, Option<i64>),
    Row(usize),
    /// A board, an item or a Follow-up.
    Id(i64),
    /// It has no id, and a draft can come in at any time. So another one in its place, or a
    /// changed mark, is not what the human clicked on.
    Action(ProposedAction),
    SprintView(SprintView),
    Field(FormField),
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
            MouseEventKind::Down(MouseButton::Left) => return self.click(x, y, came),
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
        if changed {
            // Something else is under the pointer now, also where the selection stays.
            self.last_click = None;
        }
        changed
    }

    /// An overlay has opened or closed. The rest of the scroll does nothing.
    pub(super) fn let_go_of_scroll(&mut self) {
        if let Some(scroll) = &mut self.scroll {
            scroll.place = None;
        }
    }

    /// The left button is pressed. The second press of a double click acts on what the first
    /// one selected, and a third one is a new click.
    fn click(&mut self, x: u16, y: u16, came: Came) -> bool {
        let last = self.last_click.take();
        if let Some(last) = last
            && last.is_repeated(x, y, came.after)
            && last.selected == self.view.selected()
        {
            return self.double_click(last.target);
        }
        let targets = self.view.targets.borrow().clone();
        let Some(target) = targets.at(x, y) else {
            return false;
        };
        let changed = self.view.select_target(target);
        self.last_click = Some(Click {
            x,
            y,
            at: came.read,
            target,
            targets,
            selected: self.view.selected(),
        });
        changed
    }

    /// Do what Enter does for `target`, which is selected already.
    fn double_click(&mut self, target: Target) -> bool {
        let key = match (target, self.view.active_modal()) {
            // Not for the card that is selected there: the pointer is somewhere else.
            (Target::Column(column), _) => {
                self.view.toggle_expand_column(column);
                return true;
            }
            (Target::Card(..), _) => {
                // While a filter is typed, the first Enter only ends that.
                self.view.filter_mode = false;
                KeyCode::Enter
            }
            // Enter does not choose in these lists, but Space does.
            (Target::Entry(_), Some(Modal::Dependencies | Modal::Retro)) => KeyCode::Char(' '),
            (Target::Entry(_), Some(Modal::FollowUps)) => return false,
            (Target::Field(field), _) if field.is_typed_into() => return false,
            (Target::Entry(_) | Target::Field(_), _) => KeyCode::Enter,
        };
        self.handle_key(key, KeyModifiers::NONE);
        true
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
            Modal::Away => &view.away.as_ref()?.scroll,
            Modal::ReworkForm => &view.rework_form.as_ref()?.scroll,
            _ => return None,
        };
        Some((offset, step))
    }

    /// Select the entry `step` rows down in the list of an overlay. `None` if it has no
    /// list, or if that is past its end: only the keys go on at the other one.
    fn step_in_list(&mut self, overlay: Modal, step: isize) -> Option<()> {
        let (row, rows) = self.view.list_in(overlay)?;
        let next = row.checked_add_signed(step)?;
        (next < rows).then(|| self.view.select_entry(overlay, next))?
    }
}

impl BoardView {
    /// The selected row of the list in an overlay, and how many it has. `None` if the
    /// overlay has no list, or nothing in it.
    fn list_in(&self, overlay: Modal) -> Option<(usize, usize)> {
        Some(match overlay {
            Modal::MovePicker => {
                let picker = self.move_picker.as_ref()?;
                (picker.selected, picker.options.len())
            }
            Modal::BatchMove => {
                let picker = self.batch_move.as_ref()?;
                (picker.selected, picker.options.len())
            }
            Modal::Dropdown => {
                let dropdown = self.dropdown.as_ref()?;
                (dropdown.selected, dropdown.options.len())
            }
            Modal::Dependencies => {
                let picker = self.dependency_picker.as_ref()?;
                (picker.selected, picker.shown().len())
            }
            Modal::Machines => {
                let picker = self.machine_picker.as_ref()?;
                (picker.selected, picker.choices().len())
            }
            Modal::SprintHistory => {
                let selected = self.sprint_history.as_ref()?.selected;
                let views = self.sprint_views();
                let row = views.iter().position(|view| *view == selected);
                (row.unwrap_or(0), views.len())
            }
            Modal::Boards => {
                let selected = self.selected_board()?.id();
                let mut boards = self.boards.iter();
                let row = boards.position(|board| board.id() == selected)?;
                (row, self.boards.len())
            }
            Modal::FollowUps => (self.selected_follow_up()?, self.listed_follow_ups().len()),
            Modal::Retro => {
                let retro = self.retro.as_ref()?;
                (retro.selected_action, retro.work.notes.actions.len())
            }
            _ => return None,
        })
    }

    /// Select the entry in this row of the list in an overlay. `None` if there is none.
    fn select_entry(&mut self, overlay: Modal, row: usize) -> Option<()> {
        let (_, rows) = self.list_in(overlay)?;
        if row >= rows {
            return None;
        }
        match overlay {
            Modal::MovePicker => self.move_picker.as_mut()?.selected = row,
            Modal::BatchMove => self.batch_move.as_mut()?.selected = row,
            Modal::Dropdown => self.dropdown.as_mut()?.selected = row,
            Modal::Dependencies => self.dependency_picker.as_mut()?.selected = row,
            Modal::Machines => self.machine_picker.as_mut()?.selected = row,
            Modal::SprintHistory => {
                let selected = self.sprint_views()[row];
                self.sprint_history.as_mut()?.selected = selected;
            }
            Modal::Boards => {
                let selected = self.boards[row].id();
                self.board_list = Some(BoardList { selected });
            }
            Modal::FollowUps => {
                let id = self.listed_follow_ups()[row].id;
                self.show_follow_up(id);
            }
            Modal::Retro => self.retro.as_mut()?.select_action(row),
            _ => return None,
        }
        Some(())
    }

    /// Select what the human clicks on. Returns whether there is anything new to draw.
    fn select_target(&mut self, target: Target) -> bool {
        let before = self.selected();
        let mut changed = false;
        match target {
            Target::Card(column, row) => self.select(column, row),
            Target::Column(column) => self.choose_column(column),
            Target::Entry(row) => {
                let overlay = self.active_modal();
                overlay.and_then(|overlay| self.select_entry(overlay, row));
                // Even the selected one comes into view as a whole.
                changed = matches!(overlay, Some(Modal::FollowUps | Modal::Retro));
            }
            Target::Field(field) => {
                self.focus(field);
                // As with a key, the human goes on with the form.
                changed = std::mem::take(&mut self.asks_to_discard);
            }
        }
        changed || self.selected() != before
    }

    fn focus(&mut self, field: FormField) -> Option<()> {
        match field {
            FormField::Start(field) => self.start_form.as_mut()?.field = field,
            FormField::Link(field) => self.link_form.as_mut()?.field = field,
            FormField::Rework(field) => self.rework_form.as_mut()?.field = field,
            FormField::NewItem(field) => self.new_item.as_mut()?.field = field,
            FormField::Sprint(field) => self.sprint_form.as_mut()?.field = field,
            FormField::SprintEdit(field) => self.sprint_edit_form.as_mut()?.field = field,
        }
        Some(())
    }

    fn selected(&self) -> Selected {
        let modal = self.active_modal();
        let selection = match modal {
            None => {
                let item = self.selected_item().map(|item| item.id);
                Some(Selection::Card(self.selected_col, item))
            }
            Some(modal) => self.selected_in(modal),
        };
        Selected(modal, selection)
    }

    fn selected_in(&self, overlay: Modal) -> Option<Selection> {
        let field = match overlay {
            Modal::StartForm => FormField::Start(self.start_form.as_ref()?.field),
            Modal::LinkForm => FormField::Link(self.link_form.as_ref()?.field),
            Modal::ReworkForm => FormField::Rework(self.rework_form.as_ref()?.field),
            Modal::NewItem => FormField::NewItem(self.new_item.as_ref()?.field),
            Modal::SprintForm => FormField::Sprint(self.sprint_form.as_ref()?.field),
            Modal::SprintEditForm => FormField::SprintEdit(self.sprint_edit_form.as_ref()?.field),
            _ => {
                let (row, _) = self.list_in(overlay)?;
                return Some(match overlay {
                    Modal::Boards => Selection::Id(self.boards[row].id()),
                    Modal::FollowUps => Selection::Id(self.listed_follow_ups()[row].id),
                    Modal::Dependencies => {
                        let shown = self.dependency_picker.as_ref()?.shown();
                        Selection::Id(shown.get(row)?.id)
                    }
                    Modal::Retro => {
                        let actions = &self.retro.as_ref()?.work.notes.actions;
                        Selection::Action(actions.get(row)?.clone())
                    }
                    Modal::SprintHistory => Selection::SprintView(self.sprint_views()[row]),
                    _ => Selection::Row(row),
                });
            }
        };
        Some(Selection::Field(field))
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
    use super::*;
    use crate::domain::Status;
    use crate::tui::app::test_support::*;
    use crate::tui::ui::status_text;
    use crossterm::event::MouseEventKind::{
        Down, Drag, Moved, ScrollDown, ScrollLeft, ScrollRight, ScrollUp, Up,
    };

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

        fn click(&mut self, at: (u16, u16), time: u64) -> bool {
            let time = self.start + Duration::from_millis(time);
            click_on(&mut self.app, SCREEN, at, time)
        }

        /// The cells of a card on the screen, one in each of its lines.
        fn card(&self, column: usize, row: usize) -> Vec<(u16, u16)> {
            cells_of(&self.app, Target::Card(column, row), over(column).0)
        }

        /// Every cell on the screen that hits `target`.
        fn cells(&self, target: Target) -> Vec<(u16, u16)> {
            let _ = cells_of(&self.app, target, 0);
            let targets = self.app.view.targets.borrow();
            let mut cells = Vec::new();
            for y in 0..SCREEN.height {
                for x in 0..SCREEN.width {
                    if targets.at(x, y) == Some(target) {
                        cells.push((x, y));
                    }
                }
            }
            cells
        }

        /// A cell at row `y` that hits `target`.
        fn at(&self, target: Target, y: u16) -> (u16, u16) {
            let cells = self.cells(target);
            let cell = cells.into_iter().find(|(_, row)| *row == y);
            cell.unwrap_or_else(|| panic!("no {target:?} at row {y}"))
        }

        /// The visible columns, by their places in `view.columns()`.
        fn visible(&self) -> Vec<usize> {
            let columns = self.app.view.visible_columns();
            columns.into_iter().map(|(index, _)| index).collect()
        }

        /// The key of the item whose details are open, which is the only overlay then.
        fn opened(&self) -> Option<&str> {
            let detail = self.app.view.item_detail.as_ref();
            assert_eq!(self.app.view.open_modals().len(), detail.iter().count());
            detail.map(|detail| detail.item.key.as_str())
        }

        fn selected_key(&self) -> &str {
            &self.app.view.selected_item().expect("a card").key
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
            // It has no card for the selection that is there already.
            (Down(left), over(BACKLOG)),
            (Down(left), HEADER),
            (Down(left), FOOTER),
        ];
        // Drawn, so that a click could hit something.
        desk.card(BACKLOG, 0);
        for (second, (kind, at)) in (0..).zip(events) {
            assert!(!desk.mouse(kind, at, second * 1000), "{kind:?}");
            assert_eq!(desk.selected(), (BACKLOG, 0));
        }
        let first_card = (over(DONE).0, 4);
        assert!(desk.click(first_card, 0));
        assert_eq!(desk.selected(), (DONE, 0));
        assert!(!desk.click(first_card, 1000), "it is selected");
    }

    /// The title of a column.
    fn title(column: usize) -> (u16, u16) {
        (over(column).0, 3)
    }

    /// Below the last card of a column with a few of them.
    fn blank(column: usize) -> (u16, u16) {
        (over(column).0, 30)
    }

    #[test]
    fn a_click_beside_the_cards_returns_to_the_one_selected_there_last() {
        for place in [title, blank] {
            let mut desk = Desk::new(3);
            desk.app.view.select(DONE, 2);
            desk.app.view.select(REVIEW, 1);
            desk.app.view.select(BACKLOG, 1);
            let mut time = 0;
            for selected in [(DONE, 2), (REVIEW, 1), (BACKLOG, 1), (DONE, 2)] {
                time += 1000;
                assert!(desk.click(place(selected.0), time));
                assert_eq!(desk.selected(), selected);
                // It is there already.
                time += 1000;
                assert!(!desk.click(place(selected.0), time));
                assert_eq!(desk.selected(), selected);
            }

            // One without a card gets the focus as well, and the way back is the same.
            assert!(desk.click(place(READY), 10_000));
            assert_eq!(desk.app.view.selected_col, READY);
            assert!(desk.app.view.selected_item().is_none());
            assert!(desk.click(place(READY + 1), 10_100), "next to it");
            assert_eq!(desk.app.view.selected_col, READY + 1);
            assert!(desk.click(place(DONE), 11_000));
            assert_eq!(desk.selected(), (DONE, 2));
        }
    }

    #[test]
    fn two_clicks_beside_the_cards_expand_and_restore_the_column() {
        let mut desk = Desk::new(3);
        let review = Target::Column(REVIEW);
        let at = desk.at(review, 3);
        assert!(desk.click(at, 0), "the first click selects the column");
        assert_eq!(desk.selected().0, REVIEW);
        assert_eq!(desk.app.view.expanded_column(), None);
        assert!(desk.click(at, 100), "the second click expands it");
        assert_eq!(
            desk.app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Review))
        );
        assert_eq!(desk.visible(), [3, 4, 5]);
        assert_eq!(desk.app.view.active_modal(), None);

        // Two more clicks restore all columns.
        desk.click(desk.at(review, 3), 1000);
        desk.click(desk.at(review, 3), 1100);
        assert_eq!(desk.app.view.expanded_column(), None);
        assert_eq!(desk.visible(), [0, 1, 2, 3, 4, 5]);

        // The blank place below the cards does the same.
        let done = Target::Column(DONE);
        let at = desk.at(done, 30);
        desk.click(at, 2000);
        desk.click(at, 2100);
        assert_eq!(
            desk.app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Done))
        );
        assert_eq!(desk.visible(), [3, 4, 5]);

        // A click on the next column moves there; the next one expands it.
        let review = desk.at(Target::Column(REVIEW), 3);
        desk.click(review, 3000);
        assert_eq!(
            desk.app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Done))
        );
        desk.click(review, 3100);
        assert_eq!(
            desk.app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Review))
        );
        assert_eq!(desk.app.view.active_modal(), None);
    }

    #[test]
    fn a_card_next_to_an_expanded_column_opens_and_selects_without_changing_it() {
        let mut desk = Desk::new(3);
        // Review is expanded: Blocked, Review and Done are on the screen.
        let at = desk.at(Target::Column(REVIEW), 3);
        desk.click(at, 0);
        desk.click(at, 100);
        assert_eq!(
            desk.app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Review))
        );

        // One click on a card of the neighbour only selects it.
        let review_widths = desk.app.view.visible_columns();
        let card = desk.cells(Target::Card(DONE, 1))[0];
        assert!(desk.click(card, 1000));
        assert_eq!(desk.selected(), (DONE, 1));
        assert_eq!(
            desk.app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Review))
        );
        assert_eq!(desk.app.view.visible_columns(), review_widths);
        // The card is still where the hand clicked.
        assert!(desk.cells(Target::Card(DONE, 1)).contains(&card));
        let key = desk.selected_key().to_string();

        // A double click on it opens its details, and the column stays expanded.
        desk.click(card, 2000);
        assert_eq!(desk.opened(), None);
        desk.click(card, 2100);
        assert_eq!(desk.opened(), Some(key.as_str()));
        desk.press(KeyCode::Esc);
        assert_eq!(
            desk.app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Review))
        );
    }

    #[test]
    fn clicks_and_the_wheel_act_on_the_column_under_the_pointer_while_one_is_expanded() {
        let mut desk = Desk::new(3);
        let at = desk.at(Target::Column(DONE), 3);
        desk.click(at, 0);
        desk.click(at, 100);
        assert_eq!(
            desk.app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Done))
        );
        assert_eq!(desk.visible(), [3, 4, 5]);
        assert_eq!(desk.selected(), (DONE, 0));

        // The wheel over the expanded column scrolls it.
        assert!(desk.mouse(ScrollDown, (100, 20), 1000));
        assert_eq!(desk.selected(), (DONE, 1));
        assert_eq!(
            desk.app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Done))
        );

        // Over the neighbour it moves the selection there, and keeps the expansion.
        assert!(desk.mouse(ScrollDown, (40, 20), 2000));
        assert_eq!(desk.selected().0, REVIEW);
        assert_eq!(
            desk.app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Done))
        );
        assert_eq!(desk.visible(), [3, 4, 5]);

        // A card of the neighbour comes under the pointer and is selected.
        let card = desk.cells(Target::Card(REVIEW, 2))[0];
        assert!(desk.click(card, 3000));
        assert_eq!(desk.selected(), (REVIEW, 2));
        assert_eq!(
            desk.app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Done))
        );

        // So is the frame of the expanded column.
        let card = desk.cells(Target::Card(DONE, 3))[0];
        assert!(desk.click(card, 4000));
        assert_eq!(desk.selected(), (DONE, 3));
        assert_eq!(
            desk.app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Done))
        );
    }

    #[test]
    fn two_clicks_on_a_card_open_its_details() {
        let place = |(x, y): (u16, u16), right: i16, down: i16| {
            (
                x.saturating_add_signed(right),
                y.saturating_add_signed(down),
            )
        };
        for (right, down, apart, opens) in [
            (0, 0, 0, true),
            (0, 0, 400, true),
            (0, 0, 401, false),
            // The hand is not quite still.
            (1, 0, 100, true),
            (-1, 1, 100, true),
            (2, 0, 100, false),
        ] {
            let case = format!("{right} right, {down} down, {apart} ms");
            let mut desk = Desk::new(3);
            let at = desk.card(DONE, 1)[0];
            assert!(desk.click(at, 1000));
            assert_eq!((desk.selected(), desk.opened()), ((DONE, 1), None));
            let key = desk.selected_key().to_string();
            assert_eq!(
                desk.click(place(at, right, down), 1000 + apart),
                opens,
                "{case}"
            );
            assert_eq!(desk.selected(), (DONE, 1), "{case}");
            assert_eq!(desk.opened(), opens.then_some(key.as_str()), "{case}");
        }
    }

    #[test]
    fn a_card_that_is_selected_already_opens_with_two_clicks_as_well() {
        let mut desk = Desk::new(3);
        let at = desk.card(BACKLOG, 0)[0];
        assert!(!desk.click(at, 0));
        assert!(desk.click(at, 100));
        assert_eq!(desk.opened(), Some("S-1"));
    }

    #[test]
    fn further_clicks_do_not_close_what_the_second_one_opened() {
        let mut desk = Desk::new(3);
        let at = desk.card(BACKLOG, 1)[0];
        for (time, opened) in [
            (0, None),
            (100, Some("S-2")),
            (200, Some("S-2")),
            (300, Some("S-2")),
            (400, Some("S-2")),
        ] {
            desk.click(at, time);
            assert_eq!(desk.opened(), opened, "{time}");
        }

        // Once it is closed, the first click is a first click again.
        desk.press(KeyCode::Esc);
        desk.click(at, 500);
        assert_eq!(desk.opened(), None);
        desk.click(at, 600);
        assert_eq!(desk.opened(), Some("S-2"));
    }

    #[test]
    fn two_clicks_on_two_cards_only_select() {
        let mut desk = Desk::new(3);
        let (first, second) = (desk.card(BACKLOG, 1), desk.card(BACKLOG, 2));
        // The last line of one is right above the first line of the other.
        let border = [first[first.len() - 1], second[0]];
        assert_eq!(border[0].1 + 1, border[1].1);
        for (start, clicks) in [(0, border), (1000, [first[0], desk.card(DONE, 0)[0]])] {
            desk.click(clicks[0], start);
            assert_eq!(desk.selected(), (BACKLOG, 1));
            desk.click(clicks[1], start + 50);
            assert_ne!(desk.selected(), (BACKLOG, 1));
            assert_eq!(desk.opened(), None);
        }
        // The second one counts as the first of the next two.
        desk.click(border[1], 2000);
        desk.click(border[0], 2050);
        desk.click(border[0], 2100);
        assert_eq!(desk.opened(), Some("S-2"));
    }

    /// The first click brings all of the card into view, so another one is at that place
    /// when the second click comes.
    #[test]
    fn two_clicks_on_a_card_that_is_cut_off_open_that_one() {
        for down in [0, 1] {
            let mut desk = Desk::new(0);
            for _ in 0..30 {
                let item = sample_new_item("a title that is too long for one line of its card");
                let item = desk.app.store.create_item(desk.app.board.id, &item, None);
                item.expect("item");
            }
            desk.app.reload();
            let whole = desk.card(BACKLOG, 0).len();
            let rows = (0..30).filter(|row| !desk.card(BACKLOG, *row).is_empty());
            let last = rows.last().expect("a card");
            let cut = desk.card(BACKLOG, last);
            assert!(cut.len() < whole, "{cut:?} of {whole} lines");
            let (x, y) = cut[cut.len() - 1];

            assert!(desk.click((x, y), 0));
            assert_eq!(desk.selected(), (BACKLOG, last));
            let key = desk.selected_key().to_string();
            assert_eq!(desk.card(BACKLOG, last).len(), whole, "it has scrolled in");
            desk.click((x, y + down), 100);
            assert_eq!(desk.opened(), Some(key.as_str()), "{down} down");
        }
    }

    #[test]
    fn two_clicks_in_a_list_change_the_item_as_its_key_does() {
        let entry = |desk: &Desk, row: usize| cells_of(&desk.app, Target::Entry(row), 80)[0];
        let mut desk = Desk::new(3);
        desk.press(KeyCode::Char('m'));
        let options = &desk
            .app
            .view
            .move_picker
            .as_ref()
            .expect("the list")
            .options;
        let ready = options.iter().position(|status| *status == Status::Ready);
        let at = entry(&desk, ready.expect("the option"));
        desk.click(at, 0);
        assert_eq!(desk.app.view.active_modal(), Some(Modal::MovePicker));
        desk.click(at, 100);
        assert_eq!(desk.app.view.active_modal(), None);
        let item = |desk: &Desk, key: &str| {
            let item = desk.app.store.get_item(desk.app.board.id, key);
            item.expect("read").expect("the item")
        };
        assert_eq!(item(&desk, "S-1").status, Status::Ready);
        desk.app.reload();

        // The dependencies stay open, and two more clicks take it away again.
        desk.app.view.select(BACKLOG, 0);
        let selected = desk.app.view.selected_item().expect("a card").id;
        desk.press(KeyCode::Char('a'));
        let at = entry(&desk, 1);
        let picker = desk.app.view.dependency_picker.as_ref().expect("the list");
        let other = picker.shown()[1].id;
        for (time, expected) in [(1000, vec![other]), (2000, vec![])] {
            desk.click(at, time);
            desk.click(at, time + 100);
            assert_eq!(desk.app.view.active_modal(), Some(Modal::Dependencies));
            let dependencies = desk.app.view.dependencies.get(&selected);
            assert_eq!(dependencies.cloned().unwrap_or_default(), expected);
        }
    }

    #[test]
    fn a_double_click_is_for_the_item_and_not_for_its_place() {
        let mut desk = Desk::new(3);
        let at = desk.card(BACKLOG, 1)[0];
        desk.click(at, 0);
        // Something more important comes in above it.
        let mut item = sample_new_item("urgent");
        item.priority = 1;
        let board = desk.app.board.id;
        desk.app
            .store
            .create_item(board, &item, None)
            .expect("item");
        desk.app.reload();
        assert_eq!(desk.selected(), (BACKLOG, 2));
        desk.click(at, 100);
        assert_eq!(desk.opened(), Some("S-2"));
        desk.press(KeyCode::Esc);

        // Now it goes away itself.
        let at = desk.card(BACKLOG, 2)[0];
        desk.click(at, 1000);
        let moved = desk.app.store.move_item(board, "S-2", Status::Ready);
        moved.expect("move");
        desk.app.reload();
        desk.click(at, 1100);
        assert_eq!((desk.selected_key(), desk.opened()), ("S-3", None));
    }

    #[test]
    fn a_key_or_the_wheel_between_two_clicks_makes_them_two() {
        let mut desk = Desk::new(3);
        let at = desk.card(DONE, 0)[0];
        desk.click(at, 0);
        desk.press(KeyCode::Char('i'));
        desk.click(at, 100);
        assert_eq!(desk.opened(), None);

        desk.click(at, 1000);
        assert!(desk.mouse(ScrollDown, over(DONE), 1050));
        assert_eq!(desk.selected(), (DONE, 1));
        desk.click(at, 1100);
        assert_eq!((desk.selected(), desk.opened()), ((DONE, 0), None));

        // The other events of a mouse belong to clicking.
        desk.click(at, 2000);
        for kind in [Up(MouseButton::Left), Moved, Drag(MouseButton::Left)] {
            assert!(!desk.mouse(kind, at, 2050));
        }
        desk.click(at, 2100);
        assert!(desk.opened().is_some());
    }

    #[test]
    fn a_double_click_counts_also_if_the_board_was_busy_in_between() {
        for (after, opens) in [(400, true), (401, false)] {
            let mut desk = Desk::new(3);
            let at = desk.card(BACKLOG, 0)[0];
            desk.click(at, 0);
            let click = MouseEvent {
                kind: Down(MouseButton::Left),
                column: at.0,
                row: at.1,
                modifiers: KeyModifiers::NONE,
            };
            // It may have come at any time in between.
            let came = Came {
                after: desk.start + Duration::from_millis(after),
                read: desk.start + Duration::from_secs(3),
            };
            desk.app.handle_mouse(click, came, SCREEN);
            assert_eq!(desk.opened().is_some(), opens, "{after}");
        }
    }

    #[test]
    fn clicks_while_a_filter_is_typed_choose_and_open_a_card() {
        let mut desk = Desk::new(3);
        for key in "/s-".chars() {
            desk.press(KeyCode::Char(key));
        }
        let at = desk.card(REVIEW, 1)[0];
        desk.click(at, 0);
        assert_eq!(desk.selected(), (REVIEW, 1));
        assert!(desk.app.view.filter_mode);
        assert_eq!(desk.app.view.filter, "s-");
        // What is typed next goes on, and a filter without a match returns to that card.
        desk.press(KeyCode::Char('x'));
        assert!(desk.app.view.selected_item().is_none());
        desk.press(KeyCode::Backspace);
        assert_eq!(desk.selected(), (REVIEW, 1));

        // So does one beside the cards.
        desk.click(title(BACKLOG), 1000);
        assert_eq!(desk.selected(), (BACKLOG, 0));
        assert!(desk.app.view.filter_mode);
        desk.press(KeyCode::Char('x'));
        desk.press(KeyCode::Backspace);
        assert_eq!(desk.selected(), (BACKLOG, 0));

        // Two do what Enter does twice: end the input and open the card.
        desk.click(at, 2000);
        desk.click(at, 2100);
        assert!(desk.opened().is_some() && !desk.app.view.filter_mode);
        assert_eq!(desk.app.view.filter, "s-");
    }

    #[test]
    fn a_click_leaves_the_result_of_the_last_action_and_a_double_click_does_not() {
        let mut desk = Desk::new(3);
        desk.app.view.error(status_text!("no item selected"));
        let at = desk.card(DONE, 0)[0];
        desk.click(at, 0);
        assert_eq!(desk.app.view.status, "no item selected");
        assert!(desk.app.view.status_is_error);
        desk.click(at, 100);
        assert_eq!(desk.app.view.status, "");
    }
}
