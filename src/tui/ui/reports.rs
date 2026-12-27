//! The standup, Sprint Review and Retrospective overlays.

use jiff::{Timestamp, tz::TimeZone};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};

use super::centered_rect_fixed;
use super::i18n::{fill, tr};
use super::theme::{accent, hint_text, muted_text};
use crate::service::StandupItem;
use crate::service::retro::{action_line, render_data};
use crate::tui::app::{RetroView, SprintReviewView, StandupView};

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
        fill(
            "{} exists: [y] overwrite  [k] keep, counts as held  [n] cancel",
            &[path],
        ),
        Style::default().fg(Color::Yellow),
    ))
}

/// A document as the overlays show it; its title is in the border.
fn document_lines(markdown: &str) -> Vec<Line<'static>> {
    markdown
        .lines()
        .map(|line| {
            if let Some(text) = line.strip_prefix("## ") {
                heading(text)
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
        .collect()
}

pub(super) fn draw_sprint_review(frame: &mut Frame, view: &SprintReviewView, area: Rect) {
    let markdown = crate::service::increment::render_sprint_review_markdown(&view.review);
    let lines = document_lines(&markdown);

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
        _ if view.existing.is_some() => {
            existing_question(view.existing.as_deref().unwrap_or_default())
        }
        (Some(input), _) => Line::from(vec![
            Span::styled(
                format!("{}: ", tr("feedback")),
                Style::default().fg(accent()),
            ),
            Span::raw(format!("{input}▏")),
            Span::styled(
                format!("  {}", tr("Enter add · Esc cancel")),
                Style::default().fg(hint_text()),
            ),
        ]),
        (None, Some(message)) => Line::from(Span::styled(
            message.clone(),
            Style::default().fg(Color::Yellow),
        )),
        (None, None) => hint("a add feedback · w write docs/review · r refresh · Esc close"),
    };
    frame.render_widget(Paragraph::new(footer), chunks[1]);
}

/// The sprint's data and the notes, and the line of the selected action.
fn retro_lines(view: &RetroView) -> (Vec<Line<'static>>, Option<usize>) {
    let mut lines = document_lines(&render_data(&view.retro));
    lines.push(Line::from(""));
    lines.extend(document_lines(&view.work.notes.reflection()));
    lines.push(Line::from(""));
    lines.push(heading(tr("Action items")));
    lines.push(Line::from(""));
    lines.extend(
        view.retro
            .own_actions()
            .map(|action| Line::from(action_line(action))),
    );

    let actions = &view.work.notes.actions;
    if actions.is_empty() {
        lines.push(hint(
            "d drafts the notes with the planner · e lets you write them",
        ));
        return (lines, None);
    }
    lines.push(hint(
        "the actions marked [x] go into the Product Backlog when you write",
    ));
    let first = lines.len();
    lines.extend(actions.iter().enumerate().map(|(index, action)| {
        let mark = if action.selected { "x" } else { " " };
        let (cursor, style) = if index == view.selected_action {
            let style = Style::default().fg(accent()).add_modifier(Modifier::BOLD);
            ("›", style)
        } else {
            (" ", Style::default())
        };
        Line::from(Span::styled(
            format!("{cursor} [{mark}] {}", action.text),
            style,
        ))
    }));
    (lines, Some(first + view.selected_action))
}

pub(super) fn draw_retro(frame: &mut Frame, view: &RetroView, area: Rect) {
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
            tr("Retrospective"),
            view.retro.sprint.name
        ));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(2)])
        .split(inner);

    let (lines, selected) = retro_lines(view);
    let text = |lines: &[Line<'static>]| Paragraph::new(lines.to_vec()).wrap(Wrap { trim: false });
    let rows = |lines: &[Line<'static>]| {
        let count = text(lines).line_count(chunks[0].width.max(1));
        u16::try_from(count).unwrap_or(u16::MAX)
    };
    let mut scroll = view.scroll.get();
    if let Some(selected) = selected.filter(|_| view.show_action.take()) {
        let last_visible = rows(&lines[..=selected]).saturating_sub(chunks[0].height);
        scroll = scroll.max(last_visible).min(rows(&lines[..selected]));
    }
    let scroll = scroll.min(rows(&lines).saturating_sub(chunks[0].height));
    view.scroll.set(scroll);
    frame.render_widget(text(&lines).scroll((scroll, 0)), chunks[0]);

    let status = if let Some(path) = &view.existing {
        existing_question(path)
    } else {
        let status = if view.work.drafting {
            tr("the planner is drafting… you can close this meanwhile")
        } else {
            view.message.as_deref().unwrap_or_default()
        };
        Line::from(Span::styled(
            status.to_string(),
            Style::default().fg(Color::Yellow),
        ))
    };
    let keys = hint("↑/↓ scroll · d draft · e edit · Tab/Space actions · w write · Esc close");
    frame.render_widget(Paragraph::new(vec![status, keys]), chunks[1]);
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
            Style::default().fg(hint_text()),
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
            Style::default().fg(muted_text()),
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
    use crate::domain::{ItemKind, NewItem, ScrumEvent};
    use crate::service::StandupItem;
    use crate::service::retro::{ProposedAction, build_retro};
    use crate::store::Store;
    use crate::tui::app::{BoardView, RetroView, SprintEventPrompt, StandupView};
    use crate::tui::ui::draw;
    use crate::tui::ui::test_support::*;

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

    /// The Retrospective of the closed `s1`, which S-1 left while blocked.
    fn retro_view() -> RetroView {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, Some("ship")).unwrap();
        let new = NewItem {
            kind: ItemKind::Task,
            title: "stuck work".to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: None,
            labels: Vec::new(),
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
        };
        let item = store.create_item(board.id, &new, Some(sprint.id)).unwrap();
        for status in [Status::Ready, Status::InProgress] {
            store.move_item(board.id, &item.key, status).unwrap();
        }
        store
            .block_item(board.id, &item.key, Some("no API key"), None)
            .unwrap();
        store.close_sprint_with_goal(board.id, None, None).unwrap();
        RetroView {
            retro: build_retro(&store, &board, &sprint).unwrap(),
            work: Default::default(),
            selected_action: 0,
            scroll: Default::default(),
            show_action: Default::default(),
            existing: None,
            message: None,
        }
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
            "d drafts the notes",
            "w write",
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
        assert!(contents.contains("› [x] action 9"), "{contents}");
        assert!(contents.contains("  [ ] action 8"), "{contents}");

        // Scrolling on is not undone by the next frame, and stops at the end.
        view.retro.as_ref().unwrap().scroll.set(0);
        assert!(screen(&view, 80, 24).contains("Goal: ship"));
        view.retro.as_ref().unwrap().scroll.set(u16::MAX);
        assert!(screen(&view, 80, 24).contains("› [x] action 9"));
        assert!(view.retro.as_ref().unwrap().scroll.get() < 100);

        view.retro.as_mut().unwrap().existing = Some("docs/retro/s1.md".to_string());
        let contents = screen(&view, 80, 24);
        assert!(contents.contains("docs/retro/s1.md exists: [y] overwrite"));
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
        assert!(contents.contains("[s] skip to the Retrospective"));

        prompt.event = ScrumEvent::Retrospective;
        prompt.wrote = Some("docs/review/s1.md".to_string());
        view.event_prompt = Some(prompt);
        let contents = screen(&view, 60, 24);
        assert!(contents.contains("wrote docs/review/s1.md"), "{contents}");
        assert!(contents.contains("[y] Retrospective   [n] later"));
    }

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
