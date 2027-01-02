//! The buttons below a question, for whoever has no keyboard. They say the same as the footer and
//! are on the lower side of the frame, so that the text has all the room in it.

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use super::i18n::tr;
use super::modal_hints::modal_hints;
use super::theme::{accent, yellow};
use super::wrap::wrapped;
use super::{centered_rect_fixed, clear_popup};
use crate::tui::app::{BoardView, ClickQuestion, Modal, Target};

/// Between two buttons. Half of it belongs to each of them: a finger is not precise.
const GAP: u16 = 2;

/// The buttons for a question, in as many rows as they need.
pub(super) struct Answers(Vec<Vec<(String, Target)>>);

impl Answers {
    /// A single button for what an overlay can do without having asked. `does` says more than the
    /// footer, which has no room for that.
    pub(super) fn button(does: &'static str, code: KeyCode) -> Self {
        let target = Target::Key(code, KeyModifiers::NONE);
        Self(vec![vec![(label(does), target)]])
    }

    /// Those of `modal` in its present state, for a frame of this `width`. All of them are there,
    /// however narrow it is.
    pub(super) fn of(view: &BoardView, modal: Modal, width: u16) -> Self {
        let (hints, close) = modal_hints(view, modal, false);
        let hints = hints.into_iter().chain([close]);
        let buttons = hints.filter_map(|hint| {
            let does = match (modal, hint.description) {
                // The footer has no room to say what.
                (Modal::TakeBack, "Edit") => "Alias and colour",
                (_, description) => description,
            };
            Some((label(does), hint.target?))
        });
        let room = width.saturating_sub(2);
        let mut rows: Vec<Vec<(String, Target)>> = Vec::new();
        for button in buttons {
            match rows.last_mut() {
                Some(row) if row_width(row) + GAP + width_of(&button.0) <= room => row.push(button),
                _ => rows.push(vec![button]),
            }
        }
        Self(rows)
    }

    /// How many rows they take inside the frame, above the one on its lower side.
    pub(super) fn rows_inside(&self) -> u16 {
        u16::try_from(self.0.len().saturating_sub(1)).unwrap_or(u16::MAX)
    }

    /// What they leave of the `inside` of the frame.
    pub(super) fn above(&self, inside: Rect) -> Rect {
        Rect {
            height: inside.height.saturating_sub(self.rows_inside()),
            ..inside
        }
    }

    /// Show them on the lower side of `popup`. `area` has the overlay, without the footer.
    pub(super) fn draw(&self, frame: &mut Frame, view: &BoardView, popup: Rect, area: Rect) {
        let inside = popup.width.saturating_sub(2);
        let count = self.0.len();
        for (index, row) in self.0.iter().enumerate() {
            let below = u16::try_from(count - index).unwrap_or(u16::MAX);
            // In a very low window, the last ones are what fits: they lead out of the question.
            if below >= popup.height {
                continue;
            }
            let y = popup.bottom() - below;
            let mut left = popup.x + 1 + inside.saturating_sub(row_width(row)) / 2;
            let (top, bottom) = (u16::from(index == 0), u16::from(index + 1 == count));
            for (at, (label, target)) in row.iter().enumerate() {
                let place = Rect::new(left, y, width_of(label), 1);
                let style = if index == 0 && at == 0 && count + row.len() > 2 {
                    Style::default().fg(accent()).add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                let shown = place.intersection(Rect::new(popup.x + 1, y, inside, 1));
                frame.render_widget(Span::styled(label.as_str(), style), shown);
                // The rows above and below the buttons belong to them as well.
                let reach = Rect {
                    x: place.x.saturating_sub(GAP / 2),
                    y: y.saturating_sub(top),
                    width: place.width + GAP,
                    height: 1 + top + bottom,
                };
                let reach = reach.intersection(area);
                view.targets.borrow_mut().add(reach, *target);
                left += place.width + GAP;
            }
        }
    }
}

fn label(does: &'static str) -> String {
    format!("[ {} ]", tr(does))
}

fn width_of(label: &str) -> u16 {
    u16::try_from(Span::raw(label).width()).unwrap_or(u16::MAX)
}

fn row_width(row: &[(String, Target)]) -> u16 {
    let gaps = GAP * u16::try_from(row.len().saturating_sub(1)).unwrap_or_default();
    row.iter().map(|(label, _)| width_of(label)).sum::<u16>() + gaps
}

/// What a click asks before it does what its key does at once.
pub(super) fn draw_click_question(
    frame: &mut Frame,
    view: &BoardView,
    question: &ClickQuestion,
    area: Rect,
) {
    let width = area.width.saturating_sub(4).min(60);
    let style = Style::default().fg(yellow()).add_modifier(Modifier::BOLD);
    let text = Line::styled(question.text.to_string(), style);
    let lines = wrapped([text], usize::from(width.saturating_sub(2)));
    let answers = Answers::of(view, Modal::ClickQuestion, width);
    // With a blank line, for a finger that comes down above a button.
    let height = u16::try_from(lines.len() + 3).unwrap_or(u16::MAX);
    let height = height.saturating_add(answers.rows_inside());
    let popup = centered_rect_fixed(width, height.min(area.height), area);
    clear_popup(frame, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("Please confirm")));
    frame.render_widget(Paragraph::new(lines).block(block), popup);
    answers.draw(frame, view, popup, area);
}
