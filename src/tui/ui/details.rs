//! The details pane under the board and the item detail overlay.

use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use super::board::{check_color, item_key_for_id};
use super::dialogs::{acceptance_lines, check_failure_lines, dod_entry_lines, scroll_position};
use super::follow_ups::{item_follow_ups, item_origin};
use super::i18n::{
    agent_status_label, cycle_label, edited_field_label, event_label, fill, history_status,
    lasted_label, rework_header, tr, translate, waiting_keys_in_text, waiting_message,
    with_waiting_keys,
};
use super::joined::clock;
use super::machines::{machine_color, machine_detail_state};
use super::marks::{GOAL, agent_mark, difficulty_label};
use super::refusal::joined;
use super::theme::{accent, gray, muted_text, priority_color, yellow};
use super::wrap::{blanks, hanging, wrapped};
use super::written::translate_written;
use super::{
    centered_rect_fixed, clear_popup, keep_in_range, max_scroll, padded, pending_label,
    points_label,
};
use super::{translate_in, translate_in_full};
use crate::domain::{
    Acceptance, Assignment, AutoReview, CheckRound, Completion, CurrentRework, DodStatus,
    EditedField, EventKind, ExtraChanges, FinalizeState, Item, ItemEvent, ItemFinalize, ItemReview,
    Message, OpenCheck, ReviewState, Status, Value, Waiting, automatic_acceptance,
    reworks_since_acceptance,
};
use crate::service::saved_progress::standing;
use crate::store::ProgressElsewhere;
use crate::tui::app::{BoardView, ItemDetailView, KeyAction, Lasted, SpawnKind};

const NO_REPORT: &str = "none; the agent stopped without reporting completion";
const TAKEN_IN_NOW: &str = "arrived from {}, on its way into Review";

/// For the longest name of a field with its colon and a blank.
const PANEL_LABEL_WIDTH: usize = 13;

/// How a piece of information stands out in the panel and in the overlay.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Emphasis {
    Plain,
    Warning,
    Muted,
    Accent,
    Color(Color),
}

impl Emphasis {
    fn style(self) -> Style {
        match self {
            Self::Plain => Style::default(),
            Self::Warning => Style::default().fg(yellow()),
            Self::Muted => Style::default().fg(muted_text()),
            Self::Accent => Style::default().fg(accent()),
            Self::Color(color) => Style::default().fg(color),
        }
    }
}

/// Where the overlay shows an item of information.
enum Place {
    /// Under a heading of its own, in the text lines that follow it.
    Section(&'static str),
    /// Among the fields of the overlay's `Meta` section.
    Meta,
    /// Like [`Place::Meta`], but the panel does not show it.
    OverlayMeta,
}

/// What an item of information holds besides its text.
enum Body {
    Text,
    /// An outcome and the note that the overlay writes below it.
    Outcome {
        note: Option<String>,
    },
    /// Acceptance criteria and the Reviewer's verdicts.
    Acceptance(Acceptance),
    /// The Definition of Done, with its entries and failed checks.
    Dod(DodStatus),
}

/// One piece of information about an item, as both detail views show it.
struct Info {
    /// The field name of the panel and of the overlay's `Meta` section.
    name: &'static str,
    /// The text; for an outcome, the outcome without its note.
    text: String,
    /// How it stands out.
    emphasis: Emphasis,
    /// Where the overlay shows it.
    place: Place,
    /// What else it holds when it is more than lines of text.
    body: Body,
}

impl Info {
    fn new(name: &'static str, text: String, emphasis: Emphasis, place: Place) -> Self {
        Self {
            name,
            text,
            emphasis,
            place,
            body: Body::Text,
        }
    }

    fn section(
        name: &'static str,
        section: &'static str,
        text: String,
        emphasis: Emphasis,
    ) -> Self {
        Self::new(name, text, emphasis, Place::Section(section))
    }

    fn meta(name: &'static str, text: String, emphasis: Emphasis) -> Self {
        Self::new(name, text, emphasis, Place::Meta)
    }

    fn overlay_meta(name: &'static str, text: String, emphasis: Emphasis) -> Self {
        Self::new(name, text, emphasis, Place::OverlayMeta)
    }

    fn with_body(mut self, body: Body) -> Self {
        self.body = body;
        self
    }

    fn with_note(self, note: Option<&str>) -> Self {
        self.with_body(Body::Outcome {
            note: note.map(str::to_string),
        })
    }

    fn in_panel(&self) -> bool {
        !matches!(self.place, Place::OverlayMeta)
    }
}

pub(super) fn draw_details(frame: &mut Frame, view: &BoardView, area: Rect) {
    let mut lines = Vec::new();
    let width = usize::from(area.width.saturating_sub(2)).max(1);
    let muted = Style::default().fg(muted_text());

    if let Some(item) = view.selected_item() {
        lines.push(Line::from(heading_spans(item)));
        lines.push(Line::from(item.title.clone()));
        let events = view.events_for_selected();
        for info in item_info(view, item, events) {
            if !info.in_panel() {
                continue;
            }
            let style = info.emphasis.style();
            match &info.body {
                Body::Text => lines.extend(panel_field(info.name, &info.text, style, width)),
                Body::Outcome { note } => {
                    let text = with_note(&info.text, note.as_deref());
                    lines.extend(panel_field(info.name, &text, style, width));
                }
                Body::Acceptance(acceptance) => {
                    lines.extend(panel_field(info.name, &info.text, style, width));
                    if acceptance.is_judged() {
                        lines.extend(acceptance_lines(acceptance, width));
                    }
                }
                Body::Dod(dod) => {
                    lines.extend(panel_field(info.name, &info.text, style, width));
                    push_dod_entries(&mut lines, view, dod, BoardView::FAILURE_LINES, width);
                }
            }
        }
        if events.is_empty() {
            lines.extend(panel_field("events", tr("(none)"), muted, width));
        } else {
            for event in events.iter().rev().take(10).rev() {
                push_event(&mut lines, view, event, width);
            }
        }
    } else {
        lines.push(Line::from(Span::styled(
            tr("No item selected. Use h/l and j/k to navigate."),
            muted,
        )));
    }

    lines.push(Line::from(Span::styled(view.herdr_version.clone(), muted)));

    let lines = wrapped(lines, width);
    let max_scroll = max_scroll(&lines, area.height.saturating_sub(2));
    let offset = keep_in_range(&view.details_scroll, max_scroll);
    let title = if offset > 0 {
        format!(" {} · {offset}/{max_scroll} ", tr("Details"))
    } else {
        format!(" {} ", tr("Details"))
    };
    let block = Block::default().borders(Borders::ALL).title(title);
    let text = Paragraph::new(lines).block(block);
    frame.render_widget(text.scroll((offset, 0)), area);
}

fn priority_span(item: &Item) -> Span<'static> {
    let style = Style::default().fg(priority_color(item.priority));
    Span::styled(item.priority_label(), style.add_modifier(Modifier::BOLD))
}

/// What the first line says behind the points, if anybody has said how hard the item is.
fn difficulty_span(item: &Item) -> Span<'static> {
    let label = item.difficulty.map(difficulty_label);
    let text = label.map(|label| format!("  ·  {label}"));
    Span::styled(
        text.unwrap_or_default(),
        Style::default().add_modifier(Modifier::BOLD),
    )
}

/// Read-only full-screen-ish popup for the selected item.
///
/// It shows the same information as the Details panel, laid out in sections,
/// with the fields of Meta and the full event history. The snapshot is stable
/// across background refreshes; the reload key re-reads it in place.
pub(super) fn draw_item_detail(
    frame: &mut Frame,
    view: &BoardView,
    detail: &ItemDetailView,
    area: Rect,
) -> bool {
    let item = &detail.item;
    let width = (area.width.saturating_mul(84) / 100)
        .min(area.width.saturating_sub(2))
        .max(1);
    let text_width = usize::from(width.saturating_sub(2)).max(1);
    let mut lines = Vec::new();

    lines.push(Line::from(heading_spans(item)));
    lines.push(Line::from(Span::styled(
        item.title.clone(),
        Style::default().add_modifier(Modifier::BOLD),
    )));

    let infos = item_info(view, item, &detail.events);
    let mut meta = Vec::new();
    let mut section = None;
    for info in &infos {
        match info.place {
            Place::Meta | Place::OverlayMeta => meta.push(info),
            Place::Section(title) => {
                if let Body::Acceptance(acceptance) = &info.body
                    && acceptance.is_empty()
                {
                    continue;
                }
                if section != Some(title) {
                    detail_section(&mut lines, title);
                    section = Some(title);
                }
                push_section_info(&mut lines, view, info, text_width);
            }
        }
    }
    if !meta.is_empty() {
        detail_section(&mut lines, "Meta");
        for info in meta {
            let style = info.emphasis.style();
            lines.extend(detail_field(info.name, &info.text, style, text_width));
        }
    }

    detail_section(&mut lines, "History");
    if detail.events.is_empty() {
        lines.push(Line::from(Span::styled(
            format!("  {}", tr("(none)")),
            Style::default().fg(muted_text()),
        )));
    } else {
        for event in &detail.events {
            push_event(&mut lines, view, event, text_width);
        }
    }

    let lines = wrapped(lines, text_width);
    let desired = lines.len().saturating_add(2).max(10) as u16;
    let height = desired
        .min(area.height.saturating_sub(2))
        .min(area.height.saturating_mul(80) / 100)
        .max(6);
    let popup = centered_rect_fixed(width, height, area);
    clear_popup(frame, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded);
    let inner = block.inner(popup);
    let max_scroll = max_scroll(&lines, inner.height);
    let offset = keep_in_range(&detail.scroll, max_scroll);
    let block = block.title(format!(
        " {} · {} · {}{} ",
        tr("Details"),
        item.key,
        tr("read-only"),
        scroll_position(offset, max_scroll)
    ));
    frame.render_widget(block, popup);
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), inner);
    max_scroll > 0
}

/// Every piece of information about an item, in the order of the panel. The panel
/// labels each one; the overlay puts it in a section or among the fields of Meta.
fn item_info(view: &BoardView, item: &Item, events: &[ItemEvent]) -> Vec<Info> {
    let plain = Emphasis::Plain;
    let warning = Emphasis::Warning;
    let mut infos = Vec::new();

    if let Some(text) = unsaved_text(view, item) {
        infos.push(Info::section("unsaved", "Unsaved Text", text, warning));
    }
    if let Some(review) = view.auto_review(item) {
        infos.push(Info::section(
            "auto review",
            "Automatic Review",
            auto_review_text(view, review),
            warning,
        ));
    }
    if let Some(finalize) = view.stopped_finalize(item) {
        infos.push(Info::section(
            "finalize",
            "Finalizer",
            stopped_finalize_text(finalize),
            warning,
        ));
    }
    if let Some(text) = queued_start_text(view, item.id) {
        infos.push(Info::section("start", "Start Queue", text, plain));
    }
    if let Some(text) = unseen_merge_text(view, item) {
        infos.push(Info::section("", "Start Queue", text, plain));
    }
    if let Some((text, waits)) = arrived_report_text(view, item.id) {
        let emphasis = if waits { warning } else { plain };
        infos.push(Info::section("report", "Completion Report", text, emphasis));
    }
    if let Some(text) = dispatch_text(view, item) {
        infos.push(Info::section("start", "Dispatch", text, plain));
    }
    if let Some(text) = progress_text(view, item) {
        infos.push(Info::section("progress", "Saved Progress", text, plain));
    }
    if let Some(steps) = view.steps.get(&item.id) {
        infos.push(Info::meta("steps", steps.to_string(), plain));
    }
    if item.archived_at.is_some() {
        infos.push(Info::meta(
            "archived",
            fill(
                "yes · {} + {} restores",
                &[KeyAction::Mark, KeyAction::Archive].map(|it| view.keymap.label(it)),
            ),
            Emphasis::Muted,
        ));
    }
    let reworks = reworks_since_acceptance(events);
    if let Some(current) = CurrentRework::of(&reworks) {
        infos.push(Info::section(
            "rework",
            "Rework",
            rework_text(&current),
            plain,
        ));
    }
    if let Some(description) = &item.description {
        infos.push(Info::section(
            "description",
            "Description",
            description.clone(),
            plain,
        ));
    }
    let acceptance = view.acceptance(item);
    if acceptance.is_judged() {
        infos.push(
            Info::section("acceptance", "Acceptance", acceptance.summary(), plain)
                .with_body(Body::Acceptance(acceptance)),
        );
    } else if let Some(text) = &item.acceptance {
        infos.push(
            Info::section("acceptance", "Acceptance", text.clone(), plain)
                .with_body(Body::Acceptance(acceptance)),
        );
    }
    match view.completions.get(&item.id) {
        Some(Completion::Reported { summary, .. }) => {
            infos.push(Info::section(
                "report",
                "Completion Report",
                summary.clone(),
                plain,
            ));
        }
        Some(Completion::Missing) => {
            infos.push(Info::section(
                "report",
                "Completion Report",
                format!("⚠ {}", tr(NO_REPORT)),
                warning,
            ));
        }
        None => {}
    }
    if let Some(stage) = stage_text(view, item) {
        infos.push(Info::meta("stage", stage, plain));
    }
    if let Some(changes) = changes_text(view, item) {
        infos.push(Info::meta("changes", changes, plain));
    }
    if let Some((text, note)) = review_text(view, item.id) {
        infos.push(Info::section("review", "Agent review", text, plain).with_note(note.as_deref()));
    }
    if let Some(follow_ups) = item_follow_ups(view, &item.key) {
        infos.push(Info::section("follow-ups", "Follow-ups", follow_ups, plain));
    }
    if let Some(accepted) = accepted_text(view, events) {
        infos.push(Info::meta("accepted", accepted, plain));
    }
    if let Some((text, note)) = finalize_text(view, item.id) {
        infos.push(Info::section("finalize", "Finalizer", text, plain).with_note(note.as_deref()));
    }
    let extra = ExtraChanges::in_history(events);
    if !extra.is_empty() {
        let extra: Vec<Message> = extra.into_iter().map(ExtraChanges::summary).collect();
        infos.push(Info::section(
            "extra files",
            "Extra Changes",
            joined(&extra, "; "),
            plain,
        ));
    }
    if let Some((checks, color)) = checks_text(view, item.id) {
        infos.push(Info::section(
            "checks",
            "Definition of Done",
            checks,
            Emphasis::Color(color),
        ));
    }
    if let Some(dod) = view.dod.get(&item.id).filter(|dod| !dod.is_empty()) {
        infos.push(
            Info::section("DoD", "Definition of Done", dod.summary(), plain)
                .with_body(Body::Dod(dod.clone())),
        );
    }
    if let Some(problems) = view.not_ready.get(&item.id) {
        infos.push(Info::meta("not ready", joined(problems, ", "), warning));
    }
    if item.goal_item {
        infos.push(Info::meta("goal", GOAL.label(), Emphasis::Accent));
    }
    if let Some(pending) = view.pending.get(&item.key) {
        let already_shown = match pending.kind {
            SpawnKind::Finalize => view.finalize(item.id).is_some_and(ItemFinalize::is_open),
            SpawnKind::Review => view
                .review(item.id)
                .is_some_and(|review| review.state == ReviewState::Pending),
            SpawnKind::Start
            | SpawnKind::Dispatch
            | SpawnKind::Rework
            | SpawnKind::Prompt
            | SpawnKind::Change => false,
        };
        if !already_shown {
            infos.push(Info::meta("pending", pending_label(pending), warning));
        }
    }
    let sprint_label = match item.sprint_id {
        Some(id) => view
            .sprints
            .iter()
            .find(|sprint| sprint.id == id)
            .map(|sprint| sprint.name.clone())
            .unwrap_or_else(|| format!("#{id}")),
        None => tr("backlog").to_string(),
    };
    infos.push(Info::meta("sprint", sprint_label, plain));
    let mut blocked_by: Vec<&str> = view
        .dependencies
        .get(&item.id)
        .into_iter()
        .flatten()
        .filter_map(|id| item_key_for_id(view, *id))
        .collect();
    if !blocked_by.is_empty() {
        blocked_by.sort_unstable();
        infos.push(Info::meta("blocked by", blocked_by.join(", "), warning));
    }
    let mut blocks: Vec<&str> = view
        .dependencies
        .iter()
        .filter(|(_, blockers)| blockers.contains(&item.id))
        .filter_map(|(blocked_id, _)| item_key_for_id(view, *blocked_id))
        .collect();
    if !blocks.is_empty() {
        blocks.sort_unstable();
        infos.push(Info::meta("blocks", blocks.join(", "), plain));
    }
    if let Some(parent_id) = item.parent_id
        && let Some(parent) = view
            .items
            .iter()
            .find(|candidate| candidate.id == parent_id)
    {
        infos.push(Info::meta("parent", parent.key.clone(), plain));
    }
    if let Some(origin) = item_origin(view, &item.key) {
        infos.push(Info::meta("from", origin, plain));
    }
    let children: Vec<&str> = view
        .items
        .iter()
        .filter(|candidate| candidate.parent_id == Some(item.id))
        .map(|candidate| candidate.key.as_str())
        .collect();
    if !children.is_empty() {
        infos.push(Info::meta("children", children.join(", "), plain));
    }
    if let Some(machine) = &item.machine {
        infos.push(Info::meta(
            "machine",
            machine_detail_state(view, machine),
            Emphasis::Color(machine_color(view, machine)),
        ));
    }
    if let Some(chosen) = chosen_text(view, item.id) {
        infos.push(Info::meta("machine", chosen, plain));
    }
    if let Some((label, text)) = agent_text(view, item) {
        infos.push(Info::meta(label, text, plain));
    }
    if let Some(base) = &item.base_branch {
        infos.push(Info::meta("base branch", base.clone(), plain));
    }
    if !item.labels.is_empty() {
        infos.push(Info::meta("labels", item.labels.join(", "), plain));
    }
    if let Some(due) = &item.due_on {
        let today = ZonedDateTime::now().date().strftime("%Y-%m-%d").to_string();
        let overdue = due.as_str() < today.as_str()
            && item.archived_at.is_none()
            && !matches!(item.status, Status::Done | Status::Cancelled);
        let suffix = if overdue { tr(" (overdue)") } else { "" };
        let emphasis = if overdue { warning } else { plain };
        infos.push(Info::meta("due", format!("{due}{suffix}"), emphasis));
    }
    if item.estimate_minutes.is_some() || item.spent_minutes.is_some() {
        let minutes = [item.estimate_minutes, item.spent_minutes]
            .map(|minutes| minutes.map_or("-".to_string(), |minutes| minutes.to_string()));
        let time = fill("estimate {} min · spent {} min", &minutes);
        infos.push(Info::meta("time", time, plain));
    }
    if let Some(cycle) = cycle_text(view, item) {
        infos.push(Info::meta("cycle time", cycle, plain));
    }
    if item.column() == Status::Blocked {
        infos.push(Info::meta("blocked", blocked_by_text(item), warning));
    }
    // The overlay shows these too, among the fields of Meta.
    if let Some(external_ref) = &item.external_ref {
        infos.push(Info::overlay_meta(
            "external_ref",
            external_ref.clone(),
            plain,
        ));
    }
    infos.push(Info::overlay_meta(
        "created",
        format_timestamp(&item.created_at),
        plain,
    ));
    infos.push(Info::overlay_meta(
        "updated",
        format_timestamp(&item.updated_at),
        plain,
    ));
    if let Some(completed_at) = &item.completed_at {
        infos.push(Info::overlay_meta(
            "completed",
            format_timestamp(completed_at),
            plain,
        ));
    }
    infos
}

/// One piece of information in the section of the overlay that it belongs to.
fn push_section_info(lines: &mut Vec<Line<'static>>, view: &BoardView, info: &Info, width: usize) {
    let style = info.emphasis.style();
    match &info.body {
        Body::Text => lines.extend(section_text(&info.text, style, width)),
        Body::Outcome { note } => {
            lines.extend(section_text(&info.text, style, width));
            if let Some(note) = note {
                lines.extend(section_text(note, Style::default(), width));
            }
        }
        Body::Acceptance(acceptance) => {
            if acceptance.is_judged() {
                lines.extend(section_text(&info.text, style, width));
            }
            lines.extend(acceptance_lines(acceptance, width));
        }
        Body::Dod(dod) => {
            lines.extend(section_text(&info.text, style, width));
            push_dod_entries(lines, view, dod, usize::MAX, width);
        }
    }
}

/// The first line of both detail views: key, kind, column, priority, points and difficulty.
fn heading_spans(item: &Item) -> Vec<Span<'static>> {
    vec![
        Span::styled(
            format!("{}  ", item.key),
            Style::default().fg(accent()).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "[{}]  {}  ·  ",
                tr(item.kind.label()),
                tr(item.column().label())
            ),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        priority_span(item),
        Span::styled(
            format!("  ·  {}", points_label(item.points)),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        difficulty_span(item),
    ]
}

/// The entries of the Definition of Done, each failed check with the last
/// `count` lines of its output.
fn push_dod_entries(
    lines: &mut Vec<Line<'static>>,
    view: &BoardView,
    dod: &DodStatus,
    count: usize,
    width: usize,
) {
    for entry in &dod.entries {
        lines.extend(dod_entry_lines(view, entry, width));
        if let Some(failure) = &entry.check_failure {
            lines.extend(check_failure_lines(view, failure, count, width, true));
        }
    }
}

/// How the checks of an item stand, and the colour for that. `None` if there are none.
fn checks_text(view: &BoardView, item_id: i64) -> Option<(String, Color)> {
    if let Some(ahead) = view.acceptances_ahead.get(&item_id) {
        let detail = ("{} ahead", ahead.to_string());
        return Some((
            with_detail("queued to be checked", Some(detail)),
            muted_text(),
        ));
    }
    if let Some(round) = view.checks.get(&item_id) {
        return Some((check_text(view, round), check_color(round)));
    }
    let checks = view.checks_elsewhere(item_id)?;
    let color = match checks {
        OpenCheck::Queued { .. } => muted_text(),
        OpenCheck::Running => yellow(),
    };
    Some((with_detail(checks.label(), checks.detail()), color))
}

fn check_text(view: &BoardView, round: &CheckRound) -> String {
    let detail = round.detail().map(|(template, value)| {
        let note = EventKind::DodCheckInterrupted.read_note(&value);
        (
            template,
            note.map_or(value, |note| translate_in(view, &note)),
        )
    });
    with_detail(round.label(), detail)
}

/// Why a text could not be saved and where it is. The status line often has no room for
/// all of that.
fn unsaved_text(view: &BoardView, item: &Item) -> Option<String> {
    let kept = view.unsaved.get(&item.id)?;
    let key = view.keymap.label(KeyAction::Edit);
    let way = match item.archived_at {
        Some(_) => fill(
            "restore it first ({}), then {} goes on from your text in {}",
            &[&view.keymap.restore_keys(), &key, &kept.path],
        ),
        None => fill("{} goes on from your text in {}", &[&key, &kept.path]),
    };
    Some(match &kept.problem {
        Some(problem) => format!("{problem}\n{way}"),
        None => way,
    })
}

fn auto_review_text(view: &BoardView, review: &AutoReview) -> String {
    let detail = review
        .detail()
        .map(|(template, value)| (template, auto_review_note(view, review, &value)));
    with_detail(review.step.label(), detail)
}

/// The note of a stopped Automatic Review, with the keys that the board binds for a
/// waiting agent.
fn auto_review_note(view: &BoardView, review: &AutoReview, value: &str) -> String {
    if let Some((note, values)) = review.note_template() {
        if Assignment::ALL
            .into_iter()
            .any(|assignment| assignment.waiting() == note)
        {
            let values = values.into_iter().map(Value::Text).collect();
            let mut message = Message::parts(note, values);
            with_waiting_keys(&mut message, &view.keymap);
            return translate(&message);
        }
        return fill(note, &values);
    }
    if let Some(waiting) = Waiting::parse(value) {
        let message = waiting_message(
            &view.keymap,
            waiting.assignment,
            &waiting.agent,
            &waiting.repo,
        );
        return translate(&message);
    }
    value.to_string()
}

fn stopped_finalize_text(finalize: &ItemFinalize) -> String {
    let detail = (ItemFinalize::STOPPED, finalize.agent.clone());
    with_detail(finalize.label(), Some(detail))
}

/// Where an item is being started that was dispatched, and for how long that has gone on.
fn dispatch_text(view: &BoardView, item: &Item) -> Option<String> {
    let dispatch = view.starting_elsewhere(item)?;
    let since = view.now.duration_since(dispatch.dispatched_at);
    let lasted = lasted_label(Lasted::since_contact(since));
    {
        let shown = view.display_name_with_name(&dispatch.machine);
        Some(fill("starting on {} · {}", &[&shown, &lasted]))
    }
}

/// How far the work on an item at another Machine is saved here. The copy of a board from its
/// Main Machine does not say that.
fn progress_text(view: &BoardView, item: &Item) -> Option<String> {
    if view.joined.is_some() {
        return None;
    }
    let none = ProgressElsewhere::default();
    let elsewhere = view.elsewhere.get(&item.id).unwrap_or(&none);
    let local = |at| clock(at, view.now);
    let standing = standing(elsewhere, view.dispatches.get(&item.id), local);
    standing.as_ref().map(|it| translate_in_full(view, it))
}

/// What an item in the Start Queue waits for, and the agent that it is for.
fn queued_start_text(view: &BoardView, item_id: i64) -> Option<String> {
    let queued = view.queued_starts.get(&item_id)?;
    Some(format!(
        "{} · {}",
        translate_in_full(view, &queued.standing()),
        queued.agent
    ))
}

/// What to do if an item in the Start Queue waits for a merge that Git cannot see.
fn unseen_merge_text(view: &BoardView, item: &Item) -> Option<String> {
    let queued = view.queued_starts.get(&item.id)?;
    queued
        .if_merged_unseen(&item.key)
        .as_ref()
        .map(|it| translate_in(view, it))
}

/// That the queue chooses the Machine of the item, which has none then.
fn chosen_text(view: &BoardView, item_id: i64) -> Option<String> {
    let chosen = view.queued_starts.get(&item_id)?.chosen()?;
    Some(translate_in_full(view, &chosen))
}

/// How it goes with a report from another machine that the item is not in Review with yet, and
/// whether something is wrong.
fn arrived_report_text(view: &BoardView, item_id: i64) -> Option<(String, bool)> {
    let report = view.arrived_reports.get(&item_id)?;
    Some(match &report.problem {
        Some(problem) => (problem.clone(), true),
        None => {
            let shown = view.display_name_with_name(&report.machine);
            (fill(TAKEN_IN_NOW, &[&shown]), false)
        }
    })
}

/// How many stages an item in Review is through with, as on its card, and which one is next.
fn stage_text(view: &BoardView, item: &Item) -> Option<String> {
    let stages = view.stages.get(&item.id).filter(|_| item.is_in_review())?;
    let progress = stages.at(view.commit(item.id));
    Some(translate_in_full(view, &progress.standing()))
}

/// How much an item in Review changes.
fn changes_text(view: &BoardView, item: &Item) -> Option<String> {
    let changes = view.changes_of(item)?;
    let lines = format!("+{} -{}", changes.added, changes.removed);
    Some(match changes.files {
        1 => fill("{} in 1 file", &[lines]),
        files => fill("{} in {} files", &[lines, files.to_string()]),
    })
}

/// How the review of an item stands, who does it and why it is the fallback, and the Reviewer's
/// note.
fn review_text(view: &BoardView, item_id: i64) -> Option<(String, Option<String>)> {
    let cancelled = |review: &&ItemReview| review.state == ReviewState::Cancelled;
    let review = view.review(item_id).filter(|review| !cancelled(review))?;
    let state = tr(review.state.label());
    let mut verdict = format!("{state} · {}", review.reviewer());
    if let Some(shortage) = &review.instead_of {
        verdict = format!("{verdict} · {}", translate_in(view, &shortage.message()));
    }
    let note = review
        .note
        .as_deref()
        .map(|note| waiting_keys_in_text(note, &view.keymap));
    Some((verdict, note))
}

/// How the merge of an item stands and who does it, and the Finalizer's note.
fn finalize_text(view: &BoardView, item_id: i64) -> Option<(String, Option<String>)> {
    let cancelled = |finalize: &&ItemFinalize| finalize.state == FinalizeState::Cancelled;
    let finalize = view.finalize(item_id).filter(|it| !cancelled(it))?;
    let mut outcome = translate_in(view, &finalize.standing());
    // It has none before its turn unless it is Prepared Ahead, or if that did not come to
    // anything.
    let prepared = finalize.waits_prepared();
    let agent = prepared.and_then(|prepared| prepared.agent.as_ref());
    let agent = agent.unwrap_or(&finalize.agent);
    if !agent.is_empty() {
        outcome.push_str(&format!(" · {agent}"));
    }
    let note = prepared.map_or(finalize.note.as_deref(), |prepared| {
        prepared.note.as_deref()
    });
    let note = note.map(|note| waiting_keys_in_text(note, &view.keymap));
    Some((outcome, note))
}

/// An outcome and its note as the text of one field.
fn with_note(outcome: &str, note: Option<&str>) -> String {
    let note = note.map(|note| format!(" · {note}"));
    format!("{outcome}{}", note.unwrap_or_default())
}

/// For an item that was accepted without the human.
fn accepted_text(view: &BoardView, events: &[ItemEvent]) -> Option<String> {
    let event = automatic_acceptance(events)?;
    let grounds = event.note.as_deref();
    let grounds = grounds.map(|note| format!(" · {}", note_text(view, event, note)));
    Some(format!(
        "{}{}",
        tr("automatically"),
        grounds.unwrap_or_default()
    ))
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

/// How long a Done item took, with when it started and when it was completed.
fn cycle_text(view: &BoardView, item: &Item) -> Option<String> {
    let cycle = view.cycle_time(item)?;
    let lasted = cycle_label(cycle.minutes(), false);
    let started = format_time(cycle.started_at);
    let finished = format_time(cycle.finished_at);
    Some(format!("{lasted} · {started} → {finished}"))
}

/// A time in the reader's local time zone.
fn format_time(at: Timestamp) -> String {
    at.to_zoned_datetime(TimeZone::system())
        .strftime("%Y-%m-%d %H:%M")
        .to_string()
}

/// Show stored RFC 3339 timestamps in the reader's local time zone.
pub(super) fn format_timestamp(value: &str) -> String {
    value
        .parse::<Timestamp>()
        .map(format_time)
        .unwrap_or_else(|_| value.to_string())
}

/// A field in the overlay's `Meta` section, with its further lines aligned.
fn detail_field(
    label: &'static str,
    value: &str,
    style: Style,
    width: usize,
) -> Vec<Line<'static>> {
    let label = format!("  {} ", padded(tr(label), 12));
    let label = Span::styled(label, Style::default().fg(gray()));
    let blank = blanks(&label);
    hanging(label, blank, value, style, width)
}

/// The label and the text about the agent of an item. Without a link, there is only the kind of
/// the one whose work is in Review.
fn agent_text(view: &BoardView, item: &Item) -> Option<(&'static str, String)> {
    let kind = view.agent_kinds.developers.get(&item.id);
    let kind = kind.map(|kind| format!("{}{kind}", agent_mark(kind)));
    let is_linked = item.workspace_id.is_some()
        || item.tab_id.is_some()
        || item.pane_id.is_some()
        || item.agent_name.is_some();
    if is_linked {
        return Some(("link", link_text(view, item, kind)));
    }
    let kind = kind.filter(|_| item.status == Status::Review)?;
    Some(("last agent", kind))
}

/// Where the agent of an item is, of what `kind` it is and how it is doing.
fn link_text(view: &BoardView, item: &Item, kind: Option<String>) -> String {
    let status = view.agent_status.get(&item.id);
    let status = status.map(|status| agent_status_label(status).to_string());
    let known: Vec<String> = kind.into_iter().chain(status).collect();
    let part = |id: &Option<String>| id.clone().unwrap_or_else(|| "-".to_string());
    fill(
        "workspace={} tab={} pane={} agent={} ({})",
        &[
            part(&item.workspace_id),
            part(&item.tab_id),
            part(&item.pane_id),
            part(&item.agent_name),
            if known.is_empty() {
                "-".to_string()
            } else {
                known.join(" · ")
            },
        ],
    )
}

fn blocked_by_text(item: &Item) -> String {
    if let Some(wait) = item.agent_wait() {
        let agent = wait.agent.clone().unwrap_or_else(|| "-".to_string());
        return translate(&Message::new(wait.role.waiting(), [agent]));
    }
    match item.blocked_by {
        Some(by) => fill("by {}", &[tr(by.as_str())]),
        None => tr("by -").to_string(),
    }
}

/// The name of a field of the panel, in a column of its own.
fn panel_label(label: &'static str) -> String {
    padded(&format!("{}:", tr(label)), PANEL_LABEL_WIDTH)
}

/// The latest Rework as the details show it: the kind when the record has one, who
/// returned it, when and which time, then the whole reason, with its lines.
fn rework_text(current: &CurrentRework) -> String {
    let rework = &current.latest;
    let header = rework_header(rework, current.count, &format_timestamp(&rework.at));
    format!("{header}\n{}", rework.reason.trim())
}

/// A field of the panel, with its further lines aligned.
fn panel_field(label: &'static str, text: &str, style: Style, width: usize) -> Vec<Line<'static>> {
    let label = Span::styled(panel_label(label), style);
    let blank = Span::raw(" ".repeat(PANEL_LABEL_WIDTH));
    hanging(label, blank, text.trim_end(), style, width)
}

/// Text in a section of the overlay, with its further lines aligned.
fn section_text(text: &str, style: Style, width: usize) -> Vec<Line<'static>> {
    let blank = Span::raw("  ");
    hanging(blank.clone(), blank, text.trim_end(), style, width)
}

/// An entry of the history, with its note.
fn push_event(lines: &mut Vec<Line<'static>>, view: &BoardView, event: &ItemEvent, width: usize) {
    lines.push(event_line(view, event));
    if let Some(note) = view.history_note(event) {
        let blank = Span::raw("    ");
        let yellow = Style::default().fg(yellow());
        let note = note_text(view, event, note);
        lines.extend(hanging(blank.clone(), blank, &note, yellow, width));
    }
}

/// The note of an event. What the program wrote itself is in the language of the TUI.
fn note_text(view: &BoardView, event: &ItemEvent, note: &str) -> String {
    let message = event.event_kind().and_then(|kind| kind.read_note(note));
    let Some(mut message) = message else {
        return written_note(view, event, note);
    };
    if event.is(EventKind::AutoReviewStopped) {
        // Its value can be such a note as well: why the item could not be accepted.
        for value in &mut message.values {
            let text = match value {
                Value::Text(text) => text.as_str(),
                _ => continue,
            };
            if let Some(cause) = EventKind::AutoDoneFailed.read_note(text) {
                *value = Value::Message(cause);
            }
        }
    }
    if event.is(EventKind::Edited) {
        for value in &mut message.values {
            if let Value::Text(fields) = value {
                *fields = edited_fields(fields);
            }
        }
    }
    with_waiting_keys(&mut message, &view.keymap);
    translate(&message)
}

/// A note that no template reads: an error or a refusal that herdr-scrum wrote, which the board
/// says in its own language where it knows it. What a human or an agent wrote stays as it is.
fn written_note(view: &BoardView, event: &ItemEvent, note: &str) -> String {
    let is_ours = event.event_kind().is_some_and(|kind| {
        matches!(
            kind,
            EventKind::PreparationFailed
                | EventKind::StartFailed
                | EventKind::QueuedStartFailed
                | EventKind::DispatchFailed
                | EventKind::ChangeFailed
                | EventKind::Escalated
                | EventKind::FinalizeFailed
                | EventKind::FinalizeStopped
                | EventKind::AutoDoneFailed
                | EventKind::AutoReviewStopped
                | EventKind::ReportNotUsed
                | EventKind::PromptNotDelivered
                | EventKind::DodCheckInterrupted
                | EventKind::DorBypassed
                | EventKind::DodBypassed
        )
    });
    if !is_ours {
        return note.to_string();
    }
    translate_written(note, &|name| {
        let shown = view.display_name(name);
        (shown != name).then(|| shown.to_string())
    })
}

/// The names of the fields that an edit has changed, which the history has in English.
fn edited_fields(names: &str) -> String {
    let names = names.split(", ");
    let names = names.map(|name| match EditedField::parse(name) {
        Some(field) => edited_field_label(field),
        None => name,
    });
    names.collect::<Vec<_>>().join(tr(", "))
}

fn event_line(view: &BoardView, event: &ItemEvent) -> Line<'static> {
    let status = |status: Option<Status>| status.map(history_status);
    let mut transition = match (status(event.from_status), status(event.to_status)) {
        (Some(from), Some(to)) => format!("{from} -> {to}"),
        (None, Some(to)) => format!("-> {to}"),
        (Some(from), None) => format!("{from} ->"),
        (None, None) => String::new(),
    };

    if let Some(machine) = &event.from_machine {
        let machine = view.display_name(machine);
        transition = match transition.as_str() {
            "" => fill("from {}", &[machine]),
            transition => fill("{}, from {}", &[transition, machine]),
        };
    }

    let kind = padded(event_label(event), 14);
    let at = format_timestamp(&event.at);
    Line::from(format!("  {at}  {kind} {transition}"))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use jiff::{Timestamp, tz::TimeZone};

    use super::{
        auto_review_text, check_text, dispatch_text, draw_details, draw_item_detail, event_line,
        format_timestamp, note_text, panel_label, review_text,
    };
    use crate::domain::dispatch::{Dispatch, SavedProgress};
    use crate::domain::machine_choice::Lack;
    use crate::domain::{
        AgentRole, AheadState, Assignment, AutoReview, AutoReviewStep, BlockedBy, CheckRound,
        CheckState, Completion, DodCheckResult, DodItem, DodStatus, Enforce, EventKind,
        ExtraChanges, FinalizeState, ItemEvent, ItemReview, Message, OpenCheck, ReviewStages,
        ReviewState, ReworkBy, ReworkDetail, ReworkKind, StageState, Status, Steps, StopCause,
        Waiting,
    };
    use crate::service::{ArrivedReport, KeptText};
    use crate::store::ProgressElsewhere;
    use crate::tui::app::{
        BoardColumn, BoardView, ItemDetailView, Keymap, PendingOperation, SpawnKind,
    };
    use crate::tui::ui::draw;
    use crate::tui::ui::i18n::{Locale, TEST_LOCALE, in_chinese, tr, translate, waiting_message};
    use crate::tui::ui::test_support::*;

    /// Everything in the panel, as if it were high enough.
    fn panel(view: &BoardView) -> Vec<String> {
        let cells = screen_cells(120, 100, |frame| draw_details(frame, view, frame.area()));
        let rows = cells[1..99].iter().map(|row| row[1..119].concat());
        rows.filter(|row| !row.trim().is_empty()).collect()
    }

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

    /// An escalation in the history is said in the language and units of the board, also for old
    /// events; the text in the database stays English.
    #[test]
    fn the_history_says_an_escalation_in_chinese() {
        let event = |note: &str| ItemEvent {
            id: 1,
            item_id: 1,
            at: String::new(),
            kind: EventKind::Escalated.to_string(),
            from_status: None,
            to_status: None,
            note: Some(note.to_string()),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        };
        let view = sample_view();
        for (english, chinese) in [
            ("aging: in progress for 2d 2h", "在“进行中”已停留 2天"),
            ("aging: in review for 5h 30m", "在“评审”已停留 5小时"),
            ("aging for 12m", "已停留 12分钟"),
            ("impediment for 5h", "阻塞已持续 5小时"),
            ("waiting for approval for 31m", "等待你确认已持续 31分钟"),
            (
                "agent scrum-demo-s-1 waiting for approval for 11m",
                "Agent scrum-demo-s-1 等待你确认已持续 11分钟",
            ),
            (
                "reviewer claude waiting for approval for 2h",
                "审核者 claude 等待你确认已持续 2小时",
            ),
            (
                "finalizer codex waiting for approval for 45m",
                "收尾 Agent codex 等待你确认已持续 45分钟",
            ),
        ] {
            let event = event(english);
            // The history shows the note of an escalation, in both languages.
            assert_eq!(view.history_note(&event), Some(english));
            assert_eq!(note_text(&view, &event, english), english);
            assert_eq!(in_chinese(|| note_text(&view, &event, english)), chinese);
        }
    }

    /// A refusal in the history is said in the language of the board, also when an old event has
    /// no template; what a human wrote stays as it is.
    #[test]
    fn a_note_without_a_template_is_said_in_the_language_of_the_board() {
        let make = |kind: EventKind, note: &str| ItemEvent {
            id: 1,
            item_id: 1,
            at: String::new(),
            kind: kind.to_string(),
            from_status: None,
            to_status: None,
            note: Some(note.to_string()),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        };
        let view = sample_view();
        let refused = "board demo has no repo_root; open it from a repository";
        let event = make(EventKind::QueuedStartFailed, refused);
        assert_eq!(note_text(&view, &event, refused), refused);
        assert_eq!(
            in_chinese(|| note_text(&view, &event, refused)),
            "看板 demo 没有仓库根目录（repo_root）；请在仓库里打开它"
        );
        let note = "waiting for approval for 5h";
        let event = make(EventKind::Blocked, note);
        assert_eq!(in_chinese(|| note_text(&view, &event, note)), note);
    }

    /// Under a minute, the start of the agent at another Machine is counted in seconds, not `0m`.
    #[test]
    fn a_dispatch_that_has_just_begun_is_counted_in_seconds() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let item = view.items[0].clone();
        let dispatch = Dispatch {
            dispatched_at: view.now - jiff::SignedDuration::from_secs(12),
            ..dispatch_to("mini")
        };
        view.dispatches.insert(item.id, dispatch);
        assert_eq!(
            dispatch_text(&view, &item).as_deref(),
            Some("starting on mini · 12s")
        );
        let chinese = in_chinese(|| dispatch_text(&view, &item));
        assert_eq!(chinese.as_deref(), Some("正在 mini 上启动 · 已 12秒"));
    }

    #[test]
    fn the_details_say_how_far_the_work_at_another_machine_is_saved() {
        let started = |reported_at| Dispatch {
            started_at: Some(Timestamp::now()),
            reported_at,
            ..dispatch_to("mini")
        };
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let saved = SavedProgress {
            at: view.now,
            ..SavedProgress::sample(&view.items[0])
        };
        let clock = view.now.to_zoned_datetime(TimeZone::system());
        let clock = clock.strftime("%H:%M");
        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events: Vec::new(),
            scroll: Default::default(),
        });
        let shown = |view: &BoardView| {
            let texts = [panel(view).join("\n"), render(view, 60)];
            // Wide characters take two cells.
            texts.map(|text| text.replace(' ', ""))
        };
        let expect = |view: &BoardView, texts: [&str; 2]| {
            let [en, zh] = texts.map(|text| text.replace("{}", &clock.to_string()));
            for text in shown(view) {
                assert!(text.contains(&en.replace(' ', "")), "no {en:?} in {text}");
            }
            for text in in_chinese(|| shown(view)) {
                assert!(text.contains(&zh.replace(' ', "")), "no {zh:?} in {text}");
            }
        };
        let is_silent = |view: &BoardView| {
            let texts = shown(view).join("\n").to_lowercase();
            assert!(!texts.contains("saved"), "{texts}");
        };
        is_silent(&view);

        view.dispatches.insert(1, started(None));
        expect(&view, ["nothing saved so far", "还没有存下的进度"]);
        view.dispatches.insert(1, started(Some(view.now)));
        expect(
            &view,
            ["nothing new since the last report", "上次报告之后没有新的"],
        );
        let elsewhere = |saved: &SavedProgress| ProgressElsewhere {
            saved: Some(saved.clone()),
            awaited_from: None,
        };
        view.elsewhere.insert(1, elsewhere(&saved));
        expect(
            &view,
            [
                "saved as of {}, with what was not committed",
                "已存到 {}，包括没有提交的改动",
            ],
        );
        let committed = SavedProgress {
            changes: None,
            ..saved.clone()
        };
        view.elsewhere.insert(1, elsewhere(&committed));
        expect(
            &view,
            [
                "saved as of {}; everything was committed",
                "已存到 {}；当时全部都已提交",
            ],
        );
        let left_out = SavedProgress {
            changes_left_out: true,
            ..committed
        };
        view.elsewhere.insert(1, elsewhere(&left_out));
        expect(
            &view,
            [
                "saved as of {}; what was not committed is only on mini",
                "已存到 {}；没有提交的改动只在 mini 上",
            ],
        );

        // It was just taken back.
        view.dispatches.clear();
        let asked = |saved| ProgressElsewhere {
            saved,
            awaited_from: Some("mini".to_string()),
        };
        view.elsewhere.insert(1, asked(None));
        expect(
            &view,
            ["mini was asked for the rest", "已请 mini 把其余的送来"],
        );
        view.elsewhere.insert(1, asked(Some(saved.clone())));
        expect(
            &view,
            [
                "saved as of {}, with what was not committed; mini was asked for the rest",
                "已存到 {}，包括没有提交的改动；已请 mini 把其余的送来",
            ],
        );
    }

    #[test]
    fn the_details_have_the_steps_and_the_checks_of_an_item_at_another_machine() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        view.steps.insert(1, Steps { done: 4, total: 5 });
        let mut shown = |check| {
            let there = Dispatch {
                started_at: Some(Timestamp::now()),
                check,
                ..dispatch_to("mini")
            };
            view.dispatches.insert(1, there);
            let shown = || panel(&view).join("\n").replace(' ', "");
            [shown(), in_chinese(shown)]
        };
        let [en, zh] = shown(None);
        assert!(en.contains("4/5") && zh.contains("4/5"), "{en}\n{zh}");
        assert!(
            !en.contains("checking") && !zh.contains("校验中"),
            "{en}\n{zh}"
        );
        let [en, zh] = shown(Some(OpenCheck::Queued { ahead: 2 }));
        assert!(en.contains("queuedtobechecked·2ahead"), "{en}");
        assert!(zh.contains("排队校验·前面2项"), "{zh}");
        let [en, zh] = shown(Some(OpenCheck::Running));
        assert!(en.contains("checking") && !en.contains("ahead"), "{en}");
        assert!(zh.contains("校验中"), "{zh}");
    }

    /// Its copy does not have what its Main Machine has saved, so nothing can be said.
    #[test]
    fn the_board_of_another_machine_does_not_say_what_is_saved_there() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let dispatch = Dispatch {
            started_at: Some(Timestamp::now()),
            ..dispatch_to("mini")
        };
        view.dispatches.insert(1, dispatch);
        assert!(panel(&view).join("\n").contains("nothing saved so far"));
        show_joined(&mut view, "mac");
        let shown = panel(&view).join("\n");
        assert!(!shown.contains("nothing saved so far"), "{shown}");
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
                edit: None,
                extra_changes: None,
                from_machine: None,
                rework: None,
            }],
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
        assert!(contents.contains("Details · S-1 · read-only"));
        assert!(contents.contains("M1 read-only board"));
        assert!(contents.contains("need API key"));
        assert!(contents.contains("created"));
    }

    #[test]
    fn the_history_has_the_same_local_time_as_the_item() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let at = "2026-12-27T12:20:11Z".to_string();
        view.items[0].created_at = at.clone();
        let events = vec![ItemEvent {
            id: 1,
            item_id: 1,
            at: at.clone(),
            kind: "move_undone".to_string(),
            from_status: Some(Status::Backlog),
            to_status: Some(Status::Ready),
            note: None,
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        }];
        view.events.insert(1, events.clone());
        let local = format_timestamp(&at);
        assert_ne!(local, at);
        let entry = format!("  {local}  move_undone    backlog -> ready");
        let text = panel(&view).join("\n");
        assert!(text.contains(&entry), "{text}");

        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events,
            scroll: Default::default(),
        });
        let overlay = render(&view, 60);
        assert!(overlay.contains(&entry), "{overlay}");
        assert!(
            overlay.contains(&format!("created      {local}")),
            "{overlay}"
        );
        assert!(!overlay.contains(&at), "{overlay}");
    }

    #[test]
    fn a_completion_report_is_shown_once_and_older_ones_in_the_history() {
        let mut view = sample_view();
        view.show_details = true;
        view.selected_col = 1; // Ready column, where the sample item lives
        let report = |id: i64, note: &str| ItemEvent {
            id,
            item_id: 1,
            at: "2026-12-10T00:01:00Z".to_string(),
            kind: "completion_reported".to_string(),
            from_status: None,
            to_status: None,
            note: Some(note.to_string()),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        };
        let events = vec![
            report(1, "first attempt"),
            report(2, "added a retry\ntests pass"),
        ];
        view.events.insert(1, events.clone());
        let without = panel(&view).len();
        view.completions.insert(
            1,
            Completion::Reported {
                event_id: 2,
                at: "2026-12-10T00:01:00Z".to_string(),
                summary: "added a retry\ntests pass".to_string(),
            },
        );
        // The two lines moved from the history to their own section.
        assert_eq!(panel(&view).len(), without);

        let pane = render(&view, 40);
        assert!(pane.contains("report:      added a retry"), "{pane}");

        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events,
            scroll: Default::default(),
        });
        let overlay = render(&view, 60);
        assert!(overlay.contains("Completion Report"));
        assert!(overlay.contains("first attempt"));
        assert_eq!(overlay.matches("│  tests pass").count(), 1, "{overlay}");

        view.completions.insert(1, Completion::Missing);
        assert!(render(&view, 60).contains("the agent stopped without reporting completion"));
    }

    #[test]
    fn an_unsaved_text_is_shown_with_the_whole_reason_and_path() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let path = format!("~/{}/unsaved/demo-S-1/S-1.md", "state/".repeat(12));
        let narrow = |view: &BoardView, details: bool| {
            let cells = screen_cells(60, 60, |frame| match &view.item_detail {
                Some(detail) if details => {
                    draw_item_detail(frame, view, detail, frame.area());
                }
                _ => draw_details(frame, view, frame.area()),
            });
            let rows = cells.iter().map(|row| row.concat());
            let rows = rows.map(|row| row.replace(['│', ' '], ""));
            rows.collect::<String>()
        };
        assert!(!narrow(&view, false).contains("unsaved"));
        let kept = KeptText {
            problem: Some("title must not be empty; priority must be a number".to_string()),
            path: path.clone(),
        };
        view.unsaved.insert(1, kept);
        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events: Vec::new(),
            scroll: Default::default(),
        });
        for details in [false, true] {
            let text = narrow(&view, details);
            assert!(text.contains(&path), "{text}");
            assert!(text.contains("egoesonfromyourtextin"), "{text}");
            let problem = "titlemustnotbeempty;prioritymustbeanumber";
            assert!(text.contains(problem), "{text}");
        }
        // An archived item cannot be edited until it is restored.
        let archived = Some("2026-12-26T12:00:00Z".to_string());
        view.items[0].archived_at = archived.clone();
        view.item_detail.as_mut().unwrap().item.archived_at = archived;
        view.show_archived = true;
        let columns = view.columns();
        let archived_col = columns
            .iter()
            .position(|it| matches!(it, crate::tui::app::BoardColumn::Archived));
        view.selected_col = archived_col.expect("the archived column");
        for details in [false, true] {
            let text = narrow(&view, details);
            let restore = "restoreitfirst(Space·A),thenegoesonfromyourtextin";
            assert!(text.contains(restore), "{text}");
        }
    }

    #[test]
    fn an_automatic_review_is_shown_while_it_needs_somebody() {
        let mut view = sample_view();
        let item = view.items[0].clone();
        view.selected_col = 1; // Ready column, where the sample item lives
        view.item_detail = Some(ItemDetailView {
            item: item.clone(),
            events: Vec::new(),
            scroll: Default::default(),
        });
        let without = panel(&view).len();
        let mut review = auto_review(item.id, AutoReviewStep::Reviewing);
        let mut screen = |review: &AutoReview| -> (usize, String) {
            view.auto_reviews.insert(item.id, review.clone());
            let overlay = render(&view, 60);
            (panel(&view).len() - without, overlay)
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
    fn an_acceptance_without_a_human_is_shown_in_both_detail_views() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let events = vec![ItemEvent {
            id: 1,
            item_id: 1,
            at: "2026-12-10T00:01:00Z".to_string(),
            kind: "auto_accepted".to_string(),
            from_status: None,
            to_status: None,
            note: Some("reviewer codex approved commit 0a1b2c3".to_string()),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        }];
        let accepted = "automatically · reviewer codex approved commit 0a1b2c3";
        assert!(!panel(&view).concat().contains("accepted:"));
        view.events.insert(1, events.clone());
        assert!(
            (panel(&view).iter()).any(|line| line.trim_end() == format!("accepted:    {accepted}")),
            "{:#?}",
            panel(&view)
        );

        let item = view.items[0].clone();
        view.item_detail = Some(ItemDetailView {
            item,
            events,
            scroll: Default::default(),
        });
        let overlay = render(&view, 60);
        assert!(overlay.contains(accepted), "{overlay}");
    }

    #[test]
    fn an_agent_that_waits_at_its_start_is_named_with_what_to_do() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let mut review = auto_review(1, AutoReviewStep::Stopped);
        for (assignment, cause, before) in [
            (Assignment::Review, StopCause::Failed, "needs you · "),
            (
                Assignment::Finalize,
                StopCause::NotAccepted,
                "needs you · approved, but it could not be accepted: ",
            ),
        ] {
            let waiting = Waiting {
                assignment,
                agent: "codex".to_string(),
                repo: "~/demo".to_string(),
            };
            review.stop_cause = Some(cause);
            review.note = Some(waiting.to_string());
            assert_eq!(
                auto_review_text(&view, &review),
                format!("{before}{waiting}")
            );
        }
        view.auto_reviews.insert(1, review);
        assert!(panel(&view)[2].starts_with("auto review: needs you · "));

        TEST_LOCALE.set(Some(Locale::Zh));
        for assignment in Assignment::ALL {
            let message = waiting_message(&Keymap::default(), assignment, "codex", "~/demo");
            let text = translate(&message);
            assert!(text.contains("codex 正在 ~/demo 等待你确认"), "{text}");
            let key = format!("（`{}`）", assignment.key());
            assert!(text.ends_with(&key), "{text}");
        }
        TEST_LOCALE.set(None);
    }

    /// The keys that the user has changed under `[keys]`, and the actions that they start.
    fn waiting_keymap() -> Keymap {
        let keys = [
            ("focus", "g"),
            ("start", "h"),
            ("rework", "k"),
            ("review", "x"),
            ("done", "l"),
        ]
        .map(|(name, key)| (name.to_string(), key.to_string()));
        Keymap::from_config(&keys.into())
    }

    #[test]
    fn the_details_name_the_keys_from_the_config_for_a_waiting_agent() {
        for (assignment, then, zh_then) in [
            (Assignment::Start, "h", "h"),
            (Assignment::Rework, "k", "k"),
            (Assignment::Review, "x", "x"),
            (Assignment::Finalize, "l", "l"),
        ] {
            let mut view = sample_view();
            view.selected_col = 1; // Ready column, where the sample item lives
            view.keymap = waiting_keymap();
            let mut review = auto_review(1, AutoReviewStep::Stopped);
            review.stop_cause = Some(StopCause::Failed);
            let waiting = Waiting {
                assignment,
                agent: "codex".to_string(),
                repo: "~/demo".to_string(),
            };
            // A note as it was stored before the keys of `[keys]` could change them.
            review.note = Some(waiting.to_string());
            view.auto_reviews.insert(1, review);

            let text = panel(&view).join("\n");
            let answer = "answer it (`g` on the board)".to_string();
            let again = format!("(`{then}`)");
            assert!(text.contains(&answer), "{assignment:?}: {text}");
            assert!(text.contains(&again), "{assignment:?}: {text}");

            let item = view.items[0].clone();
            view.item_detail = Some(ItemDetailView {
                item,
                events: Vec::new(),
                scroll: Default::default(),
            });
            let overlay = render(&view, 60).replace([' ', '\n', '│'], "");
            let answer = answer.replace(' ', "");
            let again = again.replace(' ', "");
            assert!(overlay.contains(&answer), "{assignment:?}: {overlay}");
            assert!(overlay.contains(&again), "{assignment:?}: {overlay}");

            TEST_LOCALE.set(Some(Locale::Zh));
            view.item_detail = None;
            let chinese = panel(&view).join("\n");
            assert!(
                chinese.contains("看板上按 `g`"),
                "{assignment:?}: {chinese}"
            );
            assert!(
                chinese.contains(&format!("（`{zh_then}`）")),
                "{assignment:?}: {chinese}"
            );
            TEST_LOCALE.set(None);
        }
    }

    #[test]
    fn a_waiting_agent_without_a_key_says_that_the_action_has_none() {
        let mut view = sample_view();
        view.selected_col = 1;
        let unbound = [
            ("focus", "\t"),
            ("start", "h"),
            ("rework", "k"),
            ("review", "x"),
            ("done", "l"),
        ]
        .map(|(name, key)| (name.to_string(), key.to_string()));
        view.keymap = Keymap::from_config(&unbound.into());
        let mut review = auto_review(1, AutoReviewStep::Stopped);
        review.stop_cause = Some(StopCause::Failed);
        let waiting = Waiting {
            assignment: Assignment::Review,
            agent: "codex".to_string(),
            repo: "~/demo".to_string(),
        };
        review.note = Some(waiting.to_string());
        view.auto_reviews.insert(1, review);

        let text = panel(&view).join("\n");
        assert!(text.contains("`focus` (no key)"), "{text}");
        TEST_LOCALE.set(Some(Locale::Zh));
        let chinese = panel(&view).join("\n");
        assert!(chinese.contains("`focus`（未绑定）"), "{chinese}");
        TEST_LOCALE.set(None);
    }

    #[test]
    fn the_history_names_the_keys_from_the_config_for_notes_already_stored() {
        let old_review = "the Reviewer codex is Waiting for Approval in ~/work/demo; \
                           answer it (`f` on the board), then start the review again (`v`)";
        let old_start = "the Developer Agent codex is Waiting for Approval in ~/work/demo; \
                         answer it (`f` on the board), then start the item again (`s`)";
        let old_rework = "the Developer Agent codex is Waiting for Approval in ~/work/demo; \
                          answer it (`f` on the board), then return the item again (`w`)";
        let old_finalize = "the Finalizer codex is Waiting for Approval in ~/work/demo; \
                            answer it (`f` on the board), then accept the item again (`d`)";
        let events = [
            (EventKind::QueuedStartFailed, old_start),
            (EventKind::ReviewCancelled, old_review),
            (EventKind::AutoReviewStopped, old_rework),
            (EventKind::FinalizeFailed, old_finalize),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (kind, note))| ItemEvent {
            id: index as i64 + 1,
            item_id: 1,
            at: String::new(),
            kind: kind.to_string(),
            from_status: None,
            to_status: None,
            note: Some(note.to_string()),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        })
        .collect::<Vec<_>>();
        let mut view = sample_view();
        view.keymap = waiting_keymap();
        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events: events.clone(),
            scroll: Default::default(),
        });
        let show = |view: &BoardView| render(view, 80).replace([' ', '\n', '│'], "");
        let overlay = show(&view);
        assert!(
            overlay.contains("answerit(`g`ontheboard),thenstarttheitemagain(`h`)"),
            "{overlay}"
        );
        assert!(
            overlay.contains("answerit(`g`ontheboard),thenstartthereviewagain(`x`)"),
            "{overlay}"
        );
        assert!(
            overlay.contains("answerit(`g`ontheboard),thenaccepttheitemagain(`l`)"),
            "{overlay}"
        );

        // Without changed keys, the old notes read as they always did.
        view.keymap = Keymap::default();
        let unchanged = show(&view);
        assert!(
            unchanged.contains("answerit(`f`ontheboard),thenstarttheitemagain(`s`)"),
            "{unchanged}"
        );
        assert!(
            unchanged.contains("answerit(`f`ontheboard),thenstartthereviewagain(`v`)"),
            "{unchanged}"
        );
        assert!(
            unchanged.contains("answerit(`f`ontheboard),thenaccepttheitemagain(`d`)"),
            "{unchanged}"
        );

        // The note itself is not changed.
        assert_eq!(events[1].note.as_deref(), Some(old_review));
        view.keymap = waiting_keymap();
        TEST_LOCALE.set(Some(Locale::Zh));
        let chinese = show(&view);
        assert!(
            chinese.contains("请先回答它（看板上按`g`），再重新开始审核（`x`）"),
            "{chinese}"
        );
        assert!(
            chinese.contains("请先回答它（看板上按`g`），再重新接受工作项（`l`）"),
            "{chinese}"
        );
        TEST_LOCALE.set(None);
    }

    #[test]
    fn the_finalize_note_names_the_keys_from_the_config_for_old_waiting_notes() {
        let old = "the Finalizer codex is Waiting for Approval in ~/work/demo; \
                   answer it (`f` on the board), then accept the item again (`d`)";
        let mut failed = pending_finalize(1);
        failed.state = FinalizeState::Failed;
        failed.note = Some(old.to_string());
        let mut prepared = prepared_ahead(1, AheadState::Failed);
        prepared.prepared_ahead.as_mut().expect("prepared").note = Some(old.to_string());
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        view.show_details = true;
        view.finalizes.insert(1, failed);
        view.keymap = waiting_keymap();
        let squeeze = |shown: &str| shown.replace([' ', '\n', '│'], "");
        for shown in [panel(&view).join("\n"), render(&view, 60)] {
            let shown = squeeze(&shown);
            assert!(
                shown.contains("answerit(`g`ontheboard),thenaccepttheitemagain(`l`)"),
                "{shown}"
            );
        }

        view.keymap = Keymap::default();
        for shown in [panel(&view).join("\n"), render(&view, 60)] {
            let shown = squeeze(&shown);
            assert!(
                shown.contains("answerit(`f`ontheboard),thenaccepttheitemagain(`d`)"),
                "{shown}"
            );
        }

        view.keymap = waiting_keymap();
        TEST_LOCALE.set(Some(Locale::Zh));
        let chinese = squeeze(&panel(&view).join("\n"));
        assert!(
            chinese.contains("请先回答它（看板上按`g`），再重新接受工作项（`l`）"),
            "{chinese}"
        );
        TEST_LOCALE.set(None);

        // The same note is shown for the Finalizer that prepares an item ahead.
        view.finalizes.insert(1, prepared);
        view.keymap = waiting_keymap();
        let shown = squeeze(&panel(&view).join("\n"));
        assert!(
            shown.contains("answerit(`g`ontheboard),thenaccepttheitemagain(`l`)"),
            "{shown}"
        );
    }

    /// Both keep the English as their note.
    #[test]
    fn a_worktree_that_is_gone_is_explained_in_chinese() {
        let reopen = "herdr worktree create --cwd '/demo' --branch 'scrum/demo/s-1' --no-focus";
        let values = ["S-1".to_string(), reopen.to_string()];
        let note = Message::new(CheckRound::WORKTREE_GONE, values).to_string();
        let chinese =
            format!("无法校验 S-1：它的分支在这里没有 worktree；用这条命令开回来：`{reopen}`");
        let view = sample_view();
        let mut review = auto_review(1, AutoReviewStep::Stopped);
        review.note = Some(note.clone());
        let event = |kind: EventKind, note: &str| {
            let event = ItemEvent {
                id: 1,
                item_id: 1,
                at: String::new(),
                kind: kind.to_string(),
                from_status: None,
                to_status: None,
                note: Some(note.to_string()),
                edit: None,
                extra_changes: None,
                from_machine: None,
                rework: None,
            };
            note_text(&view, &event, note)
        };
        for (cause, before, in_history) in [
            (StopCause::Failed, "需要你处理 · ", ""),
            (
                StopCause::NoCheckResult,
                "需要你处理 · 完成定义的校验没有结果：",
                "完成定义的校验没有结果：",
            ),
            (
                StopCause::NotAccepted,
                "需要你处理 · 已通过，但无法接受：",
                "已通过，但无法接受：",
            ),
        ] {
            review.stop_cause = Some(cause);
            in_chinese(|| {
                assert_eq!(
                    auto_review_text(&view, &review),
                    format!("{before}{chinese}")
                );
                let told = event(EventKind::AutoReviewStopped, &review.stopped_because());
                assert_eq!(told, format!("{in_history}{chinese}"));
            });
        }
        let round = CheckRound {
            note: Some(note.clone()),
            ..check_round(CheckState::Cancelled, "")
        };
        in_chinese(|| {
            assert_eq!(
                check_text(&sample_view(), &round),
                format!("校验被中断 · {chinese}")
            );
            assert_eq!(event(EventKind::DodCheckInterrupted, &note), chinese);
        });
    }

    #[test]
    fn why_it_needs_the_human_comes_first() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        view.items[0].acceptance = Some("- are retried\n- are logged".to_string());
        view.reviews.insert(1, judged_review());
        let mut review = auto_review(1, AutoReviewStep::Stopped);
        review.stop_cause = Some(StopCause::ReworkLimit);
        review.note = Some("重试按钮在手机上点不到，".repeat(6));
        view.auto_reviews.insert(1, review);

        let panel = panel(&view);
        assert!(
            panel[2].starts_with("auto review: needs you · no "),
            "{panel:#?}"
        );
        // Its further lines are aligned, and the rest follows.
        assert!(
            panel[3].starts_with(&format!("{}不到，", " ".repeat(13))),
            "{panel:#?}"
        );
        assert!(panel[4].starts_with("description: "), "{panel:#?}");

        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events: Vec::new(),
            scroll: Default::default(),
        });
        let overlay = render(&view, 60);
        let at = |text: &str| overlay.find(text).unwrap_or_else(|| panic!("no {text}"));
        assert!(at("Automatic Review") < at("Description"), "{overlay}");
    }

    #[test]
    fn a_finalizer_that_stopped_is_explained_in_both_detail_views() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let mut finalize = pending_finalize(1);
        view.finalizes.insert(1, finalize.clone());
        let screens = |view: &mut BoardView| {
            view.item_detail = None;
            let panel = panel(view);
            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: Vec::new(),
                scroll: Default::default(),
            });
            (panel, render(view, 60))
        };
        let (rows, overlay) = screens(&mut view);
        assert!(rows.concat().contains("finalizing"), "{rows:#?}");
        assert!(!overlay.contains("needs you"), "{overlay}");

        finalize.stopped_at = Some("2026-12-10T00:05:00Z".to_string());
        view.finalizes.insert(1, finalize);
        for (locale, text) in [
            (
                Locale::En,
                "needs you · finalize-s-1 stopped without a result; answer it in its tab",
            ),
            (Locale::Zh, "finalize-s-1没有给出结果就停下了"),
        ] {
            TEST_LOCALE.set(Some(locale));
            let (rows, overlay) = screens(&mut view);
            let squeeze = |text: &str| text.replace(' ', "");
            // Why it needs the human comes first.
            assert!(rows[2].starts_with(&panel_label("finalize")), "{rows:#?}");
            assert!(squeeze(&rows[2]).contains(&squeeze(text)), "{rows:#?}");
            assert!(squeeze(&overlay).contains(&squeeze(text)), "{overlay}");
            for shown in [&rows.concat(), &overlay] {
                assert!(!shown.contains("finalizing"), "{shown}");
                assert!(!squeeze(shown).contains("收尾中"), "{shown}");
            }
        }
    }

    #[test]
    fn what_merge_commits_also_change_is_one_field_of_both_detail_views() {
        let mut view = sample_view();
        view.items[0].status = Status::Done;
        view.selected_col = 5;
        view.show_details = true;
        let files = |count: usize| (1..=count).map(|number| format!("f{number}")).collect();
        let extra = [("1a2b3c4d5e6f", 2), ("2b3c4d5e6f70", 9)].map(|(commit, count)| {
            let command = format!("git -C /demo show --remerge-diff {commit}");
            ExtraChanges::new(commit.to_string(), files(count), command)
        });
        let events = extra.map(|extra| ItemEvent {
            id: 1,
            item_id: 1,
            at: "2026-12-10T00:05:00Z".to_string(),
            kind: EventKind::ExtraChanges.to_string(),
            from_status: None,
            to_status: None,
            note: Some(extra.note().to_string()),
            rework: None,
            edit: None,
            extra_changes: Some(extra),
            from_machine: None,
        });
        for (locale, label, text) in [
            (
                Locale::En,
                "extra files:",
                "1a2b3c4 · f1, f2; 2b3c4d5 · f1, f2, f3, f4, f5, f6, f7, f8 and 1 more",
            ),
            (
                Locale::Zh,
                "额外改动:",
                "1a2b3c4 · f1, f2; 2b3c4d5 · f1, f2, f3, f4, f5, f6, f7, f8，另有 1 个",
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let squeeze = |text: &str| text.replace(' ', "");
            view.item_detail = None;
            view.events.insert(1, Vec::new());
            assert!(!panel(&view).concat().contains(label));
            view.events.insert(1, events.to_vec());
            let rows = panel(&view);
            let fields = rows
                .iter()
                .filter(|row| squeeze(row).contains(&squeeze(label)));
            assert_eq!(fields.count(), 1, "{rows:#?}");
            assert!(
                squeeze(&rows.concat()).contains(&squeeze(text)),
                "{rows:#?}"
            );

            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: events.to_vec(),
                scroll: Default::default(),
            });
            // Its lines are broken, and the board is beside them.
            let overlay = squeeze(&render(&view, 60));
            let (begins, _) = text.split_once(", f3").expect("two commits");
            assert!(overlay.contains(&squeeze(begins)), "{overlay}");
            // The history below says how to look at it.
            assert_eq!(overlay.matches("--remerge-diff").count(), 2, "{overlay}");
        }
    }

    #[test]
    fn a_done_item_shows_its_cycle_time_in_both_detail_views() {
        let mut view = sample_view();
        view.items[0].status = Status::Done;
        view.selected_col = 5;
        view.show_details = true;
        view.cycle_times.insert(1, cycle(68));
        let time = cycle(68);
        let started = format_timestamp(&time.started_at.to_string());
        let finished = format_timestamp(&time.finished_at.to_string());
        for (locale, label, lasted) in [
            (Locale::En, "cycle time:", "1h8m"),
            (Locale::Zh, "周期时间:", "1小时8分钟"),
        ] {
            TEST_LOCALE.set(Some(locale));
            let text = format!("{lasted} · {started} → {finished}");
            let rows = panel(&view);
            assert!(
                rows.iter()
                    .any(|row| row.contains(label) && row.contains(&text)),
                "{locale:?}: {rows:#?}"
            );
            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: Vec::new(),
                scroll: Default::default(),
            });
            let overlay = render(&view, 60);
            let squeezed = overlay.replace(' ', "");
            let expected = text.replace(' ', "");
            assert!(
                squeezed.contains(&label.trim_end_matches(':').replace(' ', "")),
                "{locale:?}: {overlay}"
            );
            assert!(squeezed.contains(&expected), "{locale:?}: {overlay}");
            view.item_detail = None;
        }

        // Only a Done item that is not archived and went through In Progress has it.
        TEST_LOCALE.set(Some(Locale::En));
        for (status, archived, with_time) in [
            (Status::Cancelled, false, true),
            (Status::Done, true, true),
            (Status::Done, false, false),
        ] {
            view.items[0].status = status;
            view.items[0].archived_at = archived.then(|| "2026-12-26T12:00:00Z".to_string());
            if !with_time {
                view.cycle_times.clear();
            }
            assert!(!panel(&view).concat().contains("cycle time"), "{status:?}");
            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: Vec::new(),
                scroll: Default::default(),
            });
            let overlay = render(&view, 60);
            assert!(
                !overlay.contains("cycle time"),
                "{status:?}, {archived}: {overlay}"
            );
            view.item_detail = None;
        }
    }

    #[test]
    fn an_item_in_review_without_a_link_names_its_last_agent_in_both_detail_views() {
        let mut view = sample_view();
        view.agent_kinds.developers.insert(1, "claude".to_string());
        let item = &mut view.items[0];
        (item.workspace_id, item.tab_id) = (None, None);
        (item.pane_id, item.agent_name) = (None, None);
        for (status, column, locale, expected) in [
            (Status::Review, 4, Locale::En, Some("last agent ✳ claude")),
            (Status::Review, 4, Locale::Zh, Some("上一个 Agent ✳ claude")),
            // Nobody works on it.
            (Status::InProgress, 2, Locale::En, None),
        ] {
            TEST_LOCALE.set(Some(locale));
            view.items[0].status = status;
            view.selected_col = column;
            view.item_detail = None;
            let rows = panel(&view).concat();
            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: Vec::new(),
                scroll: Default::default(),
            });
            let overlay = render(&view, 60);
            let squeeze = |text: &str| text.replace([' ', ':', '：'], "");
            for shown in [&rows, &overlay] {
                match expected {
                    Some(text) => assert!(squeeze(shown).contains(&squeeze(text)), "{shown}"),
                    None => assert!(!shown.contains("last agent"), "{shown}"),
                }
                // There is no agent to go to.
                assert!(!shown.contains("pane="), "{shown}");
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn an_agent_that_waits_in_review_is_named_in_both_detail_views() {
        let mut view = sample_view();
        view.items[0].status = Status::Review;
        view.items[0].waiting = Some(waits(AgentRole::Finalizer));
        view.selected_col = 3;
        for (locale, column, who) in [
            (
                Locale::En,
                "Blocked",
                "the Finalizer finalizer-s-1 is Waiting for Approval",
            ),
            (
                Locale::Zh,
                "阻塞",
                "收尾 Agent finalizer-s-1 正在等待你确认",
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            view.item_detail = None;
            let rows = panel(&view).concat();
            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: Vec::new(),
                scroll: Default::default(),
            });
            let overlay = render(&view, 60);
            let squeeze = |text: &str| text.replace(' ', "");
            for shown in [&rows, &overlay] {
                for text in [column, who] {
                    assert!(squeeze(shown).contains(&squeeze(text)), "{text}: {shown}");
                }
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn the_place_in_the_merge_queue_is_in_both_detail_views() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        view.finalizes.insert(1, queued_finalize(1, 2));
        for (locale, text) in [
            (Locale::En, "queued to be merged · 2 ahead"),
            (Locale::Zh, "排队等待合并 · 前面 2 项"),
        ] {
            TEST_LOCALE.set(Some(locale));
            view.item_detail = None;
            let rows = panel(&view);
            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: Vec::new(),
                scroll: Default::default(),
            });
            let overlay = render(&view, 60);
            let squeeze = |text: &str| text.replace(' ', "");
            for shown in [&rows.concat(), &overlay] {
                assert!(squeeze(shown).contains(&squeeze(text)), "{shown}");
                // It has no Finalizer yet.
                let nobody = squeeze(&format!("{text} · "));
                assert!(!squeeze(shown).contains(&nobody), "{shown}");
            }
        }
    }

    #[test]
    fn how_far_an_item_is_prepared_ahead_is_in_both_detail_views() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        for (state, locale, text) in [
            (
                AheadState::Preparing,
                Locale::En,
                "preparing ahead · S-9 is merged first · finalize-s-1",
            ),
            (
                AheadState::Ready,
                Locale::En,
                "prepared ahead · waits until S-9 is merged",
            ),
            (AheadState::Preparing, Locale::Zh, "提前准备 · 先合并 S-9"),
            (AheadState::Ready, Locale::Zh, "已提前准备好 · 等 S-9 合并"),
            (AheadState::Failed, Locale::Zh, "S-9 合并后才算数"),
        ] {
            TEST_LOCALE.set(Some(locale));
            view.finalizes.insert(1, prepared_ahead(1, state));
            view.item_detail = None;
            let rows = panel(&view).concat();
            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: Vec::new(),
                scroll: Default::default(),
            });
            let overlay = render(&view, 90);
            let squeeze = |text: &str| text.replace(' ', "");
            for shown in [&rows, &overlay] {
                assert!(squeeze(shown).contains(&squeeze(text)), "{text}: {shown}");
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn what_a_queued_item_waits_for_is_in_both_detail_views() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let here = queued_start(1, &["S-2"], 0);
        let unmerged = queued_behind(&["S-2"], queued_start(1, &[], 0));
        let there = |is_online, waits_for: &[&str], ahead| {
            queued_on("mini", is_online, queued_start(1, waits_for, ahead))
        };
        for (queued, locale, text) in [
            (
                here.clone(),
                Locale::En,
                "queued to start · waits for S-2 · codex",
            ),
            (here, Locale::Zh, "排队等待启动 · 等 S-2 · codex"),
            (
                there(false, &["S-2"], 0),
                Locale::En,
                "queued to start on mini · waits for S-2 · codex",
            ),
            (
                there(false, &[], 0),
                Locale::Zh,
                "排队等待在 mini 上启动 · 等它上线 · codex",
            ),
            (
                there(true, &[], 2),
                Locale::Zh,
                "排队等待在 mini 上启动 · 等那里有空位，前面 2 项 · codex",
            ),
            (
                unmerged.clone(),
                Locale::En,
                "queued to start · waits for the merge of scrum/demo/s-2 (S-2) into main · codex",
            ),
            (
                unmerged,
                Locale::Zh,
                "排队等待启动 · 等 scrum/demo/s-2（S-2）合并进 main · codex",
            ),
        ] {
            view.queued_starts.insert(1, queued);
            TEST_LOCALE.set(Some(locale));
            view.item_detail = None;
            let rows = panel(&view);
            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: Vec::new(),
                scroll: Default::default(),
            });
            let overlay = render(&view, 60);
            let squeeze = |text: &str| text.replace(' ', "");
            // Why it does not start yet comes before a long description.
            assert!(rows[2].starts_with(&panel_label("start")), "{rows:#?}");
            for shown in [&rows[2], &overlay] {
                assert!(squeeze(shown).contains(&squeeze(text)), "{shown}");
            }
        }
    }

    #[test]
    fn that_the_queue_chooses_the_machine_is_in_both_detail_views() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let waits = queued_start(1, &["S-2"], 0);
        let full = queued_without(Lack::Room, queued_start(1, &[], 1));
        for (queued, locale, machine, start) in [
            (
                queued_anywhere("air", waits.clone()),
                Locale::En,
                "chosen by the queue, now air",
                "queued to start · waits for S-2 · codex",
            ),
            (
                queued_anywhere("air", waits),
                Locale::Zh,
                "由队列选，现在会选 air",
                "排队等待启动 · 等 S-2 · codex",
            ),
            (
                full.clone(),
                Locale::En,
                "chosen by the queue",
                "queued to start · waits until a machine has room, 1 ahead · codex",
            ),
            (
                full,
                Locale::Zh,
                "由队列选",
                "排队等待启动 · 等机器有空位，前面 1 项 · codex",
            ),
        ] {
            view.queued_starts.insert(1, queued);
            TEST_LOCALE.set(Some(locale));
            view.item_detail = None;
            let panel = panel(&view).concat();
            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: Vec::new(),
                scroll: Default::default(),
            });
            let squeeze = |text: &str| text.replace(' ', "");
            for shown in [&panel, &render(&view, 60)] {
                for text in [machine, start] {
                    assert!(squeeze(shown).contains(&squeeze(text)), "{text}: {shown}");
                }
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_report_from_another_machine_is_in_both_detail_views_before_the_item_is_in_review() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let problem = "the report of S-1 from mini has to wait: Herdr is not running";
        for (problem, locale, text) in [
            (
                None,
                Locale::En,
                "arrived from mini, on its way into Review",
            ),
            (None, Locale::Zh, "已从 mini 送到，正在进入评审"),
            (Some(problem), Locale::En, problem),
        ] {
            TEST_LOCALE.set(Some(locale));
            let report = ArrivedReport {
                machine: "mini".to_string(),
                sent_at: "2026-12-28T10:00:00Z".to_string(),
                problem: problem.map(str::to_string),
            };
            view.arrived_reports.insert(1, report);
            view.item_detail = None;
            let rows = panel(&view);
            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: Vec::new(),
                scroll: Default::default(),
            });
            let overlay = render(&view, 100);
            assert!(rows[2].starts_with(&panel_label("report")), "{rows:#?}");
            let squeeze = |text: &str| text.replace(' ', "");
            for shown in [&rows.concat(), &overlay] {
                assert!(squeeze(shown).contains(&squeeze(text)), "{shown}");
            }
        }
    }

    #[test]
    fn a_return_for_a_failed_merge_is_explained_in_both_detail_views() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let mut finalize = pending_finalize(1);
        finalize.state = FinalizeState::Failed;
        finalize.note = Some("2 tests fail".to_string());
        view.finalizes.insert(1, finalize);
        let event = |id, kind: &str, note: &str| ItemEvent {
            id,
            item_id: 1,
            at: format!("2026-12-10T00:0{id}:00Z"),
            kind: kind.to_string(),
            from_status: None,
            to_status: None,
            note: Some(note.to_string()),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        };
        let reason = "The merge into `main` failed:\n2 tests fail";
        let history = [
            event(1, "finalize_failed", "2 tests fail"),
            event(2, "auto_rework_requested", reason),
        ];
        let screens = |view: &mut BoardView, events: &[ItemEvent]| {
            view.item_detail = None;
            view.events.insert(1, events.to_vec());
            let panel = panel(view).join("\n");
            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: events.to_vec(),
                scroll: Default::default(),
            });
            [panel, render(view, 60)].map(|shown| shown.replace(' ', ""))
        };

        view.auto_reviews
            .insert(1, auto_review(1, AutoReviewStep::Returning));
        for shown in screens(&mut view, &history[..1]) {
            for part in ["finalize_failed", "2testsfail", "returningforRework"] {
                assert!(shown.contains(part), "{part} in {shown}");
            }
        }

        // No Rework is left.
        let mut review = auto_review(1, AutoReviewStep::Stopped);
        review.stop_cause = Some(StopCause::ReworkLimit);
        review.note = Some("the merge failed: 2 tests fail".to_string());
        view.auto_reviews.insert(1, review);
        for (locale, why) in [
            (
                Locale::En,
                "needsyou·noautomaticReworkleft;themergefailed:2testsfail",
            ),
            (Locale::Zh, "合并失败：2testsfail"),
        ] {
            TEST_LOCALE.set(Some(locale));
            for shown in screens(&mut view, &history[..1]) {
                assert!(shown.contains(why), "{why} in {shown}");
            }
        }
        TEST_LOCALE.set(Some(Locale::En));

        // Back with its agent, the history has it.
        view.auto_reviews.clear();
        view.finalizes.clear();
        for shown in screens(&mut view, &history) {
            for part in ["auto_rework_requested", "Themergeinto`main`failed"] {
                assert!(shown.contains(part), "{part} in {shown}");
            }
        }
    }

    #[test]
    fn long_criteria_and_notes_are_aligned_in_both_detail_views() {
        for text in LONG_ENTRIES {
            let mut view = sample_view();
            view.selected_col = 1; // Ready column, where the sample item lives
            view.items[0].acceptance = Some(format!("- {text}"));
            let mut review = judged_review();
            review.criteria.truncate(1);
            review.criteria[0].text = text.to_string();
            review.criteria[0].note = Some(text.to_string());
            for width in [80, 104] {
                view.item_detail = None;
                view.reviews.insert(1, review.clone());
                let panel = |frame: &mut ratatui::Frame<'_>| {
                    draw_details(frame, &view, frame.area());
                };
                let (rows, note) = entry_rows(&screen_cells(width, 30, panel), "[x] ");
                assert_wrapped(&rows, text);
                assert_wrapped(&note, text);

                view.item_detail = Some(ItemDetailView {
                    item: view.items[0].clone(),
                    events: Vec::new(),
                    scroll: Default::default(),
                });
                let cells = screen_cells(width, 50, |frame| draw(frame, &view));
                let overlay = entry_rows(&cells, "[x] ");
                assert_wrapped(&overlay.0, text);
                assert_wrapped(&overlay.1, text);

                // Nobody has judged it here.
                view.reviews.clear();
                let cells = screen_cells(width, 50, |frame| draw(frame, &view));
                assert_wrapped(&entry_rows(&cells, "[ ] ").0, text);
            }
        }
    }

    #[test]
    fn a_long_note_of_the_reviewer_is_aligned_in_its_other_places() {
        for text in LONG_ENTRIES {
            let mut view = sample_view();
            view.selected_col = 1; // Ready column, where the sample item lives
            let mut review = judged_review();
            review.criteria.clear();
            review.note = Some(text.to_string());
            view.reviews.insert(1, review);
            view.items[0].acceptance = Some(format!("- {text}"));
            view.events.insert(
                1,
                vec![ItemEvent {
                    id: 1,
                    item_id: 1,
                    at: "2026-12-10T00:01:00Z".to_string(),
                    kind: "review_rejected".to_string(),
                    from_status: None,
                    to_status: None,
                    note: Some(text.to_string()),
                    edit: None,
                    extra_changes: None,
                    from_machine: None,
                    rework: None,
                }],
            );
            for width in [80, 104] {
                let cells = screen_cells(width, 50, |frame| {
                    draw_details(frame, &view, frame.area());
                });
                assert_wrapped(&entry_rows(&cells, "acceptance:  ").0, &format!("- {text}"));
                let verdict = format!("agent rejected · reviewer · {text}");
                assert_wrapped(&entry_rows(&cells, "review:      ").0, &verdict);
                let event = cells
                    .iter()
                    .position(|row| row.concat().contains("review_rejected"));
                let note = &cells[event.expect("the event") + 1..];
                assert_wrapped(&entry_rows(note, "    ").0, text);
            }
        }
    }

    /// Puts a text into one field of the first item.
    type Fill = fn(&mut BoardView, &str);

    const DESCRIPTION: Fill = |view, text| view.items[0].description = Some(text.to_string());
    const REPORT: Fill = |view, text| {
        let report = Completion::Reported {
            event_id: 2,
            at: "2026-12-10T00:01:00Z".to_string(),
            summary: text.to_string(),
        };
        view.completions.insert(1, report);
    };
    const MERGE_NOTE: Fill = |view, text| {
        let mut finalize = pending_finalize(1);
        finalize.state = FinalizeState::Completed;
        finalize.note = Some(text.to_string());
        view.finalizes.insert(1, finalize);
    };

    /// The panel on a screen of `width` columns, and the overlay on another one:
    /// the rows inside their frames.
    fn both_detail_views(fill: Fill, text: &str, width: [u16; 2]) -> [Vec<Vec<String>>; 2] {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        fill(&mut view, text);
        let detail = ItemDetailView {
            item: view.items[0].clone(),
            events: Vec::new(),
            scroll: Default::default(),
        };
        let panel = screen_cells(width[0], 60, |frame| {
            draw_details(frame, &view, frame.area());
        });
        let overlay = screen_cells(width[1], 60, |frame| {
            draw_item_detail(frame, &view, &detail, frame.area());
        });
        [panel, overlay].map(|cells| {
            let inside =
                |row: &Vec<String>| row.split(|cell| cell == "│").nth(1).map(<[_]>::to_vec);
            cells.iter().filter_map(inside).collect()
        })
    }

    #[test]
    fn text_keeps_its_lines_and_indentation_in_both_detail_views() {
        let text = "上传失败时：\n\n- 自动重试三次\n  - 每次重试之前先等待几秒钟，\
                    等待的时间一次比一次长，直到最后一次为止\n\tcargo test\n\n\
                    重试全部失败时，用户能看到失败原因和重试按钮，按钮在手机上也能点到，\
                    而且不会挡住其他内容。\n";
        let further = [
            "",
            "- 自动重试三次",
            "  - 每次重试之前先等待几秒钟，等待的时间一次比",
            "  一次长，直到最后一次为止",
            "    cargo test",
            "",
            "重试全部失败时，用户能看到失败原因和重试按钮，",
            "按钮在手机上也能点到，而且不会挡住其他内容。",
        ];
        for (fill, before) in [
            (DESCRIPTION, "description: "),
            (REPORT, "report:      "),
            (MERGE_NOTE, "finalize:    finalized · finalize-s-1 · "),
        ] {
            // Both have room for 46 columns of text.
            let [panel, overlay] = both_detail_views(fill, text, [61, 60]);
            // An empty row stands before the next section of the overlay.
            for (cells, before, left, gap) in [(panel, before, 13, 0), (overlay, "  ", 2, 1)] {
                let rows = cells.iter().map(|row| row.concat().trim_end().to_string());
                let rows: Vec<String> = rows.collect();
                let first = format!("{before}上传失败时：");
                let at = rows.iter().position(|row| *row == first);
                let at = at.unwrap_or_else(|| panic!("no {first}: {rows:#?}")) + 1;
                let aligned =
                    further.map(|line| format!("{:left$}{line}", "").trim_end().to_string());
                let end = at + aligned.len();
                assert_eq!(rows[at..end], aligned, "{rows:#?}");
                // The line break at the end does not add an empty row.
                assert_ne!(rows[end + gap], "", "{rows:#?}");
            }
        }
    }

    #[test]
    fn long_paragraphs_are_aligned_in_both_detail_views() {
        for text in LONG_ENTRIES {
            for (fill, label, outcome) in [
                (DESCRIPTION, "description: ", ""),
                (REPORT, "report:      ", ""),
                (MERGE_NOTE, "finalize:    ", "finalized · finalize-s-1 · "),
            ] {
                for width in [80, 104] {
                    let [panel, overlay] = both_detail_views(fill, text, [width; 2]);
                    let shown = format!("{outcome}{text}");
                    assert_wrapped(&entry_rows(&panel, label).0, &shown);

                    let start: String = text.chars().take(4).collect();
                    let starts =
                        |row: &Vec<String>| row.concat().starts_with(&format!("  {start}"));
                    let at = overlay.iter().position(starts).expect("the text");
                    assert_wrapped(&entry_rows(&overlay[at..], "  ").0, text);
                }
            }
        }
    }

    #[test]
    fn the_note_of_a_failed_merge_is_shown_once_in_both_detail_views() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let mut finalize = pending_finalize(1);
        finalize.state = FinalizeState::Failed;
        finalize.note = Some("2 tests fail".to_string());
        finalize.finished_at = Some("2026-12-10T00:05:00Z".to_string());
        view.finalizes.insert(1, finalize);
        let failure = |id, at: &str, note: &str| ItemEvent {
            id,
            item_id: 1,
            at: at.to_string(),
            kind: "finalize_failed".to_string(),
            from_status: None,
            to_status: None,
            note: Some(note.to_string()),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        };
        let events = vec![
            failure(1, "2026-12-10T00:01:00Z", "a conflict"),
            failure(2, "2026-12-10T00:05:00Z", "2 tests fail"),
        ];
        view.events.insert(1, events.clone());
        let panel = panel(&view).join("\n");
        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events,
            scroll: Default::default(),
        });
        for shown in [panel, render(&view, 60)] {
            assert!(shown.contains("finalize failed · finalize-s-1"), "{shown}");
            assert_eq!(shown.matches("2 tests fail").count(), 1, "{shown}");
            assert_eq!(shown.matches("a conflict").count(), 1, "{shown}");
        }
    }

    #[test]
    fn the_suggestions_of_an_approval_are_shown_once_and_in_full() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let suggestions = LONG_ENTRIES.map(|text| format!("- {text}")).join("\n");
        let mut review = finished_review(ReviewState::Approved);
        review.note = Some(format!("All good.\n{suggestions}"));
        let event = ItemEvent {
            id: 1,
            item_id: 1,
            at: review.finished_at.clone().expect("a verdict"),
            kind: "review_approved".to_string(),
            from_status: None,
            to_status: None,
            note: review.note.clone(),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        };
        let earlier = ItemEvent {
            at: "2026-12-10T00:01:00Z".to_string(),
            kind: "review_rejected".to_string(),
            note: Some("no tests".to_string()),
            ..event.clone()
        };
        let events = vec![earlier, event];
        view.reviews.insert(1, review);
        view.events.insert(1, events.clone());
        // What wrapping adds is all blank.
        let bare = |text: &str| text.split_whitespace().collect::<String>();
        for overlay in [false, true] {
            let detail = ItemDetailView {
                item: view.items[0].clone(),
                events: events.clone(),
                scroll: Default::default(),
            };
            let cells = screen_cells(80, 90, |frame| match overlay {
                true => _ = draw_item_detail(frame, &view, &detail, frame.area()),
                false => draw_details(frame, &view, frame.area()),
            });
            let rows = cells.iter().map(|row| row.concat().replace('│', " "));
            let shown = bare(&rows.collect::<Vec<_>>().join("\n"));
            assert!(shown.contains("agentapproved·reviewer"), "{shown}");
            for text in LONG_ENTRIES {
                assert_eq!(shown.matches(&bare(text)).count(), 1, "{text}: {shown}");
            }
            assert_eq!(shown.matches("notests").count(), 1, "{shown}");
        }
    }

    #[test]
    fn the_panel_scrolls_to_the_end_of_wrapped_text_and_no_further() {
        let mut view = sample_view();
        view.show_details = true;
        view.selected_col = 1; // Ready column, where the sample item lives
        view.items[0].acceptance = Some(LONG_ENTRIES.map(|text| format!("- {text}")).join("\n"));
        view.items[0].description = Some("long ".repeat(80));
        let screen = |view: &BoardView| -> String {
            let cells = screen_cells(80, 40, |frame| draw(frame, view));
            cells.concat().concat()
        };
        assert!(!screen(&view).contains("herdr 0.9.5"));

        view.scroll_details(i16::MAX);
        assert!(screen(&view).contains("herdr 0.9.5"), "the last line");
        let end = view.details_scroll.get();
        assert!(end < 40, "{end}");
        view.scroll_details(-1);
        screen(&view);
        assert_eq!(view.details_scroll.get(), end - 1);
    }

    #[test]
    fn a_reviewers_verdicts_stand_next_to_the_criteria() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        view.items[0].acceptance = Some("Uploads:\n- are retried\n- are logged".to_string());
        let lines = |view: &BoardView| -> Vec<String> {
            let panel = panel(view).into_iter().skip(3);
            let lines = panel.map(|line| line.trim_end().to_string());
            lines
                .take_while(|line| !line.starts_with("sprint:"))
                .collect()
        };
        // Nobody has judged them: the panel is short and has no marks yet.
        let unjudged = [
            "acceptance:  Uploads:",
            "             - are retried",
            "             - are logged",
        ];
        assert_eq!(lines(&view), unjudged);

        view.reviews.insert(1, judged_review());
        let judged = [
            "acceptance:  1/2",
            "  Uploads:",
            "  [x] are retried",
            "  [!] are logged",
            "      │ no size",
            "review:      agent rejected · reviewer · missing tests",
        ];
        assert_eq!(lines(&view), judged);
        let pane = panel(&view).join("\n");
        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events: Vec::new(),
            scroll: Default::default(),
        });
        let overlay = render(&view, 60);
        assert!(pane.contains("acceptance:  1/2"), "{pane}");
        assert!(overlay.contains("1/2"), "{overlay}");
        for text in [&pane, &overlay] {
            for part in ["Uploads:", "[x] are retried", "[!] are logged", "│ no size"] {
                assert!(text.contains(part), "{part}: {text}");
            }
        }
    }

    #[test]
    fn a_fallback_is_shown_with_its_reason_and_the_local_time_of_the_renewal() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        let shortage = shortage(Some(300));
        let at = format_timestamp(shortage.resets_at.as_deref().expect("a time"));
        let note = shortage.fallback("review-1", "pi").to_string();
        let requested = ItemEvent {
            id: 1,
            item_id: 1,
            at: "2026-12-31T10:00:00Z".to_string(),
            kind: EventKind::ReviewRequested.to_string(),
            from_status: None,
            to_status: None,
            note: Some(note.clone()),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        };
        view.reviews.insert(
            1,
            ItemReview {
                agent_kind: Some("pi".to_string()),
                instead_of: Some(shortage),
                ..finished_review(ReviewState::Pending)
            },
        );
        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events: vec![requested.clone()],
            scroll: Default::default(),
        });

        let why = format!("codex has used 93% of its 5-hour quota, which is renewed at {at}");
        let pane = panel(&view).join("\n");
        assert!(pane.contains(&format!("reviewer (pi) · {why}")), "{pane}");
        // Its lines are shorter.
        let overlay = render(&view, 60);
        for part in ["reviewer (pi) · codex has used 93%", &at] {
            assert!(overlay.contains(part), "{part}: {overlay}");
        }
        assert_eq!(
            note_text(&view, &requested, &note),
            format!("reviewer review-1 is pi, because {why}")
        );
        in_chinese(|| {
            let why = format!("codex 的 5 小时额度已用 93%，{at} 恢复");
            let (text, _) = review_text(&view, 1).expect("a review");
            assert_eq!(text, format!("审核中 · reviewer (pi) · {why}"));
            assert_eq!(
                note_text(&view, &requested, &note),
                format!("审核者 review-1 用的是 pi，因为 {why}")
            );
        });
    }

    #[test]
    fn a_failed_check_is_shown_with_the_end_of_its_output() {
        let mut view = sample_view();
        let item = view.items[0].clone();
        view.selected_col = 1; // Ready column, where the sample item lives
        let without = panel(&view).len();
        let output: Vec<String> = (1..=15).map(|n| format!("output {n}.")).collect();
        let results = [DodCheckResult {
            text: "tests pass".to_string(),
            command: "cargo test".to_string(),
            passed: false,
            exit_code: Some(101),
            output: output.join("\n"),
            commit: Some("0123456789".to_string()),
            machine: None,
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
                ahead: None,
            },
        );
        // The round, the heading, the entry, the command and ten lines.
        assert_eq!(panel(&view).len(), without + 14);

        let screen = |view: &BoardView| -> String {
            let mut terminal = Terminal::new(TestBackend::new(120, 60)).expect("terminal");
            terminal
                .draw(|frame| draw(frame, view))
                .expect("draw should succeed");
            let buffer = terminal.backend().buffer();
            buffer.content().iter().map(|cell| cell.symbol()).collect()
        };
        let pane = panel(&view).join("\n");
        assert!(pane.contains("checks:      checks failed · commit 0123456"));
        assert!(pane.contains("`cargo test` exit 101"));
        assert!(pane.contains("output 15."));
        assert!(!pane.contains("output 5."), "only the last lines");

        view.item_detail = Some(ItemDetailView {
            item,
            events: Vec::new(),
            scroll: Default::default(),
        });
        let overlay = screen(&view);
        assert!(overlay.contains("Definition of Done"));
        assert!(overlay.contains("0/1"), "{overlay}");
        assert!(overlay.contains("│ output 1."), "all there is");
    }

    #[test]
    fn the_history_names_the_fields_that_an_edit_has_changed() {
        for (note, english, chinese) in [
            (
                "changed: points, acceptance",
                Some("changed: points, acceptance"),
                Some("修改了：点数、验收标准"),
            ),
            (
                "changed by an agent: description",
                Some("changed by an agent: description"),
                Some("由 Agent 修改：描述"),
            ),
            // A newer version may know other fields.
            (
                "changed: title, color",
                Some("changed: title, color"),
                Some("修改了：标题、color"),
            ),
            ("fields updated", None, None),
        ] {
            let event = ItemEvent {
                id: 1,
                item_id: 1,
                at: String::new(),
                kind: EventKind::Edited.to_string(),
                from_status: None,
                to_status: None,
                note: Some(note.to_string()),
                edit: None,
                extra_changes: None,
                from_machine: None,
                rework: None,
            };
            let view = sample_view();
            let shown = || {
                let note = view.history_note(&event);
                note.map(|note| note_text(&view, &event, note))
            };
            assert_eq!(shown().as_deref(), english);
            assert_eq!(in_chinese(shown).as_deref(), chinese);
        }
    }

    #[test]
    fn the_history_says_in_chinese_how_many_checks_did_not_run() {
        let event = |note: &str| ItemEvent {
            id: 1,
            item_id: 1,
            at: String::new(),
            kind: EventKind::DodChecked.to_string(),
            from_status: None,
            to_status: None,
            note: Some(note.to_string()),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        };
        for (note, chinese) in [
            (
                "0/4 DoD checks passed on 1a2b3c4; failed: lint clean; not run: 3",
                "完成定义的校验通过 0/4，提交 1a2b3c4；未通过：lint clean；3 条没有运行",
            ),
            (
                "0/4 DoD checks passed; failed: lint clean; not run: 3",
                "完成定义的校验通过 0/4；未通过：lint clean；3 条没有运行",
            ),
            // An older note, without the checks that did not run, reads as before.
            (
                "2/3 DoD checks passed on 1a2b3c4; failed: clippy",
                "完成定义的校验通过 2/3，提交 1a2b3c4；未通过：clippy",
            ),
            (
                "2/2 DoD checks passed on 1a2b3c4",
                "完成定义的校验通过 2/2，提交 1a2b3c4",
            ),
        ] {
            let event = event(note);
            let view = sample_view();
            assert_eq!(
                in_chinese(|| note_text(&view, &event, note)),
                chinese,
                "{note}"
            );
        }
    }

    #[test]
    fn the_history_says_in_chinese_how_long_a_machine_was_offline_before_take_back() {
        let event = |note: &str| ItemEvent {
            id: 1,
            item_id: 1,
            at: String::new(),
            kind: EventKind::TakenBack.to_string(),
            from_status: None,
            to_status: None,
            note: Some(note.to_string()),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        };
        let view = sample_view();
        for (english, chinese) in [
            (
                "taken back from mini, which has been offline for 21m; it goes on elsewhere",
                "从 mini 收回：它已离线 21分钟，转给其他机器接着做",
            ),
            // An event from before has the same English wording, with the units of the header.
            (
                "taken back from mini, which has been offline for 5h 30m; it goes on elsewhere",
                "从 mini 收回：它已离线 5小时，转给其他机器接着做",
            ),
        ] {
            let event = event(english);
            assert_eq!(note_text(&view, &event, english), english);
            assert_eq!(in_chinese(|| note_text(&view, &event, english)), chinese);
        }
    }

    #[test]
    fn a_check_that_did_not_run_is_unverified_in_the_details() {
        let mut view = sample_view();
        let item = view.items[0].clone();
        view.selected_col = 1; // Ready column, where the sample item lives
        let results = [DodCheckResult {
            text: "lint clean".to_string(),
            command: "cargo clippy".to_string(),
            passed: false,
            exit_code: Some(1),
            output: "warning".to_string(),
            commit: Some("0123456789".to_string()),
            machine: None,
        }];
        let entries = [
            DodItem {
                text: "lint clean".to_string(),
                check: Some("cargo clippy".to_string()),
            },
            DodItem {
                text: "tests pass".to_string(),
                check: Some("cargo test".to_string()),
            },
        ];
        let checks = Some(("2026-12-10T00:01:00Z", &results[..]));
        view.dod.insert(
            item.id,
            DodStatus::build(&entries, Enforce::Block, &[], checks),
        );
        let pane = panel(&view).join("\n");
        assert!(pane.contains("[!] lint clean"), "{pane}");
        assert!(pane.contains("[ ] tests pass"), "{pane}");
        let line = pane
            .lines()
            .find(|line| line.contains("tests pass"))
            .expect("the entry");
        assert!(
            !line.contains("check ✓") && !line.contains("check ✗"),
            "{line}"
        );
        assert_eq!(view.dod[&item.id].entries[1].met(), None);
    }

    #[test]
    fn a_failed_check_on_another_machine_shows_the_alias_and_the_real_name() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        view.machine_aliases
            .insert("mini".to_string(), "M6 主机".to_string());
        let results = [DodCheckResult {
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
            .insert(1, DodStatus::build(&entries, Enforce::Block, &[], checks));
        for (locale, expected) in [
            (Locale::En, "`cargo test` failed on M6 主机 (mini)"),
            (Locale::Zh, "`cargo test` 失败，机器：M6 主机 (mini)"),
        ] {
            TEST_LOCALE.set(Some(locale));
            let squeeze = |text: &str| text.replace(' ', "");
            let pane = squeeze(&panel(&view).join("\n"));
            assert!(pane.contains(&squeeze(expected)), "{locale:?}: {pane}");
            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: Vec::new(),
                scroll: Default::default(),
            });
            let overlay = squeeze(&render(&view, 60));
            assert!(
                overlay.contains(&squeeze(expected)),
                "{locale:?}: {overlay}"
            );
            view.item_detail = None;
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn both_detail_views_show_the_machine() {
        let mut view = sample_view();
        view.show_details = true;
        view.selected_col = 1; // Ready column, where the sample item lives
        let detail = |view: &BoardView| ItemDetailView {
            item: view.items[0].clone(),
            events: Vec::new(),
            scroll: Cell::default(),
        };
        let shown = |view: &BoardView| {
            let cells = screen_cells(120, 40, |frame| draw(frame, view));
            let rows: Vec<String> = cells.iter().map(|row| row.concat()).collect();
            rows.join("\n")
        };
        for (locale, label) in [(Locale::En, "machine"), (Locale::Zh, "机器")] {
            TEST_LOCALE.set(Some(locale));
            let row = |view: &BoardView| {
                let shown = shown(view);
                let mut rows = shown.lines().filter(|row| row.contains(label));
                rows.find(|row| row.contains("mini")).map(str::to_string)
            };
            for overlay in [false, true] {
                view.items[0].machine = None;
                view.item_detail = overlay.then(|| detail(&view));
                assert_eq!(row(&view), None, "{label}");
                view.items[0].machine = Some("mini".to_string());
                view.item_detail = overlay.then(|| detail(&view));
                assert!(row(&view).is_some(), "{label}: {}", shown(&view));
                view.machine_aliases
                    .insert("mini".to_string(), "M6 主机".to_string());
                view.item_detail = overlay.then(|| detail(&view));
                let line = row(&view).expect("the machine row");
                assert!(line.contains("M6 主机 (mini)"), "{label}: {line}");
                view.machine_aliases.clear();
            }
            view.item_detail = None;
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn both_detail_views_show_the_steps_once_there_are_any() {
        let mut view = sample_view();
        view.selected_col = 1; // Ready column, where the sample item lives
        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events: Vec::new(),
            scroll: Cell::default(),
        });
        for (locale, label) in [(Locale::En, "steps"), (Locale::Zh, "步骤")] {
            TEST_LOCALE.set(Some(locale));
            let shown = |view: &BoardView| {
                let overlay = screen_cells(120, 60, |frame| draw(frame, view));
                let overlay = overlay.iter().map(|row| row.concat()).collect();
                [panel(view), overlay].map(|rows: Vec<String>| {
                    let row = rows.into_iter().find(|row| row.contains(label));
                    row.map(|row| row.replace([' ', '│'], ""))
                })
            };
            view.steps.clear();
            assert_eq!(shown(&view), [None, None]);
            view.steps.insert(1, Steps { done: 2, total: 5 });
            let expected = [format!("{label}:2/5"), format!("{label}2/5")];
            assert_eq!(shown(&view), expected.map(Some));
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn both_detail_views_show_the_base_branch() {
        let mut view = sample_view();
        view.show_details = true;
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
            view.details_scroll.set(scroll);
            screen(&view).contains("base branch: develop")
        });
        assert!(shown, "details panel");

        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events: Vec::new(),
            scroll: Default::default(),
        });
        assert!(
            screen(&view).contains("base branch  develop"),
            "detail overlay"
        );
    }

    #[test]
    fn the_overlay_shows_the_information_that_only_the_panel_had() {
        let mut view = sample_view();
        view.items[0].status = Status::Blocked;
        view.items[0].blocked_by = Some(BlockedBy::Human);
        view.items[0].parent_id = Some(2);
        view.items[0].due_on = Some("2000-01-01".to_string());
        view.items[0].estimate_minutes = Some(30);
        view.items[0].spent_minutes = Some(20);
        view.items[0].goal_item = true;
        let other = |id, key: &str| {
            let mut item = view.items[0].clone();
            item.id = id;
            item.key = key.to_string();
            item.status = Status::Backlog;
            item.blocked_by = None;
            item.parent_id = None;
            item.due_on = None;
            item.estimate_minutes = None;
            item.spent_minutes = None;
            item.goal_item = false;
            item
        };
        let mut child = other(3, "S-3");
        child.parent_id = Some(1);
        view.items
            .extend([other(2, "S-2"), child, other(4, "S-4"), other(5, "S-5")]);
        view.dependencies.insert(1, vec![4]);
        view.dependencies.insert(5, vec![1]);
        view.not_ready
            .insert(1, vec![Message::new("no description", [])]);
        view.pending
            .insert("S-1".to_string(), PendingOperation::from(SpawnKind::Start));
        view.selected_col = view
            .columns()
            .iter()
            .position(|column| *column == BoardColumn::Status(Status::Blocked))
            .expect("a column");
        let bare = |text: &str| text.replace([' ', ':', '│'], "");
        let shown = |view: &BoardView| {
            let panel = bare(&panel(view).join("\n"));
            let overlay = bare(&overlay_rows(view, &[]).join("\n"));
            [panel, overlay]
        };
        for text in [
            "blockedbyS-4",
            "blocksS-5",
            "parentS-2",
            "childrenS-3",
            "due2000-01-01(overdue)",
            "timeestimate30min·spent20min",
            "goal◎servestheSprintGoal",
            "notreadynodescription",
            "pendingstarting…",
        ] {
            for shown in shown(&view) {
                assert!(shown.contains(text), "{text}: {shown}");
            }
        }

        view.items[0].archived_at = Some("2026-12-26T12:00:00Z".to_string());
        view.show_archived = true;
        view.selected_col = view
            .columns()
            .iter()
            .position(|column| *column == BoardColumn::Archived)
            .expect("the archived column");
        for shown in shown(&view) {
            assert!(shown.contains("archivedyes·Space+Arestores"), "{shown}");
        }
    }

    #[test]
    fn both_detail_views_show_which_stage_of_the_review_is_next() {
        let mut view = sample_view();
        view.selected_col = 4; // Review
        view.items[0].status = Status::Review;
        let shown = |view: &mut BoardView, locale| {
            TEST_LOCALE.set(Some(locale));
            let panel = panel(view).join("\n");
            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: Vec::new(),
                scroll: Default::default(),
            });
            let overlay = render(view, 60);
            view.item_detail = None;
            TEST_LOCALE.set(None);
            // Wide characters take two cells.
            [panel, overlay].map(|text| text.replace(' ', ""))
        };
        let passed = || StageState::Passed(Some("a".to_string()));
        for (checks, review, texts) in [
            (
                StageState::Open,
                StageState::Open,
                ["0/3·next:checks", "0/3·下一步：校验"],
            ),
            (
                passed(),
                StageState::Open,
                ["1/3·next:review", "1/3·下一步：审核"],
            ),
            (
                passed(),
                passed(),
                ["2/3·next:acceptanceandmerge", "2/3·下一步：接受并合并"],
            ),
        ] {
            let stages = ReviewStages {
                checks: Some(checks),
                review: Some(review),
                is_accepted: false,
            };
            view.stages.insert(1, stages);
            view.commits.insert(1, "a".to_string());
            for (locale, label, text) in [
                (Locale::En, "stage", texts[0]),
                (Locale::Zh, "阶段", texts[1]),
            ] {
                let [panel, overlay] = shown(&mut view, locale);
                assert!(panel.contains(&format!("{label}:{text}")), "{panel}");
                assert!(overlay.contains(&format!("{label}{text}")), "{overlay}");
            }
        }
        // As on the card, these are over with a new commit.
        view.commits.insert(1, "b".to_string());
        for text in shown(&mut view, Locale::En) {
            assert!(text.contains("0/3·next:checks"), "{text}");
        }
        view.items[0].status = Status::Blocked;
        view.selected_col = 3;
        for text in shown(&mut view, Locale::En) {
            assert!(!text.contains("next:"), "{text}");
        }
    }

    #[test]
    fn both_detail_views_show_how_much_an_item_in_review_changes() {
        let mut view = sample_view();
        view.selected_col = 4; // Review
        view.items[0].status = Status::Review;
        let shown = |view: &mut BoardView, locale| {
            TEST_LOCALE.set(Some(locale));
            let panel = panel(view).join("\n");
            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: Vec::new(),
                scroll: Default::default(),
            });
            let overlay = render(view, 60);
            view.item_detail = None;
            TEST_LOCALE.set(None);
            // Wide characters take two cells.
            [panel, overlay].map(|text| text.replace(' ', ""))
        };
        let label = |locale| match locale {
            Locale::En => "changes",
            Locale::Zh => "改动",
        };
        for (files, locale, text) in [
            (7, Locale::En, "+131-36in7files"),
            (1, Locale::En, "+131-36in1file"),
            (7, Locale::Zh, "+131-36，7个文件"),
            (1, Locale::Zh, "+131-36，1个文件"),
        ] {
            let mut changes = changes(131, 36);
            changes.files = files;
            view.changes.insert(1, changes);
            let [panel, overlay] = shown(&mut view, locale);
            let label = label(locale);
            assert!(panel.contains(&format!("{label}:{text}")), "{panel}");
            assert!(overlay.contains(&format!("{label}{text}")), "{overlay}");
        }
        view.changes.clear();
        for text in shown(&mut view, Locale::En) {
            assert!(!text.contains("changes"), "{text}");
        }
    }

    #[test]
    fn details_show_event_notes() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.show_details = true;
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
                edit: None,
                extra_changes: None,
                from_machine: None,
                rework: None,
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

    #[test]
    fn the_history_says_which_machine_has_asked_for_a_change() {
        let event = |kind: EventKind, status: Option<[Status; 2]>| ItemEvent {
            id: 1,
            item_id: 1,
            at: "2026-12-10T00:01:00Z".to_string(),
            kind: kind.to_string(),
            from_status: status.map(|[from, _]| from),
            to_status: status.map(|[_, to]| to),
            note: None,
            edit: None,
            extra_changes: None,
            from_machine: Some("mini".to_string()),
            rework: None,
        };
        let accepted = event(EventKind::Moved, Some([Status::Review, Status::Done]));
        let archived = event(EventKind::Archived, None);
        let mut view = sample_view();
        let ends_with = |view: &BoardView, event: &ItemEvent, expected: &str| {
            let line = event_line(view, event).to_string();
            assert!(line.ends_with(expected), "{line}");
        };
        ends_with(&view, &accepted, " review -> done, from mini");
        view.machine_aliases
            .insert("mini".to_string(), "M6 主机".to_string());
        ends_with(&view, &archived, " from M6 主机");
        in_chinese(|| {
            ends_with(&view, &accepted, " -> 完成，来自 M6 主机");
            ends_with(&view, &archived, " 来自 M6 主机");
        });
    }

    /// An `auto_rework_requested` event, with `kind` when the record has one.
    fn rework_event(
        id: i64,
        at: &str,
        note: &str,
        by: ReworkBy,
        kind: Option<ReworkKind>,
        agent_kind: Option<&str>,
    ) -> ItemEvent {
        let event_kind = match by {
            ReworkBy::Human => EventKind::ReworkRequested,
            ReworkBy::AutomaticReview => EventKind::AutoReworkRequested,
        };
        ItemEvent {
            id,
            item_id: 1,
            at: at.to_string(),
            kind: event_kind.to_string(),
            from_status: Some(Status::Review),
            to_status: Some(Status::InProgress),
            note: Some(note.to_string()),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: (kind.is_some() || agent_kind.is_some()).then(|| ReworkDetail {
                kind,
                agent_kind: agent_kind.map(str::to_string),
                commit: None,
            }),
        }
    }

    /// The rows of the overlay, as one string with the border of its frame.
    fn overlay_rows(view: &BoardView, events: &[ItemEvent]) -> Vec<String> {
        let detail = ItemDetailView {
            item: view.items[0].clone(),
            events: events.to_vec(),
            scroll: Default::default(),
        };
        let cells = screen_cells(160, 70, |frame| {
            draw_item_detail(frame, view, &detail, frame.area());
        });
        cells.iter().map(|row| row.concat()).collect()
    }

    #[test]
    fn the_latest_return_comes_before_the_description_in_both_detail_views() {
        let at = "2026-12-26T10:00:00Z";
        let time = format_timestamp(at);
        let older = rework_event(
            1,
            "2026-12-25T09:00:00Z",
            "older reason",
            ReworkBy::AutomaticReview,
            Some(ReworkKind::Checks),
            None,
        );
        let latest = rework_event(
            2,
            at,
            "缺少测试\n第二行",
            ReworkBy::AutomaticReview,
            Some(ReworkKind::Review),
            Some("claude"),
        );
        for (locale, header, section) in [
            (
                Locale::En,
                format!("review · Reviewer Agent claude · {time} · 2nd time"),
                "Rework",
            ),
            (
                Locale::Zh,
                format!("审核未通过 · 审核 Agent claude · {time} · 第 2 次"),
                "返工",
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = sample_view();
            view.items[0].status = Status::InProgress;
            view.items[0].description = Some("The retry.".to_string());
            view.selected_col = view
                .columns()
                .iter()
                .position(|column| *column == BoardColumn::Status(Status::InProgress))
                .expect("a column");
            view.events.insert(1, vec![older.clone(), latest.clone()]);

            let rows = panel(&view);
            let at_row = |needle: &str, starts: bool| -> usize {
                rows.iter()
                    .position(|row| {
                        if starts {
                            row.starts_with(needle)
                        } else {
                            row.contains(needle)
                        }
                    })
                    .unwrap_or_else(|| panic!("no {needle}: {rows:#?}"))
            };
            let rework = at_row(&panel_label("rework"), true);
            let description_at = at_row(&panel_label("description"), true);
            assert!(rework < description_at, "{rows:#?}");
            assert!(rows[rework].contains(&header), "{rows:#?}");
            let reason = at_row("缺少测试", false);
            let second = at_row("第二行", false);
            assert!(rework < reason && reason < description_at, "{rows:#?}");
            assert!(reason != second, "the line break is kept: {rows:#?}");
            assert!(
                rows[second].starts_with(&" ".repeat(13)),
                "the reason stays aligned: {:?}",
                rows[second]
            );
            assert!(at_row("older reason", false) > description_at, "{rows:#?}");

            let cells = overlay_rows(&view, &view.events[&1]);
            let text = cells.join("\n");
            let at = |needle: &str| {
                text.find(needle)
                    .unwrap_or_else(|| panic!("no {needle}: {text}"))
            };
            let section_at = at(section);
            let description = tr("Description");
            assert!(section_at < at(description), "{text}");
            let header_at = cells
                .iter()
                .position(|row| row.contains(&header))
                .unwrap_or_else(|| panic!("no {header}: {text}"));
            assert!(header_at < at(description), "{text}");
            let reason = cells
                .iter()
                .position(|row| row.contains("缺少测试"))
                .expect("the reason");
            let second = cells
                .iter()
                .position(|row| row.contains("第二行"))
                .expect("the second line");
            assert!(reason != second && reason < second, "{text}");
            assert!(at("older reason") > at(description), "{text}");

            // Still there once it is in Review again.
            view.items[0].status = Status::Review;
            view.selected_col = view
                .columns()
                .iter()
                .position(|column| *column == BoardColumn::Status(Status::Review))
                .expect("a column");
            let rows = panel(&view);
            assert!(
                rows.iter()
                    .any(|row| row.starts_with(&panel_label("rework")))
            );

            // Until Done: then it is only in the history.
            let mut done = latest.clone();
            done.id = 3;
            done.kind = EventKind::Moved.to_string();
            done.note = None;
            done.rework = None;
            done.from_status = Some(Status::Review);
            done.to_status = Some(Status::Done);
            let events = vec![older.clone(), latest.clone(), done];
            view.events.insert(1, events.clone());
            let rows = panel(&view);
            assert!(
                rows.iter()
                    .all(|row| !row.starts_with(&panel_label("rework"))),
                "{rows:#?}"
            );
            assert!(rows.iter().any(|row| row.contains("缺少测试")));
            let cells = overlay_rows(&view, &events);
            assert!(cells.iter().all(|row| row.trim() != section), "{cells:#?}");
            assert!(cells.iter().any(|row| row.contains("缺少测试")));
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn the_details_name_who_returned_the_item_and_how_often() {
        let at = "2026-12-26T10:00:00Z";
        let time = format_timestamp(at);
        let cases = [
            (
                ReworkBy::AutomaticReview,
                Some(ReworkKind::Review),
                Some("claude"),
                format!("review · Reviewer Agent claude · {time} · 1st time"),
                format!("审核未通过 · 审核 Agent claude · {time} · 第 1 次"),
            ),
            (
                ReworkBy::AutomaticReview,
                Some(ReworkKind::Checks),
                None,
                format!("checks · automatic checks · {time} · 1st time"),
                format!("校验未通过 · 自动校验 · {time} · 第 1 次"),
            ),
            (
                ReworkBy::AutomaticReview,
                Some(ReworkKind::Merge),
                None,
                format!("merge · Finalizer · {time} · 1st time"),
                format!("合并失败 · 收尾 Agent · {time} · 第 1 次"),
            ),
            (
                ReworkBy::Human,
                Some(ReworkKind::Human),
                None,
                format!("by you · {time} · 1st time"),
                format!("你退回的 · {time} · 第 1 次"),
            ),
            (
                ReworkBy::AutomaticReview,
                None,
                None,
                format!("Automatic Review returned it · {time} · 1st time"),
                format!("自动审核退回 · {time} · 第 1 次"),
            ),
            (
                ReworkBy::Human,
                None,
                None,
                format!("you returned it · {time} · 1st time"),
                format!("你退回 · {time} · 第 1 次"),
            ),
        ];
        for (by, kind, agent_kind, en, zh) in cases {
            for (locale, expected) in [(Locale::En, en), (Locale::Zh, zh)] {
                TEST_LOCALE.set(Some(locale));
                let mut view = sample_view();
                view.items[0].status = Status::InProgress;
                view.selected_col = 2;
                let event = rework_event(1, at, "no tests", by, kind, agent_kind);
                view.events.insert(1, vec![event]);
                let rows = panel(&view);
                let row = rows
                    .iter()
                    .find(|row| row.starts_with(&panel_label("rework")))
                    .unwrap_or_else(|| panic!("no return: {rows:#?}"));
                assert!(row.contains(&expected), "{locale:?} {kind:?}: {row}");
                let cells = overlay_rows(&view, &view.events[&1]);
                assert!(
                    cells.iter().any(|row| row.contains(&expected)),
                    "{locale:?} {kind:?}: {cells:#?}"
                );
            }
        }
        TEST_LOCALE.set(None);
    }
}
