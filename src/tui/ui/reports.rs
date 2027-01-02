//! The standup, Sprint Review and Retrospective overlays.

use std::cell::Cell;
use std::ops::Range;

use crossterm::event::{KeyCode, KeyModifiers};
use jiff::{Timestamp, tz::TimeZone};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use super::answers::Answers;
use super::i18n::{WORDING, agent_status_label, fill, tr};
use super::theme::{accent, gray, green, hint_text, muted_text, red, yellow};
use super::wrap::{blanks, hanging, hanging_lines, wrapped};
use super::{
    centered_rect_fixed, clear_popup, discard_question, keep_in_range, max_scroll, points_label,
    selection_style,
};
use crate::service::StandupItem;
use crate::service::increment::render_sprint_review;
use crate::service::retro::{action_line, render_data};
use crate::tui::app::{BoardView, Modal, RetroView, SprintReviewView, StandupView, Target};

fn heading(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        text.to_string(),
        Style::default().fg(accent()).add_modifier(Modifier::BOLD),
    ))
}

fn hint(text: &'static str) -> Line<'static> {
    Line::from(Span::styled(tr(text), Style::default().fg(hint_text())))
}

/// What to do about a document that exists already.
fn existing_question(path: &str) -> Line<'static> {
    Line::from(Span::styled(
        fill("{} exists already. Overwrite it, or keep it?", &[path]),
        Style::default().fg(yellow()),
    ))
}

/// A message of an overlay in lines of at most `width` columns, so that a long one can
/// be read in full and scrolls with the rest of the overlay's text.
fn message_lines(message: &str, width: usize) -> Vec<Line<'static>> {
    let style = Style::default().fg(yellow());
    let lines = message
        .split('\n')
        .map(|line| Line::from(Span::styled(line.to_string(), style)));
    wrapped(lines, width)
}

/// A document as the overlays show it, in lines of at most `width` columns; its title
/// is in the border.
fn document_lines(markdown: &str, width: usize) -> Vec<Line<'static>> {
    let lines = markdown.lines().flat_map(|line| {
        if let Some(text) = line.strip_prefix("## ") {
            wrapped([heading(text)], width)
        } else if line.starts_with("# ") {
            vec![Line::from("")]
        } else if line.contains("[!]") {
            entry_lines(line, Style::default().fg(red()), width)
        } else {
            entry_lines(&line.replace("**", ""), Style::default(), width)
        }
    });
    lines.collect()
}

/// A line of a document. Below an entry of a list, its further lines are aligned with
/// its text.
fn entry_lines(line: &str, style: Style, width: usize) -> Vec<Line<'static>> {
    let (mark, text) = line.split_at(mark_length(line));
    let blank = Span::raw(" ".repeat(mark.len()));
    let mark = Span::styled(mark.to_string(), style);
    hanging(mark, blank, text, style, width)
}

/// How much of `line` stands before the text of an entry, such as `  - [x] `. Nothing
/// if it is not one.
fn mark_length(line: &str) -> usize {
    let Some(entry) = line.trim_start_matches(' ').strip_prefix("- ") else {
        return 0;
    };
    let is_box = |it: &&str| ["[ ] ", "[x] ", "[!] "].contains(it);
    let text = entry.get(..4).filter(is_box).map_or(entry, |_| &entry[4..]);
    line.len() - text.len()
}

fn report_place(area: Rect) -> Rect {
    let width = (area.width.saturating_mul(84) / 100)
        .min(area.width.saturating_sub(2))
        .max(1);
    let height = (area.height.saturating_mul(85) / 100).max(8);
    centered_rect_fixed(width, height, area)
}

/// The buttons for what the report `asks`, such as what to do about a document that exists already.
/// They take their rows from the text, which the line for messages moves up into.
fn draw_report_answers(
    frame: &mut Frame,
    view: &BoardView,
    modal: Modal,
    asks: bool,
    [text, message]: [Rect; 2],
    area: Rect,
) -> [Rect; 2] {
    if !asks {
        return [text, message];
    }
    let popup = report_place(area);
    let answers = Answers::of(view, modal, popup.width);
    answers.draw(frame, view, popup, area);
    let text = answers.above(text);
    let message = Rect {
        y: message.y.min(text.bottom()),
        ..message
    };
    [text, message]
}

/// The frame of a report that takes most of the screen, and in it the room for the text
/// and a line for messages. `asks` whether to discard what was entered.
pub(super) fn report_popup(frame: &mut Frame, title: String, asks: bool, area: Rect) -> [Rect; 2] {
    let popup = report_place(area);
    clear_popup(frame, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(title)
        .title_bottom(discard_question(asks));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(inner)
}

/// Scroll no further than it takes to have the `rows` of `lines` in view, or the first
/// of them if there is no room for all.
pub(super) fn show_rows(scroll: &Cell<u16>, lines: &[Line<'_>], rows: &Range<usize>, height: u16) {
    let first = u16::try_from(rows.start).unwrap_or(u16::MAX);
    let last_visible = max_scroll(&lines[..rows.end], height);
    scroll.set(scroll.get().max(last_visible).min(first));
}

/// Highlight the selected `rows` of a text that `area` shows from its line `offset` on.
/// Those that are out of sight are left out.
pub(super) fn highlight_rows(frame: &mut Frame, rows: &Range<usize>, offset: u16, area: Rect) {
    for (line, row) in (usize::from(offset)..).zip(area.rows()) {
        if rows.contains(&line) {
            frame.buffer_mut().set_style(row, selection_style());
        }
    }
}

/// Note where a click hits each of the `entries` in a text that `area` shows from its line
/// `offset` on. The lines that belong to none are left out.
pub(super) fn add_entries(view: &BoardView, entries: &[Range<usize>], offset: u16, area: Rect) {
    let mut targets = view.targets.borrow_mut();
    for (line, row) in (usize::from(offset)..).zip(area.rows()) {
        if let Some(entry) = entries.iter().position(|lines| lines.contains(&line)) {
            targets.add(row, Target::Entry(entry));
        }
    }
}

pub(super) fn draw_sprint_review(
    frame: &mut Frame,
    view: &BoardView,
    review: &SprintReviewView,
    asks: bool,
    area: Rect,
) -> bool {
    let name = &review.review.sprint.name;
    let title = format!(" {} · {name} ", tr("Sprint Review"));
    let rooms = report_popup(frame, title, asks, area);
    let exists = review.existing.is_some();
    let rooms = draw_report_answers(frame, view, Modal::SprintReview, exists, rooms, area);
    let [content, status] = rooms;

    let width = usize::from(content.width);
    let mut lines = Vec::new();
    if let Some(message) = review.message.as_deref()
        && !message.is_empty()
    {
        lines.extend(message_lines(message, width));
        lines.push(Line::from(""));
    }
    let document = render_sprint_review(&review.review, WORDING);
    lines.extend(document_lines(&document, width));
    let max_scroll = max_scroll(&lines, content.height);
    let offset = keep_in_range(&review.scroll, max_scroll);
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), content);

    let footer = match (&review.feedback_input, &review.existing) {
        (_, Some(path)) => existing_question(path),
        (Some(input), None) => Line::from(vec![
            Span::styled(
                format!("{}: ", tr("feedback")),
                Style::default().fg(accent()),
            ),
            Span::raw(format!("{input}▏")),
        ]),
        (None, None) => Line::from(""),
    };
    frame.render_widget(Paragraph::new(footer), status);
    max_scroll > 0
}

/// The sprint's data and the notes in lines of at most `width` columns, and which of
/// them each proposed action has.
fn retro_lines(view: &RetroView, width: usize) -> (Vec<Line<'static>>, Vec<Range<usize>>) {
    let mut lines = Vec::new();
    if let Some(message) = view.message.as_deref()
        && !message.is_empty()
    {
        lines.extend(message_lines(message, width));
        lines.push(Line::from(""));
    }
    lines.extend(document_lines(&render_data(&view.retro, WORDING), width));
    lines.push(Line::from(""));
    lines.extend(document_lines(&view.work.notes.reflection(WORDING), width));
    lines.push(Line::from(""));
    lines.push(heading(tr("Action items")));
    lines.push(Line::from(""));
    lines.extend(view.retro.own_actions().flat_map(|action| {
        let line = action_line(action, WORDING);
        entry_lines(&line, Style::default(), width)
    }));

    let actions = &view.work.notes.actions;
    if actions.is_empty() {
        let hint = hint("no notes yet: have the planner draft them, or write them yourself");
        lines.extend(wrapped([hint], width));
        return (lines, Vec::new());
    }
    let hint = hint("the actions marked [x] go into the Product Backlog when you write");
    lines.extend(wrapped([hint], width));
    let mut entries = Vec::with_capacity(actions.len());
    for (index, action) in actions.iter().enumerate() {
        let mark = if action.selected { "x" } else { " " };
        let (cursor, style) = if index == view.selected_action {
            ("▸", Style::default().add_modifier(Modifier::BOLD))
        } else {
            (" ", Style::default())
        };
        let mark = Span::styled(format!("{cursor} [{mark}] "), style);
        let blank = blanks(&mark);
        let first = lines.len();
        lines.extend(hanging(mark, blank, &action.text, style, width));
        entries.push(first..lines.len());
    }
    (lines, entries)
}

pub(super) fn draw_retro(
    frame: &mut Frame,
    view: &BoardView,
    retro: &RetroView,
    area: Rect,
) -> bool {
    let title = format!(" {} · {} ", tr("Retrospective"), retro.retro.sprint.name);
    let rooms = report_popup(frame, title, false, area);
    let rooms = draw_report_answers(frame, view, Modal::Retro, retro.asks(), rooms, area);
    let [content, status_area] = rooms;
    if retro.can_discard_notes() {
        // In a narrow window the footer has no room for it.
        let x = Target::Key(KeyCode::Char('x'), KeyModifiers::NONE);
        let discard = Answers::button("Discard notes", x);
        discard.draw(frame, view, report_place(area), area);
    }

    let (lines, entries) = retro_lines(retro, usize::from(content.width));
    let selected = entries.get(retro.selected_action);
    if let Some(selected) = selected
        && retro.show_action.take()
    {
        show_rows(&retro.scroll, &lines, selected, content.height);
    }
    let max_scroll = max_scroll(&lines, content.height);
    let scroll = keep_in_range(&retro.scroll, max_scroll);
    frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), content);
    if let Some(selected) = selected {
        highlight_rows(frame, selected, scroll, content);
    }
    if !retro.asks() {
        add_entries(view, &entries, scroll, content);
    }

    let status = if let Some(path) = &retro.existing {
        existing_question(path)
    } else if retro.asks_to_discard_notes {
        // Short enough for the smallest windows.
        Line::styled(tr("Discard these notes?"), Style::default().fg(yellow()))
    } else if retro.work.drafting {
        Line::from(Span::styled(
            tr("the planner is drafting… you can close this meanwhile").to_string(),
            Style::default().fg(yellow()),
        ))
    } else {
        Line::from("")
    };
    frame.render_widget(Paragraph::new(status), status_area);
    max_scroll > 0
}

pub(super) fn draw_standup(
    frame: &mut Frame,
    view: &BoardView,
    standup: &StandupView,
    area: Rect,
) -> bool {
    let width = (area.width.saturating_mul(84) / 100)
        .min(area.width.saturating_sub(2))
        .max(1);
    let text_width = usize::from(width.saturating_sub(2));
    let message = standup.message.as_deref().unwrap_or_default();
    // A message that fits on one line stays in the footer under the report, as
    // before; a longer one wraps at the top of the report where it scrolls with it.
    let message_rows = message_lines(message, text_width);
    let message_in_footer = message_rows.len() <= 1;
    let mut lines = Vec::new();
    if !message_in_footer {
        lines.extend(message_rows);
        lines.push(Line::from(""));
    }
    if let Some(goal) = &standup.report.sprint_goal {
        lines.push(Line::from(Span::styled(
            format!("{} · {}", tr("Sprint Goal progress"), goal.sprint),
            Style::default().fg(accent()).add_modifier(Modifier::BOLD),
        )));
        if let Some(text) = &goal.goal {
            let blank = Span::raw("  ");
            let style = Style::default();
            lines.extend(hanging(blank.clone(), blank, text, style, text_width));
        }
        lines.push(Line::from(fill(
            "  goal items: {}/{} done",
            &[goal.done.to_string(), goal.total.to_string()],
        )));
        lines.push(Line::from(""));
        if !goal.open.is_empty() {
            standup_section(&mut lines, view, "Open goal items", &goal.open, text_width);
        }
    }
    standup_section(
        &mut lines,
        view,
        "Yesterday",
        &standup.report.yesterday,
        text_width,
    );
    standup_section(&mut lines, view, "Today", &standup.report.today, text_width);
    standup_section(
        &mut lines,
        view,
        "Blockers",
        &standup.report.blockers,
        text_width,
    );
    let lines = wrapped(lines, text_width);

    // Size the popup to the content, capped at 80% of the screen, so a mostly
    // empty report does not open a mostly empty box.
    let desired = lines.len().saturating_add(3).max(10) as u16;
    let height = desired
        .min(area.height.saturating_sub(2))
        .min(area.height.saturating_mul(80) / 100)
        .max(6);
    let popup = centered_rect_fixed(width, height, area);
    clear_popup(frame, popup);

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

    let max_scroll = max_scroll(&lines, chunks[0].height);
    let offset = keep_in_range(&standup.scroll, max_scroll);
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), chunks[0]);

    if message_in_footer {
        frame.render_widget(
            Paragraph::new(message)
                .style(Style::default().fg(yellow()))
                .alignment(Alignment::Center),
            chunks[1],
        );
    }
    max_scroll > 0
}

/// Its items in lines of at most `width` columns, aligned behind their keys.
fn standup_section(
    lines: &mut Vec<Line<'static>>,
    view: &BoardView,
    title: &'static str,
    items: &[StandupItem],
    width: usize,
) {
    lines.push(Line::from(Span::styled(
        tr(title),
        Style::default().fg(accent()).add_modifier(Modifier::BOLD),
    )));
    if items.is_empty() {
        lines.push(Line::from(Span::styled(
            format!("  {}", tr("none")),
            Style::default().fg(muted_text()),
        )));
    } else {
        for item in items {
            let key = Span::styled(
                format!("  {} ", item.key),
                Style::default().fg(accent()).add_modifier(Modifier::BOLD),
            );
            let blank = blanks(&key);
            let status = match &item.machine {
                Some(machine) => fill(
                    "{} (on {})",
                    &[tr(item.status.label()), view.display_name(machine)],
                ),
                None => tr(item.status.label()).to_string(),
            };
            let mut spans = vec![
                Span::raw(item.title.clone()),
                Span::styled(format!("  — {status}"), Style::default().fg(gray())),
            ];
            if item.points.is_some() {
                spans.push(Span::styled(
                    format!(" · {}", points_label(item.points)),
                    Style::default().fg(gray()),
                ));
            }
            match (&item.agent, &item.agent_status) {
                (Some(agent), Some(status)) => spans.push(Span::styled(
                    format!(" · {agent}:{}", agent_status_label(status)),
                    Style::default().fg(green()),
                )),
                (Some(agent), None) => spans.push(Span::styled(
                    format!(" · {agent}"),
                    Style::default().fg(green()),
                )),
                _ => {}
            }
            if let Some(note) = &item.note {
                spans.push(Span::styled(
                    format!(" — {}", note.text(WORDING)),
                    Style::default().fg(yellow()),
                ));
            }
            lines.extend(hanging_lines(key, blank, [Line::from(spans)], width));
        }
    }
    lines.push(Line::from(""));
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::{document_lines, message_lines};
    use crate::domain::{BlockedBy, GoalProgress, ScrumEvent, Status};
    use crate::service::increment::SprintReview;
    use crate::service::retro::ProposedAction;
    use crate::service::{StandupItem, standup};
    use crate::tui::app::{BoardView, SprintEventPrompt, SprintReviewView, StandupView};
    use crate::tui::ui::test_support::*;
    use crate::tui::ui::{StatusText, draw};

    fn screen(view: &BoardView, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        terminal.draw(|frame| draw(frame, view)).expect("draw");
        let buffer = terminal.backend().buffer();
        let cells: Vec<&str> = buffer.content().iter().map(|cell| cell.symbol()).collect();
        cells
            .chunks(usize::from(width))
            .map(|row| row.concat() + "\n")
            .collect()
    }

    #[test]
    fn the_retro_overlay_shows_the_data_and_brings_the_selected_action_into_view() {
        let mut view = sample_view();
        view.retro = Some(retro_view());
        let contents = screen(&view, 100, 60);
        for expected in [
            "Retrospective · s1",
            "Goal: ship",
            "Nothing was returned from Review.",
            "no API key",
            "Time in each stage",
            "What went well",
            "have the planner draft them",
            "w Write",
        ] {
            assert!(contents.contains(expected), "{expected}: {contents}");
        }

        let retro = view.retro.as_mut().unwrap();
        retro.work.notes.went_well = "- it shipped".to_string();
        retro.work.notes.actions = (1..=9)
            .map(|number| ProposedAction {
                text: format!("action {number}"),
                selected: number == 9,
            })
            .collect();
        let contents = screen(&view, 80, 24);
        assert!(contents.contains("Goal: ship"), "{contents}");
        assert!(!contents.contains("action 9"), "it opens on the data");

        let retro = view.retro.as_mut().unwrap();
        retro.selected_action = 8;
        retro.show_action.set(true);
        let contents = screen(&view, 80, 24);
        assert!(contents.contains("▸ [x] action 9"), "{contents}");
        assert!(contents.contains("  [ ] action 8"), "{contents}");

        // Scrolling on is not undone by the next frame, and stops at the end.
        view.retro.as_ref().unwrap().scroll.set(0);
        assert!(screen(&view, 80, 24).contains("Goal: ship"));
        view.retro.as_ref().unwrap().scroll.set(u16::MAX);
        assert!(screen(&view, 80, 24).contains("▸ [x] action 9"));
        assert!(view.retro.as_ref().unwrap().scroll.get() < 100);

        view.retro.as_mut().unwrap().existing = Some("docs/retro/s1.md".to_string());
        let contents = screen(&view, 80, 24);
        assert!(contents.contains("docs/retro/s1.md exists already. Overwrite it, or keep it?"));
        assert!(contents.contains("y Overwrite  • k Keep, counts as held"));
    }

    #[test]
    fn a_long_entry_of_a_document_is_aligned_with_its_text() {
        let markdown =
            "# title\n## heading\n- **one** two three\n  - [x] four five six\nseven eight";
        let lines = document_lines(markdown, 15);
        let rows: Vec<String> = lines.iter().map(ToString::to_string).collect();
        let expected = [
            "",
            "heading",
            "- one two three",
            "  - [x] four",
            "        five",
            "        six",
            "seven eight",
        ];
        assert_eq!(rows, expected);
        let rows = document_lines("- 会重试，有记录\n- [边框](a)", 12);
        let rows: Vec<String> = rows.iter().map(ToString::to_string).collect();
        assert_eq!(rows, ["- 会重试，有", "  记录", "- [边框](a)"]);
    }

    #[test]
    fn the_questions_after_a_sprint_fit_on_a_small_terminal() {
        let mut view = sample_view();
        let mut prompt = SprintEventPrompt {
            sprint: retro_view().retro.sprint,
            event: ScrumEvent::SprintReview,
            wrote: None,
        };
        view.event_prompt = Some(prompt.clone());
        let contents = screen(&view, 80, 24);
        assert!(contents.contains("s1 is closed. Hold its Sprint Review now?"));
        assert!(contents.contains("s Skip to Retrospective"));

        prompt.event = ScrumEvent::Retrospective;
        prompt.wrote = Some("docs/review/s1.md".to_string());
        view.event_prompt = Some(prompt);
        let contents = screen(&view, 60, 24);
        assert!(contents.contains("wrote docs/review/s1.md"), "{contents}");
        assert!(contents.contains("y/⏎ Retrospective  • n/q/Esc Later"));
    }

    #[test]
    fn renders_the_standup_overlay() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        let standup_item =
            |key: &str, title: &str, status: Status, by: Option<BlockedBy>| StandupItem {
                key: key.to_string(),
                title: title.to_string(),
                status,
                points: Some(3),
                agent: Some("claude".to_string()),
                agent_status: Some("done".to_string()),
                machine: None,
                note: by.map(|by| standup::Block {
                    by: Some(by),
                    hours: None,
                    reason: None,
                }),
            };
        let mut blocker = standup_item("S-3", "stuck", Status::Blocked, Some(BlockedBy::Human));
        blocker.machine = Some("mini".to_string());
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
                blockers: vec![blocker],
                sprint_goal: None,
            },
            scroll: Default::default(),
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
        assert!(contents.contains("Blocked (on mini)"));
        assert!(contents.contains("blocked by human"));
        assert!(contents.contains("w Write Markdown"));
    }

    fn standup_board(message: Option<&str>) -> BoardView {
        let item = |key: &str, title: &str, status: Status| StandupItem {
            key: key.to_string(),
            title: title.to_string(),
            status,
            points: Some(3),
            agent: None,
            agent_status: None,
            machine: None,
            note: None,
        };
        let mut view = sample_view();
        view.standup = Some(StandupView {
            report: crate::service::StandupReport {
                generated_at: "2026-12-10T09:41:00Z".to_string(),
                since: "2026-12-09T09:41:00Z".to_string(),
                yesterday: vec![item("S-1", "reviewed yesterday", Status::Review)],
                today: vec![item("S-2", "working now", Status::InProgress)],
                blockers: Vec::new(),
                sprint_goal: None,
            },
            scroll: Default::default(),
            message: message.map(StatusText::verbatim),
        });
        view
    }

    /// The rows inside the rounded popup of a screen, without its border, top to bottom.
    fn popup_interior(contents: &str) -> Vec<String> {
        let rows: Vec<Vec<char>> = contents
            .lines()
            .map(|line| line.chars().collect())
            .collect();
        let top = rows
            .iter()
            .position(|row| row.contains(&'╭'))
            .expect("popup top");
        let left = rows[top]
            .iter()
            .position(|cell| *cell == '╭')
            .expect("popup left");
        let right = rows[top]
            .iter()
            .rposition(|cell| *cell == '╮')
            .expect("popup right");
        let bottom = (top + 1..rows.len())
            .find(|row| rows[*row].get(left) == Some(&'╰'))
            .expect("popup bottom");
        (top + 1..bottom)
            .map(|row| rows[row][left + 1..right].iter().collect())
            .collect()
    }

    /// Every line of the standup text, gathered from the top until scrolling stops.
    fn scrolled_standup_lines(view: &mut BoardView, width: u16, height: u16) -> Vec<String> {
        let mut collected: Vec<String> = Vec::new();
        let mut previous: Option<Vec<String>> = None;
        for offset in 0..=200u16 {
            view.standup.as_ref().unwrap().scroll.set(offset);
            let interior = popup_interior(&screen(view, width, height));
            let content_rows = interior.len().saturating_sub(1);
            let rows: Vec<String> = interior.into_iter().take(content_rows).collect();
            if previous.as_ref() == Some(&rows) {
                break;
            }
            for (line, row) in (usize::from(offset)..).zip(&rows) {
                if line == collected.len() {
                    collected.push(row.clone());
                }
            }
            previous = Some(rows);
        }
        collected
    }

    #[test]
    fn a_long_standup_message_is_readable_at_common_and_small_sizes() {
        let messages = [
            "wrote /home/agent/.local/state/herdr-scrum/boards/demo/standup-2027-01-02.md",
            "write: cannot write /home/agent/.local/state/herdr-scrum/boards/demo/standup-2027-01-02.md: Permission denied (os error 13)",
        ];
        let without_whitespace =
            |text: &str| -> String { text.chars().filter(|cell| !cell.is_whitespace()).collect() };
        for (width, height) in [(80, 24), (40, 12)] {
            for message in messages {
                let mut view = standup_board(Some(message));
                let top = screen(&view, width, height);
                assert_eq!(
                    popup_interior(&top).last().unwrap().trim(),
                    "",
                    "{width}x{height}: the footer is left out when the message wraps"
                );
                let lines = scrolled_standup_lines(&mut view, width, height);
                let shown = without_whitespace(&lines.join(""));
                assert!(
                    shown.contains(&without_whitespace(message)),
                    "{width}x{height}: {message}\n{shown}"
                );
            }
        }
    }

    #[test]
    fn a_standup_message_that_fits_leaves_the_screen_as_it_was() {
        let message = "standup refreshed";
        for (width, height) in [(80, 24), (40, 12)] {
            let plain = screen(&standup_board(None), width, height);
            let with = screen(&standup_board(Some(message)), width, height);
            let changed: Vec<usize> = plain
                .lines()
                .zip(with.lines())
                .enumerate()
                .filter(|(_, (before, after))| before != after)
                .map(|(row, _)| row)
                .collect();
            assert_eq!(changed.len(), 1, "{width}x{height}: {changed:?}");

            let plain_interior = popup_interior(&plain);
            let with_interior = popup_interior(&with);
            assert_eq!(plain_interior.len(), with_interior.len());
            let footer = plain_interior.len() - 1;
            assert_eq!(&plain_interior[..footer], &with_interior[..footer]);
            assert_eq!(plain_interior[footer].trim(), "");
            let inner = with_interior[footer].chars().count();
            assert_eq!(
                with_interior[footer],
                format!("{message:^inner$}"),
                "{width}x{height}: the footer keeps its centered message"
            );
            let rows: Vec<&str> = with.lines().collect();
            let bottom = rows
                .iter()
                .rposition(|line| line.contains('╰'))
                .expect("popup bottom");
            assert_eq!(changed[0], bottom - 1, "only the footer row changes");
        }
    }

    #[test]
    fn a_long_message_is_readable_in_both_report_overlays() {
        let items = (1..=10)
            .map(|number| format!("S-{number} \"Fix the long item title number {number}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let message = format!(
            "write: write /repo/docs/s1.md: Permission denied (os error 13)\n\
             could not undo the changes on the board: database error: undo refused\n\
             left on the board: the Sprint Review of sprint s1 is recorded as held, \
             and items {items} stay in the Product Backlog"
        );
        let mut retro_board = sample_view();
        let mut retro = retro_view();
        let sprint = retro.retro.sprint.clone();
        retro.message = Some(StatusText::verbatim(message.clone()));
        retro_board.retro = Some(retro);
        let mut review_board = sample_view();
        review_board.sprint_review = Some(SprintReviewView {
            review: SprintReview {
                sprint,
                product_goal: None,
                goal_progress: GoalProgress::default(),
                increment: Vec::new(),
                increment_points: 0,
                excluded: Vec::new(),
                unfinished: Vec::new(),
                feedback: Vec::new(),
                follow_ups: Vec::new(),
                tag: None,
            },
            scroll: Default::default(),
            feedback_input: None,
            existing: None,
            retro_next: false,
            message: Some(StatusText::verbatim(message.clone())),
        });
        let readable = |contents: &str| {
            contents
                .replace('│', " ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        let expected = [
            "write",
            "Permission denied",
            "os error",
            "undo refused",
            "recorded as held",
            "S-1",
            "S-10",
            "Fix the long item title number 10",
            "Product Backlog",
        ];
        for (name, board) in [
            ("Sprint Review", &review_board),
            ("Retrospective", &retro_board),
        ] {
            for width in [120, 160, 200] {
                let screen = readable(&screen(board, width, 40));
                for part in expected {
                    assert!(
                        screen.contains(part),
                        "{name} at {width} columns misses {part:?}:\n{screen}"
                    );
                }
            }

            // The message is part of the scrollable text, so a longer one can be read to
            // its end even on a small screen.
            let scroll = match name {
                "Sprint Review" => &review_board.sprint_review.as_ref().unwrap().scroll,
                _ => &retro_board.retro.as_ref().unwrap().scroll,
            };
            scroll.set(0);
            let top = readable(&screen(board, 80, 12));
            assert!(top.contains("Permission denied"), "{name}:\n{top}");
            assert!(!top.contains("S-10"), "{name}:\n{top}");
            let message_rows = message_lines(&message, 65).len();
            scroll.set(u16::try_from(message_rows.saturating_sub(4)).unwrap());
            let further = readable(&screen(board, 80, 12));
            assert!(further.contains("S-10"), "{name}:\n{further}");
            assert!(further.contains("Backlog"), "{name}:\n{further}");
        }
    }
}
