//! The standup and Sprint Review overlays.

use jiff::{Timestamp, tz::TimeZone};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};

use super::centered_rect_fixed;
use super::i18n::{fill, tr};
use super::theme::accent;
use crate::service::StandupItem;
use crate::tui::app::{SprintReviewView, StandupView};

pub(super) fn draw_sprint_review(frame: &mut Frame, view: &SprintReviewView, area: Rect) {
    let markdown = crate::service::increment::render_sprint_review_markdown(&view.review);
    let lines: Vec<Line<'static>> = markdown
        .lines()
        .map(|line| {
            if let Some(heading) = line.strip_prefix("## ") {
                Line::from(Span::styled(
                    heading.to_string(),
                    Style::default().fg(accent()).add_modifier(Modifier::BOLD),
                ))
            } else if line.starts_with("# ") {
                Line::from("")
            } else if line.contains("[!]") {
                Line::from(Span::styled(
                    line.to_string(),
                    Style::default().fg(Color::Red),
                ))
            } else {
                Line::from(line.replace("**", ""))
            }
        })
        .collect();

    let width = (area.width.saturating_mul(84) / 100)
        .min(area.width.saturating_sub(2))
        .max(1);
    let height = (area.height.saturating_mul(85) / 100).max(8);
    let popup = centered_rect_fixed(width, height, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(
            " {} · {} ",
            tr("Sprint Review"),
            view.review.sprint.name
        ));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(1)])
        .split(inner);

    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    let total = paragraph.line_count(chunks[0].width.max(1));
    let max_scroll = total
        .saturating_sub(usize::from(chunks[0].height))
        .min(usize::from(u16::MAX)) as u16;
    frame.render_widget(
        paragraph.scroll((view.scroll.min(max_scroll), 0)),
        chunks[0],
    );

    let footer = match (&view.feedback_input, &view.message) {
        (Some(input), _) => Line::from(vec![
            Span::styled(
                format!("{}: ", tr("feedback")),
                Style::default().fg(accent()),
            ),
            Span::raw(format!("{input}▏")),
            Span::styled(
                format!("  {}", tr("Enter add · Esc cancel")),
                Style::default().fg(Color::DarkGray),
            ),
        ]),
        (None, Some(message)) => Line::from(Span::styled(
            message.clone(),
            Style::default().fg(Color::Yellow),
        )),
        (None, None) => Line::from(Span::styled(
            tr("a add feedback · w write docs/review · r refresh · Esc close"),
            Style::default().fg(Color::DarkGray),
        )),
    };
    frame.render_widget(Paragraph::new(footer), chunks[1]);
}

pub(super) fn draw_standup(frame: &mut Frame, standup: &StandupView, area: Rect) {
    let mut lines = Vec::new();
    if let Some(goal) = &standup.report.sprint_goal {
        lines.push(Line::from(Span::styled(
            format!("{} · {}", tr("Sprint Goal progress"), goal.sprint),
            Style::default().fg(accent()).add_modifier(Modifier::BOLD),
        )));
        if let Some(text) = &goal.goal {
            lines.push(Line::from(format!("  {text}")));
        }
        lines.push(Line::from(fill(
            "  goal items: {}/{} done",
            &[goal.done.to_string(), goal.total.to_string()],
        )));
        lines.push(Line::from(""));
        if !goal.open.is_empty() {
            standup_section(&mut lines, "Open goal items", &goal.open);
        }
    }
    standup_section(&mut lines, "Yesterday", &standup.report.yesterday);
    standup_section(&mut lines, "Today", &standup.report.today);
    standup_section(&mut lines, "Blockers", &standup.report.blockers);

    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    // Size the popup to the content, capped at 80% of the screen. The line
    // count uses the same width the paragraph will be rendered at, so a
    // mostly empty report does not open a mostly empty box.
    let width = (area.width.saturating_mul(84) / 100)
        .min(area.width.saturating_sub(2))
        .max(1);
    let content_width = width.saturating_sub(2).max(1);
    let total = paragraph.line_count(content_width);
    let desired = total.saturating_add(3).max(10) as u16;
    let height = desired
        .min(area.height.saturating_sub(2))
        .min(area.height.saturating_mul(80) / 100)
        .max(6);
    let popup = centered_rect_fixed(width, height, area);
    frame.render_widget(Clear, popup);

    let generated = standup
        .report
        .generated_at
        .parse::<Timestamp>()
        .map(|at| {
            at.to_zoned_datetime(TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| standup.report.generated_at.clone());
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(
            " {} · {} · {generated} ",
            tr("Standup"),
            tr("last 24h")
        ));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(4), Constraint::Length(1)])
        .split(inner);

    let max_scroll = total
        .saturating_sub(usize::from(chunks[0].height))
        .min(usize::from(u16::MAX)) as u16;
    let offset = standup.scroll.min(max_scroll);
    frame.render_widget(paragraph.scroll((offset, 0)), chunks[0]);

    let footer = match &standup.message {
        Some(message) => Line::from(Span::styled(
            message.clone(),
            Style::default().fg(Color::Yellow),
        )),
        None => Line::from(Span::styled(
            "↑/↓ scroll · r refresh · w write markdown · Esc close",
            Style::default().fg(Color::DarkGray),
        )),
    };
    frame.render_widget(
        Paragraph::new(footer).alignment(Alignment::Center),
        chunks[1],
    );
}

fn standup_section(lines: &mut Vec<Line<'static>>, title: &str, items: &[StandupItem]) {
    lines.push(Line::from(Span::styled(
        title.to_string(),
        Style::default().fg(accent()).add_modifier(Modifier::BOLD),
    )));
    if items.is_empty() {
        lines.push(Line::from(Span::styled(
            "  none",
            Style::default().fg(Color::DarkGray),
        )));
    } else {
        for item in items {
            let mut spans = vec![
                Span::styled(
                    format!("  {} ", item.key),
                    Style::default().fg(accent()).add_modifier(Modifier::BOLD),
                ),
                Span::raw(item.title.clone()),
                Span::styled(
                    format!("  — {}", tr(item.status.label())),
                    Style::default().fg(Color::Gray),
                ),
            ];
            if let Some(points) = item.points {
                spans.push(Span::styled(
                    format!(" · {points}pt"),
                    Style::default().fg(Color::Gray),
                ));
            }
            match (&item.agent, &item.agent_status) {
                (Some(agent), Some(status)) => spans.push(Span::styled(
                    format!(" · {agent}:{status}"),
                    Style::default().fg(Color::Green),
                )),
                (Some(agent), None) => spans.push(Span::styled(
                    format!(" · {agent}"),
                    Style::default().fg(Color::Green),
                )),
                _ => {}
            }
            if let Some(note) = &item.note {
                spans.push(Span::styled(
                    format!(" — {note}"),
                    Style::default().fg(Color::Yellow),
                ));
            }
            lines.push(Line::from(spans));
        }
    }
    lines.push(Line::from(""));
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use crate::domain::Status;
    use crate::service::StandupItem;
    use crate::tui::app::StandupView;
    use crate::tui::ui::draw;
    use crate::tui::ui::test_support::*;

    #[test]
    fn renders_the_standup_overlay() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        let standup_item =
            |key: &str, title: &str, status: Status, note: Option<&str>| StandupItem {
                key: key.to_string(),
                title: title.to_string(),
                status,
                points: Some(3),
                agent: Some("claude".to_string()),
                agent_status: Some("done".to_string()),
                note: note.map(str::to_string),
            };
        view.standup = Some(StandupView {
            report: crate::service::StandupReport {
                generated_at: "2026-12-10T09:41:00Z".to_string(),
                since: "2026-12-09T09:41:00Z".to_string(),
                yesterday: vec![standup_item(
                    "S-1",
                    "reviewed yesterday",
                    Status::Review,
                    None,
                )],
                today: vec![standup_item("S-2", "working now", Status::InProgress, None)],
                blockers: vec![standup_item(
                    "S-3",
                    "stuck",
                    Status::Blocked,
                    Some("blocked by human"),
                )],
                sprint_goal: None,
            },
            scroll: 0,
            message: None,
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
        assert!(contents.contains("Standup"), "contents: {contents}");
        assert!(contents.contains("Yesterday"));
        assert!(contents.contains("reviewed yesterday"));
        assert!(contents.contains("working now"));
        assert!(contents.contains("blocked by human"));
        assert!(contents.contains("w write markdown"));
    }
}
