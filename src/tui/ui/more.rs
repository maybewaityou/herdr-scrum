//! The list of all that can be done now, which `⋯ More` in the last line opens.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, ListItem};

use crossterm::event::{KeyCode, KeyModifiers};

use super::dialogs::selected_text;
use super::help::hints_behind_more;
use super::i18n::{fill, tr};
use super::theme::{accent, hint_key};
use super::{centered_rect_fixed, clear_popup, draw_popup_list, padded};
use crate::tui::app::{BoardView, Modal, Target};

pub(super) fn draw_more(frame: &mut Frame, view: &BoardView, area: Rect) {
    let hints = hints_behind_more(view);
    let selected = view.lines_of_more().map(|(row, _)| row);
    let width_of = |text: &str| Span::raw(text).width();
    let keys = hints.iter().map(|hint| width_of(&hint.keys)).max();
    let keys = keys.unwrap_or_default();
    let lines: Vec<Line<'_>> = hints
        .iter()
        .enumerate()
        .map(|(row, hint)| {
            let is_selected = selected == Some(row);
            let style = selected_text(is_selected);
            Line::from(vec![
                Span::styled(if is_selected { "▸ " } else { "  " }, style),
                Span::styled(padded(&hint.keys, keys), style.fg(hint_key())),
                Span::styled(format!("  {}", tr(hint.description)), style),
            ])
        })
        .collect();

    let title = format!(" {} ", title(view));
    // Two blanks behind the longest line, and the frame.
    let widest = lines.iter().map(Line::width).max().unwrap_or_default() + 2;
    let width = widest.max(width_of(&title)) + 2;
    let width = u16::try_from(width).unwrap_or(u16::MAX).min(area.width);
    let height = u16::try_from(lines.len() + 2).unwrap_or(u16::MAX);
    let popup = centered_rect_fixed(width, height.min(area.height), area);
    clear_popup(frame, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(title);
    let count = lines.len();
    let entries = lines.into_iter().map(ListItem::new).collect();
    draw_popup_list(frame, view, Modal::More, block, entries, selected, popup);
    draw_ways_on(frame, view, count, popup);
}

/// What the list is about. With marks, some lines are about the marked items and some about the
/// selected one.
fn title(view: &BoardView) -> String {
    let more = tr("More");
    if view.below_more().is_some() {
        return more.to_string();
    }
    match (view.marked.len(), view.selected_item()) {
        (0, Some(item)) => format!("{more} · {}", item.key),
        (0, None) => more.to_string(),
        (count, _) => format!("{more} · {}", fill("{} marked", &[count.to_string()])),
    }
}

/// How many of the `count` lines are above and below those on the screen, on the frame. Without a
/// keyboard or a wheel, a click on that side of the frame leads there.
fn draw_ways_on(frame: &mut Frame, view: &BoardView, count: usize, popup: Rect) {
    let mut targets = view.targets.borrow_mut();
    let Some((first, last)) = targets.entries() else {
        return;
    };
    let side = |y| Rect {
        y,
        height: 1,
        ..popup
    };
    for (hidden, arrow, key, side) in [
        (first, "↑", KeyCode::PageUp, side(popup.y)),
        (
            count - 1 - last,
            "↓",
            KeyCode::PageDown,
            side(popup.bottom() - 1),
        ),
    ] {
        if hidden == 0 {
            continue;
        }
        let label = format!(" {arrow} {hidden} ");
        let width = u16::try_from(Span::raw(&label).width()).unwrap_or(u16::MAX);
        let place = Rect {
            x: side.right().saturating_sub(width + 1),
            width,
            ..side
        };
        let label = Span::styled(label, Style::default().fg(accent()));
        frame.render_widget(label, place.intersection(side));
        targets.add(side, Target::Key(key, KeyModifiers::NONE));
    }
}
