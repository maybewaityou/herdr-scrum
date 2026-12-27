//! The details pane under the board and the item detail overlay.

use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};

use super::board::{check_color, item_key_for_id};
use super::dialogs::{acceptance_lines, check_failure_lines, dod_entry_line};
use super::i18n::{fill, tr};
use super::theme::accent;
use super::{centered_rect_fixed, pending_label};
use crate::domain::{
    AutoReview, CheckRound, Completion, DodStatus, FinalizeState, ItemEvent, ReviewState, Status,
};
use crate::tui::app::{BoardView, ItemDetailView, SpawnKind};

const NO_REPORT: &str = "none; the agent stopped without reporting completion";

pub(super) fn draw_details(frame: &mut Frame, view: &BoardView, area: Rect) {
    let mut lines = Vec::new();

    if let Some(item) = view.selected_item() {
        lines.push(Line::from(vec![
            Span::styled(
                format!("{}  ", item.key),
                Style::default().fg(accent()).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "[{}]  {}  ·  {}  ·  {}",
                    item.kind.as_str(),
                    tr(item.status.label()),
                    item.priority_label(),
                    item.points_label()
                ),
                Style::default().add_modifier(Modifier::BOLD),
            ),
        ]));
        lines.push(Line::from(item.title.clone()));
        if item.archived_at.is_some() {
            lines.push(Line::from(Span::styled(
                "archived:    yes · Space + A restores",
                Style::default().fg(Color::DarkGray),
            )));
        }

        if let Some(description) = &item.description {
            lines.push(Line::from(format!("description: {description}")));
        }
        let acceptance = view.acceptance(item);
        if acceptance.is_judged() {
            lines.push(Line::from(format!("acceptance:  {}", acceptance.summary())));
            lines.extend(acceptance_lines(&acceptance));
        } else if let Some(acceptance) = &item.acceptance {
            lines.push(Line::from(format!("acceptance:  {acceptance}")));
        }
        match view.completions.get(&item.id) {
            Some(Completion::Reported { summary, .. }) => {
                for (index, text_line) in summary.lines().enumerate() {
                    let label = if index == 0 { "report:" } else { "" };
                    lines.push(Line::from(format!("{label:<13}{text_line}")));
                }
            }
            Some(Completion::Missing) => {
                lines.push(Line::from(Span::styled(
                    format!("report:      ⚠ {}", tr(NO_REPORT)),
                    Style::default().fg(Color::Yellow),
                )));
            }
            None => {}
        }
        if let Some(review) = view.reviews.get(&item.id)
            && review.state != ReviewState::Cancelled
        {
            let note = review
                .note
                .as_deref()
                .map(|note| format!(" · {note}"))
                .unwrap_or_default();
            lines.push(Line::from(format!(
                "review:      {} · {}{}",
                tr(review.state.label()),
                review.reviewer_agent,
                note
            )));
        }
        if let Some(finalize) = view.finalizes.get(&item.id)
            && finalize.state != FinalizeState::Cancelled
        {
            let note = finalize
                .note
                .as_deref()
                .map(|note| format!(" · {note}"))
                .unwrap_or_default();
            lines.push(Line::from(format!(
                "finalize:    {} · {}{}",
                tr(finalize.state.label()),
                finalize.agent,
                note
            )));
        }
        if let Some(round) = view.checks.get(&item.id) {
            lines.push(Line::from(Span::styled(
                format!("checks:      {}", check_text(round)),
                Style::default().fg(check_color(round.state)),
            )));
        }
        if let Some(review) = view.auto_review(item.id) {
            lines.push(Line::from(Span::styled(
                format!("auto review: {}", auto_review_text(review)),
                Style::default().fg(Color::Yellow),
            )));
        }
        if let Some(dod) = view.dod.get(&item.id).filter(|dod| !dod.is_empty()) {
            lines.push(Line::from(format!(
                "{:<13}{}",
                format!("{}:", tr("DoD")),
                dod.summary()
            )));
            push_dod_entries(&mut lines, dod, BoardView::FAILURE_LINES);
        }
        if let Some(problems) = view.not_ready.get(&item.id) {
            lines.push(Line::from(Span::styled(
                format!("not ready:   {}", problems.join(", ")),
                Style::default().fg(Color::Yellow),
            )));
        }
        if item.goal_item {
            lines.push(Line::from(Span::styled(
                format!("goal:        ◎ {}", tr("serves the Sprint Goal")),
                Style::default().fg(accent()),
            )));
        }
        if let Some(pending) = view.pending.get(&item.key) {
            let already_shown = match pending.kind {
                SpawnKind::Finalize => view
                    .finalizes
                    .get(&item.id)
                    .is_some_and(|finalize| finalize.state == FinalizeState::Pending),
                SpawnKind::Review => view
                    .reviews
                    .get(&item.id)
                    .is_some_and(|review| review.state == ReviewState::Pending),
                SpawnKind::Start | SpawnKind::Rework => false,
            };
            if !already_shown {
                lines.push(Line::from(Span::styled(
                    format!("pending:     {}", pending_label(pending)),
                    Style::default().fg(Color::Yellow),
                )));
            }
        }
        let sprint_label = match item.sprint_id {
            Some(id) => view
                .sprints
                .iter()
                .find(|sprint| sprint.id == id)
                .map(|sprint| sprint.name.clone())
                .unwrap_or_else(|| format!("#{id}")),
            None => "backlog".to_string(),
        };
        lines.push(Line::from(format!("sprint:      {sprint_label}")));
        let mut blocked_by: Vec<&str> = view
            .dependencies
            .get(&item.id)
            .into_iter()
            .flatten()
            .filter_map(|id| item_key_for_id(view, *id))
            .collect();
        if !blocked_by.is_empty() {
            blocked_by.sort_unstable();
            lines.push(Line::from(Span::styled(
                format!("blocked by:  {}", blocked_by.join(", ")),
                Style::default().fg(Color::Yellow),
            )));
        }
        let mut blocks: Vec<&str> = view
            .dependencies
            .iter()
            .filter(|(_, blockers)| blockers.contains(&item.id))
            .filter_map(|(blocked_id, _)| item_key_for_id(view, *blocked_id))
            .collect();
        if !blocks.is_empty() {
            blocks.sort_unstable();
            lines.push(Line::from(format!("blocks:      {}", blocks.join(", "))));
        }
        if let Some(parent_id) = item.parent_id
            && let Some(parent) = view
                .items
                .iter()
                .find(|candidate| candidate.id == parent_id)
        {
            lines.push(Line::from(format!("parent:      {}", parent.key)));
        }
        let children: Vec<&str> = view
            .items
            .iter()
            .filter(|candidate| candidate.parent_id == Some(item.id))
            .map(|candidate| candidate.key.as_str())
            .collect();
        if !children.is_empty() {
            lines.push(Line::from(format!("children:    {}", children.join(", "))));
        }
        if item.workspace_id.is_some()
            || item.tab_id.is_some()
            || item.pane_id.is_some()
            || item.agent_name.is_some()
        {
            let status = item
                .pane_id
                .as_ref()
                .and_then(|pane_id| view.agent_status.get(pane_id))
                .map(String::as_str)
                .unwrap_or("-");
            lines.push(Line::from(format!(
                "link:        workspace={} tab={} pane={} agent={} ({status})",
                item.workspace_id.as_deref().unwrap_or("-"),
                item.tab_id.as_deref().unwrap_or("-"),
                item.pane_id.as_deref().unwrap_or("-"),
                item.agent_name.as_deref().unwrap_or("-"),
            )));
        }
        if let Some(base) = &item.base_branch {
            lines.push(Line::from(format!(
                "{:<13}{base}",
                format!("{}:", tr("base branch"))
            )));
        }
        if !item.labels.is_empty() {
            lines.push(Line::from(format!(
                "labels:      {}",
                item.labels.join(", ")
            )));
        }
        if let Some(due) = &item.due_on {
            let today = ZonedDateTime::now().date().strftime("%Y-%m-%d").to_string();
            let overdue = due.as_str() < today.as_str()
                && item.archived_at.is_none()
                && !matches!(item.status, Status::Done | Status::Cancelled);
            lines.push(Line::from(Span::styled(
                format!(
                    "due:         {due}{}",
                    if overdue { " (overdue)" } else { "" }
                ),
                if overdue {
                    Style::default().fg(Color::Yellow)
                } else {
                    Style::default()
                },
            )));
        }
        if item.estimate_minutes.is_some() || item.spent_minutes.is_some() {
            lines.push(Line::from(format!(
                "time:        estimate {} min · spent {} min",
                item.estimate_minutes
                    .map(|minutes| minutes.to_string())
                    .unwrap_or_else(|| "-".to_string()),
                item.spent_minutes
                    .map(|minutes| minutes.to_string())
                    .unwrap_or_else(|| "-".to_string()),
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
                if let Some(note) = view.history_note(event) {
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
            " {} · {}/{} ",
            tr("Details"),
            view.details_scroll,
            view.max_details_scroll()
        )
    } else {
        format!(" {} ", tr("Details"))
    };

    let paragraph = Paragraph::new(lines)
        .block(Block::default().borders(Borders::ALL).title(title))
        .wrap(Wrap { trim: true })
        .scroll((view.details_scroll, 0));

    frame.render_widget(paragraph, area);
}

/// Read-only full-screen-ish popup for the selected item.
///
/// It mirrors the Details panel but drops the ten-event cap, shows the
/// timestamps and wrapping long text, so Enter is the "read everything" view
/// without leaving the board. The snapshot is stable across background
/// refreshes; the reload key re-reads it in place.
pub(super) fn draw_item_detail(
    frame: &mut Frame,
    view: &BoardView,
    detail: &ItemDetailView,
    area: Rect,
) {
    let item = &detail.item;
    let mut lines = Vec::new();

    lines.push(Line::from(vec![
        Span::styled(
            format!("{}  ", item.key),
            Style::default().fg(accent()).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "[{}]  {}  ·  {}  ·  {}",
                item.kind.as_str(),
                tr(item.status.label()),
                item.priority_label(),
                item.points_label()
            ),
            Style::default().add_modifier(Modifier::BOLD),
        ),
    ]));
    lines.push(Line::from(Span::styled(
        item.title.clone(),
        Style::default().add_modifier(Modifier::BOLD),
    )));

    if let Some(description) = &item.description {
        detail_section(&mut lines, "Description");
        for text_line in description.lines() {
            lines.push(Line::from(format!("  {text_line}")));
        }
    }
    let judged = view.acceptance(item);
    if judged.is_judged() {
        detail_section(&mut lines, "Acceptance");
        lines.extend(acceptance_lines(&judged));
    } else if let Some(acceptance) = &item.acceptance {
        detail_section(&mut lines, "Acceptance");
        for text_line in acceptance.lines() {
            lines.push(Line::from(format!("  {text_line}")));
        }
    }

    match view.completions.get(&item.id) {
        Some(Completion::Reported { summary, .. }) => {
            detail_section(&mut lines, "Completion Report");
            for text_line in summary.lines() {
                lines.push(Line::from(format!("  {text_line}")));
            }
        }
        Some(Completion::Missing) => {
            detail_section(&mut lines, "Completion Report");
            lines.push(Line::from(Span::styled(
                format!("  ⚠ {}", tr(NO_REPORT)),
                Style::default().fg(Color::Yellow),
            )));
        }
        None => {}
    }

    let round = view.checks.get(&item.id);
    let dod = view.dod.get(&item.id).filter(|dod| !dod.is_empty());
    if round.is_some() || dod.is_some() {
        detail_section(&mut lines, "Definition of Done");
    }
    if let Some(round) = round {
        lines.push(Line::from(Span::styled(
            format!("  {}", check_text(round)),
            Style::default().fg(check_color(round.state)),
        )));
    }
    if let Some(dod) = dod {
        push_dod_entries(&mut lines, dod, usize::MAX);
    }
    if let Some(review) = view.auto_review(item.id) {
        detail_section(&mut lines, "Automatic Review");
        lines.push(Line::from(Span::styled(
            format!("  {}", auto_review_text(review)),
            Style::default().fg(Color::Yellow),
        )));
    }

    detail_section(&mut lines, "Meta");
    let sprint_label = match item.sprint_id {
        Some(id) => view
            .sprints
            .iter()
            .find(|sprint| sprint.id == id)
            .map(|sprint| sprint.name.clone())
            .unwrap_or_else(|| format!("#{id}")),
        None => "backlog".to_string(),
    };
    lines.push(detail_field("sprint", &sprint_label));
    if !item.labels.is_empty() {
        lines.push(detail_field("labels", &item.labels.join(", ")));
    }
    if let Some(external_ref) = &item.external_ref {
        lines.push(detail_field("external_ref", external_ref));
    }
    if item.workspace_id.is_some()
        || item.tab_id.is_some()
        || item.pane_id.is_some()
        || item.agent_name.is_some()
    {
        let status = item
            .pane_id
            .as_ref()
            .and_then(|pane_id| view.agent_status.get(pane_id))
            .map(String::as_str)
            .unwrap_or("-");
        lines.push(detail_field(
            "link",
            &format!(
                "workspace={} tab={} pane={} agent={} ({status})",
                item.workspace_id.as_deref().unwrap_or("-"),
                item.tab_id.as_deref().unwrap_or("-"),
                item.pane_id.as_deref().unwrap_or("-"),
                item.agent_name.as_deref().unwrap_or("-"),
            ),
        ));
    }
    if let Some(base) = &item.base_branch {
        lines.push(detail_field("base branch", base));
    }
    if item.status == Status::Blocked {
        let by = item.blocked_by.map(|by| by.as_str()).unwrap_or("-");
        lines.push(Line::from(vec![
            Span::styled("  blocked_by  ", Style::default().fg(Color::Gray)),
            Span::styled(format!("by {by}"), Style::default().fg(Color::Yellow)),
        ]));
    }
    lines.push(detail_field("created", &format_timestamp(&item.created_at)));
    lines.push(detail_field("updated", &format_timestamp(&item.updated_at)));
    if let Some(completed_at) = &item.completed_at {
        lines.push(detail_field("completed", &format_timestamp(completed_at)));
    }

    detail_section(&mut lines, "History");
    if detail.events.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (none)",
            Style::default().fg(Color::DarkGray),
        )));
    } else {
        for event in &detail.events {
            lines.push(event_line(event));
            if let Some(note) = view.history_note(event) {
                for note_line in note.lines() {
                    lines.push(Line::from(Span::styled(
                        format!("    {note_line}"),
                        Style::default().fg(Color::Yellow),
                    )));
                }
            }
        }
    }

    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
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

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(
            " {} · {} · {} ",
            tr("Details"),
            item.key,
            tr("read-only")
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
    let offset = detail.scroll.min(max_scroll);
    frame.render_widget(paragraph.scroll((offset, 0)), chunks[0]);

    let footer = if max_scroll > 0 {
        format!(
            "↑/↓, j/k scroll · PgUp/PgDn · Home/End · r refresh · Esc close  ({offset}/{max_scroll})"
        )
    } else {
        "r refresh · Esc / Enter close".to_string()
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            footer,
            Style::default().fg(Color::DarkGray),
        )))
        .alignment(Alignment::Center),
        chunks[1],
    );
}

/// The entries of the Definition of Done, each failed check with the last
/// `count` lines of its output.
fn push_dod_entries(lines: &mut Vec<Line<'static>>, dod: &DodStatus, count: usize) {
    for entry in &dod.entries {
        lines.push(dod_entry_line(entry));
        if let Some(failure) = &entry.check_failure {
            lines.extend(check_failure_lines(failure, count));
        }
    }
}

fn check_text(round: &CheckRound) -> String {
    with_detail(round.state.label(), round.detail())
}

fn auto_review_text(review: &AutoReview) -> String {
    let detail = review.detail().map(|(template, value)| {
        let note = review.note_template();
        let note = note.map(|(note, values)| fill(note, &values));
        (template, note.unwrap_or(value))
    });
    with_detail(review.step.label(), detail)
}

fn with_detail(label: &'static str, detail: Option<(&'static str, String)>) -> String {
    let detail = detail.map(|(template, value)| format!(" · {}", fill(template, &[value])));
    format!("{}{}", tr(label), detail.unwrap_or_default())
}

fn detail_section(lines: &mut Vec<Line<'static>>, title: &'static str) {
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        tr(title).to_string(),
        Style::default().fg(accent()).add_modifier(Modifier::BOLD),
    )));
}

/// Show stored RFC 3339 timestamps in the reader's local time zone.
fn format_timestamp(value: &str) -> String {
    value
        .parse::<Timestamp>()
        .map(|at| {
            at.to_zoned_datetime(TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| value.to_string())
}

fn detail_field(label: &'static str, value: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!("  {:<12} ", tr(label)),
            Style::default().fg(Color::Gray),
        ),
        Span::raw(value.to_string()),
    ])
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

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use crate::domain::{
        AutoReview, AutoReviewStep, CheckRound, CheckState, Completion, DodCheckResult, DodItem,
        DodStatus, Enforce, ItemEvent, Status, StopCause,
    };
    use crate::tui::app::{BoardView, ItemDetailView};
    use crate::tui::ui::draw;
    use crate::tui::ui::test_support::*;

    fn render(view: &BoardView, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(120, height)).expect("terminal");
        terminal
            .draw(|frame| draw(frame, view))
            .expect("draw should succeed");
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn renders_item_detail_overlay_contents() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events: vec![ItemEvent {
                id: 1,
                item_id: 1,
                at: "2026-12-10T00:01:00Z".to_string(),
                kind: "blocked".to_string(),
                from_status: Some(Status::InProgress),
                to_status: Some(Status::Blocked),
                note: Some("need API key".to_string()),
            }],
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
        assert!(contents.contains("Details · S-1 · read-only"));
        assert!(contents.contains("M1 read-only board"));
        assert!(contents.contains("need API key"));
        assert!(contents.contains("created"));
    }

    #[test]
    fn a_completion_report_is_shown_once_and_older_ones_in_the_history() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let report = |id: i64, note: &str| ItemEvent {
            id,
            item_id: 1,
            at: "2026-12-10T00:01:00Z".to_string(),
            kind: "completion_reported".to_string(),
            from_status: None,
            to_status: None,
            note: Some(note.to_string()),
        };
        let events = vec![
            report(1, "first attempt"),
            report(2, "added a retry\ntests pass"),
        ];
        view.events.insert(1, events.clone());
        let without = view.details_line_count();
        view.completions.insert(
            1,
            Completion::Reported {
                event_id: 2,
                at: "2026-12-10T00:01:00Z".to_string(),
                summary: "added a retry\ntests pass".to_string(),
            },
        );
        // The two lines moved from the history to their own section.
        assert_eq!(view.details_line_count(), without);

        let pane = render(&view, 40);
        assert!(pane.contains("report:      added a retry"), "{pane}");

        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events,
            scroll: 0,
        });
        let overlay = render(&view, 60);
        assert!(overlay.contains("Completion Report"));
        assert!(overlay.contains("first attempt"));
        assert_eq!(overlay.matches("  tests pass").count(), 1, "{overlay}");

        view.completions.insert(1, Completion::Missing);
        assert!(render(&view, 60).contains("the agent stopped without reporting completion"));
    }

    #[test]
    fn an_automatic_review_is_shown_while_it_needs_somebody() {
        let mut view = sample_view();
        let item = view.items[0].clone();
        view.selected_col = 1; // Ready column, where the sample item lives
        view.item_detail = Some(ItemDetailView {
            item: item.clone(),
            events: Vec::new(),
            scroll: 0,
        });
        let without = view.details_line_count();
        let mut review = auto_review(item.id, AutoReviewStep::Reviewing);
        let mut screen = |review: &AutoReview| -> (usize, String) {
            view.auto_reviews.insert(item.id, review.clone());
            let overlay = render(&view, 60);
            (view.details_line_count() - without, overlay)
        };
        let (lines, overlay) = screen(&review);
        assert_eq!(lines, 0, "the review round says it");
        assert!(!overlay.contains("Automatic Review"), "{overlay}");

        review.step = AutoReviewStep::Returning;
        let (lines, overlay) = screen(&review);
        assert_eq!(lines, 1);
        assert!(overlay.contains("Automatic Review"), "{overlay}");
        assert!(
            overlay.contains("  returning for Rework · the next sync does it"),
            "{overlay}"
        );
        review.opened_at = Some("2026-12-26T00:00:01Z".to_string());
        let (_, overlay) = screen(&review);
        assert!(
            overlay.contains("  returning for Rework · tab w9:t1"),
            "{overlay}"
        );

        review.step = AutoReviewStep::Stopped;
        review.stop_cause = Some(StopCause::ReworkLimit);
        review.note = Some("no tests".to_string());
        let (lines, overlay) = screen(&review);
        assert_eq!(lines, 1);
        assert!(
            overlay.contains("  needs you · no automatic Rework left; no tests"),
            "{overlay}"
        );
    }

    #[test]
    fn a_reviewers_verdicts_stand_next_to_the_criteria() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        view.items[0].acceptance = Some("Uploads:\n- are retried\n- are logged".to_string());
        let without = view.details_line_count();
        assert!(!render(&view, 60).contains("[ ] are retried"));

        view.reviews.insert(1, judged_review());
        // The heading takes the line of the text; three lines and a note follow.
        assert_eq!(view.details_line_count(), without + 4);
        let mut pane = String::new();
        for scroll in 0..=view.max_details_scroll() {
            view.details_scroll = scroll;
            pane.push_str(&render(&view, 60));
        }
        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events: Vec::new(),
            scroll: 0,
        });
        let overlay = render(&view, 60);
        assert!(pane.contains("acceptance:  1/2"), "{pane}");
        for text in [&pane, &overlay] {
            for part in ["Uploads:", "[x] are retried", "[!] are logged", "│ no size"] {
                assert!(text.contains(part), "{part}: {text}");
            }
        }
    }

    #[test]
    fn a_failed_check_is_shown_with_the_end_of_its_output() {
        let mut view = sample_view();
        let item = view.items[0].clone();
        view.selected_col = 1; // Ready column, where the sample item lives
        let without = view.details_line_count();
        let output: Vec<String> = (1..=15).map(|n| format!("output {n}.")).collect();
        let results = [DodCheckResult {
            text: "tests pass".to_string(),
            command: "cargo test".to_string(),
            passed: false,
            exit_code: Some(101),
            output: output.join("\n"),
            commit: Some("0123456789".to_string()),
        }];
        let entries = [DodItem {
            text: "tests pass".to_string(),
            check: Some("cargo test".to_string()),
        }];
        let checks = Some(("2026-12-10T00:01:00Z", &results[..]));
        view.dod.insert(
            item.id,
            DodStatus::build(&entries, Enforce::Warn, &[], checks),
        );
        view.checks.insert(
            item.id,
            CheckRound {
                id: 1,
                item_id: item.id,
                state: CheckState::Failed,
                requested_at: "2026-12-10T00:00:00Z".to_string(),
                opened_at: None,
                workspace_id: None,
                tab_id: None,
                commit: Some("0123456789".to_string()),
                note: None,
                finished_at: None,
            },
        );
        // The round, the heading, the entry, the command and ten lines.
        assert_eq!(view.details_line_count(), without + 14);

        let screen = |view: &BoardView| -> String {
            let mut terminal = Terminal::new(TestBackend::new(120, 60)).expect("terminal");
            terminal
                .draw(|frame| draw(frame, view))
                .expect("draw should succeed");
            let buffer = terminal.backend().buffer();
            buffer.content().iter().map(|cell| cell.symbol()).collect()
        };
        let mut pane = String::new();
        for scroll in 0..=view.max_details_scroll() {
            view.details_scroll = scroll;
            pane.push_str(&screen(&view));
        }
        assert!(pane.contains("checks:      checks failed · commit 0123456"));
        assert!(pane.contains("`cargo test` exit 101"));
        assert!(pane.contains("output 15."));
        assert!(!pane.contains("output 5."), "only the last lines");

        view.item_detail = Some(ItemDetailView {
            item,
            events: Vec::new(),
            scroll: 0,
        });
        let overlay = screen(&view);
        assert!(overlay.contains("Definition of Done"));
        assert!(overlay.contains("│ output 1."), "all there is");
    }

    #[test]
    fn both_detail_views_show_the_base_branch() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        view.items[0].base_branch = Some("develop".to_string());
        let screen = |view: &BoardView| -> String {
            let mut terminal = Terminal::new(TestBackend::new(120, 60)).expect("terminal");
            terminal
                .draw(|frame| draw(frame, view))
                .expect("draw should succeed");
            let buffer = terminal.backend().buffer();
            buffer.content().iter().map(|cell| cell.symbol()).collect()
        };

        // The panel under the board is short; scroll to the line.
        let shown = (0..10).any(|scroll| {
            view.details_scroll = scroll;
            screen(&view).contains("base branch: develop")
        });
        assert!(shown, "details panel");

        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events: Vec::new(),
            scroll: 0,
        });
        assert!(
            screen(&view).contains("base branch  develop"),
            "detail overlay"
        );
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

        // The sprint membership line pushes the note below the 7-row panel,
        // so scroll to the bottom before asserting it is rendered.
        view.scroll_details(10);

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
}
