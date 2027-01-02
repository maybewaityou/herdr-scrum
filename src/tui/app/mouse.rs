//! The mouse: a click selects what is under the pointer, a double click expands the column
//! there, opens the details of a card in the expanded column or does what Enter does in an
//! overlay, and the wheel scrolls what is under the pointer. A few buttons need only one click.
//!
//! What the header says about the work that is not pushed opens the question with one click, and
//! there a click on the chosen button is enough as well. One on a text of several lines in a form or
//! in the planner opens the [Text Box](super::text_box), where each click puts the cursor somewhere.
//! A hint in the footer is its key with one click too, and so is a line in the list of
//! [`more`](super::more); [`click_question`](super::click_question) says which of them ask first, and
//! which double clicks do.
//!
//! Only these and a double click that opens an overlay or acts in one are a key. All else leaves the
//! result of the last action on the screen, and the wheel also leaves the question whether to
//! discard what was entered.

use std::cell::Cell;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};

use super::App;
use super::keymap::KeyAction;
use super::targets::{FormField, Target, Targets};
use super::view::{BoardColumn, BoardList, BoardView, Modal, SprintView, scroll_by};
use crate::service::retro::ProposedAction;
use crate::tui::input::Came;
use crate::tui::ui::{self, BoardPart};

/// Two clicks at the same place are a double click if they are no further apart than this.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// How many cells the hand may move to the side, and up or down, between the two clicks of a
/// double click on an entry or a field. The next one is often in the next line.
const REACH: (u16, u16) = (1, 1);

/// The same in a column of the board, where it makes no difference which card the second click
/// hits. A finger on a tablet covers several cells and rarely comes down on the same one twice;
/// a cell is about twice as high as it is wide. Even the shortest card has two lines, so this
/// reaches the card next to it at most. Two clicks that are further apart only select.
const COLUMN_REACH: (u16, u16) = (3, 2);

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
    /// scrolls its column, and a click next to the expanded column gives all of them another
    /// width. The second click still means what was there before.
    targets: Targets,
    /// Whether it hit the column that was expanded then. This decides what a double click
    /// does, because the click itself may have expanded the column.
    was_expanded: bool,
    selected: Selected,
    /// Whether the first click already did what a button says, so that a second click
    /// within the double-click time must not hit what it has just opened or left.
    once: bool,
}

impl Click {
    /// Whether a click at this place, which did not come before `after`, makes it a double
    /// click. The hand may move a little between them, but not to another column or entry, and
    /// anywhere on a button or hint that is a key.
    fn is_repeated(&self, x: u16, y: u16, after: Instant) -> bool {
        let column = self.target.column();
        let (right, down) = column.map_or(REACH, |_| COLUMN_REACH);
        let is_near = self.x.abs_diff(x) <= right && self.y.abs_diff(y) <= down;
        // Without a target there it is just past the edge, and nothing else can be meant. Nor can
        // a hint of the footer, which is right below the cards.
        let is_same = self.targets.at(x, y).is_none_or(|there| match column {
            Some(_) => there.column() == column || matches!(there, Target::Key(..)),
            None => there == self.target,
        });
        let is_hint = matches!(self.target, Target::Key(..) | Target::More);
        let is_same_key = is_hint && self.targets.at(x, y) == Some(self.target);
        self.is_soon(after) && (is_near && is_same || is_same_key)
    }

    /// Whether a click that did not come before `after` is as close to this one as the two of a
    /// double click.
    fn is_soon(&self, after: Instant) -> bool {
        after.saturating_duration_since(self.at) <= DOUBLE_CLICK
    }

    /// Whether it has done all that it can, so that a second click means nothing. Who turns the
    /// pages of a text taps as often as there are pages to turn.
    fn is_done(&self) -> bool {
        self.once || matches!(self.target, Target::Key(code, _) if !turns_pages(code))
    }
}

/// What a click selects: a card, an entry or a field, and the overlay that it is in. A reload
/// can change the place of an entry, so whatever has an id goes by that.
#[derive(Debug, PartialEq)]
struct Selected(Option<Modal>, Option<Selection>);

#[derive(Debug, PartialEq)]
pub(super) enum Selection {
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
        if step != 0 {
            // Turning the wheel starts a new click, even where it scrolls nothing, such as
            // at the end of a list or over an empty column.
            self.last_click = None;
        }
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

    /// The left button is pressed. The second press of a double click acts on what the first
    /// one selected, and a third one is a new click unless the first has opened something there.
    fn click(&mut self, x: u16, y: u16, came: Came) -> bool {
        let mut last = self.last_click.take();
        if self.view.click_question.is_some()
            && let Some(asked) = last.take_if(|last| last.is_soon(came.after))
        {
            // The click before this one has opened the question, which nobody reads that fast. So
            // this is no answer, wherever it comes down.
            let at = came.read;
            self.last_click = Some(Click { at, ..asked });
            return false;
        }
        if let Some(last) = last
            && last.is_repeated(x, y, came.after)
        {
            if last.is_done() {
                // It has already done what it says; the second tap must not hit what is
                // under the pointer now. Nor must a third one, if that is something else now.
                let there = self.view.targets.borrow().at(x, y);
                if there != Some(last.target) || self.view.asks_to_discard {
                    let at = came.read;
                    self.last_click = Some(Click { at, ..last });
                }
                return false;
            }
            if last.selected == self.view.selected() {
                let changed = self.double_click(&last);
                if self.view.click_question.is_some() {
                    let at = came.read;
                    self.last_click = Some(Click { at, ..last });
                }
                return changed;
            }
        }
        let targets = self.view.targets.borrow().clone();
        let Some(target) = targets.at(x, y) else {
            return false;
        };
        if target == Target::Push {
            // It only opens the question, so one tap is enough.
            self.handle_action(KeyAction::Push);
            self.remember_once(x, y, came, target, targets);
            return true;
        }
        if target == Target::More {
            self.open_more();
            self.remember_once(x, y, came, target, targets);
            return true;
        }
        if let (Target::Entry(row), Some(Modal::More)) = (target, self.view.active_modal()) {
            // Each line is a hint, and for those one tap is enough.
            self.click_more(row);
            self.remember_once(x, y, came, target, targets);
            return true;
        }
        if let Some(text) = self.view.text_behind(target) {
            // In the editor, which the key opens, nobody can write without a keyboard.
            self.open_text_box(text);
            self.remember_once(x, y, came, target, targets);
            return true;
        }
        if target == Target::Text {
            // However fast two clicks are, each one is for the place that it is at.
            self.view.asks_to_discard = false;
            if let Some(text_box) = &mut self.view.text_box {
                text_box.click(Position { x, y });
            }
            return true;
        }
        if self.view.is_chosen_button(target) {
            // Two taps do what a button says, however slow they are. The first one on the button to
            // begin with only closes the overlay, which needs no second one.
            self.handle_key(KeyCode::Enter, KeyModifiers::NONE);
            self.remember_once(x, y, came, target, targets);
            return true;
        }
        let column = target.column();
        let was_expanded = column.is_some_and(|column| self.view.is_expanded(column));
        let changed = match target {
            Target::Key(code, modifiers) => {
                self.click_key(code, modifiers);
                true
            }
            _ => self.view.select_target(target),
        };
        self.last_click = Some(Click {
            x,
            y,
            at: came.read,
            target,
            targets,
            was_expanded,
            selected: self.view.selected(),
            once: false,
        });
        changed
    }

    /// Note a click on a button that has already done what it says, so that a second tap
    /// within the double-click time does not reach what it has opened or left.
    fn remember_once(&mut self, x: u16, y: u16, came: Came, target: Target, targets: Targets) {
        self.last_click = Some(Click {
            x,
            y,
            at: came.read,
            target,
            targets,
            was_expanded: false,
            selected: self.view.selected(),
            once: true,
        });
    }

    /// The second click after `first`, whose target is selected already. Returns whether
    /// there is anything new to draw.
    fn double_click(&mut self, first: &Click) -> bool {
        let key = match (first.target, self.view.active_modal()) {
            // In the expanded column, two clicks on a card open its details, as Enter does.
            // While a filter is typed, they end the input and keep the filter.
            (Target::Card(_, _), _) if first.was_expanded => {
                self.view.filter_mode = false;
                KeyCode::Enter
            }
            // On the title, frame or blank part of the expanded column, they restore all
            // columns. A column that was not expanded before the first click becomes the
            // expanded one.
            (Target::Card(column, _) | Target::Column(column), _) => {
                let before = self.view.expanded_column();
                if first.was_expanded {
                    self.view.collapse_columns();
                } else {
                    self.view.expand_column(column);
                }
                return self.view.expanded_column() != before;
            }
            // Enter does not choose in these lists, but Space does.
            (Target::Entry(_), Some(Modal::Dependencies | Modal::Retro)) => KeyCode::Char(' '),
            (Target::Entry(_), Some(Modal::FollowUps)) => return false,
            (Target::Field(field), _) if field.is_typed_into() => return false,
            // The others are done with the first click.
            (Target::Key(code, _), _) => code,
            (Target::Arrow(_) | Target::Scroll(..), _) => {
                return self.view.select_target(first.target);
            }
            // No click there is remembered.
            (Target::Input | Target::Text | Target::More, _) => return false,
            (Target::Entry(_) | Target::Field(_) | Target::Push, _) => KeyCode::Enter,
        };
        self.double_click_key(key);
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
        if let (Place::Overlay(Modal::TextBox), Some(text_box)) = (place, &mut self.view.text_box) {
            return text_box.scroll(step);
        }
        let text = match place {
            Place::Details => {
                self.view.clamp_details_scroll();
                Some((&self.view.details_scroll, step))
            }
            Place::Overlay(overlay) => {
                // A reason longer than the form can show scrolls first; it is always in
                // sight, right above the buttons.
                if self.view.problem_max_scroll(overlay) > 0 {
                    return self.view.scroll_form_problem(overlay, step.into());
                }
                if self.scroll_form(overlay, step) {
                    return true;
                }
                self.text_of(overlay, step)
            }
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
                // If another one has been expanded since the scroll began, it may be hidden
                // now. To select a card there would expand it.
                let mut columns = self.view.visible_columns().into_iter();
                let shown = columns.find(|(_, it)| *it == column);
                shown.is_some_and(|(index, _)| self.view.step_in_column(index, step.into()))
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
            Modal::Flow => &view.flow.as_ref()?.scroll,
            Modal::Away => &view.away.as_ref()?.scroll,
            Modal::EditConflict => &view.conflict.as_ref()?.scroll,
            Modal::ReworkForm => &view.rework_form.as_ref()?.scroll,
            Modal::Push => &view.push_dialog.as_ref()?.scroll,
            _ => return None,
        };
        Some((offset, step))
    }

    /// Scroll the fields of a form by `step` rows. The field with the keys stays in
    /// sight: if it would leave, the nearest row that stays takes the keys. `false`
    /// for overlays that have no rows of fields, or when there is nothing to scroll.
    fn scroll_form(&mut self, overlay: Modal, step: i8) -> bool {
        if !matches!(
            overlay,
            Modal::NewItem
                | Modal::StartForm
                | Modal::LinkForm
                | Modal::SprintForm
                | Modal::SprintEditForm
                | Modal::MachineForm
        ) {
            return false;
        }
        let Some(form) = self.view.form_view.borrow().clone() else {
            return false;
        };
        let total = u16::try_from(form.fields.len()).unwrap_or(u16::MAX);
        let max_top = total.saturating_sub(form.visible);
        if form.visible == 0 || max_top == 0 {
            return false;
        }
        let before = form.top.min(max_top);
        let after = before.saturating_add_signed(i16::from(step)).min(max_top);
        if after == before {
            return false;
        }
        self.view.form_scroll.borrow_mut().insert(overlay, after);
        if let Some(view) = self.view.form_view.borrow_mut().as_mut() {
            view.top = after;
        }
        let focused = match self.view.selected_in(overlay) {
            Some(Selection::Field(field)) => Some(field),
            _ => None,
        };
        if let Some(field) = focused
            && let Some(row) = form.fields.iter().position(|it| *it == field)
        {
            let row = row as u16;
            if !(after..after + form.visible).contains(&row) {
                let nearest = row.clamp(after, after + form.visible - 1) as usize;
                if let Some(field) = form.fields.get(nearest) {
                    self.view.focus(*field);
                }
            }
        }
        true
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
            Modal::More => self.lines_of_more()?,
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
            Modal::More => self.select_line_of_more(row)?,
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

    /// Select what the human clicks on. While a column is expanded, the one with the click
    /// becomes the expanded one. Returns whether there is anything new to draw.
    fn select_target(&mut self, target: Target) -> bool {
        let before = (self.selected(), self.expanded_column());
        let mut changed = false;
        match target {
            Target::Card(column, row) => self.select(column, row),
            Target::Column(column) => self.choose_column(column),
            Target::Arrow(step) => {
                // Behind the last one there is nothing more.
                if let Some(column) = self.hidden_beside(step) {
                    self.choose_column(column);
                }
            }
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
            Target::Scroll(row, last) => {
                if let Some(dialog) = &self.push_dialog {
                    dialog.goes_to.set(Some((row, last)));
                    changed = true;
                }
            }
            // They do something and select nothing.
            Target::Input | Target::Text | Target::More | Target::Push | Target::Key(..) => {}
        }
        if let Some(column) = target.column()
            && self.expanded_column().is_some()
        {
            self.expand_column(column);
        }
        changed || (self.selected(), self.expanded_column()) != before
    }

    /// Whether this is the button in the question about a push that Enter is for.
    fn is_chosen_button(&self, target: Target) -> bool {
        let chosen = self.push_dialog.as_ref().map(|dialog| dialog.field);
        let is_open = self.active_modal() == Some(Modal::Push);
        is_open && chosen.is_some_and(|field| target == Target::Field(FormField::Push(field)))
    }

    pub(super) fn focus(&mut self, field: FormField) -> Option<()> {
        if self.form_waits(self.active_modal()?).is_some() {
            return None;
        }
        match field {
            FormField::Start(field) => self.start_form.as_mut()?.field = field,
            FormField::Link(field) => self.link_form.as_mut()?.field = field,
            FormField::Rework(field) => self.rework_form.as_mut()?.field = field,
            FormField::NewItem(field) => self.new_item.as_mut()?.field = field,
            FormField::Sprint(field) => self.sprint_form.as_mut()?.field = field,
            FormField::SprintEdit(field) => self.sprint_edit_form.as_mut()?.field = field,
            FormField::Push(field) => self.push_dialog.as_mut()?.field = field,
            FormField::Machine(field) => self.machine_form.as_mut()?.field = field,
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

    pub(super) fn selected_in(&self, overlay: Modal) -> Option<Selection> {
        let field = match overlay {
            Modal::StartForm => FormField::Start(self.start_form.as_ref()?.field),
            Modal::LinkForm => FormField::Link(self.link_form.as_ref()?.field),
            Modal::ReworkForm => FormField::Rework(self.rework_form.as_ref()?.field),
            Modal::NewItem => FormField::NewItem(self.new_item.as_ref()?.field),
            Modal::SprintForm => FormField::Sprint(self.sprint_form.as_ref()?.field),
            Modal::SprintEditForm => FormField::SprintEdit(self.sprint_edit_form.as_ref()?.field),
            Modal::Push => FormField::Push(self.push_dialog.as_ref()?.field),
            Modal::MachineForm => FormField::Machine(self.machine_form.as_ref()?.field),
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

/// Whether this key only moves a text, so that nothing else can be in its place afterwards.
fn turns_pages(code: KeyCode) -> bool {
    let keys = [
        KeyCode::PageUp,
        KeyCode::PageDown,
        KeyCode::Home,
        KeyCode::End,
    ];
    keys.contains(&code)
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
    /// Behind the hints.
    const FOOTER: (u16, u16) = (169, 39);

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

        /// The expanded column, by its place in `view.columns()`.
        fn expanded(&self) -> Option<usize> {
            let expanded = self.app.view.expanded_column()?;
            let columns = self.app.view.columns();
            columns.into_iter().position(|column| column == expanded)
        }

        /// Cells of a column that has two cards at least, as it is on the screen now: in its
        /// title, its frame, its second card and the blank part below the cards.
        fn places(&self, column: usize) -> [(u16, u16); 4] {
            let (left, top) = self.cells(Target::Column(column))[0];
            let card = self.cells(Target::Card(column, 1))[0];
            [(left + 4, top), (left, top + 10), card, (left + 5, 30)]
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
    fn two_clicks_on_a_column_expand_and_restore_it() {
        for place in [0, 1, 3] {
            let mut desk = Desk::new(3);
            let at = desk.places(REVIEW)[place];
            assert!(desk.click(at, 0), "the first click selects");
            let selected = (REVIEW, 0);
            assert_eq!((desk.selected(), desk.expanded()), (selected, None));
            assert!(desk.click(at, 100), "the second one expands");
            assert_eq!(desk.expanded(), Some(REVIEW), "{place}");
            assert_eq!(desk.visible(), [3, 4, 5]);
            assert_eq!((desk.selected(), desk.opened()), (selected, None));

            // Two more restore all columns, and the first of them changes nothing.
            let at = desk.places(REVIEW)[place];
            assert!(!desk.click(at, 1000));
            assert_eq!(desk.expanded(), Some(REVIEW), "{place}");
            assert!(desk.click(at, 1100));
            assert_eq!(desk.expanded(), None, "{place}");
            assert_eq!(desk.visible(), [0, 1, 2, 3, 4, 5]);
            assert_eq!((desk.selected(), desk.opened()), (selected, None));

            // Enter opens the details of the selected card.
            let key = desk.selected_key().to_string();
            desk.press(KeyCode::Enter);
            assert_eq!(desk.opened(), Some(key.as_str()));
        }
    }

    #[test]
    fn a_double_click_on_a_card_in_the_expanded_column_opens_its_details() {
        let mut desk = Desk::new(3);
        let at = desk.places(REVIEW)[2];
        assert!(desk.click(at, 0));
        assert_eq!(
            (desk.selected(), desk.expanded(), desk.opened()),
            ((REVIEW, 1), None, None)
        );
        // With no column expanded, two clicks expand the column only.
        assert!(desk.click(at, 100));
        assert_eq!((desk.expanded(), desk.opened()), (Some(REVIEW), None));
        let key = desk.selected_key().to_string();

        // Once it is expanded, two clicks open the details of the card.
        let at = desk.places(REVIEW)[2];
        assert!(!desk.click(at, 1000));
        assert!(desk.click(at, 1100));
        assert_eq!(desk.opened(), Some(key.as_str()));
        assert_eq!(desk.expanded(), Some(REVIEW));
        assert_eq!(desk.selected(), (REVIEW, 1));

        // Closing them leaves the column expanded and the card selected.
        desk.press(KeyCode::Esc);
        assert_eq!(
            (desk.selected(), desk.expanded(), desk.opened()),
            ((REVIEW, 1), Some(REVIEW), None)
        );
        assert_eq!(desk.selected_key(), key);

        // Two more on the title restore all columns.
        let at = desk.places(REVIEW)[0];
        assert!(!desk.click(at, 2000));
        assert!(desk.click(at, 2100));
        assert_eq!((desk.expanded(), desk.opened()), (None, None));
    }

    /// The first click decides which card it is, wherever the second one lands.
    #[test]
    fn a_double_click_on_an_expanded_card_opens_the_card_of_the_first_click() {
        for (right, down) in [(0, 0), (3, 2), (-3, -2), (3, -2), (-3, 2)] {
            let case = format!("{right} right, {down} down");
            let mut desk = Desk::new(3);
            desk.app.view.expand_column(DONE);
            let cells = desk.cells(Target::Card(DONE, 1));
            let first = cells[cells.len() / 2];
            let again = (
                first.0.saturating_add_signed(right),
                first.1.saturating_add_signed(down),
            );
            let column = desk.app.view.targets.borrow().at(again.0, again.1);
            assert_eq!(column.and_then(Target::column), Some(DONE), "{case}");

            assert!(desk.click(first, 0), "{case}");
            let key = desk.selected_key().to_string();
            desk.click(again, 100);
            assert_eq!(desk.opened(), Some(key.as_str()), "{case}");
            assert_eq!(desk.expanded(), Some(DONE), "{case}");
        }

        // The second click may land on the blank part of the column.
        let mut desk = Desk::new(3);
        desk.app.view.expand_column(DONE);
        let cards: Vec<_> = (0..4)
            .flat_map(|row| desk.cells(Target::Card(DONE, row)))
            .collect();
        let blanks = desk.cells(Target::Column(DONE));
        let near = cards.iter().find_map(|card| {
            let blank = blanks.iter().find(|blank| {
                blank.1 > card.1
                    && card.0.abs_diff(blank.0) <= COLUMN_REACH.0
                    && card.1.abs_diff(blank.1) <= COLUMN_REACH.1
            });
            blank.map(|blank| (*card, *blank))
        });
        let (first, blank) = near.expect("a blank cell near a card");
        let target = desk.app.view.targets.borrow().at(first.0, first.1);
        let Some(Target::Card(_, row)) = target else {
            panic!("not a card: {target:?}");
        };
        desk.click(first, 2000);
        assert_eq!(desk.selected(), (DONE, row));
        let key = desk.selected_key().to_string();
        desk.click(blank, 2100);
        assert_eq!(desk.opened(), Some(key.as_str()));
        assert_eq!(desk.expanded(), Some(DONE));
    }

    #[test]
    fn a_click_on_another_column_expands_that_one_instead() {
        for place in 0..4 {
            for twice in [false, true] {
                let case = format!("{place}, twice: {twice}");
                let mut desk = Desk::new(3);
                desk.app.view.select(REVIEW, 0);
                desk.press(KeyCode::Char('z'));
                for (column, time) in [(DONE, 1000), (REVIEW, 2000), (DONE, 3000)] {
                    let at = desk.places(column)[place];
                    assert!(desk.click(at, time), "{case}");
                    let selected = (column, usize::from(place == 2));
                    assert_eq!(desk.expanded(), Some(column), "{case}");
                    assert_eq!(desk.selected(), selected, "{case}");
                    if twice {
                        // It does not take back what the first one did.
                        assert!(!desk.click(at, time + 100), "{case}");
                        assert_eq!(desk.expanded(), Some(column), "{case}");
                        assert_eq!(desk.selected(), selected, "{case}");
                    }
                    assert_eq!(desk.opened(), None, "{case}");
                }
            }
        }
    }

    /// The first click gives all columns another width, so the second one comes down on
    /// another column than the first.
    #[test]
    fn two_clicks_on_another_column_leave_that_one_expanded_wherever_it_has_gone() {
        const IN_PROGRESS: usize = 2;
        const BLOCKED: usize = 3;
        let mut desk = Desk::new(3);
        desk.app.view.select(REVIEW, 0);
        desk.press(KeyCode::Char('z'));
        // It has no card.
        let at = desk.at(Target::Column(BLOCKED), 20);
        assert!(desk.click(at, 0));
        assert_eq!(desk.expanded(), Some(BLOCKED));
        assert!(desk.cells(Target::Column(IN_PROGRESS)).contains(&at));
        assert!(!desk.click(at, 100));
        assert_eq!(desk.expanded(), Some(BLOCKED));
        assert_eq!(desk.app.view.selected_col, BLOCKED);
        // A third one is a new one.
        assert!(desk.click(at, 200));
        assert_eq!(desk.expanded(), Some(IN_PROGRESS));
    }

    /// Only a Backlog, with more cards than fit, which are higher while it is expanded.
    fn long_backlog() -> Desk {
        let mut desk = Desk::new(0);
        for _ in 0..30 {
            let mut item = sample_new_item("a title that is too long for one line of its card");
            item.description = Some("What it is about.".to_string());
            item.labels = vec!["tui".to_string()];
            let item = desk.app.store.create_item(desk.app.board.id, &item, None);
            item.expect("item");
        }
        desk.app.reload();
        desk
    }

    #[test]
    fn a_card_that_expands_its_column_is_on_the_screen_as_a_whole() {
        let mut desk = long_backlog();
        let narrow = desk.card(BACKLOG, 0).len();
        desk.app.view.expand_column(BACKLOG);
        let whole = desk.card(BACKLOG, 0).len();
        assert_ne!(whole, narrow);
        let mut rows = 0;
        loop {
            desk.app.view.select(BACKLOG, 0);
            desk.app.view.expand_column(READY);
            let cells = desk.cells(Target::Card(BACKLOG, rows));
            let Some(at) = cells.last() else { break };
            assert!(desk.click(*at, rows as u64 * 1000));
            assert_eq!(desk.selected(), (BACKLOG, rows));
            assert_eq!(desk.expanded(), Some(BACKLOG));
            assert_eq!(desk.card(BACKLOG, rows).len(), whole, "{rows}");
            rows += 1;
        }
        assert!(rows > 5, "{rows}");
    }

    #[test]
    fn the_wheel_never_changes_which_column_is_expanded() {
        let mut desk = Desk::new(3);
        let at = desk.at(Target::Column(DONE), 3);
        desk.click(at, 0);
        desk.click(at, 100);
        assert_eq!(desk.expanded(), Some(DONE));
        assert_eq!(desk.visible(), [3, 4, 5]);
        assert_eq!(desk.selected(), (DONE, 0));

        // Over the expanded column it scrolls that one.
        assert!(desk.mouse(ScrollDown, (100, 20), 1000));
        assert_eq!((desk.selected(), desk.expanded()), ((DONE, 1), Some(DONE)));
        // Over the neighbour the selection goes there, and the widths stay.
        for (time, row) in [(2000, 1), (2100, 2), (2200, 2)] {
            desk.mouse(ScrollDown, (40, 20), time);
            assert_eq!(desk.selected(), (REVIEW, row));
            assert_eq!(desk.expanded(), Some(DONE));
            assert_eq!(desk.visible(), [3, 4, 5]);
        }

        // A click there does, also on the card that is selected already.
        let card = desk.cells(Target::Card(REVIEW, 2))[0];
        assert!(desk.click(card, 3000));
        assert_eq!(
            (desk.selected(), desk.expanded()),
            ((REVIEW, 2), Some(REVIEW))
        );
    }

    /// A trackpad goes on sending events after the fingers have left it.
    #[test]
    fn the_rest_of_a_scroll_does_not_expand_the_column_that_a_click_has_hidden() {
        let mut desk = Desk::new(3);
        desk.app.view.expand_column(READY);
        assert!(desk.mouse(ScrollDown, over(BACKLOG), 0));
        assert_eq!(desk.selected(), (BACKLOG, 1));
        // Two clicks on, the Backlog is out of sight.
        for (column, row, time) in [(READY + 1, 10, 50), (READY + 2, 30, 100)] {
            assert!(desk.click(desk.at(Target::Column(column), row), time));
            assert_eq!(desk.expanded(), Some(column));
        }
        assert!(!desk.visible().contains(&BACKLOG));
        assert!(!desk.mouse(ScrollDown, over(BACKLOG), 200));
        assert_eq!(desk.expanded(), Some(READY + 2));
        assert_eq!(desk.app.view.selected_col, READY + 2);
    }

    #[test]
    fn two_clicks_near_each_other_are_a_double_click() {
        for (right, down, apart, expands) in [
            (0, 0, 0, true),
            (0, 0, 400, true),
            (0, 0, 401, false),
            // A finger does not come down on the same cell twice.
            (3, 2, 100, true),
            (-3, -2, 100, true),
            (4, 0, 100, false),
            (-4, 0, 100, false),
            (0, 3, 100, false),
            (0, -3, 100, false),
        ] {
            let case = format!("{right} right, {down} down, {apart} ms");
            let mut desk = Desk::new(3);
            let (x, y) = desk.card(DONE, 2)[0];
            assert!(desk.click((x, y), 1000));
            assert_eq!((desk.selected(), desk.expanded()), ((DONE, 2), None));
            let again = (
                x.saturating_add_signed(right),
                y.saturating_add_signed(down),
            );
            desk.click(again, 1000 + apart);
            assert_eq!(desk.expanded(), expands.then_some(DONE), "{case}");
            if expands {
                assert_eq!(desk.selected(), (DONE, 2), "{case}");
            }
            assert_eq!(desk.opened(), None, "{case}");
        }
    }

    #[test]
    fn two_clicks_on_a_card_and_the_one_next_to_it_select_the_first() {
        let mut desk = Desk::new(3);
        let (first, second) = (desk.card(BACKLOG, 1), desk.card(BACKLOG, 2));
        // The last line of one is right above the first line of the other.
        let border = [first[first.len() - 1], second[0]];
        assert_eq!(border[0].1 + 1, border[1].1);
        desk.click(border[0], 0);
        desk.click(border[1], 100);
        assert_eq!(desk.expanded(), Some(BACKLOG));
        assert_eq!((desk.selected(), desk.opened()), ((BACKLOG, 1), None));
    }

    #[test]
    fn two_clicks_far_from_each_other_or_in_two_columns_only_select() {
        let mut desk = Desk::new(3);
        let cards = [desk.card(DONE, 0)[0], desk.card(DONE, 3)[0]];
        for (time, row) in [(0, 0), (50, 3), (100, 0), (150, 3)] {
            desk.click(cards[usize::from(row == 3)], time);
            assert_eq!((desk.selected(), desk.expanded()), ((DONE, row), None));
        }
        // The last one counts as the first of the next two.
        desk.click(cards[1], 200);
        assert_eq!((desk.selected(), desk.expanded()), ((DONE, 3), Some(DONE)));
        desk.press(KeyCode::Esc);

        // The frames of two columns are side by side.
        let done = desk.at(Target::Column(DONE), 20);
        let review = (done.0 - 1, 20);
        assert!(desk.cells(Target::Column(REVIEW)).contains(&review));
        for (at, time, column) in [(review, 1000, REVIEW), (done, 1050, DONE)] {
            desk.click(at, time);
            assert_eq!((desk.selected().0, desk.expanded()), (column, None));
        }
        assert_eq!(desk.opened(), None);
    }

    #[test]
    fn two_clicks_on_the_card_that_is_selected_already_expand_as_well() {
        let mut desk = Desk::new(3);
        let at = desk.card(BACKLOG, 0)[0];
        assert!(!desk.click(at, 0));
        assert!(desk.click(at, 100));
        assert_eq!((desk.expanded(), desk.opened()), (Some(BACKLOG), None));
    }

    #[test]
    fn a_third_click_is_a_new_one() {
        let mut desk = Desk::new(3);
        let at = desk.card(BACKLOG, 1)[0];
        let expanded = Some(BACKLOG);
        assert!(desk.click(at, 0));
        let key = desk.selected_key().to_string();
        assert_eq!((desk.expanded(), desk.opened()), (None, None));
        // The third click at 200 is a new one, and the fourth pairs with it.
        for (time, opened) in [(100, None), (200, None), (300, Some(key.as_str()))] {
            desk.click(at, time);
            assert_eq!(
                (desk.expanded(), desk.opened()),
                (expanded, opened),
                "{time}"
            );
        }
    }

    /// The first click brings all of the card into view, so another one is at that place
    /// when the second click comes.
    #[test]
    fn two_clicks_on_a_card_that_is_cut_off_select_that_one() {
        for down in 0..=2 {
            let mut desk = long_backlog();
            let whole = desk.card(BACKLOG, 0).len();
            let rows = (0..30).filter(|row| !desk.card(BACKLOG, *row).is_empty());
            let last = rows.last().expect("a card");
            let cut = desk.card(BACKLOG, last);
            assert!(cut.len() < whole, "{cut:?} of {whole} lines");
            let (x, y) = cut[cut.len() - 1];

            assert!(desk.click((x, y), 0));
            assert_eq!(desk.selected(), (BACKLOG, last));
            assert_eq!(desk.card(BACKLOG, last).len(), whole, "it has scrolled in");
            desk.click((x, y + down), 100);
            assert_eq!(desk.expanded(), Some(BACKLOG), "{down} down");
            assert_eq!((desk.selected(), desk.opened()), ((BACKLOG, last), None));
            let shown = desk.card(BACKLOG, last).len();
            desk.app.view.select(BACKLOG, 0);
            assert_eq!(shown, desk.card(BACKLOG, 0).len(), "it is there as a whole");
        }
    }

    #[test]
    fn two_clicks_do_nothing_where_there_is_only_one_column() {
        let mut desk = Desk::new(3);
        desk.app.view.columns = vec![Status::Backlog];
        for (place, time) in [(0, 0), (1, 1000), (2, 2000), (3, 3000)] {
            let at = desk.places(BACKLOG)[place];
            desk.click(at, time);
            assert!(!desk.click(at, time + 100), "{place}");
            assert_eq!((desk.expanded(), desk.opened()), (None, None), "{place}");
        }
        assert_eq!(desk.selected(), (BACKLOG, 1));
        desk.press(KeyCode::Enter);
        assert_eq!(desk.opened(), Some("S-2"));
    }

    #[test]
    fn clicks_do_the_same_while_a_closed_sprint_is_shown() {
        let mut desk = Desk::new(0);
        let (store, board) = (&mut desk.app.store, desk.app.board.id);
        let sprint = store.start_sprint(board, "s1", 7, None).expect("sprint");
        let item = store.create_item(board, &sample_new_item("work"), Some(sprint.id));
        let key = item.expect("item").key;
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store.move_item(board, &key, status).expect("move");
        }
        store.close_sprint(board).expect("close");
        desk.app.view.sprint_view = SprintView::Sprint(sprint.id);
        desk.app.reload();
        assert!(desk.app.view.viewing_closed_sprint());

        // With nothing expanded, two clicks on the card expand its column.
        let at = desk.card(DONE, 0)[0];
        desk.click(at, 0);
        desk.click(at, 100);
        assert_eq!((desk.expanded(), desk.opened()), (Some(DONE), None));
        let key = desk.selected_key().to_string();

        // In the expanded column they open its details.
        let at = desk.cells(Target::Card(DONE, 0))[0];
        desk.click(at, 1000);
        desk.click(at, 1100);
        assert_eq!(
            (desk.expanded(), desk.opened()),
            (Some(DONE), Some(key.as_str()))
        );
        desk.press(KeyCode::Esc);
        assert_eq!(
            (desk.selected_key(), desk.expanded(), desk.opened()),
            (key.as_str(), Some(DONE), None)
        );

        // Two clicks beside the cards restore all columns.
        let at = desk.at(Target::Column(DONE), 30);
        desk.click(at, 2000);
        desk.click(at, 2100);
        assert_eq!(desk.expanded(), None);

        // One click on another column while one is expanded expands that one.
        let at = desk.card(DONE, 0)[0];
        desk.click(at, 3000);
        desk.click(at, 3100);
        assert_eq!(desk.expanded(), Some(DONE));
        let at = desk.at(Target::Column(REVIEW), 20);
        assert!(desk.click(at, 4000));
        assert_eq!(
            (desk.app.view.selected_col, desk.expanded()),
            (REVIEW, Some(REVIEW))
        );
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
        assert_eq!(
            (desk.selected_key(), desk.expanded()),
            ("S-2", Some(BACKLOG))
        );
        desk.press(KeyCode::Esc);

        // Now it goes away itself.
        let at = desk.card(BACKLOG, 2)[0];
        desk.click(at, 1000);
        let moved = desk.app.store.move_item(board, "S-2", Status::Ready);
        moved.expect("move");
        desk.app.reload();
        desk.click(at, 1100);
        assert_eq!((desk.selected_key(), desk.expanded()), ("S-3", None));
    }

    #[test]
    fn a_key_or_the_wheel_between_two_clicks_makes_them_two() {
        let mut desk = Desk::new(3);
        let at = desk.card(DONE, 0)[0];
        desk.click(at, 0);
        desk.press(KeyCode::Char('i'));
        desk.click(at, 100);
        assert_eq!(desk.expanded(), None);

        desk.click(at, 1000);
        assert!(desk.mouse(ScrollDown, over(DONE), 1050));
        assert_eq!(desk.selected(), (DONE, 1));
        desk.click(at, 1100);
        assert_eq!((desk.selected(), desk.expanded()), ((DONE, 0), None));

        // The other events of a mouse belong to clicking.
        desk.click(at, 2000);
        for kind in [Up(MouseButton::Left), Moved, Drag(MouseButton::Left)] {
            assert!(!desk.mouse(kind, at, 2050));
        }
        desk.click(at, 2100);
        assert_eq!(desk.expanded(), Some(DONE));
    }

    #[test]
    fn a_double_click_counts_also_if_the_board_was_busy_in_between() {
        for (after, expands) in [(400, true), (401, false)] {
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
            assert_eq!(desk.expanded().is_some(), expands, "{after}");
        }
    }

    #[test]
    fn clicks_while_a_filter_is_typed_select_and_expand_and_the_input_goes_on() {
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

        // And so do two on a title or the blank part: they expand or restore the
        // column, and the input goes on.
        for key in [KeyCode::Backspace; 2] {
            desk.press(key);
        }
        for key in "wor".chars() {
            desk.press(KeyCode::Char(key));
        }
        for (place, start) in [(0, 2000), (3, 4000)] {
            for (time, expanded) in [(start, Some(REVIEW)), (start + 1000, None)] {
                let at = desk.places(REVIEW)[place];
                desk.click(at, time);
                desk.click(at, time + 100);
                assert_eq!((desk.expanded(), desk.opened()), (expanded, None));
                assert!(desk.app.view.filter_mode);
                desk.press(KeyCode::Char('k'));
                assert_eq!(desk.app.view.filter, "work");
                desk.press(KeyCode::Backspace);
            }
        }
    }

    #[test]
    fn a_double_click_on_an_expanded_card_ends_the_filter_input_and_opens_its_details() {
        let mut desk = Desk::new(3);
        for key in "/wor".chars() {
            desk.press(KeyCode::Char(key));
        }
        assert!(desk.app.view.filter_mode);
        assert_eq!(desk.app.view.filter, "wor");

        // The first pair only expands the column, and the input goes on.
        let at = desk.places(REVIEW)[2];
        desk.click(at, 0);
        desk.click(at, 100);
        assert_eq!((desk.expanded(), desk.opened()), (Some(REVIEW), None));
        assert!(desk.app.view.filter_mode);
        desk.press(KeyCode::Char('k'));
        assert_eq!(desk.app.view.filter, "work");
        desk.press(KeyCode::Backspace);
        assert_eq!(desk.app.view.filter, "wor");

        // In the expanded column it ends the input, keeps the filter and opens the details.
        let at = desk.places(REVIEW)[2];
        desk.click(at, 1000);
        assert!(
            desk.app.view.filter_mode,
            "the first click goes on with the input"
        );
        let key = desk.selected_key().to_string();
        assert!(desk.click(at, 1100));
        assert_eq!(desk.opened(), Some(key.as_str()));
        assert_eq!(desk.expanded(), Some(REVIEW));
        assert!(!desk.app.view.filter_mode);
        assert_eq!(desk.app.view.filter, "wor");

        // Closing the details keeps the filter and the expanded column.
        desk.press(KeyCode::Esc);
        assert_eq!(desk.opened(), None);
        assert!(!desk.app.view.filter_mode);
        assert_eq!(desk.app.view.filter, "wor");
        assert_eq!(desk.expanded(), Some(REVIEW));
        assert_eq!(desk.selected_key(), key);
    }

    #[test]
    fn only_a_double_click_that_opens_an_overlay_takes_the_result_of_the_last_action_away() {
        let mut desk = Desk::new(3);
        desk.app.view.error(status_text!("no item selected"));
        let at = desk.card(DONE, 0)[0];
        for time in [0, 100] {
            desk.click(at, time);
            assert_eq!(desk.app.view.status, "no item selected");
            assert!(desk.app.view.status_is_error);
        }
        assert_eq!(desk.expanded(), Some(DONE));
        let key = desk.selected_key().to_string();

        // The details open as Enter opens them, and leave the message read.
        let at = desk.cells(Target::Card(DONE, 0))[0];
        desk.click(at, 1000);
        desk.click(at, 1100);
        assert_eq!(desk.opened(), Some(key.as_str()));
        assert_eq!(desk.app.view.status, "");
        desk.press(KeyCode::Esc);

        desk.app.view.select(BACKLOG, 0);
        desk.press(KeyCode::Char('m'));
        desk.app.view.error(status_text!("no item selected"));
        let at = desk.cells(Target::Entry(0))[0];
        desk.click(at, 2000);
        assert_eq!(desk.app.view.status, "no item selected");
        desk.click(at, 2100);
        assert_ne!(desk.app.view.status, "no item selected");
    }

    #[test]
    fn a_wheel_that_scrolls_nothing_makes_the_next_click_a_new_one() {
        // Over an empty column the wheel does nothing, but it is still a turn of the wheel.
        let mut desk = Desk::new(3);
        let at = desk.card(DONE, 0)[0];
        assert!(desk.click(at, 0));
        assert!(!desk.mouse(ScrollDown, over(READY), 100));
        assert!(!desk.click(at, 200));
        assert_eq!(desk.expanded(), None);

        // At the end of a list, where a double click would act on the selected entry.
        let mut desk = Desk::new(3);
        desk.app.view.move_picker = Some(crate::tui::app::MovePicker {
            item_key: "S-1".to_string(),
            from: Status::Backlog,
            options: vec![Status::Ready, Status::Cancelled],
            selected: 1,
        });
        let at = desk.cells(Target::Entry(1))[0];
        assert!(!desk.click(at, 0), "the last entry is selected already");
        assert!(!desk.mouse(ScrollDown, at, 100), "it is the last entry");
        assert!(!desk.click(at, 200), "it only selects the entry again");
        assert_eq!(desk.app.view.active_modal(), Some(Modal::MovePicker));
        let item = desk
            .app
            .store
            .get_item(desk.app.board.id, "S-1")
            .expect("read")
            .expect("the item");
        assert_eq!(item.status, Status::Backlog, "it was not moved");
    }
}
