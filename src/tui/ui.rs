use chrono::Local;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, Clear, List, ListItem, Paragraph, Row, Table, Wrap,
};

use crate::domain::{ItemEvent, Status};
use crate::tui::app::{
    BoardView, Dropdown, LinkField, LinkForm, MovePicker, NewItemField, NewItemForm, NoteAction,
    NoteForm, RenameForm, StartField, StartForm, visible_event_note,
};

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

    if let Some(prompt) = &view.prompt_preview {
        draw_prompt_preview(frame, prompt, frame.area());
    }

    if let Some(key) = &view.pending_unlink {
        draw_unlink_modal(frame, key, frame.area());
    }

    if let Some(picker) = &view.move_picker {
        draw_move_picker(frame, picker, frame.area());
    }

    if let Some(form) = &view.start_form {
        draw_start_form(frame, form, frame.area());
    }

    if let Some(form) = &view.link_form {
        draw_link_form(frame, form, frame.area());
    }

    if let Some(form) = &view.note_form {
        draw_note_form(frame, form, frame.area());
    }

    if let Some(form) = &view.rename_form {
        draw_rename_form(frame, form, frame.area());
    }

    if let Some(form) = &view.new_item {
        draw_new_item_modal(frame, form, frame.area());
    }

    if let Some(dropdown) = &view.dropdown {
        draw_dropdown(frame, dropdown, frame.area());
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
    let statuses = view.columns();
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(vec![
            Constraint::Ratio(1, statuses.len() as u32);
            statuses.len()
        ])
        .split(area);

    for (index, column_area) in columns.iter().enumerate() {
        let status = statuses[index];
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
                format!(" {} ({}) ", status.label(), items.len()),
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
            } else if status == Status::Cancelled {
                Style::default().add_modifier(Modifier::DIM)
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
        if item.status == Status::Blocked {
            let by = item.blocked_by.map(|by| by.as_str()).unwrap_or("-");
            lines.push(Line::from(Span::styled(
                format!("blocked:     by {by}"),
                Style::default().fg(Color::Yellow),
            )));
        }

        let events = view.events_for_selected();
        if events.is_empty() {
            lines.push(Line::from(Span::styled(
                "events:      (none)",
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            for event in events.iter().rev().take(10).rev() {
                lines.push(event_line(event));
                if let Some(note) = visible_event_note(event) {
                    for note_line in note.lines() {
                        lines.push(Line::from(Span::styled(
                            format!("    {note_line}"),
                            Style::default().fg(Color::Yellow),
                        )));
                    }
                }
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

    let title = if view.details_scroll > 0 {
        format!(
            " Details · {}/{} ",
            view.details_scroll,
            view.max_details_scroll()
        )
    } else {
        " Details ".to_string()
    };

    let paragraph = Paragraph::new(lines)
        .block(Block::default().borders(Borders::ALL).title(title))
        .wrap(Wrap { trim: true })
        .scroll((view.details_scroll, 0));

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
        "q quit · hjkl nav · n new · s start · m move · d done · b/u block · e edit · L/U link · C cancelled · R rename · / filter · f focus · J/K details · r",
    );
    frame.render_widget(
        Paragraph::new(footer).style(Style::default().fg(Color::DarkGray)),
        area,
    );
}

fn draw_new_item_modal(frame: &mut Frame, form: &NewItemForm, area: Rect) {
    let width = area.width.saturating_sub(8).min(100);
    let height = area.height.saturating_sub(4).min(14);
    let popup = centered_rect_fixed(width, height, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(" New item ");
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(9), Constraint::Length(3)])
        .split(inner);

    let rows = vec![
        form_row(
            "Title",
            text_value(form, NewItemField::Title, &form.title),
            form.field == NewItemField::Title,
        ),
        form_row(
            "Kind",
            format!("{} ▾", form.kind.as_str()),
            form.field == NewItemField::Kind,
        ),
        form_row(
            "Priority",
            format!("{} ▾", form.priority),
            form.field == NewItemField::Priority,
        ),
        form_row(
            "Sprint",
            format!("{} ▾", form.sprint.label()),
            form.field == NewItemField::Sprint,
        ),
        form_row(
            "Points",
            text_value(form, NewItemField::Points, &form.points),
            form.field == NewItemField::Points,
        ),
        form_row(
            "Labels",
            text_value(form, NewItemField::Labels, &form.labels),
            form.field == NewItemField::Labels,
        ),
        form_row(
            "Description",
            long_preview(&form.description),
            form.field == NewItemField::Description,
        ),
        form_row(
            "Acceptance",
            long_preview(&form.acceptance),
            form.field == NewItemField::Acceptance,
        ),
    ];

    let table = Table::new(rows, [Constraint::Length(13), Constraint::Min(0)])
        .header(Row::new(vec!["FIELD", "VALUE"]).style(Style::default().fg(Color::DarkGray)))
        .column_spacing(2);
    frame.render_widget(table, chunks[0]);

    let create_style = if form.field == NewItemField::Create {
        active_style()
    } else {
        Style::default().fg(Color::Gray)
    };
    let footer = Paragraph::new(vec![
        Line::from(Span::styled("[ Create item ]", create_style)),
        Line::from(Span::styled(
            "Tab/Shift-Tab field · Enter open/select/edit · Esc cancel",
            Style::default().fg(Color::DarkGray),
        )),
    ])
    .alignment(Alignment::Center)
    .block(
        Block::default()
            .borders(Borders::TOP)
            .border_type(BorderType::Rounded),
    );
    frame.render_widget(footer, chunks[1]);
}

fn text_value(form: &NewItemForm, field: NewItemField, value: &str) -> String {
    if form.field == field {
        format!("{value}_")
    } else {
        value.to_string()
    }
}

fn form_row(label: &str, value: String, active: bool) -> Row<'static> {
    let style = if active {
        active_style()
    } else {
        Style::default()
    };
    Row::new(vec![Cell::from(label.to_string()), Cell::from(value)]).style(style)
}

fn active_style() -> Style {
    Style::default()
        .fg(Color::Black)
        .bg(Color::Cyan)
        .add_modifier(Modifier::BOLD)
}

fn long_preview(text: &str) -> String {
    if text.trim().is_empty() {
        return "(empty — Enter to edit)".to_string();
    }

    let lines = text.lines().count();
    let first = text.lines().next().unwrap_or("");
    let mut preview = if first.chars().count() > 46 {
        format!("{}…", first.chars().take(45).collect::<String>())
    } else {
        first.to_string()
    };
    if lines > 1 {
        preview.push_str(&format!("  ({lines} lines)"));
    }
    preview
}

fn draw_dropdown(frame: &mut Frame, dropdown: &Dropdown, area: Rect) {
    let Some(options) = dropdown.field.options() else {
        return;
    };
    let title = match dropdown.field {
        NewItemField::Kind => "Kind",
        NewItemField::Priority => "Priority",
        NewItemField::Sprint => "Sprint",
        _ => "Select",
    };
    let height = options.len() as u16 + 2;
    let popup = centered_rect_fixed(30, height, area);
    frame.render_widget(Clear, popup);

    let items = options
        .iter()
        .enumerate()
        .map(|(index, option)| {
            let selected = index == dropdown.selected;
            let style = if selected {
                active_style()
            } else {
                Style::default()
            };
            let prefix = if selected { "▸ " } else { "  " };
            ListItem::new(Line::from(Span::styled(format!("{prefix}{option}"), style)))
        })
        .collect::<Vec<_>>();

    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(" {title} ")),
    );
    frame.render_widget(list, popup);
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

fn draw_start_form(frame: &mut Frame, form: &StartForm, area: Rect) {
    let width = area.width.saturating_sub(40).min(70);
    let popup = centered_rect_fixed(width, 8, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" Start {} ", form.item_key));
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Length(3)])
        .split(inner);

    let rows = vec![
        form_row(
            "Agent",
            active_text(form.field == StartField::Agent, &form.agent_kind),
            form.field == StartField::Agent,
        ),
        form_row(
            "Dry run",
            if form.dry_run {
                "yes".to_string()
            } else {
                "no".to_string()
            },
            form.field == StartField::DryRun,
        ),
    ];
    let table = Table::new(rows, [Constraint::Length(10), Constraint::Min(0)])
        .header(Row::new(vec!["FIELD", "VALUE"]).style(Style::default().fg(Color::DarkGray)))
        .column_spacing(2);
    frame.render_widget(table, chunks[0]);

    let button_style = if form.field == StartField::Start {
        active_style()
    } else {
        Style::default().fg(Color::Gray)
    };
    let footer = Paragraph::new(vec![
        Line::from(Span::styled("[ Start ]", button_style)),
        Line::from(Span::styled(
            "Tab field · Enter toggle/run · Esc cancel",
            Style::default().fg(Color::DarkGray),
        )),
    ])
    .alignment(Alignment::Center);
    frame.render_widget(footer, chunks[1]);
}

fn draw_link_form(frame: &mut Frame, form: &LinkForm, area: Rect) {
    let width = area.width.saturating_sub(30).min(76);
    let popup = centered_rect_fixed(width, 9, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" Link {} ", form.item_key));
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(4), Constraint::Length(3)])
        .split(inner);

    let rows = vec![
        form_row(
            "Workspace",
            active_text(form.field == LinkField::Workspace, &form.workspace),
            form.field == LinkField::Workspace,
        ),
        form_row(
            "Pane",
            active_text(form.field == LinkField::Pane, &form.pane),
            form.field == LinkField::Pane,
        ),
        form_row(
            "Agent",
            active_text(form.field == LinkField::Agent, &form.agent),
            form.field == LinkField::Agent,
        ),
    ];
    let table = Table::new(rows, [Constraint::Length(12), Constraint::Min(0)])
        .header(Row::new(vec!["FIELD", "VALUE"]).style(Style::default().fg(Color::DarkGray)))
        .column_spacing(2);
    frame.render_widget(table, chunks[0]);

    let button_style = if form.field == LinkField::Link {
        active_style()
    } else {
        Style::default().fg(Color::Gray)
    };
    let footer = Paragraph::new(vec![
        Line::from(Span::styled("[ Link ]", button_style)),
        Line::from(Span::styled(
            "Tab field · Enter next/link · Esc cancel",
            Style::default().fg(Color::DarkGray),
        )),
    ])
    .alignment(Alignment::Center);
    frame.render_widget(footer, chunks[1]);
}

fn draw_note_form(frame: &mut Frame, form: &NoteForm, area: Rect) {
    let (title, label) = match form.action {
        NoteAction::Block => ("Block", "Reason"),
        NoteAction::Unblock => ("Unblock", "Note"),
    };
    let popup = centered_rect_fixed(60, 7, area);
    frame.render_widget(Clear, popup);

    let text = Paragraph::new(vec![
        Line::from(format!("{label}:")),
        Line::from(format!("{}_", form.text)),
        Line::from(""),
        Line::from("[Enter] submit   [Esc] cancel"),
    ])
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(" {title} {} ", form.item_key)),
    );
    frame.render_widget(text, popup);
}

fn draw_rename_form(frame: &mut Frame, form: &RenameForm, area: Rect) {
    let popup = centered_rect_fixed(60, 7, area);
    frame.render_widget(Clear, popup);

    let text = Paragraph::new(vec![
        Line::from("Board name:"),
        Line::from(format!("{}_", form.text)),
        Line::from(""),
        Line::from("[Enter] save   [Esc] cancel"),
    ])
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(" Rename board "),
    );
    frame.render_widget(text, popup);
}

fn draw_move_picker(frame: &mut Frame, picker: &MovePicker, area: Rect) {
    let height = picker.options.len() as u16 + 2;
    let popup = centered_rect_fixed(36, height, area);
    frame.render_widget(Clear, popup);

    let items = picker
        .options
        .iter()
        .enumerate()
        .map(|(index, status)| {
            let selected = index == picker.selected;
            let style = if selected {
                active_style()
            } else {
                Style::default()
            };
            let prefix = if selected { "▸ " } else { "  " };
            ListItem::new(Line::from(Span::styled(
                format!("{prefix}{}", status.label()),
                style,
            )))
        })
        .collect::<Vec<_>>();

    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(
                " Move {} · from {} ",
                picker.item_key,
                picker.from.label()
            )),
    );
    frame.render_widget(list, popup);
}

fn draw_unlink_modal(frame: &mut Frame, key: &str, area: Rect) {
    let popup = centered_rect_fixed(52, 7, area);
    frame.render_widget(Clear, popup);

    let text = Paragraph::new(vec![
        Line::from(format!("Unlink {key}?")),
        Line::from("This clears workspace, pane and agent."),
        Line::from(""),
        Line::from("[y] unlink   [n] cancel"),
    ])
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(" Unlink "),
    );
    frame.render_widget(text, popup);
}

fn draw_prompt_preview(frame: &mut Frame, prompt: &str, area: Rect) {
    let popup = centered_rect(80, 82, area);
    frame.render_widget(Clear, popup);

    let text = Paragraph::new(prompt).wrap(Wrap { trim: false }).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(" Dry run prompt · Esc to close "),
    );
    frame.render_widget(text, popup);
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
    use super::*;
    use crate::domain::{Item, ItemEvent, ItemKind, Status};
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
    fn renders_cancelled_column_only_when_enabled() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        let mut cancelled = view.items[0].clone();
        cancelled.id = 2;
        cancelled.key = "S-2".to_string();
        cancelled.title = "dropped".to_string();
        cancelled.status = Status::Cancelled;
        view.items.push(cancelled);

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let hidden: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(!hidden.contains("dropped"));

        view.show_cancelled = true;
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let shown: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(shown.contains("Cancelled"));
        assert!(shown.contains("dropped"));
    }

    #[test]
    fn details_show_event_notes() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        view.events.insert(
            1,
            vec![ItemEvent {
                id: 1,
                item_id: 1,
                at: "2026-12-10T00:01:00Z".to_string(),
                kind: "blocked".to_string(),
                from_status: Some(Status::InProgress),
                to_status: Some(Status::Blocked),
                note: Some("need API key".to_string()),
            }],
        );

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
        assert!(contents.contains("need API key"));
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
            field: NewItemField::Title,
            ..NewItemForm::default()
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_move_picker_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.move_picker = Some(MovePicker {
            item_key: "S-1".to_string(),
            from: Status::Backlog,
            options: vec![Status::Ready, Status::Cancelled],
            selected: 0,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_start_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.start_form = Some(StartForm {
            item_key: "S-1".to_string(),
            agent_kind: "claude".to_string(),
            dry_run: true,
            field: StartField::DryRun,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_note_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.note_form = Some(NoteForm {
            item_key: "S-1".to_string(),
            action: NoteAction::Block,
            text: "waiting on API key".to_string(),
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_rename_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.rename_form = Some(RenameForm {
            text: "我的新项目".to_string(),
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
        assert!(contents.contains("Rename board"));
        // Wide CJK glyphs leave an empty cell after each character, so
        // compare the whitespace-stripped buffer.
        let compact: String = contents.split_whitespace().collect();
        assert!(compact.contains("我的新项目"));
    }

    #[test]
    fn renders_link_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.link_form = Some(LinkForm {
            item_key: "S-1".to_string(),
            workspace: "w1".to_string(),
            pane: "w1:p1".to_string(),
            agent: "reviewer".to_string(),
            field: LinkField::Workspace,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_unlink_modal_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.pending_unlink = Some("S-1".to_string());

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_prompt_preview_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.prompt_preview = Some("You are working on Scrum item S-1".to_string());

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_dropdown_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.new_item = Some(NewItemForm::default());
        view.dropdown = Some(Dropdown {
            field: NewItemField::Kind,
            selected: 1,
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
