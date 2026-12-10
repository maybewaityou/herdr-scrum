use chrono::Local;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

use crate::domain::{ItemEvent, Status};
use crate::tui::app::{BoardView, NewItemForm};

pub fn draw(frame: &mut Frame, view: &BoardView) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(6),
            Constraint::Length(9),
            Constraint::Length(1),
        ])
        .split(frame.area());

    draw_header(frame, view, chunks[0]);
    draw_columns(frame, view, chunks[1]);
    draw_details(frame, view, chunks[2]);
    draw_footer(frame, chunks[3]);

    if let Some(form) = &view.new_item {
        draw_new_item_modal(frame, form, frame.area());
    }

    if let Some(key) = &view.pending_done {
        draw_done_modal(frame, key, frame.area());
    }
}

fn draw_header(frame: &mut Frame, view: &BoardView, area: Rect) {
    let sprint_label = match &view.sprint {
        Some(sprint) => {
            let today = Local::now().date_naive();
            match sprint.days_left(today) {
                Some(days) => format!("{} · {days}d left", sprint.name),
                None => sprint.name.clone(),
            }
        }
        None => "no active sprint".to_string(),
    };

    let filter = if view.filter_mode {
        format!("  ·  filter: {}_", view.filter)
    } else if !view.filter.is_empty() {
        format!("  ·  filter: {}", view.filter)
    } else {
        String::new()
    };

    let title = Line::from(vec![
        Span::styled(
            " Scrum ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(
            "  {}  ·  {}{}  ·  {}",
            view.board_name, sprint_label, filter, view.status
        )),
    ]);

    let header = Paragraph::new(title).block(Block::default().borders(Borders::ALL));
    frame.render_widget(header, area);
}

fn draw_columns(frame: &mut Frame, view: &BoardView, area: Rect) {
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(vec![Constraint::Ratio(1, 6); 6])
        .split(area);

    for (index, column_area) in columns.iter().enumerate() {
        let items = view.items_in_column(index);
        let selected_column = index == view.selected_col;
        let border_style = if selected_column {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default().fg(Color::DarkGray)
        };

        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(border_style)
            .title(Span::styled(
                format!(" {} ({}) ", Status::BOARD[index].label(), items.len()),
                if selected_column {
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Gray)
                },
            ));

        let mut lines = Vec::new();
        if items.is_empty() {
            lines.push(Line::from(Span::styled(
                "  empty",
                Style::default().fg(Color::DarkGray),
            )));
        }

        for (row, item) in items.iter().enumerate() {
            let selected = selected_column && row == view.selected_row;
            let style = if selected {
                Style::default()
                    .bg(Color::DarkGray)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let marker = if selected { "▸ " } else { "  " };

            lines.push(Line::from(vec![
                Span::styled(format!("{marker}{} ", item.key), style.fg(Color::Cyan)),
                Span::styled(item.title.clone(), style),
            ]));
            let agent = item.agent_name.as_deref().unwrap_or("-");
            let agent_status = item
                .pane_id
                .as_ref()
                .and_then(|pane_id| view.agent_status.get(pane_id));
            let meta = match agent_status {
                Some(status) => format!(
                    "   {} · {} · {}:{}",
                    item.points_label(),
                    item.priority_label(),
                    agent,
                    status
                ),
                None => format!(
                    "   {} · {} · {}",
                    item.points_label(),
                    item.priority_label(),
                    agent
                ),
            };
            lines.push(Line::from(Span::styled(meta, style.fg(Color::Gray))));
        }

        let paragraph = Paragraph::new(lines).block(block).wrap(Wrap { trim: true });
        frame.render_widget(paragraph, *column_area);
    }
}

fn draw_details(frame: &mut Frame, view: &BoardView, area: Rect) {
    let mut lines = Vec::new();

    if let Some(item) = view.selected_item() {
        lines.push(Line::from(vec![
            Span::styled(
                format!("{}  ", item.key),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "[{}]  {}  ·  {}  ·  {}",
                    item.kind.as_str(),
                    item.status.label(),
                    item.priority_label(),
                    item.points_label()
                ),
                Style::default().add_modifier(Modifier::BOLD),
            ),
        ]));
        lines.push(Line::from(item.title.clone()));

        if let Some(description) = &item.description {
            lines.push(Line::from(format!("description: {description}")));
        }
        if let Some(acceptance) = &item.acceptance {
            lines.push(Line::from(format!("acceptance:  {acceptance}")));
        }
        if item.workspace_id.is_some() || item.pane_id.is_some() || item.agent_name.is_some() {
            let status = item
                .pane_id
                .as_ref()
                .and_then(|pane_id| view.agent_status.get(pane_id))
                .map(String::as_str)
                .unwrap_or("-");
            lines.push(Line::from(format!(
                "link:        workspace={} pane={} agent={} ({status})",
                item.workspace_id.as_deref().unwrap_or("-"),
                item.pane_id.as_deref().unwrap_or("-"),
                item.agent_name.as_deref().unwrap_or("-"),
            )));
        }
        if !item.labels.is_empty() {
            lines.push(Line::from(format!(
                "labels:      {}",
                item.labels.join(", ")
            )));
        }

        let events = view.events_for_selected();
        if events.is_empty() {
            lines.push(Line::from(Span::styled(
                "events:      (none)",
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            for event in events.iter().rev().take(3).rev() {
                lines.push(event_line(event));
            }
        }
    } else {
        lines.push(Line::from(Span::styled(
            "No item selected. Use h/l and j/k to navigate.",
            Style::default().fg(Color::DarkGray),
        )));
    }

    lines.push(Line::from(Span::styled(
        view.herdr_version.clone(),
        Style::default().fg(Color::DarkGray),
    )));

    let paragraph = Paragraph::new(lines)
        .block(Block::default().borders(Borders::ALL).title(" Details "))
        .wrap(Wrap { trim: true });

    frame.render_widget(paragraph, area);
}

fn event_line(event: &ItemEvent) -> Line<'static> {
    let transition = match (event.from_status, event.to_status) {
        (Some(from), Some(to)) => format!("{from} -> {to}"),
        (None, Some(to)) => format!("-> {to}"),
        (Some(from), None) => format!("{from} ->"),
        (None, None) => String::new(),
    };

    Line::from(format!("  {}  {:<14} {}", event.at, event.kind, transition))
}

fn draw_footer(frame: &mut Frame, area: Rect) {
    let footer = Line::from(
        "q quit · h/l column · j/k item · n new · s start · d done · b block · u unblock · e edit · / filter · f focus · r reload",
    );
    frame.render_widget(
        Paragraph::new(footer).style(Style::default().fg(Color::DarkGray)),
        area,
    );
}

fn draw_new_item_modal(frame: &mut Frame, form: &NewItemForm, area: Rect) {
    let popup = centered_rect(60, 26, area);
    frame.render_widget(Clear, popup);

    let text = Paragraph::new(vec![
        Line::from("Title:"),
        Line::from(format!("{}_", form.title)),
        Line::from(""),
        Line::from("[Enter] create   [Esc] cancel"),
        Line::from("Defaults: task · P3 · no points; press e after creation to edit"),
    ])
    .block(Block::default().borders(Borders::ALL).title(" New item "));

    frame.render_widget(text, popup);
}

fn draw_done_modal(frame: &mut Frame, key: &str, area: Rect) {
    let popup = centered_rect(56, 24, area);
    frame.render_widget(Clear, popup);

    let text = Paragraph::new(vec![
        Line::from(format!("Accept {key} as Done?")),
        Line::from("Agent reported completion; verify the acceptance criteria."),
        Line::from(""),
        Line::from("[y] accept   [n] cancel"),
    ])
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(" Confirm Done "),
    );

    frame.render_widget(text, popup);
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
    use super::*;
    use crate::domain::{Item, ItemKind, Status};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn sample_view() -> BoardView {
        let item = Item {
            id: 1,
            board_id: 1,
            key: "S-1".to_string(),
            kind: ItemKind::Task,
            title: "render the board".to_string(),
            description: Some("M1 read-only board".to_string()),
            acceptance: None,
            status: Status::Ready,
            priority: 2,
            points: Some(3),
            sprint_id: None,
            workspace_id: None,
            pane_id: None,
            agent_name: Some("claude".to_string()),
            blocked_by: None,
            labels: vec!["tui".to_string()],
            external_ref: None,
            created_at: "2026-12-10T00:00:00Z".to_string(),
            updated_at: "2026-12-10T00:00:00Z".to_string(),
            completed_at: None,
        };

        BoardView {
            board_name: "demo".to_string(),
            items: vec![item],
            status: "1 items".to_string(),
            herdr_version: "herdr 0.9.5".to_string(),
            ..BoardView::default()
        }
    }

    #[test]
    fn renders_empty_board_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let view = BoardView::default();

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_items_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let view = sample_view();

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn filter_narrows_the_ready_column() {
        let mut view = sample_view();
        view.filter = "nomatch".to_string();
        assert!(view.items_in_column(1).is_empty());

        view.filter = "render".to_string();
        assert_eq!(view.items_in_column(1).len(), 1);
    }

    #[test]
    fn renders_new_item_modal_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.new_item = Some(NewItemForm {
            title: "new item".to_string(),
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_done_confirmation_modal_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.pending_done = Some("S-1".to_string());

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }
}
