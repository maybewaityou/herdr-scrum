//! Pickers, previews and confirmation dialogs.

use jiff::Timestamp;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, ListItem, Paragraph};
use std::cell::Cell;

use super::answers::Answers;
use super::i18n::{WORDING, fill, status_label, tr};
use super::theme::{accent, cyan, gray, green, muted_text, red, yellow};
use super::wrap::{blanks, clamped, hanging, wrapped};
use super::{
    centered_rect, centered_rect_fixed, clear_popup, draw_list, draw_popup_list, keep_in_range,
    max_scroll, padded, translate_in, translate_in_full,
};
use crate::domain::{
    Acceptance, AcceptancePart, CheckFailure, Completion, DodEntryStatus, DodStatus, GoalOutcome,
    Item, ScrumEvent, Status,
};
use crate::service::Round;
use crate::service::flow::duration;
use crate::tui::app::{
    BatchMovePicker, BoardView, CloseSprintPreview, DependencyPicker, Modal, MovePicker,
    PendingArchive, PendingUnplan, PromptPreview, RoundDialog, SprintEventPrompt, SprintHistory,
    SprintView,
};

/// How many of the `items` are in the flow already, and which. Long mark batches are
/// cut, as they would push the explanation out of a popup with a fixed height.
fn in_flight_line(items: &[(String, Status)]) -> Line<'static> {
    const SHOWN: usize = 3;
    let mut active = items
        .iter()
        .take(SHOWN)
        .map(|(key, status)| format!("{key} ({})", status_label(*status)))
        .collect::<Vec<_>>()
        .join(", ");
    let remaining = items.len().saturating_sub(SHOWN);
    if remaining > 0 {
        active.push_str(&fill(" +{} more", &[remaining.to_string()]));
    }
    Line::from(fill(
        "{} already in the flow: {}",
        &[items.len().to_string(), active],
    ))
}

pub(super) fn draw_unplan_modal(
    frame: &mut Frame,
    view: &BoardView,
    pending: &PendingUnplan,
    area: Rect,
) {
    let answers = Answers::of(view, Modal::PendingUnplan, area.width.min(76));
    let popup = centered_rect_fixed(76, 8 + answers.rows_inside(), area);
    clear_popup(frame, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("Confirm return to the backlog")));
    let lines = [
        Line::from(fill(
            "Take {} item(s) out of {}?",
            &[
                pending.change.items.len().to_string(),
                pending.sprint.name.clone(),
            ],
        )),
        in_flight_line(&pending.change.in_flight_leaving()),
        Line::from(tr(
            "They keep their status and agent, but no longer count for the sprint.",
        )),
    ];
    let text = Paragraph::new(wrapped(lines, usize::from(block.inner(popup).width)));
    frame.render_widget(text.block(block), popup);
    answers.draw(frame, view, popup, area);
}

pub(super) fn draw_archive_modal(
    frame: &mut Frame,
    view: &BoardView,
    pending: &PendingArchive,
    area: Rect,
) {
    let answers = Answers::of(view, Modal::PendingArchive, area.width.min(76));
    let popup = centered_rect_fixed(76, 9 + answers.rows_inside(), area);
    clear_popup(frame, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("Confirm archive")));
    let lines = [
        Line::from(tr("Confirm archiving the marked items?")),
        in_flight_line(&pending.active),
        Line::from(tr(
            "Archiving removes them from sprint stats (remaining, WIP, carryover).",
        )),
        Line::from(tr(
            "Cancel and set a final status (Done / Cancelled) instead.",
        )),
    ];
    let text = Paragraph::new(wrapped(lines, usize::from(block.inner(popup).width)));
    frame.render_widget(text.block(block), popup);
    answers.draw(frame, view, popup, area);
}

/// What the human sees before accepting an item.
pub(super) struct DoneEvidence<'a> {
    pub agent_approved: bool,
    pub completion: Option<&'a Completion>,
    pub acceptance: Acceptance,
    pub dod: Option<&'a DodStatus>,
    /// What there is to say about checks that are not over, see [`BoardView::open_checks`].
    pub open_checks: Option<&'static str>,
    /// Why the item cannot be accepted as it is, see [`BoardView::done_obstacle`].
    pub obstacle: Option<&'a str>,
    /// What the Main Machine is called here, if the board is not that of this computer.
    pub main_machine: Option<&'a str>,
}

pub(super) fn draw_done_modal(
    frame: &mut Frame,
    view: &BoardView,
    key: &str,
    evidence: &DoneEvidence<'_>,
    scroll: &Cell<u16>,
    area: Rect,
) -> bool {
    let DoneEvidence {
        agent_approved,
        completion,
        acceptance,
        dod,
        open_checks,
        obstacle,
        main_machine,
    } = evidence;
    let width = area.width.saturating_sub(4).min(72);
    let inner_width = usize::from(width.saturating_sub(2)).max(1);
    let mut lines = vec![Line::from(fill("Accept {} as Done?", &[key]))];
    // Why it cannot be accepted as it is stays at the top, where every window shows it.
    if let (None, Some(why)) = (open_checks, obstacle) {
        lines.push(Line::styled(*why, Style::default().fg(red())));
    }
    lines.push(Line::from(tr(if *agent_approved {
        "Agent review approved; verify the acceptance criteria."
    } else {
        match completion {
            Some(Completion::Reported { .. }) => {
                "Agent reported completion; verify the acceptance criteria."
            }
            Some(Completion::Missing) => {
                "The agent stopped without a report; verify the acceptance criteria."
            }
            None => "Verify the acceptance criteria.",
        }
    })));
    if let Some(machine) = main_machine {
        lines.push(Line::styled(
            fill("{} checks and merges it as its settings say.", &[*machine]),
            Style::default().fg(muted_text()),
        ));
    }
    if !acceptance.is_empty() {
        let mut heading = tr("Acceptance criteria").to_string();
        if acceptance.is_judged() {
            heading.push_str(&format!(" ({})", acceptance.summary()));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            heading,
            Style::default().add_modifier(Modifier::BOLD),
        )));
        lines.extend(acceptance_lines(acceptance, inner_width));
    }
    if let Some(dod) = dod.filter(|dod| !dod.is_empty()) {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("{} ({})", tr("Definition of Done"), dod.summary()),
            Style::default().add_modifier(Modifier::BOLD),
        )));
        for entry in &dod.entries {
            lines.extend(dod_entry_lines(view, entry, inner_width));
            if let Some(failure) = &entry.check_failure {
                lines.extend(check_failure_lines(view, failure, 0, inner_width, false));
            }
        }
        if dod.entries.iter().any(|entry| entry.check.is_some()) {
            let hint = match (open_checks, obstacle) {
                (Some(state), _) => Some((tr(state), yellow())),
                (None, Some(_)) => None,
                (None, None) => Some((
                    tr("accepting runs the checks not yet passed on this commit"),
                    muted_text(),
                )),
            };
            lines.extend(hint.map(|(hint, color)| Line::styled(hint, Style::default().fg(color))));
        }
    }
    let lines = wrapped(lines, inner_width);
    let answers = Answers::of(view, Modal::PendingDone, width);
    let height = u16::try_from(lines.len() + 2).unwrap_or(u16::MAX);
    let height = height.saturating_add(answers.rows_inside());
    let popup = centered_rect_fixed(width, height.min(area.height), area);
    clear_popup(frame, popup);
    let block = Block::default().borders(Borders::ALL);
    let inner = answers.above(block.inner(popup));
    let max_scroll = max_scroll(&lines, inner.height);
    let offset = keep_in_range(scroll, max_scroll);
    let block = block.title(format!(
        " {}{} ",
        tr("Confirm Done"),
        scroll_position(offset, max_scroll)
    ));
    frame.render_widget(block, popup);
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), inner);
    answers.draw(frame, view, popup, area);
    max_scroll > 0
}

/// What goes on for an item, who does it and for how long. The footer says what can be
/// done about it.
pub(super) fn draw_round_dialog(
    frame: &mut Frame,
    view: &BoardView,
    dialog: &RoundDialog,
    area: Rect,
) {
    let RoundDialog {
        item_key, round, ..
    } = dialog;
    let is_open = round.is_open();
    let is_queued = round.is_queued();
    let (title, agent, question) = match (round, is_open) {
        (Round::Review(_), true) => ("Review in progress", "Reviewer", "Cancel the review?"),
        (Round::Review(_), false) => ("Review is over", "Reviewer", ""),
        (Round::Merge(_), true) if is_queued => (
            "Waiting to be merged",
            "Finalizer",
            "Take it out of the queue?",
        ),
        (Round::Merge(_), true) => ("Merge in progress", "Finalizer", "Cancel the merge?"),
        (Round::Merge(_), false) => ("Merge is over", "Finalizer", ""),
        (Round::Start(_), true) if is_queued => (
            "Waiting to be started",
            "Agent",
            "Take it out of the queue?",
        ),
        (Round::Start(_), true) => ("Starting its agent", "Agent", "Cancel the start?"),
        (Round::Start(_), false) => ("Not in the start queue any more", "Agent", ""),
        (Round::Dispatch { .. }, true) => {
            ("Starting on another machine", "Agent", "Cancel the start?")
        }
        (Round::Dispatch { .. }, false) => ("The start is over", "Agent", ""),
    };
    let width = area.width.saturating_sub(4).min(72);
    let inner_width = usize::from(width.saturating_sub(2));

    let item = view.items.iter().find(|item| &item.key == item_key);
    let key = Span::raw(format!("{item_key} "));
    let item_title = item.map_or("", |item| item.title.as_str());
    let mut lines = hanging(
        key.clone(),
        blanks(&key),
        item_title,
        Style::default(),
        inner_width,
    );
    lines.push(Line::from(""));

    let since = || time_since(&round.requested_at());
    let standing = translate_in(view, &round.standing());
    let mut fields = match (is_open, is_queued) {
        (true, true) => vec![("Queue", standing), ("Waiting for", since())],
        (true, false) => vec![("Running for", since())],
        (false, _) => vec![("Outcome", standing)],
    };
    // A merge has nobody before its turn.
    if !round.agent().is_empty() {
        fields.insert(0, (agent, round.agent().to_string()));
    }
    if let Some(machine) = round.machine() {
        fields.insert(0, ("Machine", view.display_name(machine).to_string()));
    }
    let chosen = match round {
        Round::Start(queued) => queued.chosen(),
        _ => None,
    };
    if let Some(chosen) = &chosen {
        fields.insert(0, ("Machine", translate_in(view, chosen)));
    }
    let widths = fields.iter().map(|(label, _)| Span::raw(tr(label)).width());
    let label_width = widths.max().unwrap_or_default();
    for (label, value) in &fields {
        let label = Span::styled(
            format!("{}  ", padded(tr(label), label_width)),
            Style::default().fg(gray()),
        );
        let blank = blanks(&label);
        let style = Style::default();
        lines.extend(hanging(label, blank, value, style, inner_width));
    }
    lines.push(Line::from(""));

    if is_open {
        let is_start = matches!(round, Round::Start(_) | Round::Dispatch { .. });
        if is_queued {
            lines.push(Line::from(match round.machine() {
                Some(machine) => fill(
                    "Its agent starts by itself once every dependency is Done, and {} is online and has room.",
                    &[view.display_name(machine)],
                ),
                None if chosen.is_some() => {
                    tr("Its agent starts by itself once every dependency is Done and a machine that gets new items is online and has room. The queue chooses that machine.")
                        .to_string()
                }
                None if is_start => {
                    tr("Its agent starts by itself once every dependency is Done and In Progress has room.")
                        .to_string()
                }
                None => {
                    tr("The board merges one item at a time. This one follows by itself when it is its turn.")
                        .to_string()
                }
            }));
        }
        lines.push(Line::from(match round.machine() {
            Some(machine) => fill(
                "If you cancel it, the item stays Ready and assigned to {}. You can start or queue it again.",
                &[view.display_name(machine)],
            ),
            None if is_start => {
                tr("If you cancel it, the item stays Ready. You can start or queue it again.")
                    .to_string()
            }
            None => {
                tr("If you cancel it, the item stays in Review. You can then have it reviewed, accept it or return it.")
                    .to_string()
            }
        }));
        let automatic = item.and_then(|item| view.auto_reviews.get(&item.id));
        if let Round::Review(review) = round
            && automatic.is_some_and(|it| it.review_id == Some(review.id))
        {
            lines.push(Line::from(tr(
                "Automatic Review leaves the item to you then.",
            )));
        }
    } else {
        lines.push(Line::from(tr("There is nothing to cancel any more.")));
    }
    if dialog.confirms {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            tr(question),
            Style::default().fg(yellow()).add_modifier(Modifier::BOLD),
        )));
    }

    let lines = wrapped(lines, inner_width);
    let answers = Answers::of(view, Modal::Round, width);
    let height = u16::try_from(lines.len() + 2).unwrap_or(u16::MAX);
    let height = height.saturating_add(answers.rows_inside());
    let popup = centered_rect_fixed(width, height.min(area.height), area);
    clear_popup(frame, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr(title)));
    frame.render_widget(Paragraph::new(lines).block(block), popup);
    answers.draw(frame, view, popup, area);
}

/// How long ago a stored time was.
fn time_since(at: &str) -> String {
    let Ok(at) = at.parse::<Timestamp>() else {
        return "-".to_string();
    };
    match Timestamp::now().duration_since(at).as_mins() {
        ..1 => tr("less than a minute").to_string(),
        minutes => duration(minutes, WORDING),
    }
}

/// How far down an overlay is scrolled, for its title. Empty if everything fits.
pub(super) fn scroll_position(offset: u16, max_scroll: u16) -> String {
    if max_scroll == 0 {
        return String::new();
    }
    format!(" · {offset}/{max_scroll}")
}

/// The acceptance criteria, each with its mark and what the Reviewer noted, in
/// lines of at most `width` columns.
pub(super) fn acceptance_lines(acceptance: &Acceptance, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for part in &acceptance.parts {
        let criterion = match part {
            AcceptancePart::Context(text) => {
                let blank = Span::raw("  ");
                let style = Style::default();
                lines.extend(hanging(blank.clone(), blank, text, style, width));
                continue;
            }
            AcceptancePart::Criterion(criterion) => criterion,
        };
        let indent = " ".repeat(criterion.indent + 2);
        let blank = Span::raw(format!("{indent}    "));
        let mark = Span::styled(
            format!("{indent}{} ", criterion.mark()),
            Style::default().fg(verdict_color(criterion.met)),
        );
        let style = Style::default();
        lines.extend(hanging(mark, blank, &criterion.text, style, width));
        if let Some(note) = &criterion.note {
            let style = Style::default().fg(gray());
            let bar = Span::styled(format!("{indent}    │ "), style);
            lines.extend(hanging(bar.clone(), bar, note, style, width));
        }
    }
    lines
}

fn verdict_color(met: Option<bool>) -> Color {
    match met {
        Some(true) => green(),
        Some(false) => red(),
        None => muted_text(),
    }
}

/// One DoD entry: mark, text and where the verdict came from.
pub(super) fn dod_entry_lines(
    view: &BoardView,
    entry: &DodEntryStatus,
    width: usize,
) -> Vec<Line<'static>> {
    let blank = Span::raw("      ");
    let mark = Span::styled(
        format!("  {} ", entry.mark()),
        Style::default().fg(verdict_color(entry.met())),
    );
    let mut lines = hanging(mark, blank.clone(), &entry.text, Style::default(), width);
    let mut sources = Vec::new();
    if let Some(met) = entry.review {
        sources.push(tr(if met { "review ✓" } else { "review ✗" }).to_string());
    }
    if let Some(passed) = entry.check_passed {
        sources.push(match entry.check_machine.as_deref() {
            Some(machine) if passed => fill("check on {} ✓", &[view.display_name(machine)]),
            Some(machine) => fill("check on {} ✗", &[view.display_name(machine)]),
            None => tr(if passed { "check ✓" } else { "check ✗" }).to_string(),
        });
    }
    if sources.is_empty() {
        return lines;
    }
    let sources = Span::styled(
        format!("({})", sources.join(", ")),
        Style::default().fg(muted_text()),
    );
    match lines.last_mut() {
        Some(last) if last.width() + 2 + sources.width() <= width => {
            last.extend([Span::raw("  "), sources]);
        }
        _ => lines.push(Line::from(vec![blank, sources])),
    }
    lines
}

/// Why a check failed: the command and the end of its output. With `with_name`, the real name of
/// the Machine stands next to its alias, as the details show it.
pub(super) fn check_failure_lines(
    view: &BoardView,
    failure: &CheckFailure,
    count: usize,
    width: usize,
    with_name: bool,
) -> Vec<Line<'static>> {
    let blank = Span::raw("      ");
    let red = Style::default().fg(red());
    let message = failure.summary();
    let summary = match with_name {
        true => translate_in_full(view, &message),
        false => translate_in(view, &message),
    };
    let mut lines = hanging(blank.clone(), blank, &summary, red, width);
    let gray = Style::default().fg(gray());
    let bar = Span::styled("      │ ", gray);
    for line in failure.last_lines(count) {
        lines.extend(hanging(bar.clone(), bar.clone(), line, gray, width));
    }
    lines
}

pub(super) fn draw_close_sprint_modal(
    frame: &mut Frame,
    view: &BoardView,
    preview: &CloseSprintPreview,
    area: Rect,
) {
    const WIDTH: u16 = 66;

    let text_width = usize::from(WIDTH.min(area.width).saturating_sub(2));
    let mut lines = vec![
        Line::from(fill("Close {}?", std::slice::from_ref(&preview.name))),
        Line::from(fill(
            "{} done item(s) · {} points counted as velocity",
            &[
                preview.done_count.to_string(),
                preview.done_points.to_string(),
            ],
        )),
        Line::from(fill(
            "{} unfinished item(s) return to the backlog",
            &[preview.carryover_count.to_string()],
        )),
    ];
    if preview.elsewhere_count > 0 {
        lines.push(Line::from(fill(
            "{} of them are taken back from other machines, whose agents stop",
            &[preview.elsewhere_count.to_string()],
        )));
    }
    lines.push(Line::from(fill(
        "{} archived item(s) stay archived ({} points)",
        &[
            preview.archived_count.to_string(),
            preview.archived_points.to_string(),
        ],
    )));
    if let Some(goal) = &preview.goal {
        lines.push(Line::from(""));
        let label = Span::raw(format!("{}: ", tr("Sprint Goal")));
        let blank = blanks(&label);
        lines.extend(hanging(label, blank, goal, Style::default(), text_width));
        if preview.goal_progress.total > 0 {
            lines.push(Line::from(fill(
                "goal items: {}/{} done",
                &[
                    preview.goal_progress.done.to_string(),
                    preview.goal_progress.total.to_string(),
                ],
            )));
        }
    }
    let outcome = match preview.goal_met {
        Some(GoalOutcome::Yes) => tr("met"),
        Some(GoalOutcome::Partial) => tr("partially met"),
        Some(GoalOutcome::No) => tr("not met"),
        None => tr("not recorded"),
    };
    lines.push(Line::from(vec![
        Span::raw(format!("{}: ", tr("Goal outcome"))),
        Span::styled(
            outcome.to_string(),
            Style::default().fg(accent()).add_modifier(Modifier::BOLD),
        ),
    ]));

    let lines = wrapped(lines, text_width);
    let answers = Answers::of(view, Modal::PendingCloseSprint, WIDTH.min(area.width));
    let height = u16::try_from(lines.len() + 2).unwrap_or(u16::MAX);
    let height = height.saturating_add(answers.rows_inside());
    let popup = centered_rect_fixed(WIDTH, height.min(area.height), area);
    clear_popup(frame, popup);
    let text = Paragraph::new(lines).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(" {} ", tr("Close sprint"))),
    );
    frame.render_widget(text, popup);
    answers.draw(frame, view, popup, area);
}

/// Asks about the Sprint Review and then about the Retrospective of a sprint
/// that has closed.
pub(super) fn draw_event_prompt(
    frame: &mut Frame,
    view: &BoardView,
    prompt: &SprintEventPrompt,
    area: Rect,
) {
    let name = std::slice::from_ref(&prompt.sprint.name);
    let mut lines = Vec::new();
    if let Some(path) = &prompt.wrote {
        lines.push(Line::from(fill("wrote {}", std::slice::from_ref(path))));
        lines.push(Line::from(""));
    }
    let title = match prompt.event {
        ScrumEvent::SprintReview => {
            lines.push(Line::from(fill(
                "{} is closed. Hold its Sprint Review now?",
                name,
            )));
            lines.push(Line::from(tr(
                "It covers the Increment, and feedback goes into the Product Backlog.",
            )));
            "Sprint Review"
        }
        ScrumEvent::Retrospective => {
            lines.push(Line::from(fill(
                "Go on with the Retrospective of {}?",
                name,
            )));
            lines.push(Line::from(tr(
                "It covers what was returned or blocked, and the time in each stage.",
            )));
            "Retrospective"
        }
    };
    lines.push(Line::from(Span::styled(
        tr("I and T open them at any time."),
        Style::default().fg(muted_text()),
    )));

    let width = area.width.saturating_sub(4).min(76);
    let lines = wrapped(lines, usize::from(width.saturating_sub(2)));
    let answers = Answers::of(view, Modal::EventPrompt, width);
    let height = u16::try_from(lines.len() + 2).unwrap_or(u16::MAX);
    let height = height.saturating_add(answers.rows_inside());
    let popup = centered_rect_fixed(width, height.min(area.height), area);
    clear_popup(frame, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr(title)));
    frame.render_widget(Paragraph::new(lines).block(block), popup);
    answers.draw(frame, view, popup, area);
}

pub(super) fn draw_sprint_history(
    frame: &mut Frame,
    view: &BoardView,
    history: &SprintHistory,
    area: Rect,
) {
    let views = view.sprint_views();
    let count = views.len();
    let max_height = area.height.saturating_sub(2).max(5);
    let height = u16::try_from(count + 3).unwrap_or(u16::MAX).min(max_height);
    let popup = centered_rect_fixed(90, height, area);
    clear_popup(frame, popup);

    let label = |entry: SprintView| match entry {
        SprintView::CurrentWork => tr("Current work").to_string(),
        SprintView::All => tr("All items").to_string(),
        SprintView::Sprint(id) => match view.sprints.iter().find(|sprint| sprint.id == id) {
            Some(sprint) => format!(
                "{}  {}  {} → {}  {} {}",
                padded(&sprint.name, 20),
                padded(tr(sprint.state.as_str()), 7),
                sprint.starts_on,
                sprint.ends_on,
                tr("velocity"),
                sprint
                    .velocity_points
                    .map(|points| fill("{} pts", &[points.to_string()]))
                    .unwrap_or_else(|| "-".to_string()),
            ),
            None => format!("#{id}"),
        },
    };
    let items = views.iter().map(|entry| {
        let selected = *entry == history.selected;
        let marker = if selected { "▸ " } else { "  " };
        let current = if *entry == view.sprint_view {
            "  •"
        } else {
            ""
        };
        ListItem::new(Line::from(Span::styled(
            format!("{marker}{}{current}", label(*entry)),
            selected_text(selected),
        )))
    });

    let selected = views
        .iter()
        .position(|entry| *entry == history.selected)
        .unwrap_or(0);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(
            " {} · {}/{} ",
            tr("Sprint history"),
            selected + 1,
            count
        ));
    let (modal, items) = (Modal::SprintHistory, items.collect());
    draw_popup_list(frame, view, modal, block, items, Some(selected), popup);
}

/// Text without a colour of its own in an entry of a list.
pub(super) fn selected_text(is_selected: bool) -> Style {
    if is_selected {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    }
}

pub(super) fn draw_move_picker(
    frame: &mut Frame,
    view: &BoardView,
    picker: &MovePicker,
    area: Rect,
) {
    let title = fill(
        " Move {} · from {} ",
        &[picker.item_key.as_str(), tr(picker.from.label())],
    );
    let list = (Modal::MovePicker, &picker.options[..], picker.selected);
    draw_statuses(frame, view, list, title, 36, area);
}

pub(super) fn draw_batch_move_picker(
    frame: &mut Frame,
    view: &BoardView,
    picker: &BatchMovePicker,
    area: Rect,
) {
    let count = picker.item_keys.len().to_string();
    let title = format!(" {} ", fill("Move {} marked item(s)", &[count]));
    let list = (Modal::BatchMove, &picker.options[..], picker.selected);
    draw_statuses(frame, view, list, title, 46, area);
}

/// The statuses that items can move to, in a popup of `width` columns. The list is that of
/// which overlay, what is in it and which one is selected.
fn draw_statuses(
    frame: &mut Frame,
    view: &BoardView,
    (modal, options, selected): (Modal, &[Status], usize),
    title: String,
    width: u16,
    area: Rect,
) {
    let popup = centered_rect_fixed(width, options.len() as u16 + 2, area);
    clear_popup(frame, popup);

    let items = options.iter().enumerate().map(|(index, status)| {
        let is_selected = index == selected;
        let marker = if is_selected { "▸ " } else { "  " };
        let text = format!("{marker}{}", tr(status.label()));
        ListItem::new(Line::from(Span::styled(text, selected_text(is_selected))))
    });
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(title);
    let items = items.collect();
    draw_popup_list(frame, view, modal, block, items, Some(selected), popup);
}

pub(super) fn draw_dependencies(
    frame: &mut Frame,
    view: &BoardView,
    picker: &DependencyPicker,
    area: Rect,
) {
    const WIDTH: u16 = 90;
    const MIN_HEIGHT: u16 = 6;

    let width = usize::from(WIDTH.min(area.width).saturating_sub(2));
    let message = picker.message.as_ref().map(|(text, is_refusal)| {
        let color = if *is_refusal { red() } else { green() };
        Line::styled(text.to_string(), Style::default().fg(color))
    });
    let mut message = wrapped(message, width);
    if message.is_empty() {
        // Its row stays free, so that the first message does not move the list.
        message.push(Line::default());
    }
    // All items count, so that the popup keeps its size while the filter is typed.
    let height = u16::try_from(picker.items.len() + message.len() + 3).unwrap_or(u16::MAX);
    let height = height.min(area.height.saturating_sub(2)).max(MIN_HEIGHT);
    let popup = centered_rect_fixed(WIDTH, height, area);
    clear_popup(frame, popup);

    let blockers = view.dependencies.get(&picker.item_id).map_or(0, Vec::len);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(
            " {} · {blockers} ",
            fill("Dependencies of {}", &[&picker.item_key])
        ));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let message_rows = u16::try_from(message.len()).unwrap_or(u16::MAX);
    let [filter, list, below] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(message_rows),
    ])
    .areas(inner);

    let text = fill("filter: {}_", &[&picker.filter]);
    frame.render_widget(Paragraph::new(text), filter);
    frame.render_widget(Paragraph::new(message), below);

    let shown = picker.shown();
    if shown.is_empty() {
        let text = Line::styled(
            format!("  {}", tr("no item matches the filter")),
            Style::default().fg(muted_text()),
        );
        frame.render_widget(Paragraph::new(text), list);
        return;
    }
    let state_of = |item: &Item| match item.archived_at {
        Some(_) => tr("Archived"),
        None => status_label(item.column()),
    };
    let widest = |text: &dyn Fn(&Item) -> usize| picker.items.iter().map(text).max().unwrap_or(0);
    let key_width = widest(&|item| Span::raw(&item.key).width());
    let state_width = widest(&|item| Span::raw(state_of(item)).width());
    let rows = shown.iter().enumerate().map(|(row, item)| {
        let is_chosen = view.depends_on(picker.item_id, item.id);
        let is_selected = row == picker.selected;
        let cursor = if is_selected { "▸" } else { " " };
        let style = if is_chosen {
            Style::default().fg(cyan()).add_modifier(Modifier::BOLD)
        } else {
            selected_text(is_selected)
        };
        let mark = if is_chosen { "x" } else { " " };
        let before = format!(
            "{cursor} [{mark}] {}  {}  ",
            padded(&item.key, key_width),
            padded(state_of(item), state_width)
        );
        ListItem::new(clamped(
            Span::styled(before, style),
            &item.title,
            style,
            width,
            1,
        ))
    });
    let (rows, selected) = (rows.collect(), Some(picker.selected));
    let top = draw_list(frame, view, rows, selected, picker.top.get(), list);
    picker.top.set(top);
}

pub(super) fn draw_unlink_modal(frame: &mut Frame, view: &BoardView, key: &str, area: Rect) {
    let answers = Answers::of(view, Modal::PendingUnlink, area.width.min(52));
    let popup = centered_rect_fixed(52, 4 + answers.rows_inside(), area);
    clear_popup(frame, popup);

    let text = Paragraph::new(vec![
        Line::from(fill("Unlink {}?", &[key.to_string()])),
        Line::from(tr("This clears workspace, pane and agent.")),
    ])
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(" {} ", tr("Unlink"))),
    );
    frame.render_widget(text, popup);
    answers.draw(frame, view, popup, area);
}

pub(super) fn draw_prompt_preview(frame: &mut Frame, preview: &PromptPreview, area: Rect) -> bool {
    let popup = centered_rect(80, 82, area);
    clear_popup(frame, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("Dry run prompt")));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let lines = preview.text.lines().map(Line::raw);
    let lines = wrapped(lines, usize::from(inner.width));
    let max_scroll = max_scroll(&lines, inner.height);
    let offset = keep_in_range(&preview.scroll, max_scroll);
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), inner);
    max_scroll > 0
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Cell;
    use ratatui::text::Line;

    use super::dod_entry_lines;
    use crate::domain::{
        Completion, DodEntryStatus, DodItem, DodStatus, Enforce, EntryVerdict, Item, Sprint,
        SprintState, Status,
    };
    use crate::service::ScopeChange;
    use crate::tui::app::{
        BatchMovePicker, BoardView, CloseSprintPreview, DependencyPicker, MovePicker,
        PendingArchive, PendingUnplan, PromptPreview, SprintHistory, SprintView,
    };
    use crate::tui::ui::test_support::*;
    use crate::tui::ui::{StatusText, draw};

    #[test]
    fn a_machine_in_a_dialog_shows_its_alias() {
        let mut view = sample_view();
        view.machine_aliases
            .insert("mini".to_string(), "M6 主机".to_string());
        let entry = DodEntryStatus {
            text: "tests pass".to_string(),
            check: Some("cargo test".to_string()),
            review: None,
            review_note: None,
            check_passed: Some(true),
            check_machine: Some("mini".to_string()),
            check_failure: None,
        };
        let lines = dod_entry_lines(&view, &entry, 80);
        let text: String = lines.iter().map(Line::to_string).collect();
        assert!(text.contains("check on M6 主机 ✓"), "{text}");

        view.round_dialog = Some(crate::tui::app::RoundDialog {
            item_key: "S-1".to_string(),
            round: crate::service::Round::Dispatch {
                dispatch: dispatch_to("mini"),
                is_open: true,
            },
            confirms: false,
        });
        let cells = screen_cells(120, 30, |frame| draw(frame, &view));
        let shown: String = cells.concat().concat();
        assert!(shown.contains("M6 主机"), "{shown}");
        assert!(!shown.contains("mini"), "{shown}");
    }

    #[test]
    fn the_done_dialog_shows_a_failed_check_with_the_alias_of_the_machine() {
        let mut view = sample_view();
        view.pending_done = Some("S-1".to_string());
        view.machine_aliases
            .insert("mini".to_string(), "M6 主机".to_string());
        let results = [crate::domain::DodCheckResult {
            text: "tests pass".to_string(),
            command: "cargo test".to_string(),
            passed: false,
            exit_code: None,
            output: "boom".to_string(),
            commit: None,
            machine: Some("mini".to_string()),
        }];
        let entries = [DodItem {
            text: "tests pass".to_string(),
            check: Some("cargo test".to_string()),
        }];
        let checks = Some(("2026-12-10T00:01:00Z", &results[..]));
        view.dod
            .insert(1, DodStatus::build(&entries, Enforce::Warn, &[], checks));
        let cells = screen_cells(120, 40, |frame| draw(frame, &view));
        let shown = cells.concat().concat();
        assert!(shown.contains("`cargo test` failed on M6 主机"), "{shown}");
        assert!(shown.contains("check on M6 主机 ✗"), "{shown}");
        assert!(!shown.contains("mini"), "{shown}");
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
    fn renders_batch_move_picker_and_marks() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.marked.insert(view.items[0].key.clone());
        view.batch_move = Some(BatchMovePicker {
            item_keys: vec!["S-7".to_string()],
            options: vec![Status::InProgress, Status::Cancelled],
            selected: 0,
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
        assert!(
            contents.contains("Move 1 marked item(s)"),
            "contents: {contents}"
        );
        assert!(contents.contains('✓'), "contents: {contents}");
    }

    #[test]
    fn the_dependencies_show_key_title_and_state() {
        let mut view = sample_view();
        let other = |id: i64, title: &str, status| Item {
            id,
            key: format!("S-{id}"),
            title: title.to_string(),
            status,
            ..view.items[0].clone()
        };
        let items = vec![
            other(12, "重试上传", Status::InProgress),
            other(3, "log uploads", Status::Backlog),
        ];
        let mut picker = DependencyPicker::new(&view.items[0], items);
        picker.message = Some((StatusText::verbatim("what it came to"), false));
        view.dependencies.insert(1, vec![12]);
        view.dependency_picker = Some(picker);
        let screen = |view: &BoardView| -> String {
            let cells = screen_cells(100, 24, |frame| draw(frame, view));
            let rows = cells.iter().map(|row| row.concat() + "\n");
            rows.collect()
        };
        let shown = screen(&view);
        for part in [
            "╭ Dependencies of S-1 · 1 ─",
            "│filter: _ ",
            "│▸ [x] S-12  In Progress  重试上传 ",
            "│  [ ] S-3   Backlog      log uploads ",
            "│what it came to ",
        ] {
            assert!(shown.contains(part), "{part}:\n{shown}");
        }

        view.dependency_picker.as_mut().unwrap().filter = "none".to_string();
        let empty = screen(&view);
        assert!(empty.contains("│  no item matches the filter "), "{empty}");
        assert_eq!(shown.find('╭'), empty.find('╭'), "it keeps its size");
    }

    #[test]
    fn the_dependencies_scroll_with_the_selected_row() {
        let mut view = sample_view();
        let items = (2..=60).map(|id| Item {
            id,
            key: format!("S-{id}"),
            ..view.items[0].clone()
        });
        let picker = DependencyPicker::new(&view.items[0], items.collect());
        view.dependency_picker = Some(picker);
        let rows = |view: &mut BoardView, selected: usize| -> Vec<String> {
            view.dependency_picker.as_mut().unwrap().selected = selected;
            let cells = screen_cells(100, 24, |frame| draw(frame, view));
            let rows = cells.iter().map(|row| row.concat());
            rows.filter(|row| row.contains(" [ ] S-")).collect()
        };
        assert!(rows(&mut view, 0)[0].contains("▸ [ ] S-2 "));
        let end = rows(&mut view, 58);
        assert!(end.last().unwrap().contains("▸ [ ] S-60"), "{end:#?}");
        // One row up moves the cursor and not the list.
        let back = rows(&mut view, 57);
        assert!(back[back.len() - 2].contains("▸ [ ] S-59"), "{back:#?}");
        assert!(rows(&mut view, 0)[0].contains("▸ [ ] S-2 "));
    }

    #[test]
    fn leaving_the_sprint_is_confirmed_with_what_it_changes() {
        let mut view = sample_view();
        let sprint = burndown_sprint();
        let items: Vec<Item> = (1..=5)
            .map(|id| Item {
                key: format!("S-{id}"),
                sprint_id: Some(sprint.id),
                ..view.items[0].clone()
            })
            .collect();
        let change = ScopeChange::of(&items, &sprint);
        let name = sprint.name.clone();
        view.pending_unplan = Some(PendingUnplan { sprint, change });
        let cells = screen_cells(100, 24, |frame| draw(frame, &view));
        let rows: Vec<String> = cells.iter().map(|row| row.concat()).collect();
        let screen = rows.join("\n");
        for part in [
            "Confirm return to the backlog",
            &format!("Take 5 item(s) out of {name}?"),
            "5 already in the flow: S-1 (Ready), S-2 (Ready), S-3 (Ready) +2 more",
            "They keep their status and agent",
        ] {
            assert!(screen.contains(part), "{part}:\n{screen}");
        }
    }

    #[test]
    fn closing_a_sprint_shows_the_outcome_below_a_long_goal() {
        let mut view = sample_view();
        view.pending_close_sprint = Some(CloseSprintPreview {
            name: "s1".to_string(),
            done_points: 5,
            done_count: 2,
            carryover_count: 1,
            elsewhere_count: 1,
            archived_count: 0,
            archived_points: 0,
            goal: Some("everybody can plan a sprint without help; ".repeat(5)),
            goal_met: None,
            goal_progress: Default::default(),
        });
        let cells = screen_cells(80, 24, |frame| draw(frame, &view));
        let rows: Vec<String> = cells.iter().map(|row| row.concat()).collect();
        let screen = rows.join("\n");
        assert_eq!(screen.matches("everybody").count(), 5, "{screen}");
        assert!(screen.contains("Goal outcome: not recorded"), "{screen}");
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
        view.prompt_preview = Some(PromptPreview {
            text: "You are working on Scrum item S-1".to_string(),
            scroll: u16::MAX.into(),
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

        for (completion, hint) in [
            (None, "│Verify the acceptance criteria."),
            (
                Some(Completion::Missing),
                "│The agent stopped without a report; verify the acceptance criteria.",
            ),
        ] {
            view.completions.clear();
            view.completions
                .extend(completion.map(|completion| (1, completion)));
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
            assert!(contents.contains(hint), "{contents}");
        }
    }

    #[test]
    fn the_done_dialog_shows_the_verdict_on_every_criterion() {
        let mut view = sample_view();
        view.pending_done = Some("S-1".to_string());
        view.items[0].acceptance = Some("- are retried\n- are logged".to_string());
        let screen = |view: &BoardView, height: u16| -> Vec<String> {
            let mut terminal = Terminal::new(TestBackend::new(80, height)).expect("terminal");
            terminal.draw(|frame| draw(frame, view)).expect("draw");
            let cells = terminal.backend().buffer().content();
            let row = |row: &[Cell]| row.iter().map(Cell::symbol).collect();
            cells.chunks(80).map(row).collect()
        };

        let unjudged = screen(&view, 24).join("\n");
        assert!(unjudged.contains("│Acceptance criteria  "), "{unjudged}");
        assert!(unjudged.contains("│  [ ] are logged"), "{unjudged}");

        view.reviews.insert(1, judged_review());
        let judged = screen(&view, 24).join("\n");
        for part in [
            "│Acceptance criteria (1/2)",
            "│  [x] are retried",
            "│  [!] are logged",
            "│      │ no size",
            "y Accept  • n/q/Esc No  ",
        ] {
            assert!(judged.contains(part), "{part}: {judged}");
        }

        // With more than fits, the rest can be scrolled to.
        let long = "every word of this criterion counts and ".repeat(4);
        let criteria: Vec<_> = (1..=9).map(|n| format!("- {n} {long}")).collect();
        view.items[0].acceptance = Some(criteria.join("\n"));
        let top = screen(&view, 24).join("\n");
        assert!(top.contains("[ ] 1 every"), "{top}");
        assert!(!top.contains("[ ] 9 every"), "{top}");
        assert!(
            top.contains("y Accept  • ↑/↓ Scroll  • n/q/Esc No"),
            "{top}"
        );
        assert!(top.contains(" Confirm Done · 0/"), "{top}");
        view.done_scroll.set(u16::MAX);
        let bottom = screen(&view, 24).join("\n");
        assert!(bottom.contains("[ ] 9 every"), "{bottom}");
        // Scrolling back starts where the text ends.
        let end = view.done_scroll.get();
        assert!(bottom.contains(&format!(" · {end}/{end} ")), "{bottom}");
        view.done_scroll.set(end - 1);
        assert_ne!(screen(&view, 24).join("\n"), bottom);
    }

    #[test]
    fn long_entries_are_aligned_in_the_done_dialog() {
        for text in LONG_ENTRIES {
            let mut view = sample_view();
            view.pending_done = Some("S-1".to_string());
            view.items[0].acceptance = Some(format!("- {text}"));
            let entries = [DodItem {
                text: text.to_string(),
                check: Some("true".to_string()),
            }];
            let met = [EntryVerdict {
                text: text.to_string(),
                met: true,
                note: None,
                checked_commit: None,
            }];
            let dod = DodStatus::build(&entries, Enforce::Warn, &met, None);
            view.dod.insert(1, dod);
            let mut review = judged_review();
            review.criteria.remove(0);
            review.criteria[0].text = text.to_string();
            review.criteria[0].note = Some(text.to_string());
            for width in [80, 104] {
                let cells = |view: &BoardView| screen_cells(width, 40, |frame| draw(frame, view));
                view.reviews.clear();
                assert_wrapped(&entry_rows(&cells(&view), "[ ] ").0, text);

                view.reviews.insert(1, review.clone());
                let (rows, note) = entry_rows(&cells(&view), "[!] ");
                assert_wrapped(&rows, text);
                assert_wrapped(&note, text);

                let (rows, _) = entry_rows(&cells(&view), "[x] ");
                assert_wrapped(&rows, &format!("{text} (review ✓)"));
            }
        }
    }

    #[test]
    fn renders_close_sprint_modal_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.pending_close_sprint = Some(CloseSprintPreview {
            name: "sprint-1".to_string(),
            done_points: 5,
            done_count: 2,
            carryover_count: 1,
            elsewhere_count: 1,
            archived_count: 1,
            archived_points: 3,
            goal: None,
            goal_met: None,
            goal_progress: Default::default(),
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
        assert!(contents.contains("Close sprint"));
        assert!(contents.contains("1 of them are taken back from other machines"));
    }

    #[test]
    fn renders_archive_confirmation_modal() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.pending_archive = Some(PendingArchive {
            keys: vec!["S-1".to_string()],
            active: vec![("S-1".to_string(), Status::Review)],
            restoring: Vec::new(),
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
        assert!(contents.contains("Confirm archive"));
        assert!(contents.contains("Confirm archiving the marked items?"));
        assert!(contents.contains("S-1 (Review)"));
    }

    #[test]
    fn archive_confirmation_truncates_long_batches() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.pending_archive = Some(PendingArchive {
            keys: (1..=5).map(|n| format!("S-{n}")).collect(),
            active: (1..=5)
                .map(|n| (format!("S-{n}"), Status::Review))
                .collect(),
            restoring: Vec::new(),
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
        assert!(contents.contains("S-3 (Review)"));
        assert!(contents.contains("+2 more"));
        assert!(contents.contains("y Archive"));
    }

    #[test]
    fn renders_sprint_history_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.sprints = vec![Sprint {
            id: 1,
            board_id: 1,
            name: "sprint-1".to_string(),
            goal: None,
            starts_on: "2026-12-01".to_string(),
            ends_on: "2026-12-14".to_string(),
            state: SprintState::Closed,
            velocity_points: Some(5),
            created_at: "2026-12-01T00:00:00Z".to_string(),
            closed_at: Some("2026-12-14T00:00:00Z".to_string()),
            requirements_path: None,
            capacity_points: None,
            committed_points: None,
            goal_met: None,
            goal_note: None,
            goal_progress: None,
            cancel_reason: None,
            scope_added_points: None,
            scope_removed_points: None,
            review_held_at: None,
            retro_held_at: None,
        }];
        view.sprint_history = Some(SprintHistory {
            selected: SprintView::Sprint(1),
        });
        view.sprint_view = SprintView::Sprint(1);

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
        assert!(contents.contains("Sprint history"));
        for entry in ["  Current work", "  All items", "▸ sprint-1"] {
            assert!(contents.contains(entry), "{entry}: {contents}");
        }
    }

    #[test]
    fn sprint_history_scrolls_to_the_selected_row() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.sprints = (0..60)
            .map(|index| Sprint {
                id: index + 1,
                board_id: 1,
                name: format!("sprint-{index:02}"),
                goal: None,
                starts_on: "2026-12-01".to_string(),
                ends_on: "2026-12-14".to_string(),
                state: SprintState::Closed,
                velocity_points: Some(5),
                created_at: "2026-12-01T00:00:00Z".to_string(),
                closed_at: Some("2026-12-14T00:00:00Z".to_string()),
                requirements_path: None,
                capacity_points: None,
                committed_points: None,
                goal_met: None,
                goal_note: None,
                goal_progress: None,
                cancel_reason: None,
                scope_added_points: None,
                scope_removed_points: None,
                review_held_at: None,
                retro_held_at: None,
            })
            .collect();
        view.sprint_history = Some(SprintHistory {
            selected: SprintView::Sprint(60),
        });
        view.sprint_view = SprintView::Sprint(60);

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
        assert!(contents.contains("sprint-59"));
        assert!(!contents.contains("sprint-00"));
    }
}
