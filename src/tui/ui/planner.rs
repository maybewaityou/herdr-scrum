//! The sprint planner conversation and plan preview.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};

use super::centered_rect;
use super::i18n::tr;
use super::theme::accent;
use crate::tui::app::{BoardView, ChatRole, PlannerPreview};

pub(super) fn draw_planner(frame: &mut Frame, view: &BoardView, area: Rect) {
    let planner = &view.planner;
    let outer = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(
            " New sprint · {} · describe requirements ",
            view.board_name
        ));
    let inner = outer.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(outer, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(5),
            Constraint::Length(3),
            Constraint::Length(1),
        ])
        .split(inner);

    let mut lines = Vec::new();
    for message in &planner.messages {
        let (prefix, prefix_style, body_style) = match message.role {
            ChatRole::User => (
                tr("You: "),
                Style::default().fg(accent()).add_modifier(Modifier::BOLD),
                Style::default(),
            ),
            ChatRole::Assistant => (
                tr("Planner: "),
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
                Style::default(),
            ),
            ChatRole::Info => (
                "· ",
                Style::default().fg(Color::DarkGray),
                Style::default().fg(Color::DarkGray),
            ),
            ChatRole::Error => (
                "! ",
                Style::default().fg(Color::Red),
                Style::default().fg(Color::Red),
            ),
        };
        lines.push(Line::from(vec![
            Span::styled(prefix, prefix_style),
            Span::styled(message.text.as_str(), body_style),
        ]));
        lines.push(Line::from(""));
    }

    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    let width = chunks[0].width.max(1);
    let total = paragraph.line_count(width);
    let max_scroll = total
        .saturating_sub(usize::from(chunks[0].height))
        .min(usize::from(u16::MAX)) as u16;
    let offset = max_scroll.saturating_sub(planner.scroll_back);
    frame.render_widget(paragraph.scroll((offset, 0)), chunks[0]);

    let title = if planner.busy {
        Span::styled(
            format!(" {} ", tr("Message · planner is thinking…")),
            Style::default().fg(Color::Yellow),
        )
    } else {
        Span::styled(format!(" {} ", tr("Message")), Style::default())
    };
    let input_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(title);
    let input_inner = input_block.inner(chunks[1]);
    frame.render_widget(input_block, chunks[1]);
    let input_line = Line::from(format!("> {}", planner.input));
    let cursor_width = input_line.width() as u16;
    frame.render_widget(Paragraph::new(input_line), input_inner);
    if input_inner.width > 0 {
        let cursor_x = input_inner.x + cursor_width.min(input_inner.width.saturating_sub(1));
        frame.set_cursor_position((cursor_x, input_inner.y));
    }

    frame.render_widget(
        Paragraph::new(
            "Enter send · Ctrl+G generate sprint · Ctrl+L clear · Esc close · ↑/↓ scroll",
        )
        .style(Style::default().fg(Color::DarkGray)),
        chunks[2],
    );
}

pub(super) fn draw_planner_preview(
    frame: &mut Frame,
    view: &BoardView,
    preview: &PlannerPreview,
    area: Rect,
) {
    let popup = centered_rect(90, 82, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(
            " {} ",
            tr("Sprint plan preview · y create · n back")
        ));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(4), Constraint::Length(2)])
        .split(inner);

    let mut lines = Vec::new();
    if let Some(goal) = &preview.plan.goal {
        lines.push(Line::from(vec![
            Span::styled("Goal  ", Style::default().fg(Color::DarkGray)),
            Span::raw(goal.as_str()),
        ]));
    }
    lines.push(Line::from(format!(
        "Timebox  {} days  ·  {} items  ·  {} points",
        preview.plan.days,
        preview.plan.items.len(),
        preview.plan.total_points()
    )));
    if let Some(active) = &view.sprint {
        lines.push(Line::from(Span::styled(
            format!(
                "⚠ {} is active; close it before creating this sprint",
                active.name
            ),
            Style::default().fg(Color::Yellow),
        )));
    }
    lines.push(Line::from(""));
    for (index, item) in preview.plan.items.iter().enumerate() {
        let points = item
            .points
            .map(|points| format!("{points}pt"))
            .unwrap_or_else(|| "-".to_string());
        let reuse = item
            .existing_key
            .as_deref()
            .map(|key| format!("reuse {key}  "))
            .unwrap_or_default();
        lines.push(Line::from(vec![
            Span::styled(
                format!("{:>2}. ", index + 1),
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(
                format!("[{}] ", item.kind.as_str()),
                Style::default().fg(accent()),
            ),
            Span::styled(
                format!("P{} {points}  ", item.priority),
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(reuse, Style::default().fg(Color::Yellow)),
            Span::styled(
                if item.goal_item { "◎ " } else { "" },
                Style::default().fg(accent()),
            ),
            Span::raw(item.title.as_str()),
        ]));
    }

    let paragraph = Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .scroll((preview.scroll, 0));
    frame.render_widget(paragraph, chunks[0]);

    frame.render_widget(
        Paragraph::new(vec![
            Line::from("[y/Enter] create sprint & items    [n/Esc] back to conversation"),
            Line::from(Span::styled(
                "↑/↓ scroll",
                Style::default().fg(Color::DarkGray),
            )),
        ])
        .alignment(Alignment::Center),
        chunks[1],
    );
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use crate::tui::app::{ChatRole, PlannerPreview};
    use crate::tui::ui::draw;
    use crate::tui::ui::test_support::*;

    #[test]
    fn renders_the_sprint_planner_conversation() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.planner_open = true;
        view.planner.note(ChatRole::User, "Add a login page");
        view.planner.input = "next message".to_string();

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("describe requirements"));
        assert!(contents.contains("Add a login page"));
        assert!(contents.contains("next message"));
        assert!(contents.contains("Ctrl+G generate sprint"));
    }

    #[test]
    fn renders_the_sprint_plan_preview() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.planner_open = true;
        view.planner_preview = Some(PlannerPreview {
            plan: crate::service::parse_plan(
                r#"{"goal":"ship login","days":7,"items":[{"title":"Build the form","kind":"story","priority":1,"points":3}]}"#,
                14,
            )
            .expect("plan"),
            scroll: 0,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Sprint plan preview"));
        assert!(contents.contains("ship login"));
        assert!(contents.contains("Build the form"));
        assert!(contents.contains("create sprint & items"));
    }
}
