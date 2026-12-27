//! The key hint footer and the key binding help overlay.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

use super::centered_rect_fixed;
use super::i18n::tr;
use super::theme::{accent, hint_key, hint_text};

// Footer hints follow the lazyssh/lazytmux convention: navigation and the
// main workflow first, utilities next, then help, with quit always last.
type Hint = (&'static str, &'static str);

const FOOTER_WIDE: &[Hint] = &[
    ("hjkl", "Navigate"),
    ("⏎", "Details"),
    ("n", "New"),
    ("m", "Move"),
    ("s", "Start"),
    ("p", "Prompt"),
    ("d", "Done"),
    ("/", "Filter"),
    ("r", "Reload"),
    ("?", "Help"),
    ("q", "Quit"),
];

const FOOTER_MID: &[Hint] = &[
    ("hjkl", "Navigate"),
    ("⏎", "Details"),
    ("n", "New"),
    ("m", "Move"),
    ("s", "Start"),
    ("d", "Done"),
    ("/", "Filter"),
    ("?", "Help"),
    ("q", "Quit"),
];

const FOOTER_SMALL: &[Hint] = &[
    ("hjkl", "Navigate"),
    ("s", "Start"),
    ("/", "Filter"),
    ("?", "Help"),
    ("q", "Quit"),
];

const FOOTER_NARROW: &[Hint] = &[("?", "Help"), ("q", "Quit")];

fn hint_line(hints: &[Hint]) -> Line<'static> {
    let mut spans = Vec::with_capacity(hints.len() * 3);
    for (index, (key, description)) in hints.iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled("  • ", Style::default().fg(hint_text())));
        }
        spans.push(Span::styled(*key, Style::default().fg(hint_key())));
        spans.push(Span::styled(
            format!(" {}", tr(description)),
            Style::default().fg(hint_text()),
        ));
    }
    Line::from(spans)
}

pub(super) fn draw_footer(frame: &mut Frame, area: Rect) {
    // Only the most-used keys fit in the footer; the complete, grouped list
    // lives behind `?`. Hints stay packed to the left: stretching them across
    // a wide terminal would leave huge, uneven-looking gaps.
    let hints = if area.width >= 110 {
        FOOTER_WIDE
    } else if area.width >= 98 {
        FOOTER_MID
    } else if area.width >= 56 {
        FOOTER_SMALL
    } else {
        FOOTER_NARROW
    };
    frame.render_widget(Paragraph::new(hint_line(hints)), area);
}

struct HelpSection {
    title: &'static str,
    keys: &'static [(&'static str, &'static str)],
}

const HELP_SECTIONS: &[HelpSection] = &[
    HelpSection {
        title: "Navigate",
        keys: &[
            ("h / l  ← / →", "previous / next column"),
            ("j / k  ↓ / ↑", "next / previous item"),
            ("Enter", "full details (read-only)"),
            ("J / K  PgDn / PgUp", "scroll details"),
            ("Home / End", "details top / bottom"),
            ("C", "toggle Cancelled column"),
            ("H", "toggle Archived column"),
            ("/", "filter items"),
            ("c", "clear filter"),
        ],
    },
    HelpSection {
        title: "Items",
        keys: &[
            ("n", "new item"),
            ("e", "edit item in $EDITOR"),
            ("m", "move item (or marked items)"),
            ("Space", "mark / unmark for batch actions"),
            ("A", "archive / restore marked items"),
            ("[ / ]", "move within the priority group"),
            ("s", "start Ready item (or marked items), one agent each"),
            ("v", "request an independent agent review"),
            ("w", "return Review item for rework, with the reason"),
            ("p", "prompt the item's linked agent"),
            (
                "d",
                "mark Done (human confirm; runs finalize when configured)",
            ),
            ("b / u", "block (reason) / unblock (note)"),
            ("R", "rename item"),
            ("L / U", "link workspace/tab/pane/agent / unlink"),
            ("f", "focus item's agent pane"),
            ("P", "plan selected item"),
        ],
    },
    HelpSection {
        title: "Sprints & reports",
        keys: &[
            ("S", "start or plan a sprint"),
            ("E", "edit the viewed active/planned sprint"),
            ("X", "close sprint"),
            ("V", "sprint history / all items"),
            ("t", "daily standup"),
            ("B", "burndown for the active/closed sprint"),
            ("F", "cumulative flow for the active/closed sprint"),
            ("W", "swimlanes by kind/label/agent"),
            ("I", "sprint review: increment + feedback"),
            ("G", "requirements → sprint planner"),
        ],
    },
    HelpSection {
        title: "General",
        keys: &[
            ("r", "reload board"),
            ("Ctrl-Z", "undo the last single-item move"),
            ("?", "toggle this help"),
            ("q / Esc", "quit"),
            ("Ctrl-C", "quit"),
        ],
    },
    HelpSection {
        title: "Planner (G)",
        keys: &[
            ("Enter", "send message"),
            ("Ctrl-G", "generate sprint plan"),
            ("Ctrl-L", "clear conversation"),
            ("↑ / ↓  PgUp / PgDn", "scroll transcript"),
            ("Esc", "close planner"),
        ],
    },
    HelpSection {
        title: "Planner preview",
        keys: &[
            ("y / Enter", "accept plan and create sprint"),
            ("n / Esc / q", "close preview"),
            ("j / k  ↑ / ↓", "scroll"),
        ],
    },
    HelpSection {
        title: "Standup (t)",
        keys: &[
            ("j / k  ↑ / ↓", "scroll"),
            ("r", "refresh"),
            ("w", "write Markdown"),
            ("Esc / q / t", "close"),
        ],
    },
    HelpSection {
        title: "Details (Enter)",
        keys: &[
            ("j / k  ↑ / ↓", "scroll"),
            ("PgUp / PgDn", "scroll faster"),
            ("Home / End", "top / bottom"),
            ("Esc / q / Enter", "close"),
        ],
    },
    HelpSection {
        title: "Forms & pickers",
        keys: &[
            ("Tab / Shift-Tab", "next / previous field"),
            ("↑ / ↓  j / k", "choose option"),
            ("Enter / Space", "open / select / confirm"),
            ("← / →", "cycle option"),
            ("Esc", "cancel"),
        ],
    },
    HelpSection {
        title: "Filter mode (/)",
        keys: &[
            (
                "type",
                "filter by key, title, agent, label, description, ref",
            ),
            ("Backspace / Ctrl-U", "delete character / clear"),
            ("Enter / Esc", "apply / exit"),
        ],
    },
];

pub(super) fn draw_help(frame: &mut Frame, scroll: u16, area: Rect) {
    const KEY_WIDTH: usize = 18;

    let mut lines = Vec::new();
    for (index, section) in HELP_SECTIONS.iter().enumerate() {
        if index > 0 {
            lines.push(Line::from(""));
        }
        lines.push(Line::from(Span::styled(
            tr(section.title),
            Style::default().fg(accent()).add_modifier(Modifier::BOLD),
        )));
        for (key, description) in section.keys {
            let gap = KEY_WIDTH.saturating_sub(key.chars().count()) + 2;
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    (*key).to_string(),
                    Style::default().fg(accent()).add_modifier(Modifier::BOLD),
                ),
                Span::raw(" ".repeat(gap)),
                Span::raw(tr(description).to_string()),
            ]));
        }
    }
    let total = lines.len() as u16;

    let width = (area.width.saturating_mul(84) / 100).clamp(1, 78);
    let height = total
        .saturating_add(3) // borders + key hint line
        .min(area.height.saturating_sub(2))
        .min(area.height.saturating_mul(80) / 100)
        .max(6);
    let popup = centered_rect_fixed(width, height, area);
    frame.render_widget(Clear, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("Help · key bindings")));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(inner);

    let max_scroll = total.saturating_sub(chunks[0].height);
    let offset = scroll.min(max_scroll);
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), chunks[0]);

    let hint = if max_scroll > 0 {
        "↑/↓, j/k scroll · PgUp/PgDn · ? / Esc close"
    } else {
        "? / Esc close"
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            hint,
            Style::default().fg(Color::DarkGray),
        )))
        .alignment(Alignment::Center),
        chunks[1],
    );
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use crate::tui::ui::draw;
    use crate::tui::ui::test_support::*;

    #[test]
    fn renders_the_key_binding_help_overlay() {
        let backend = TestBackend::new(120, 70);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.help_open = true;

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("Help · key bindings"));
        assert!(rendered.contains("toggle this help"));
        assert!(rendered.contains("mark Done"));
        assert!(
            rendered.contains("start Ready item"),
            "help should list the start key: {rendered}"
        );
    }
}
