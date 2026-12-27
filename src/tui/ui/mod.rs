//! Rendering the board and its overlays with ratatui.
//!
//! [`draw`] renders the board and then the topmost modal; each overlay family
//! lives in its own child module. Layout helpers shared by the overlays stay
//! here.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::domain::{CheckState, ReviewState};
use crate::service::PreparationStep;
use crate::tui::app::{BoardView, Modal, PendingOperation};

mod board;
mod charts;
mod details;
mod dialogs;
mod forms;
mod help;
mod i18n;
mod planner;
mod refusal;
mod reports;
mod theme;
mod wrap;

#[cfg(test)]
mod test_support;

pub use self::board::{hit_test, sprint_view_label};
#[cfg(test)]
pub use self::i18n::in_chinese;
pub use self::i18n::{fill, set_locale, status_label, tr, translate};
pub use self::refusal::explain;
pub use self::theme::set_theme;

use self::board::{board_layout, draw_columns, draw_header};
use self::charts::{draw_burndown, draw_cfd, draw_swimlane};
use self::details::{draw_details, draw_item_detail};
use self::dialogs::{
    DoneEvidence, draw_archive_modal, draw_batch_move_picker, draw_close_sprint_modal,
    draw_done_modal, draw_event_prompt, draw_move_picker, draw_prompt_preview, draw_sprint_history,
    draw_unlink_modal,
};
use self::forms::{
    draw_dropdown, draw_link_form, draw_new_item_modal, draw_note_form, draw_prompt_form,
    draw_rename_form, draw_rework_form, draw_sprint_edit_form, draw_sprint_form, draw_start_form,
};
use self::help::{draw_footer, draw_help};
use self::planner::{draw_planner, draw_planner_preview};
use self::reports::{draw_retro, draw_sprint_review, draw_standup};
use self::theme::{accent, on_accent};

pub fn draw(frame: &mut Frame, view: &BoardView) {
    if view.planner_open {
        draw_planner(frame, view, frame.area());
        if let Some(preview) = &view.planner_preview {
            draw_planner_preview(frame, view, preview, frame.area());
        }
        return;
    }

    let layout = board_layout(view, frame.area());
    draw_header(frame, view, layout.header);
    draw_columns(frame, view, &layout.columns);
    if let Some(area) = layout.details {
        draw_details(frame, view, area);
    }
    draw_footer(frame, view, layout.footer);

    // Paint bottom-up so the overlay that owns the keyboard is on top.
    for modal in view.open_modals().into_iter().rev() {
        draw_modal(frame, view, modal);
    }
}

fn draw_modal(frame: &mut Frame, view: &BoardView, modal: Modal) {
    let area = frame.area();
    match modal {
        // Full-screen; drawn by `draw` before the board.
        Modal::Planner | Modal::PlannerPreview => {}
        Modal::ItemDetail => {
            if let Some(detail) = &view.item_detail {
                draw_item_detail(frame, view, detail, area);
            }
        }
        Modal::PromptPreview => {
            if let Some(preview) = &view.prompt_preview {
                draw_prompt_preview(frame, preview, area);
            }
        }
        Modal::PendingUnlink => {
            if let Some(key) = &view.pending_unlink {
                draw_unlink_modal(frame, key, area);
            }
        }
        Modal::MovePicker => {
            if let Some(picker) = &view.move_picker {
                draw_move_picker(frame, picker, area);
            }
        }
        Modal::BatchMove => {
            if let Some(picker) = &view.batch_move {
                draw_batch_move_picker(frame, picker, area);
            }
        }
        Modal::StartForm => {
            if let Some(form) = &view.start_form {
                draw_start_form(frame, form, area);
            }
        }
        Modal::LinkForm => {
            if let Some(form) = &view.link_form {
                draw_link_form(frame, form, area);
            }
        }
        Modal::NoteForm => {
            if let Some(form) = &view.note_form {
                draw_note_form(frame, form, area);
            }
        }
        Modal::ReworkForm => {
            if let Some(form) = &view.rework_form {
                draw_rework_form(frame, form, area);
            }
        }
        Modal::PromptForm => {
            if let Some(form) = &view.prompt_form {
                draw_prompt_form(frame, form, area);
            }
        }
        Modal::RenameForm => {
            if let Some(form) = &view.rename_form {
                draw_rename_form(frame, form, area);
            }
        }
        Modal::SprintForm => {
            if let Some(form) = &view.sprint_form {
                draw_sprint_form(frame, form, area);
            }
        }
        Modal::SprintEditForm => {
            if let Some(form) = &view.sprint_edit_form {
                draw_sprint_edit_form(frame, form, area);
            }
        }
        Modal::PendingCloseSprint => {
            if let Some(preview) = &view.pending_close_sprint {
                draw_close_sprint_modal(frame, preview, area);
            }
        }
        Modal::SprintHistory => {
            if let Some(history) = &view.sprint_history {
                draw_sprint_history(frame, view, history, area);
            }
        }
        Modal::NewItem => {
            if let Some(form) = &view.new_item {
                draw_new_item_modal(frame, form, area);
            }
        }
        Modal::Dropdown => {
            if let Some(dropdown) = &view.dropdown {
                draw_dropdown(frame, dropdown, area);
            }
        }
        Modal::Standup => {
            if let Some(standup) = &view.standup {
                draw_standup(frame, standup, area);
            }
        }
        Modal::SprintReview => {
            if let Some(review) = &view.sprint_review {
                draw_sprint_review(frame, review, area);
            }
        }
        Modal::Retro => {
            if let Some(retro) = &view.retro {
                draw_retro(frame, retro, area);
            }
        }
        Modal::EventPrompt => {
            if let Some(prompt) = &view.event_prompt {
                draw_event_prompt(frame, prompt, area);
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
        Modal::Swimlane => {
            if let Some(swimlane) = &view.swimlane {
                draw_swimlane(frame, swimlane, area);
            }
        }
        Modal::PendingDone => {
            if let Some(key) = &view.pending_done {
                let item = view.items.iter().find(|item| &item.key == key);
                let evidence = DoneEvidence {
                    agent_approved: item
                        .and_then(|item| view.reviews.get(&item.id))
                        .is_some_and(|review| review.state == ReviewState::Approved),
                    completion: item.and_then(|item| view.completions.get(&item.id)),
                    acceptance: item.map(|item| view.acceptance(item)).unwrap_or_default(),
                    dod: item.and_then(|item| view.dod.get(&item.id)),
                    checks_running: item
                        .and_then(|item| view.checks.get(&item.id))
                        .is_some_and(|round| round.state == CheckState::Running),
                };
                draw_done_modal(frame, key, &evidence, &view.done_scroll, area);
            }
        }
        Modal::PendingArchive => {
            if let Some(pending) = &view.pending_archive {
                draw_archive_modal(frame, pending, area);
            }
        }
        Modal::Help => draw_help(frame, view.help_scroll, area),
    }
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
/// for how long it has been running.
fn pending_label(pending: &PendingOperation) -> String {
    let step = pending.step.as_ref();
    match step.and_then(|(step, since)| Some((step_label(step)?, since))) {
        Some((step, since)) => format!("{step}… {}s", since.elapsed().as_secs()),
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

fn active_style() -> Style {
    Style::default()
        .fg(on_accent())
        .bg(accent())
        .add_modifier(Modifier::BOLD)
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
