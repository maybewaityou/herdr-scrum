//! Rendering the board and its overlays with ratatui.
//!
//! [`draw`] renders the board, the open overlays over it and the footer with the
//! keys that work now. Each overlay family lives in its own child module. Layout
//! helpers shared by the overlays stay here.

use std::cell::Cell;

use ratatui::Frame;
use ratatui::buffer::{self, CellWidth};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState};

use crate::domain::{Message, ReviewState};
use crate::service::PreparationStep;
use crate::tui::app::{BoardView, Modal, PendingOperation, Target};

mod answers;
mod board;
mod boards;
mod charts;
mod conflict;
mod details;
mod dialogs;
mod follow_ups;
mod forms;
mod glide;
mod guide;
mod help;
mod i18n;
mod joined;
mod machine_form;
mod machines;
mod marks;
mod modal_hints;
mod more;
mod planner;
mod push;
mod push_text;
mod refusal;
mod reports;
mod status_text;
mod text_box;
mod text_rows;
mod theme;
mod wrap;
mod written;

#[cfg(test)]
mod click_tests;
#[cfg(test)]
mod discard_tests;
#[cfg(test)]
mod edit_form_tests;
#[cfg(test)]
mod form_error_tests;
#[cfg(test)]
mod frame_tests;
#[cfg(test)]
mod glide_tests;
#[cfg(test)]
mod hint_tests;
#[cfg(test)]
mod language_tests;
#[cfg(test)]
mod lit_bar_tests;
#[cfg(test)]
mod narrow_tests;
#[cfg(test)]
mod report_message_tests;
#[cfg(test)]
mod selection_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod warnings_tests;
#[cfg(test)]
mod wheel_tests;

pub use self::board::{BoardPart, part_at, sprint_view_label};
pub use self::forms::SEND_REWORK;
pub use self::help::keys_behind_more;
#[cfg(test)]
pub use self::i18n::in_chinese;
pub use self::i18n::{
    edited_field_label, fill, is_translated, set_locale, status_label, tr, translate,
    waiting_keys_in_text,
};
pub use self::joined::joined_label;
pub use self::marks::difficulty_label;
pub use self::push::commit_count;
pub use self::refusal::{explain_elsewhere, explain_in, restore_first};
pub(crate) use self::status_text::status_text;
pub use self::status_text::{StatusText, placeholders};
pub use self::text_rows::{TextCursor, TextRows};
pub use self::theme::set_theme;
pub use self::wrap::hanging_text;

/// A service message in the language of the board, with the aliases of the Machines.
pub fn translate_in(view: &BoardView, message: &Message) -> String {
    self::i18n::translate_with(message, &|name| {
        let shown = view.display_name(name);
        (shown != name).then(|| shown.to_string())
    })
}

/// [`translate_in`] with the real name in parentheses, for the details.
pub(super) fn translate_in_full(view: &BoardView, message: &Message) -> String {
    self::i18n::translate_with(message, &|name| {
        let shown = view.display_name(name);
        (shown != name).then(|| format!("{shown} ({name})"))
    })
}

use self::answers::draw_click_question;
use self::board::{board_layout, draw_arrows, draw_columns, draw_header, first_to_fit};
use self::boards::{draw_boards, draw_deleted};
use self::charts::{draw_burndown, draw_cfd, draw_flow, draw_swimlane};
use self::conflict::draw_conflict;
use self::details::{draw_details, draw_item_detail};
use self::dialogs::{
    DoneEvidence, draw_archive_modal, draw_batch_move_picker, draw_close_sprint_modal,
    draw_dependencies, draw_done_modal, draw_event_prompt, draw_move_picker, draw_prompt_preview,
    draw_round_dialog, draw_sprint_history, draw_unlink_modal, draw_unplan_modal,
};
use self::follow_ups::draw_follow_ups;
use self::forms::{
    draw_dropdown, draw_link_form, draw_new_item_modal, draw_note_form, draw_prompt_form,
    draw_rename_form, draw_rework_form, draw_sprint_edit_form, draw_sprint_form, draw_start_form,
};
use self::glide::draw_gliding;
use self::guide::draw_guide;
use self::help::{draw_footer, draw_help, draw_modal_footer};
use self::machine_form::draw_machine_form;
use self::machines::{draw_away, draw_machines, draw_take_back};
use self::more::draw_more;
use self::planner::{draw_planner, draw_planner_preview};
use self::push::draw_push;
use self::reports::{draw_retro, draw_sprint_review, draw_standup};
use self::text_box::draw_text_box;
use self::theme::{accent, on_accent, selection_bg, text, yellow};

pub fn draw(frame: &mut Frame, view: &BoardView) {
    view.prune_form_problems();
    // For all that is drawn without a colour of its own.
    let area = frame.area();
    frame.buffer_mut().set_style(area, text());
    let open = view.open_modals();
    let top = open.first().copied();
    view.targets.borrow_mut().clear();
    *view.form_view.borrow_mut() = None;
    // The next time that a list opens, it starts at its top.
    let mut list_tops = view.list_tops.borrow_mut();
    list_tops.retain(|modal, _| open.contains(modal));
    drop(list_tops);
    view.form_scroll
        .borrow_mut()
        .retain(|modal, _| open.contains(modal));
    let mut lit_bars = Vec::new();
    // The planner takes the place of the board, and so does the news that it is deleted.
    if !view.planner_open && !view.is_deleted {
        let layout = board_layout(view, frame.area());
        let details_too_low = view.show_details && layout.details.is_none();
        draw_header(frame, view, layout.header, details_too_low);
        let moving = draw_columns(frame, view, &layout.columns);
        draw_arrows(frame, view, layout.arrows);
        if let Some(area) = layout.details {
            draw_details(frame, view, area);
        }
        // The keys that these name do nothing while an overlay is open.
        if top.is_none() {
            draw_guide(frame, view, &layout.columns);
            draw_footer(frame, view, layout.footer);
        }
        draw_gliding(frame, moving.gliding, &layout.columns);
        lit_bars = moving.lit_bars;
    } else {
        view.forget_motion();
    }
    view.follow_light(!lit_bars.is_empty());
    let Some(top) = top else {
        return;
    };

    // The footer has the keys of the overlay, so nothing may cover it.
    let [area, footer] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(frame.area());
    let mut scrolls = false;
    let bars = cells_at(frame, &lit_bars);
    // Paint bottom-up so the overlay that owns the keyboard is on top.
    for modal in open.into_iter().rev() {
        // A click only hits what is in the overlay on top.
        view.targets.borrow_mut().clear();
        *view.form_view.borrow_mut() = None;
        scrolls = draw_modal(frame, view, modal, area);
    }
    // Behind an overlay, nobody sees the light.
    let left = cells_at(frame, &lit_bars);
    view.follow_light(bars.iter().zip(&left).any(|(bar, left)| bar == left));
    draw_modal_footer(frame, view, top, scrolls, footer);
}

/// What the frame has at `areas` so far.
fn cells_at(frame: &mut Frame, areas: &[Rect]) -> Vec<buffer::Cell> {
    let buffer = frame.buffer_mut();
    let positions = areas.iter().flat_map(|area| area.positions());
    positions.map(|at| buffer[at].clone()).collect()
}

/// Whether there is more text than fits into the overlay, so that it scrolls.
fn draw_modal(frame: &mut Frame, view: &BoardView, modal: Modal, area: Rect) -> bool {
    let asks = view.asks_to_discard && view.active_modal() == Some(modal);
    match modal {
        Modal::More => draw_more(frame, view, area),
        Modal::ClickQuestion => {
            if let Some(question) = &view.click_question {
                draw_click_question(frame, view, question, area);
            }
        }
        Modal::TextBox => {
            if let Some(text_box) = &view.text_box {
                draw_text_box(frame, view, text_box, asks, area);
            }
        }
        Modal::Planner => return draw_planner(frame, view, asks, area),
        Modal::PlannerPreview => {
            if let Some(preview) = &view.planner_preview {
                return draw_planner_preview(frame, view, preview, area);
            }
        }
        Modal::ItemDetail => {
            if let Some(detail) = &view.item_detail {
                return draw_item_detail(frame, view, detail, area);
            }
        }
        Modal::PromptPreview => {
            if let Some(preview) = &view.prompt_preview {
                return draw_prompt_preview(frame, preview, area);
            }
        }
        Modal::PendingUnlink => {
            if let Some(key) = &view.pending_unlink {
                draw_unlink_modal(frame, view, key, area);
            }
        }
        Modal::MovePicker => {
            if let Some(picker) = &view.move_picker {
                draw_move_picker(frame, view, picker, area);
            }
        }
        Modal::Dependencies => {
            if let Some(picker) = &view.dependency_picker {
                draw_dependencies(frame, view, picker, area);
            }
        }
        Modal::Machines => {
            if let Some(picker) = &view.machine_picker {
                draw_machines(frame, view, picker, asks, area);
            }
        }
        Modal::MachineForm => {
            if let Some(form) = &view.machine_form {
                return draw_machine_form(frame, view, form, asks, area);
            }
        }
        Modal::EditConflict => {
            if let Some(dialog) = &view.conflict {
                return draw_conflict(frame, view, dialog, area);
            }
        }
        Modal::BatchMove => {
            if let Some(picker) = &view.batch_move {
                draw_batch_move_picker(frame, view, picker, area);
            }
        }
        Modal::StartForm => {
            if let Some(form) = &view.start_form {
                return draw_start_form(frame, view, form, area);
            }
        }
        Modal::LinkForm => {
            if let Some(form) = &view.link_form {
                return draw_link_form(frame, view, form, asks, area);
            }
        }
        Modal::NoteForm => {
            if let Some(form) = &view.note_form {
                return draw_note_form(frame, view, form, asks, area);
            }
        }
        Modal::ReworkForm => {
            if let Some(form) = &view.rework_form {
                return draw_rework_form(frame, view, form, asks, area);
            }
        }
        Modal::PromptForm => {
            if let Some(form) = &view.prompt_form {
                return draw_prompt_form(frame, view, form, asks, area);
            }
        }
        Modal::RenameForm => {
            if let Some(form) = &view.rename_form {
                return draw_rename_form(frame, view, form, asks, area);
            }
        }
        Modal::SprintForm => {
            if let Some(form) = &view.sprint_form {
                return draw_sprint_form(frame, view, form, asks, area);
            }
        }
        Modal::SprintEditForm => {
            if let Some(form) = &view.sprint_edit_form {
                return draw_sprint_edit_form(frame, view, form, asks, area);
            }
        }
        Modal::PendingCloseSprint => {
            if let Some(preview) = &view.pending_close_sprint {
                draw_close_sprint_modal(frame, view, preview, area);
            }
        }
        Modal::SprintHistory => {
            if let Some(history) = &view.sprint_history {
                draw_sprint_history(frame, view, history, area);
            }
        }
        Modal::Boards => draw_boards(frame, view, area),
        Modal::Deleted => draw_deleted(frame, view, area),
        Modal::NewItem => {
            if let Some(form) = &view.new_item {
                return draw_new_item_modal(frame, view, form, asks, area);
            }
        }
        Modal::Dropdown => {
            if let Some(dropdown) = &view.dropdown {
                draw_dropdown(frame, view, dropdown, area);
            }
        }
        Modal::Standup => {
            if let Some(standup) = &view.standup {
                return draw_standup(frame, view, standup, area);
            }
        }
        Modal::SprintReview => {
            if let Some(review) = &view.sprint_review {
                return draw_sprint_review(frame, view, review, asks, area);
            }
        }
        Modal::Retro => {
            if let Some(retro) = &view.retro {
                return draw_retro(frame, view, retro, area);
            }
        }
        Modal::FollowUps => {
            if let Some(list) = &view.follow_up_list {
                return draw_follow_ups(frame, view, list, area);
            }
        }
        Modal::EventPrompt => {
            if let Some(prompt) = &view.event_prompt {
                draw_event_prompt(frame, view, prompt, area);
            }
        }
        Modal::Burndown => {
            if let Some(burndown) = &view.burndown {
                draw_burndown(frame, burndown, area);
            }
        }
        Modal::Cfd => {
            if let Some(cfd) = &view.cfd {
                draw_cfd(frame, cfd, area);
            }
        }
        Modal::Flow => {
            if let Some(flow) = &view.flow {
                return draw_flow(frame, flow, area);
            }
        }
        Modal::Swimlane => {
            if let Some(swimlane) = &view.swimlane {
                draw_swimlane(frame, view, swimlane, area);
            }
        }
        Modal::PendingDone => {
            if let Some(key) = &view.pending_done {
                let item = view.items.iter().find(|item| &item.key == key);
                let main = view.joined.as_ref().map(|joined| &joined.main_machine);
                let evidence = DoneEvidence {
                    agent_approved: item
                        .and_then(|item| view.reviews.get(&item.id))
                        .is_some_and(|review| review.state == ReviewState::Approved),
                    completion: item.and_then(|item| view.completions.get(&item.id)),
                    acceptance: item.map(|item| view.acceptance(item)).unwrap_or_default(),
                    // That of another Machine is not known here.
                    dod: item
                        .filter(|_| main.is_none())
                        .and_then(|item| view.dod.get(&item.id)),
                    open_checks: item.and_then(|item| view.open_checks(item.id)),
                    obstacle: view.done_obstacle.as_deref(),
                    main_machine: main.map(|name| view.display_name(name)),
                };
                return draw_done_modal(frame, view, key, &evidence, &view.done_scroll, area);
            }
        }
        Modal::TakeBack => {
            if let Some(dialog) = &view.take_back {
                draw_take_back(frame, view, dialog, area);
            }
        }
        Modal::Away => {
            if let Some(dialog) = &view.away {
                return draw_away(frame, view, dialog, area);
            }
        }
        Modal::Push => {
            if let Some(dialog) = &view.push_dialog {
                return draw_push(frame, view, dialog, area);
            }
        }
        Modal::Round => {
            if let Some(dialog) = &view.round_dialog {
                draw_round_dialog(frame, view, dialog, area);
            }
        }
        Modal::PendingArchive => {
            if let Some(pending) = &view.pending_archive {
                draw_archive_modal(frame, view, pending, area);
            }
        }
        Modal::PendingUnplan => {
            if let Some(pending) = &view.pending_unplan {
                draw_unplan_modal(frame, view, pending, area);
            }
        }
        Modal::Help => return draw_help(frame, view, area),
    }
    false
}

/// A step of the Preparation. `None` once it is over: the start itself goes on.
fn step_label(step: &PreparationStep) -> Option<String> {
    match step {
        PreparationStep::CopyFiles(count) => {
            Some(fill("copying ignored files ({})", &[count.to_string()]))
        }
        PreparationStep::Setup(_) => Some(tr("running setup").to_string()),
        PreparationStep::Done => None,
    }
}

/// What a worker is doing for an item. A step that can take minutes also shows
/// for how long it has been running. What another Machine is asked for says who that is.
fn pending_label(pending: &PendingOperation) -> String {
    if let Some(sent) = &pending.sent {
        return fill("sent to {}…", &[sent.machine.as_str()]);
    }
    let step = pending.step.as_ref();
    match step.and_then(|(step, since)| Some((step_label(step)?, since))) {
        Some((step, since)) => fill("{}… {}s", &[step, since.elapsed().as_secs().to_string()]),
        None => format!("{}…", tr(pending.kind.label())),
    }
}

/// `line` in at most `width` terminal columns. One that is cut ends in `…`.
fn fit_line(line: Line<'static>, width: usize) -> Line<'static> {
    if line.width() <= width {
        return line;
    }
    let mut left = width.saturating_sub(1);
    let mut spans = Vec::new();
    for span in line.spans {
        let mut text = String::new();
        // As they are drawn: an emoji can consist of several characters.
        for grapheme in span.styled_graphemes(Style::default()) {
            let grapheme_width = Span::raw(grapheme.symbol).width();
            if grapheme_width > left {
                text.push('…');
                spans.push(Span::styled(text, span.style));
                return Line::from(spans);
            }
            left -= grapheme_width;
            text.push_str(grapheme.symbol);
        }
        spans.push(Span::styled(text, span.style));
    }
    Line::from(spans)
}

/// `text` with blanks behind it up to `width` terminal columns. `{:<width$}` counts
/// characters, and a Chinese one takes two columns.
pub fn padded(text: &str, width: usize) -> String {
    let blanks = width.saturating_sub(Span::raw(text).width());
    format!("{text}{}", " ".repeat(blanks))
}

/// Such as `3pt`, or `-` without an estimate.
fn points_label(points: Option<u32>) -> String {
    let points = points.map(|points| fill("{}pt", &[points.to_string()]));
    points.unwrap_or_else(|| "-".to_string())
}

/// `name (count)` in at most `width` terminal columns. Only the name is cut.
fn fit_count(name: &str, count: usize, width: usize) -> String {
    let count = format!(" ({count})");
    let room = width.saturating_sub(count.len());
    let name = fit_line(Line::from(name.to_string()), room);
    // Marked as cut if not even the count fits: part of a number would be wrong.
    fit_line(Line::from(format!("{name}{count}")), width).to_string()
}

/// How far down text can be scrolled that is shown in `height` rows.
fn max_scroll(lines: &[Line<'_>], height: u16) -> u16 {
    let hidden = lines.len().saturating_sub(usize::from(height));
    u16::try_from(hidden).unwrap_or(u16::MAX)
}

/// The offset to draw at. What is stored goes back into range as well, or the keys
/// that went past the end would have to be taken back before anything moves again.
fn keep_in_range(scroll: &Cell<u16>, max_scroll: u16) -> u16 {
    let offset = scroll.get().min(max_scroll);
    scroll.set(offset);
    offset
}

/// On the lower side of a form while the next Esc discards what was entered in it.
/// Which key that is stands in the footer.
fn discard_question(asks: bool) -> Line<'static> {
    if !asks {
        return Line::default();
    }
    let style = Style::default().fg(yellow()).add_modifier(Modifier::BOLD);
    let question = tr("Press again to discard what you entered");
    Line::styled(format!(" {question} "), style)
}

/// Behind every line of the selected card or of the selected entry of a list, from one
/// border to the other. The text on it keeps its colours.
fn selection_style() -> Style {
    Style::default().bg(selection_bg())
}

/// The field or the button of a form that the keys are for.
fn active_style() -> Style {
    Style::default()
        .fg(on_accent())
        .bg(accent())
        .add_modifier(Modifier::BOLD)
}

/// Draw the entries of a list, each of which a click selects. `top` is the first one that was
/// on the screen, and the list scrolls no further from there than the selected one needs: what
/// the human clicks on stays under the pointer. Returns the first one now.
fn draw_list(
    frame: &mut Frame,
    view: &BoardView,
    entries: Vec<ListItem<'_>>,
    selected: Option<usize>,
    top: usize,
    area: Rect,
) -> usize {
    let height = |entry: &ListItem<'_>| u16::try_from(entry.height()).unwrap_or(u16::MAX);
    let heights: Vec<u16> = entries.iter().map(height).collect();
    // With more room than before, no row stays empty that entries above could take.
    let top = top.min(first_to_fit(&heights, area.height));
    let mut state = ListState::default()
        .with_offset(top)
        .with_selected(selected);
    let list = List::new(entries).highlight_style(selection_style());
    frame.render_stateful_widget(list, area, &mut state);

    let mut targets = view.targets.borrow_mut();
    let mut left = area;
    for (row, height) in heights.into_iter().enumerate().skip(state.offset()) {
        // One that does not fit as a whole is not drawn.
        if height > left.height {
            break;
        }
        targets.add(Rect { height, ..left }, Target::Entry(row));
        left.y += height;
        left.height -= height;
    }
    state.offset()
}

/// The popup of an overlay that has nothing but a list. See [`draw_list`].
fn draw_popup_list(
    frame: &mut Frame,
    view: &BoardView,
    modal: Modal,
    block: Block<'_>,
    entries: Vec<ListItem<'_>>,
    selected: Option<usize>,
    popup: Rect,
) {
    let area = block.inner(popup);
    frame.render_widget(block, popup);
    let top = view.list_tops.borrow().get(&modal).copied();
    let top = draw_list(frame, view, entries, selected, top.unwrap_or(0), area);
    view.list_tops.borrow_mut().insert(modal, top);
}

/// Clear the place of a popup before it is drawn. Every overlay goes through here.
///
/// A wide character that starts just left of the popup reaches into it. ratatui
/// never writes the cell behind a wide character to the terminal, so the border
/// of the popup would be missing there: such a character becomes a space.
fn clear_popup(frame: &mut Frame, popup: Rect) {
    frame.render_widget(Clear, popup);
    frame.buffer_mut().set_style(popup, text());
    let Some(left) = popup.x.checked_sub(1) else {
        return;
    };
    let buffer = frame.buffer_mut();
    for y in popup.top()..popup.bottom() {
        if let Some(cell) = buffer.cell_mut((left, y))
            && cell.cell_width() > 1
        {
            cell.set_symbol(" ");
        }
    }
}

fn centered_rect_fixed(width: u16, height: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(area.height.saturating_sub(height) / 2),
            Constraint::Length(height),
            Constraint::Min(0),
        ])
        .split(area);
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(area.width.saturating_sub(width) / 2),
            Constraint::Length(width),
            Constraint::Min(0),
        ])
        .split(vertical[1]);
    horizontal[1]
}

fn active_text(active: bool, value: &str) -> String {
    if active {
        format!("{value}_")
    } else {
        value.to_string()
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1]);
    horizontal[1]
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::draw;
    use super::test_support::*;
    use crate::domain::Status;
    use crate::tui::app::{BoardView, BurndownView, ItemDetailView, NewItemForm, PromptPreview};

    /// A board full of Chinese titles. They start at even and at odd columns.
    fn chinese_board() -> BoardView {
        let mut view = sample_view();
        let item = view.items.remove(0);
        for status in Status::ALL {
            for title in ["弹窗盖住中文标题时边框保持完整", "a弹窗盖住中文标题时边框"]
            {
                let mut item = item.clone();
                item.id = view.items.len() as i64 + 1;
                item.key = format!("S-{}", item.id);
                item.title = title.repeat(4);
                item.status = status;
                view.items.push(item);
            }
        }
        view
    }

    /// The Chinese board under popups of different widths. The text in them is
    /// short: this is about what they cover, not about how they wrap their own.
    fn popups_over_chinese() -> [(&'static str, BoardView); 6] {
        let opened = |open: fn(&mut BoardView)| {
            let mut view = chinese_board();
            open(&mut view);
            view
        };
        [
            ("help", opened(|view| view.help_open = true)),
            (
                "unlink",
                opened(|view| view.pending_unlink = Some("S-1".to_string())),
            ),
            (
                "new item",
                opened(|view| view.new_item = Some(NewItemForm::default())),
            ),
            (
                "item detail",
                opened(|view| {
                    view.item_detail = Some(ItemDetailView {
                        item: sample_view().items.remove(0),
                        events: Vec::new(),
                        scroll: Default::default(),
                    });
                }),
            ),
            (
                "prompt preview",
                opened(|view| {
                    view.prompt_preview = Some(PromptPreview {
                        text: "brief".to_string(),
                        scroll: Default::default(),
                    });
                }),
            ),
            (
                "burndown",
                opened(|view| {
                    view.burndown = Some(BurndownView {
                        sprint: burndown_sprint(),
                        snapshots: Vec::new(),
                        today: "2026-12-02".parse().expect("date"),
                    });
                }),
            ),
        ]
    }

    /// The column and row where `symbol` is first on the screen.
    fn position(cells: &[Vec<String>], symbol: &str) -> Option<(usize, usize)> {
        cells.iter().enumerate().find_map(|(y, row)| {
            let x = row.iter().position(|cell| cell == symbol)?;
            Some((x, y))
        })
    }

    #[test]
    fn popups_keep_their_border_over_wide_characters() {
        let board = chinese_board();
        let popups = popups_over_chinese();
        let (mut cut_left, mut cut_right, mut at_the_left_edge) = (0, 0, 0);
        for width in 40..=160 {
            for (name, view) in &popups {
                let place = format!("{name}, {width} columns");
                let mut terminal = Terminal::new(TestBackend::new(width, 30)).expect("terminal");
                terminal.draw(|frame| draw(frame, &board)).expect("draw");
                let before = terminal_cells(&terminal);
                // Only popups have round corners.
                assert_eq!(position(&before, "╭"), None);
                terminal.draw(|frame| draw(frame, view)).expect("draw");
                let after = terminal_cells(&terminal);

                let corner = |symbol| {
                    position(&after, symbol).unwrap_or_else(|| panic!("{place}: no {symbol}"))
                };
                let (left, top) = corner("╭");
                let (right, bottom) = corner("╯");
                assert_eq!(corner("╮"), (right, top), "{place}");
                assert_eq!(corner("╰"), (left, bottom), "{place}");
                for (y, row) in after.iter().enumerate().take(bottom).skip(top + 1) {
                    assert_eq!(row[left], "│", "{place}, row {y}");
                    assert_eq!(row[right], "│", "{place}, row {y}");
                }
                // The buttons of a question are on the lower side.
                let below = after[bottom][left + 1..right].concat();
                let mut between = below.split(']').map(|part| part.split('[').next());
                let is_line =
                    |part: Option<&str>| part.is_some_and(|it| it.chars().all(|it| it == '─'));
                assert!(between.all(is_line), "{place}: {below}");
                at_the_left_edge += usize::from(left == 0);

                // The last row is the footer, which follows what is open.
                for (y, row) in before.iter().enumerate().take(before.len() - 1) {
                    let beside = (top..=bottom).contains(&y);
                    for (x, cell) in row.iter().enumerate() {
                        if beside && (left..=right).contains(&x) {
                            continue;
                        }
                        // The second half of a wide character is empty.
                        let expected = if beside && x + 1 == left && row[left].is_empty() {
                            cut_left += 1;
                            " "
                        } else if beside && x == right + 1 && cell.is_empty() {
                            cut_right += 1;
                            " "
                        } else {
                            cell
                        };
                        assert_eq!(after[y][x], expected, "{place}, row {y}, column {x}");
                    }
                }

                // Without the popup everything is back.
                terminal.draw(|frame| draw(frame, &board)).expect("draw");
                assert_eq!(terminal_cells(&terminal), before, "{place}");
            }
        }
        assert!(cut_left > 0 && cut_right > 0 && at_the_left_edge > 0);
    }

    /// Fails for every file but this one and `home` that contains `code`.
    fn assert_only_in(home: &str, code: &str) {
        let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tui/ui");
        for entry in std::fs::read_dir(directory).expect("directory") {
            let path = entry.expect("entry").path();
            if path.ends_with("mod.rs") || path.ends_with(home) {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("source");
            assert!(!source.contains(code), "{}", path.display());
        }
    }

    /// A popup that is cleared in another way can lose its left border.
    #[test]
    fn only_clear_popup_uses_the_clear_widget() {
        assert_only_in("mod.rs", "Clear,");
    }

    /// Chinese text that ratatui wraps can cover the right border.
    #[test]
    fn only_the_wrap_module_breaks_text_into_lines() {
        assert_only_in("wrap.rs", "Wrap {");
    }
}
