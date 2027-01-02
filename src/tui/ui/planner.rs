//! The sprint planner conversation and plan preview.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use super::answers::Answers;
use super::i18n::{fill, tr};
use super::machines::machine_color;
use super::marks::{GOAL, MACHINE, difficulty_label};
use super::text_box::draw_edit_button;
use super::theme::{accent, green, muted_text, priority_color, red, yellow};
use super::wrap::{blanks, hanging, hanging_lines, wrapped};
use super::{
    centered_rect, clear_popup, discard_question, keep_in_range, max_scroll, points_label,
    translate_in,
};
use crate::tui::app::{BoardView, ChatRole, Modal, PlannerPreview, Target};

pub(super) fn draw_planner(frame: &mut Frame, view: &BoardView, asks: bool, area: Rect) -> bool {
    let planner = &view.planner;
    let outer = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(fill(
            " New sprint · {} · describe requirements ",
            &[&view.board_name],
        ));
    let inner = outer.inner(area);
    clear_popup(frame, area);
    frame.render_widget(outer, area);

    // The underscore keeps the place of the cursor behind a trailing blank.
    let input = hanging(
        Span::raw("> "),
        Span::raw("  "),
        &format!("{}_", planner.input),
        Style::default(),
        usize::from(inner.width.saturating_sub(2)),
    );
    // A long input shows its end, where typing goes on, and leaves room for the
    // conversation.
    let input_rows = u16::try_from(input.len()).unwrap_or(u16::MAX);
    let shown_rows = input_rows.min((inner.height / 3).max(1));
    // The input keeps its rows and its frame; the conversation has what is left above it.
    let input_height = shown_rows.saturating_add(2).min(inner.height);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(input_height)])
        .split(inner);

    let width = usize::from(chunks[0].width);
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
                Style::default().fg(green()).add_modifier(Modifier::BOLD),
                Style::default(),
            ),
            ChatRole::Info => (
                "· ",
                Style::default().fg(muted_text()),
                Style::default().fg(muted_text()),
            ),
            ChatRole::Error => ("! ", Style::default().fg(red()), Style::default().fg(red())),
        };
        let prefix = Span::styled(prefix, prefix_style);
        let blank = blanks(&prefix);
        lines.extend(hanging(prefix, blank, &message.text, body_style, width));
        lines.push(Line::from(""));
    }

    let max_scroll = max_scroll(&lines, chunks[0].height);
    let offset = max_scroll - keep_in_range(&planner.scroll_back, max_scroll);
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), chunks[0]);

    let title = if planner.busy {
        Span::styled(
            format!(" {} ", tr("Message · planner is thinking…")),
            Style::default().fg(yellow()),
        )
    } else {
        Span::styled(format!(" {} ", tr("Message")), Style::default())
    };
    let input_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(title)
        .title_bottom(discard_question(asks));
    let input_inner = input_block.inner(chunks[1]);
    frame.render_widget(input_block, chunks[1]);
    // With its frame, because a short text is only one row high.
    view.targets.borrow_mut().add(chunks[1], Target::Input);
    draw_edit_button(frame, view, asks, chunks[1], area);
    let last_width = input.last().map(Line::width).unwrap_or_default() as u16;
    let above = input_rows.saturating_sub(input_inner.height);
    frame.render_widget(Paragraph::new(input).scroll((above, 0)), input_inner);
    // With something over it, such as the Text Box, nobody types here.
    if view.active_modal() == Some(Modal::Planner) && !input_inner.is_empty() {
        let cursor_x = last_width.min(input_inner.width).saturating_sub(1);
        let cursor_y = input_rows.min(input_inner.height) - 1;
        frame.set_cursor_position((input_inner.x + cursor_x, input_inner.y + cursor_y));
    }
    max_scroll > 0
}

pub(super) fn draw_planner_preview(
    frame: &mut Frame,
    view: &BoardView,
    preview: &PlannerPreview,
    area: Rect,
) -> bool {
    let popup = centered_rect(90, 82, area);
    clear_popup(frame, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("Sprint plan preview")));
    let answers = Answers::of(view, Modal::PlannerPreview, popup.width);
    let inner = answers.above(block.inner(popup));
    frame.render_widget(block, popup);

    let width = usize::from(inner.width);
    let mut lines = Vec::new();
    if let Some(goal) = &preview.plan.goal {
        let label = Span::styled(
            format!("{}  ", tr("Goal")),
            Style::default().fg(muted_text()),
        );
        let blank = blanks(&label);
        lines.extend(hanging(label, blank, goal, Style::default(), width));
    }
    lines.push(Line::from(fill(
        "Timebox  {} days  ·  {} items  ·  {} points",
        &[
            preview.plan.days.to_string(),
            preview.plan.items.len().to_string(),
            preview.plan.total_points().to_string(),
        ],
    )));
    if let Some(active) = &view.sprint {
        lines.push(Line::from(Span::styled(
            fill(
                "⚠ {} is active; close it before creating this sprint",
                &[&active.name],
            ),
            Style::default().fg(yellow()),
        )));
    }
    lines.push(Line::from(""));
    for (index, item) in preview.plan.items.iter().enumerate() {
        let points = points_label(preview.plan.points_of(index));
        let difficulty = match item.difficulty {
            Some(Some(difficulty)) => format!("{}  ", difficulty_label(difficulty)),
            Some(None) => format!("{}  ", tr("no difficulty")),
            None => String::new(),
        };
        let reuse = item
            .existing_key
            .as_deref()
            .map(|key| fill("reuse {}  ", &[key]))
            .unwrap_or_default();
        let id = item
            .id
            .as_deref()
            .map(|id| fill("id {}  ", &[id]))
            .unwrap_or_default();
        let depends_on = if item.depends_on.is_empty() {
            String::new()
        } else {
            fill("  depends on {}", &[item.depends_on.join(", ")])
        };
        let number = Span::styled(
            format!("{:>2}. ", index + 1),
            Style::default().fg(muted_text()),
        );
        let blank = blanks(&number);
        let machine = item.machine.as_ref().map(|name| {
            let style = Style::default().fg(machine_color(view, name));
            Span::styled(
                format!("  {}{}", MACHINE.symbol, view.display_name(name)),
                style,
            )
        });
        let machine = machine.unwrap_or_default();
        let item = Line::from(vec![
            Span::styled(
                format!("[{}] ", tr(item.kind.label())),
                Style::default().fg(accent()),
            ),
            Span::styled(
                format!("P{}", item.priority),
                Style::default().fg(priority_color(item.priority)),
            ),
            Span::styled(
                format!(" {points}  {difficulty}"),
                Style::default().fg(muted_text()),
            ),
            Span::styled(reuse, Style::default().fg(yellow())),
            Span::styled(id, Style::default().fg(muted_text())),
            Span::styled(
                if item.goal_item { GOAL.symbol } else { "" },
                Style::default().fg(accent()),
            ),
            Span::raw(item.title.as_str()),
            machine,
            Span::styled(depends_on, Style::default().fg(yellow())),
        ]);
        lines.extend(hanging_lines(number, blank, [item], width));
    }
    if !preview.warnings.is_empty() {
        lines.push(Line::from(""));
        for warning in &preview.warnings {
            let warning = format!("⚠ {}", translate_in(view, warning));
            lines.push(Line::from(Span::styled(
                warning,
                Style::default().fg(yellow()),
            )));
        }
    }

    let lines = wrapped(lines, width);
    let max_scroll = max_scroll(&lines, inner.height);
    let offset = keep_in_range(&preview.scroll, max_scroll);
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), inner);
    answers.draw(frame, view, popup, area);
    max_scroll > 0
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Cell;

    use crate::tui::app::{BoardView, ChatRole, PlannerPreview};
    use crate::tui::ui::draw;
    use crate::tui::ui::test_support::*;

    #[test]
    fn renders_the_sprint_planner_conversation() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.planner_open = true;
        view.planner.say(ChatRole::User, "Add a login page");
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
        assert!(contents.contains("Ctrl-G Generate plan"));
    }

    #[test]
    fn the_input_and_the_conversation_show_line_breaks() {
        let mut view = sample_view();
        view.planner_open = true;
        view.planner
            .say(ChatRole::User, "add a login\nwithout passwords");
        let screen = |view: &BoardView| {
            let mut terminal = Terminal::new(TestBackend::new(80, 30)).expect("terminal");
            terminal.draw(|frame| draw(frame, view)).expect("draw");
            let cursor = terminal.get_cursor_position().expect("cursor");
            let cells = terminal.backend().buffer().content().chunks(80);
            let row = |row: &[Cell]| row.iter().map(|cell| cell.symbol()).collect::<String>();
            (cells.map(row).collect::<Vec<_>>(), cursor)
        };

        view.planner.input = "first\nsecond ".to_string();
        let (rows, cursor) = screen(&view);
        let find = |text: &str| rows.iter().position(|row| row.contains(text));
        assert_eq!(
            find("without passwords"),
            find("add a login").map(|row| row + 1)
        );
        // Aligned behind the name of who wrote it.
        assert!(find("     without passwords").is_some(), "{rows:#?}");
        assert_eq!(find("  second _"), find("> first").map(|row| row + 1));
        // On the underscore: two frames, the indent and the text come before it.
        assert_eq!(usize::from(cursor.x), 2 + "  second ".len());
        assert_eq!(Some(usize::from(cursor.y)), find("  second _"));

        // A long text shows its end and leaves room for the conversation.
        view.planner.input = "line\n".repeat(200) + "the end";
        let (rows, cursor) = screen(&view);
        let find = |text: &str| rows.iter().position(|row| row.contains(text));
        assert_eq!(find("  the end_"), Some(usize::from(cursor.y)));
        assert!(find("without passwords").is_some(), "{rows:#?}");
        assert!(find("> line").is_none(), "{rows:#?}");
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
            warnings: Vec::new(),
            scroll: Default::default(),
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
        assert!(contents.contains("y/⏎ Create sprint"));
    }

    #[test]
    fn the_sprint_plan_preview_says_how_hard_the_items_are() {
        let mut view = sample_view();
        view.planner_open = true;
        view.planner_preview = Some(PlannerPreview {
            plan: crate::service::parse_plan(
                r#"{"items":[{"title":"One","priority":1,"points":3,"difficulty":"hard"},
                    {"title":"Two","priority":1,"points":3},
                    {"title":"Three","priority":1,"points":3,"difficulty":"none",
                     "existing_key":"S-1"},
                    {"title":"Four","priority":1,"points":3,"difficulty":"medium"}]}"#,
                14,
            )
            .expect("plan"),
            warnings: Vec::new(),
            scroll: Default::default(),
        });
        let cells = screen_cells(120, 40, |frame| draw(frame, &view));
        let screen = cells.concat().concat();
        for text in [
            "P1 3pt  ▲ hard  One",
            "P1 3pt  Two",
            "P1 3pt  no difficulty  reuse S-1  Three",
            "P1 3pt  ◐ medium  Four",
        ] {
            assert!(screen.contains(text), "{text} in {screen}");
        }
    }

    #[test]
    fn the_sprint_plan_preview_shows_ids_and_dependencies() {
        let mut view = sample_view();
        view.planner_open = true;
        view.planner_preview = Some(PlannerPreview {
            plan: crate::service::parse_plan(
                r#"{"items":[
                    {"title":"Write CSV","id":"csv","priority":1,"points":2},
                    {"title":"Download","priority":1,"points":1,"depends_on":["csv","S-1"]}
                ]}"#,
                14,
            )
            .expect("plan"),
            warnings: Vec::new(),
            scroll: Default::default(),
        });
        let cells = screen_cells(120, 40, |frame| draw(frame, &view));
        let screen = cells.concat().concat();
        assert!(screen.contains("id csv"), "{screen}");
        assert!(screen.contains("depends on csv, S-1"), "{screen}");
    }

    #[test]
    fn the_planner_input_keeps_its_line_and_frame_in_a_short_window() {
        for (width, height) in [(40, 8), (40, 12), (80, 9), (120, 12)] {
            let mut view = sample_view();
            view.planner_open = true;
            view.planner.say(ChatRole::User, "Add a login page");
            view.planner.input = "next message".to_string();
            let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
            terminal
                .draw(|frame| draw(frame, &view))
                .expect("draw should succeed");
            let cursor = terminal.get_cursor_position().expect("cursor");
            let cells = terminal_cells(&terminal);
            let rows: Vec<String> = cells.iter().map(|row| row.concat()).collect();
            let shown = rows.join("\n");
            let input_row = rows
                .iter()
                .position(|row| row.contains("next message_"))
                .unwrap_or_else(|| panic!("{width}x{height}: no input:\n{shown}"));
            assert_eq!(
                usize::from(cursor.y),
                input_row,
                "{width}x{height}:\n{shown}"
            );
            assert!(
                rows[input_row - 1].contains("Message"),
                "{width}x{height}: the input has no upper border:\n{shown}"
            );
            assert!(
                rows[input_row + 1].contains('╰') && rows[input_row + 1].contains('╯'),
                "{width}x{height}: the input has no lower border:\n{shown}"
            );
            let outer_bottom = usize::from(height) - 2;
            assert!(
                rows[outer_bottom].contains('╰') && rows[outer_bottom].contains('╯'),
                "{width}x{height}: the outer frame is covered:\n{shown}"
            );
            assert!(
                rows.iter().any(|row| row.contains("Add a login page")),
                "{width}x{height}: the conversation is hidden:\n{shown}"
            );
        }
    }
}
