//! Modal forms and the dropdown picker.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, Clear, List, ListItem, ListState, Padding, Paragraph, Row,
    Table, Wrap,
};

use super::i18n::{fill, tr};
use super::theme::{hint_text, muted_text};
use super::{active_style, active_text, centered_rect_fixed};
use crate::tui::app::{
    Dropdown, LinkField, LinkForm, NewItemField, NewItemForm, NoteAction, NoteForm, PromptForm,
    RenameForm, ReworkField, ReworkForm, SprintEditField, SprintEditForm, SprintField, SprintForm,
    SprintMode, StartField, StartForm, StartMode,
};

pub(super) fn draw_new_item_modal(frame: &mut Frame, form: &NewItemForm, area: Rect) {
    let width = area.width.saturating_sub(8).min(100);
    let height = area.height.saturating_sub(4).min(14);
    let popup = centered_rect_fixed(width, height, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("New item")));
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
        .header(Row::new(vec!["FIELD", "VALUE"]).style(Style::default().fg(muted_text())))
        .column_spacing(2);
    frame.render_widget(table, chunks[0]);

    let create_style = if form.field == NewItemField::Create {
        active_style()
    } else {
        Style::default().fg(Color::Gray)
    };
    let footer = Paragraph::new(vec![
        Line::from(Span::styled(tr("[ Create item ]"), create_style)),
        Line::from(Span::styled(
            tr("Tab/Shift-Tab field · Enter open/select/edit · Esc cancel"),
            Style::default().fg(hint_text()),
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

fn form_row(label: &'static str, value: String, active: bool) -> Row<'static> {
    let style = if active {
        active_style()
    } else {
        Style::default()
    };
    Row::new(vec![Cell::from(tr(label).to_string()), Cell::from(value)]).style(style)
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

pub(super) fn draw_dropdown(frame: &mut Frame, dropdown: &Dropdown, area: Rect) {
    if dropdown.options.is_empty() {
        return;
    }

    // The agent list is long; cap the popup and let ratatui scroll the list
    // so the selected row stays visible.
    let widest = dropdown
        .options
        .iter()
        .map(|option| option.chars().count())
        .max()
        .unwrap_or(0);
    let width = (widest as u16 + 8).clamp(24, 44).min(area.width);
    let rows = (dropdown.options.len() as u16).min(area.height.saturating_sub(4).max(3));
    let popup = centered_rect_fixed(width, rows + 2, area);
    frame.render_widget(Clear, popup);

    let items = dropdown
        .options
        .iter()
        .enumerate()
        .map(|(index, option)| {
            let cursor = index == dropdown.selected;
            let current = index == dropdown.current;
            let style = if cursor {
                active_style()
            } else if current {
                // The value the form already holds stays marked while the
                // cursor moves, so it is clear what Enter will change.
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let pointer = if cursor { "▸ " } else { "  " };
            let check = if current { "  ✓" } else { "" };
            ListItem::new(Line::from(Span::styled(
                format!("{pointer}{option}{check}"),
                style,
            )))
        })
        .collect::<Vec<_>>();

    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(" {} ", dropdown.title)),
    );
    let mut state = ListState::default().with_selected(Some(dropdown.selected));
    frame.render_stateful_widget(list, popup, &mut state);
}

pub(super) fn draw_start_form(frame: &mut Frame, form: &StartForm, area: Rect) {
    let width = area.width.saturating_sub(40).min(70);
    let popup = centered_rect_fixed(width, 8, area);
    let keys = form.item_keys.join(", ");
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(match form.mode {
            StartMode::Start if form.item_keys.len() > 1 => format!(
                " {}: {keys} ",
                fill(
                    "Start {} marked item(s)",
                    &[form.item_keys.len().to_string()]
                )
            ),
            StartMode::Start => format!(" Start {keys} "),
            StartMode::Review => format!(" Review {keys} "),
        });
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Length(3)])
        .split(inner);

    let agent_value = if form.field == StartField::Agent {
        format!("{} ▾", form.agent_kind)
    } else {
        form.agent_kind.clone()
    };
    let rows = vec![
        form_row("Agent", agent_value, form.field == StartField::Agent),
        form_row(
            "Dry run",
            if form.dry_run {
                tr("yes").to_string()
            } else {
                tr("no").to_string()
            },
            form.field == StartField::DryRun,
        ),
    ];
    let table = Table::new(rows, [Constraint::Length(10), Constraint::Min(0)])
        .header(Row::new(vec!["FIELD", "VALUE"]).style(Style::default().fg(muted_text())))
        .column_spacing(2);
    frame.render_widget(table, chunks[0]);

    let button_style = if form.field == StartField::Start {
        active_style()
    } else {
        Style::default().fg(Color::Gray)
    };
    let footer = Paragraph::new(vec![
        Line::from(Span::styled(tr("[ Start ]"), button_style)),
        Line::from(Span::styled(
            tr("Tab field · Enter open/select/run · Esc cancel"),
            Style::default().fg(hint_text()),
        )),
    ])
    .alignment(Alignment::Center);
    frame.render_widget(footer, chunks[1]);
}

pub(super) fn draw_link_form(frame: &mut Frame, form: &LinkForm, area: Rect) {
    let width = area.width.saturating_sub(30).min(76);
    let popup = centered_rect_fixed(width, 10, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} {} ", tr("Link"), form.item_key));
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
            "Tab",
            active_text(form.field == LinkField::Tab, &form.tab),
            form.field == LinkField::Tab,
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
        .header(Row::new(vec!["FIELD", "VALUE"]).style(Style::default().fg(muted_text())))
        .column_spacing(2);
    frame.render_widget(table, chunks[0]);

    let button_style = if form.field == LinkField::Link {
        active_style()
    } else {
        Style::default().fg(Color::Gray)
    };
    let footer = Paragraph::new(vec![
        Line::from(Span::styled(tr("[ Link ]"), button_style)),
        Line::from(Span::styled(
            tr("Tab cycles fields · Enter next/link · Esc cancel"),
            Style::default().fg(hint_text()),
        )),
    ])
    .alignment(Alignment::Center);
    frame.render_widget(footer, chunks[1]);
}

pub(super) fn draw_note_form(frame: &mut Frame, form: &NoteForm, area: Rect) {
    let (title, label) = match form.action {
        NoteAction::Block => (tr("Block"), tr("Reason")),
        NoteAction::Unblock => (tr("Unblock"), tr("Note")),
    };
    let title = format!("{title} {}", form.item_key);
    let keys = tr("[Enter] submit   [Esc] cancel");
    draw_text_form(
        frame,
        60,
        &title,
        &format!("{label}:"),
        &form.text,
        keys,
        area,
    );
}

/// A form with nothing but one text. It grows with the text, and once that is
/// taller than the screen it shows the end, where typing goes on.
fn draw_text_form(
    frame: &mut Frame,
    width: u16,
    title: &str,
    label: &str,
    text: &str,
    keys: &str,
    area: Rect,
) {
    /// Borders, the label, a blank line and the keys.
    const AROUND_THE_TEXT: u16 = 5;

    let text = long_text(true, text);
    let total = line_count(&text, width.min(area.width).saturating_sub(2));
    let height = total
        .max(2)
        .saturating_add(AROUND_THE_TEXT)
        .min(area.height.saturating_sub(4).max(7));
    let popup = centered_rect_fixed(width, height, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {title} "));
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(2),
        ])
        .split(inner);
    frame.render_widget(Paragraph::new(label), chunks[0]);
    let above = total.saturating_sub(chunks[1].height);
    frame.render_widget(text.scroll((above, 0)), chunks[1]);
    frame.render_widget(
        Paragraph::new(vec![Line::from(""), Line::from(keys)]),
        chunks[2],
    );
}

/// The text of an input that takes several lines.
fn long_text(writing: bool, text: &str) -> Paragraph<'static> {
    // A terminal cell cannot hold a tab.
    let text = active_text(writing, text).replace('\t', "    ");
    Paragraph::new(text).wrap(Wrap { trim: false })
}

fn line_count(text: &Paragraph<'_>, width: u16) -> u16 {
    u16::try_from(text.line_count(width.max(1))).unwrap_or(u16::MAX)
}

/// The reason can be a whole review, so this form takes as much room as it
/// needs and scrolls beyond that.
pub(super) fn draw_rework_form(frame: &mut Frame, form: &ReworkForm, area: Rect) {
    /// Borders, the recipient with a blank line, a blank line and the footer.
    const AROUND_THE_REASON: u16 = 7;

    let writing = form.field == ReworkField::Reason;
    let reason = if form.text.is_empty() {
        let hint = tr("(empty: type the reason, or press Enter to open $EDITOR)");
        Paragraph::new(Span::styled(hint, Style::default().fg(muted_text())))
            .wrap(Wrap { trim: false })
    } else {
        long_text(writing, &form.text)
    };

    let width = area.width.saturating_sub(8).min(100);
    let total = line_count(&reason, width.saturating_sub(4));
    let height = total
        .max(5)
        .saturating_add(AROUND_THE_REASON)
        .min(area.height.saturating_sub(4));
    let popup = centered_rect_fixed(width, height, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .title(format!(" {} {} ", tr("Rework"), form.item_key));
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(3),
        ])
        .split(inner);
    let recipient = match &form.running_agent {
        Some(agent) => fill("To: {} (still running)", &[agent]),
        None => tr("To: a new agent, with all earlier reasons").to_string(),
    };
    frame.render_widget(Paragraph::new(recipient), chunks[0]);

    let last = total.saturating_sub(chunks[1].height);
    form.scroll.set(form.scroll.get().min(last));
    frame.render_widget(reason.scroll((form.scroll.get(), 0)), chunks[1]);

    let button_style = if writing {
        Style::default().fg(Color::Gray)
    } else {
        active_style()
    };
    let footer = Paragraph::new(vec![
        Line::from(""),
        Line::from(Span::styled(tr("[ Return for rework ]"), button_style)),
        Line::from(Span::styled(
            tr("Tab field · Enter edit in $EDITOR/send · ↑/↓ scroll · Esc cancel"),
            Style::default().fg(hint_text()),
        )),
    ])
    .alignment(Alignment::Center);
    frame.render_widget(footer, chunks[2]);
}

pub(super) fn draw_prompt_form(frame: &mut Frame, form: &PromptForm, area: Rect) {
    let title = format!("{} {}", tr("Prompt"), form.item_key);
    let keys = tr("[Enter] send   [Esc] cancel");
    draw_text_form(frame, 70, &title, tr("Message:"), &form.text, keys, area);
}

pub(super) fn draw_rename_form(frame: &mut Frame, form: &RenameForm, area: Rect) {
    let popup = centered_rect_fixed(60, 7, area);
    frame.render_widget(Clear, popup);

    let text = Paragraph::new(vec![
        Line::from(tr("Board name:")),
        Line::from(format!("{}_", form.text)),
        Line::from(""),
        Line::from(tr("[Enter] save   [Esc] cancel")),
    ])
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(" {} ", tr("Rename board"))),
    );
    frame.render_widget(text, popup);
}

pub(super) fn draw_sprint_form(frame: &mut Frame, form: &SprintForm, area: Rect) {
    let (title, button) = match form.mode {
        SprintMode::StartNow => (tr("Start sprint"), tr("[ Start sprint ]")),
        SprintMode::PlanOnly => (tr("Plan sprint"), tr("[ Schedule sprint ]")),
    };
    let popup = centered_rect_fixed(70, 12, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {title} "));
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(7), Constraint::Length(3)])
        .split(inner);

    let mode = match form.mode {
        SprintMode::StartNow => tr("◀ start now ▶"),
        SprintMode::PlanOnly => tr("◀ plan only ▶"),
    };
    let rows = vec![
        form_row(
            "Days",
            active_text(form.field == SprintField::Days, &form.days),
            form.field == SprintField::Days,
        ),
        form_row(
            "Goal",
            active_text(form.field == SprintField::Goal, &form.goal),
            form.field == SprintField::Goal,
        ),
        form_row("Mode", mode.to_string(), form.field == SprintField::Mode),
    ];
    let table = Table::new(rows, [Constraint::Length(10), Constraint::Min(0)])
        .header(Row::new(vec!["FIELD", "VALUE"]).style(Style::default().fg(muted_text())))
        .column_spacing(2);
    frame.render_widget(table, chunks[0]);

    let button_style = if form.field == SprintField::Start {
        active_style()
    } else {
        Style::default().fg(Color::Gray)
    };
    let footer = Paragraph::new(vec![
        Line::from(Span::styled(button, button_style)),
        Line::from(Span::styled(
            tr("Tab field · Space/←/→ toggle mode · Enter next/submit · Esc cancel"),
            Style::default().fg(hint_text()),
        )),
    ])
    .alignment(Alignment::Center);
    frame.render_widget(footer, chunks[1]);
}

pub(super) fn draw_sprint_edit_form(frame: &mut Frame, form: &SprintEditForm, area: Rect) {
    let popup = centered_rect_fixed(76, 12, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("Edit sprint")));
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(7), Constraint::Length(3)])
        .split(inner);

    let rows = vec![
        form_row(
            "Name",
            active_text(form.field == SprintEditField::Name, &form.name),
            form.field == SprintEditField::Name,
        ),
        form_row(
            "Days",
            active_text(form.field == SprintEditField::Days, &form.days),
            form.field == SprintEditField::Days,
        ),
        form_row(
            "Goal",
            active_text(form.field == SprintEditField::Goal, &form.goal),
            form.field == SprintEditField::Goal,
        ),
    ];
    let table = Table::new(rows, [Constraint::Length(10), Constraint::Min(0)])
        .header(Row::new(vec!["FIELD", "VALUE"]).style(Style::default().fg(muted_text())))
        .column_spacing(2);
    frame.render_widget(table, chunks[0]);

    let button_style = if form.field == SprintEditField::Save {
        active_style()
    } else {
        Style::default().fg(Color::Gray)
    };
    let footer = Paragraph::new(vec![
        Line::from(Span::styled(tr("[ Save sprint ]"), button_style)),
        Line::from(Span::styled(
            tr("Tab field · Enter next/save · Esc cancel"),
            Style::default().fg(hint_text()),
        )),
    ])
    .alignment(Alignment::Center);
    frame.render_widget(footer, chunks[1]);
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use crate::tui::app::DropdownTarget;

    use crate::tui::app::{
        BoardView, Dropdown, LinkField, LinkForm, NewItemField, NewItemForm, NoteAction, NoteForm,
        PromptForm, RenameForm, ReworkField, ReworkForm, SprintEditField, SprintEditForm,
        SprintField, SprintForm, SprintMode, StartField, StartForm, StartMode,
    };
    use crate::tui::ui::draw;
    use crate::tui::ui::test_support::*;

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
    fn renders_start_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.start_form = Some(StartForm {
            item_keys: vec!["S-1".to_string()],
            agent_kind: "claude".to_string(),
            dry_run: true,
            field: StartField::DryRun,
            mode: StartMode::Start,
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
    fn renders_prompt_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.prompt_form = Some(PromptForm {
            item_key: "S-1".to_string(),
            text: "please add tests".to_string(),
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
        assert!(contents.contains("Prompt S-1"), "contents: {contents}");
        assert!(
            contents.contains("please add tests"),
            "contents: {contents}"
        );
    }

    #[test]
    fn forms_for_one_text_show_its_lines_and_grow_up_to_the_screen() {
        let prompt = |text: &str| {
            let mut view = sample_view();
            view.prompt_form = Some(PromptForm {
                item_key: "S-1".to_string(),
                text: text.to_string(),
            });
            view
        };
        let note = |text: &str| {
            let mut view = sample_view();
            view.note_form = Some(NoteForm {
                item_key: "S-1".to_string(),
                action: NoteAction::Block,
                text: text.to_string(),
            });
            view
        };
        // The rows inside the frame of the form.
        let rows = |view: &BoardView| -> Vec<String> {
            let cells = screen_cells(100, 24, |frame| draw(frame, view));
            let rows: Vec<String> = cells.iter().map(|row| row.concat()).collect();
            let top = rows.iter().position(|row| row.contains("S-1 ─")).unwrap();
            let left = rows[top].chars().position(|it| it == '╭').unwrap() + 1;
            let inside = |row: &String| {
                let text = row.chars().skip(left).take_while(|it| *it != '│');
                text.collect::<String>().trim_end().to_string()
            };
            let rows = rows[top + 1..].iter();
            rows.take_while(|row| row.chars().nth(left - 1) != Some('╰'))
                .map(inside)
                .collect()
        };

        assert_eq!(
            rows(&prompt("first\n\tsecond")),
            [
                "Message:",
                "first",
                "    second_",
                "",
                "[Enter] send   [Esc] cancel"
            ]
        );
        assert_eq!(
            rows(&note("first\nsecond\n")),
            [
                "Reason:",
                "first",
                "second",
                "_",
                "",
                "[Enter] submit   [Esc] cancel"
            ]
        );
        // A line that is too long for the form goes on in the next row.
        let long = rows(&note(&"word ".repeat(30)));
        assert_eq!(long.concat().matches("word").count(), 30, "{long:?}");

        let lines: Vec<String> = (1..=60).map(|number| format!("line {number}.")).collect();
        for view in [prompt(&lines.join("\n")), note(&lines.join("\n"))] {
            let rows = rows(&view);
            assert_eq!(rows.len(), 18, "{rows:?}");
            assert_eq!(rows[rows.len() - 3], "line 60._");
            assert!(rows.last().unwrap().contains("[Esc] cancel"), "{rows:?}");
        }
    }

    #[test]
    fn the_rework_form_shows_the_recipient_and_follows_the_typing() {
        let lines: Vec<String> = (1..=60).map(|number| format!("point {number}.")).collect();
        let mut view = sample_view();
        view.rework_form = Some(ReworkForm {
            item_key: "S-1".to_string(),
            suggestion: String::new(),
            text: lines.join("\n"),
            running_agent: Some("scrum-demo-s-1".to_string()),
            field: ReworkField::Reason,
            scroll: Default::default(),
        });
        let screen = |view: &BoardView| -> String {
            let mut terminal = Terminal::new(TestBackend::new(120, 30)).expect("terminal");
            terminal.draw(|frame| draw(frame, view)).expect("draw");
            let cells = terminal.backend().buffer().content();
            cells.iter().map(|cell| cell.symbol()).collect()
        };

        let start = screen(&view);
        for text in [
            "Rework S-1",
            "To: scrum-demo-s-1 (still running)",
            "point 1.",
            "[ Return for rework ]",
        ] {
            assert!(start.contains(text), "{text}: {start}");
        }
        assert!(!start.contains("point 60."), "{start}");

        let form = view.rework_form.as_mut().unwrap();
        form.input_char('!');
        let end = screen(&view);
        assert!(end.contains("point 60.!_"), "{end}");
        assert!(!end.contains("point 1."), "{end}");

        // Drawing brought the offset back into range, so one step is visible.
        view.rework_form.as_ref().unwrap().scroll_by(-1);
        assert!(!screen(&view).contains("point 60.!_"));

        let form = view.rework_form.as_mut().unwrap();
        form.text.clear();
        form.running_agent = None;
        let empty = screen(&view);
        assert!(empty.contains("To: a new agent"), "{empty}");
        assert!(empty.contains("type the reason"), "{empty}");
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
            tab: "w1:t2".to_string(),
            pane: "w1:p1".to_string(),
            agent: "reviewer".to_string(),
            field: LinkField::Workspace,
        });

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
            target: DropdownTarget::NewItem(NewItemField::Kind),
            title: "Kind",
            options: ["story", "task", "bug", "spike", "improvement"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            selected: 1,
            current: 1,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_agent_dropdown_and_marks_the_current_value() {
        let backend = TestBackend::new(80, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.start_form = Some(StartForm {
            item_keys: vec!["S-1".to_string()],
            agent_kind: "claude".to_string(),
            dry_run: false,
            field: StartField::Agent,
            mode: StartMode::Start,
        });
        // The form holds `claude` while the cursor sits on another kind, so
        // the current value needs its own marker.
        let options: Vec<String> = crate::herdr::AGENT_KINDS
            .iter()
            .map(|kind| (*kind).to_string())
            .collect();
        let current = options.iter().position(|kind| kind == "claude").unwrap();
        let selected = options.len() - 1;
        view.dropdown = Some(Dropdown {
            target: DropdownTarget::AgentKind,
            title: "Agent",
            options,
            selected,
            current,
        });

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
        assert!(rendered.contains("muse"), "rendered: {rendered}");
        assert!(rendered.contains("claude  ✓"), "rendered: {rendered}");
        assert!(rendered.contains("▸ muse"), "rendered: {rendered}");
    }

    #[test]
    fn renders_sprint_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.sprint_form = Some(SprintForm {
            days: "14".to_string(),
            goal: "ship the sprint".to_string(),
            mode: SprintMode::StartNow,
            field: SprintField::Goal,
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
        assert!(contents.contains("Start sprint"));
        assert!(contents.contains("start now"));
    }

    #[test]
    fn renders_planned_sprint_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.sprint_form = Some(SprintForm {
            days: "14".to_string(),
            goal: "next time".to_string(),
            mode: SprintMode::PlanOnly,
            field: SprintField::Mode,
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
        assert!(contents.contains("Plan sprint"));
        assert!(contents.contains("plan only"));
    }

    #[test]
    fn renders_sprint_edit_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.sprint_edit_form = Some(SprintEditForm {
            sprint_id: 1,
            name: "sprint-1".to_string(),
            days: "14".to_string(),
            goal: "ship it".to_string(),
            field: SprintEditField::Save,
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
        assert!(contents.contains("Edit sprint"));
        assert!(contents.contains("Save sprint"));
    }
}
