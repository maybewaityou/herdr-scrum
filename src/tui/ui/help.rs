//! The key hint footer and the key binding help overlay.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

use super::centered_rect_fixed;
use super::i18n::tr;
use super::theme::{accent, hint_key, hint_text};

/// A key, what it does and its rank: a footer that is too narrow loses the hint
/// with the highest rank first.
type Hint = (&'static str, &'static str, u8);

// Footer hints follow the lazyssh/lazytmux convention: navigation and the
// main workflow first, utilities next, then help, with quit always last.
const FOOTER: &[Hint] = &[
    ("hjkl", "Navigate", 1),
    ("⏎", "Details", 8),
    ("n", "New", 7),
    ("m", "Move", 5),
    ("s", "Start", 2),
    ("f", "Focus", 4),
    ("p", "Prompt", 9),
    ("d", "Done", 6),
    ("/", "Filter", 3),
    ("r", "Reload", 10),
    ("?", "Help", 0),
    ("q", "Quit", 0),
];

/// The hints up to `rank`.
fn hint_line(rank: u8) -> Line<'static> {
    let mut spans = Vec::with_capacity(FOOTER.len() * 3);
    for (key, description, _) in FOOTER.iter().filter(|hint| hint.2 <= rank) {
        if !spans.is_empty() {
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

/// As many hints as fit into `width`, which depends on the language.
fn footer_line(width: u16) -> Line<'static> {
    let last = FOOTER.iter().map(|hint| hint.2).max().unwrap_or(0);
    (1..=last)
        .rev()
        .map(hint_line)
        .find(|line| line.width() <= usize::from(width))
        .unwrap_or_else(|| hint_line(0))
}

pub(super) fn draw_footer(frame: &mut Frame, area: Rect) {
    // Only the most-used keys fit in the footer; the complete, grouped list
    // lives behind `?`. Hints stay packed to the left: stretching them across
    // a wide terminal would leave huge, uneven-looking gaps.
    frame.render_widget(Paragraph::new(footer_line(area.width)), area);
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
            ("D", "show the item's changes in a pane"),
            ("w", "return Review item for rework, with the reason"),
            ("p", "prompt the item's linked agent"),
            (
                "d",
                "mark Done (human confirm; runs finalize when configured)",
            ),
            ("b / u", "block (reason) / unblock (note)"),
            ("R", "rename item"),
            ("L / U", "link workspace/tab/pane/agent / unlink"),
            ("f", "jump to the item's agent, tab or worktree"),
            ("P", "plan selected item"),
        ],
    },
    HelpSection {
        title: "Sprints & reports",
        keys: &[
            ("S", "start or plan a sprint"),
            ("E", "edit the active sprint, or the viewed one"),
            ("X", "close sprint"),
            ("V", "view current work, all items or one sprint"),
            ("t", "daily standup"),
            ("B", "burndown for the active/closed sprint"),
            ("F", "cumulative flow for the active/closed sprint"),
            ("W", "swimlanes by kind/label/agent"),
            ("I", "sprint review: increment + feedback"),
            ("T", "retrospective: what happened + your notes"),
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
        title: "Sprint Review (I)",
        keys: &[
            ("j / k  ↑ / ↓", "scroll"),
            ("a", "add feedback to the Product Backlog"),
            ("w", "write docs/review, counts as held"),
            ("r", "refresh"),
            ("Esc / q / I", "close"),
        ],
    },
    HelpSection {
        title: "Retrospective (T)",
        keys: &[
            ("j / k  ↑ / ↓", "scroll"),
            ("d", "draft the notes with the planner"),
            ("e", "edit the notes in $EDITOR"),
            ("Tab / Shift-Tab", "next / previous action"),
            ("Space", "select the action for the Product Backlog"),
            ("w", "write docs/retro, counts as held"),
            ("r", "refresh"),
            ("Esc / q / T", "close"),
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

    use super::footer_line;
    use crate::tui::ui::draw;
    use crate::tui::ui::test_support::*;

    #[test]
    fn the_footer_never_cuts_off_a_hint() {
        for width in 16..=200 {
            let line = footer_line(width);
            assert!(line.width() <= usize::from(width), "{width}: {line}");
            assert!(line.to_string().ends_with("? Help  • q Quit"), "{line}");
        }
        assert_eq!(
            footer_line(133).to_string(),
            "hjkl Navigate  • ⏎ Details  • n New  • m Move  • s Start  • f Focus  • p Prompt  \
             • d Done  • / Filter  • r Reload  • ? Help  • q Quit"
        );
        // The usual width of a terminal.
        assert_eq!(
            footer_line(80).to_string(),
            "hjkl Navigate  • m Move  • s Start  • f Focus  • / Filter  • ? Help  • q Quit"
        );
        assert_eq!(footer_line(1).to_string(), "? Help  • q Quit");
    }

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
        assert!(rendered.contains("jump to the item's agent, tab or worktree"));
    }
}
