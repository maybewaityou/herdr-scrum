//! The board itself: header, columns and cards.

use std::collections::HashMap;

use jiff::ZonedDateTime;
use jiff::civil::Date;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect, Size};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use super::boards::work_elsewhere;
use super::details::format_timestamp;
use super::glide::{GlidingCard, mark_landed, take_gliding};
use super::help::key_label;
use super::i18n::{
    agent_status_label, cycle_label, fill, lasted_label, rework_kind_label, short_column_names, tr,
    translate, with_waiting_keys,
};
use super::joined::{JoinedLabel, copy_is_current, joined_label, joined_problem};
use super::machines::{chosen_on_card, machine_color, machine_on_card, offline_machines};
use super::marks::{GOAL, MACHINE, MARKED, NEEDS_YOU, REWORK, WAITS, agent_mark, difficulty_mark};
use super::push::{add_push_target, push_labels};
use super::theme::{
    accent, bar_color, dimmed, gray, green, muted_border, muted_text, on_accent, priority_color,
    red, yellow,
};
use super::wrap::{clamped_hanging, clamped_parts, hanging, wrapped};
use super::{
    fit_count, fit_line, pending_label, points_label, selection_style, step_label, translate_in,
};
use crate::domain::machine_choice::Lack;
use crate::domain::{
    AGENT_CHECKING, AGENT_QUEUED, AgentStatus, AheadState, CheckRound, CheckState, Completion,
    CurrentRework, FinalizeState, Item, ItemFinalize, OpenCheck, PreparedAhead, Presence,
    ProgressBar, QueuedStart, ReviewState, SharedBoard, Sprint, SprintProgress, SprintState,
    Status,
};
use crate::tui::app::{
    BoardColumn, BoardView, ColumnNeeds, ColumnScroll, KeyAction, PendingOperation, SpawnKind,
    SprintView, Target, light_phase,
};

/// Fixed two-cell card gutter: one cell for the selection arrow, one for the
/// gap after it, which takes a mark that has no room behind the key. Both selected
/// and unselected rows reserve it, so changing the selection never shifts the card
/// text sideways.
const CARD_GUTTER: &str = "  ";

/// Before the title and the states of a card: two cells more than before its key.
const CARD_INDENT: &str = "    ";

/// A longer title is cut in a column of its own width; an expanded column shows all of it,
/// and so do the details.
const TITLE_ROWS: usize = 2;

/// Narrower columns have the states of a card below its key instead of its title, so
/// that the status of an agent stays on one line and `finalizing` or a date is seldom cut.
const INDENTED_STATES_WIDTH: usize = CARD_INDENT.len() + "finalizing".len();

/// Where the parts of the board are, for drawing and for the mouse alike.
pub(super) struct BoardLayout {
    pub header: Rect,
    /// One area per [`BoardView::visible_columns`], frame included.
    pub columns: Vec<Rect>,
    /// The places on the left and on the right of them for the arrows that lead to the hidden
    /// ones. Empty if the window is wide enough for all columns.
    pub arrows: [Rect; 2],
    /// `None` while the Details panel is hidden; the columns have its rows then.
    pub details: Option<Rect>,
    pub footer: Rect,
}

pub(super) fn board_layout(view: &BoardView, area: Rect) -> BoardLayout {
    /// The least rows of the columns.
    const COLUMNS_LEAST: u16 = 6;
    /// The height of the Details panel when there is room for it.
    const DETAILS_HEIGHT: u16 = 9;
    /// The frame of the panel and at least one row of text in it.
    const DETAILS_LEAST: u16 = 3;

    // The header and the footer keep their rows, also in a very low window.
    let header_height = 3.min(area.height);
    let rest = area.height - header_height;
    let footer_height = 1.min(rest);
    let usable = rest - footer_height;
    // Where the panel would have no row of text while the columns keep their own, it
    // takes no rows at all and the columns have them.
    let details_height = if view.show_details && usable >= COLUMNS_LEAST + DETAILS_LEAST {
        (usable - COLUMNS_LEAST).min(DETAILS_HEIGHT)
    } else {
        0
    };
    let columns_height = usable - details_height;
    let [header, columns, details, footer] = Layout::vertical([
        Constraint::Length(header_height),
        Constraint::Length(columns_height),
        Constraint::Length(details_height),
        Constraint::Length(footer_height),
    ])
    .areas(area);
    view.fit_columns(columns.width, column_needs(view));
    let arrow = Constraint::Length(view.arrow_width());
    let [left, columns, right] =
        Layout::horizontal([arrow, Constraint::Fill(1), arrow]).areas(columns);
    let visible = view.visible_columns();
    let constraints: Vec<Constraint> = match view.expanded_column() {
        // The expanded one takes the rest.
        Some(expanded) => {
            let constraint = |(_, column): &(usize, BoardColumn)| match *column == expanded {
                true => Constraint::Fill(1),
                false => Constraint::Length(view.width_beside_expanded()),
            };
            visible.iter().map(constraint).collect()
        }
        None => vec![Constraint::Ratio(1, visible.len() as u32); visible.len()],
    };
    let columns = Layout::horizontal(constraints).split(columns).to_vec();
    BoardLayout {
        header,
        columns,
        arrows: [left, right],
        details: (view.show_details && details_height > 0).then_some(details),
        footer,
    }
}

/// What each column needs for the longest key on the board and the largest number of items in a
/// title. What the filter hides counts as well, so that the columns stay while it is typed.
fn column_needs(view: &BoardView) -> ColumnNeeds {
    let mut counts: HashMap<BoardColumn, usize> = HashMap::new();
    for item in &view.items {
        *counts.entry(BoardColumn::of(item)).or_default() += 1;
    }
    let columns = view.columns();
    let counts = columns.iter().filter_map(|column| counts.get(column));
    let count = format!(" ({})", counts.max().unwrap_or(&0)).len();
    let first = |column: &BoardColumn| {
        let first = tr(column.label()).chars().next();
        first.map_or(0, |first| Span::raw(first.to_string()).width())
    };
    let first = columns.iter().map(first).max().unwrap_or_default();
    let keys = view.items.iter().map(|item| Span::raw(&item.key).width());
    let key = CARD_GUTTER.len() + keys.max().unwrap_or_default();

    // `least` has `…` and a blank before the number, or a short name of two cells without one.
    let cells = |title: usize| u16::try_from(key.max(title) + 2).unwrap_or(u16::MAX);
    ColumnNeeds {
        least: cells(1 + count),
        named: cells(first + 1 + count),
    }
}

/// Names the view on screen, for the header and status messages.
pub fn sprint_view_label(view: &BoardView) -> String {
    match view.sprint_view {
        SprintView::CurrentWork => tr("Current work").to_string(),
        SprintView::All => tr("All items").to_string(),
        SprintView::Sprint(id) => match view.viewed_sprint() {
            Some(sprint) => fill(
                "Sprint {} ({})",
                &[sprint.name.as_str(), tr(sprint.state.as_str())],
            ),
            None => format!("#{id}"),
        },
    }
}

/// The board and its sprint in the border, and the status line inside. `details_hidden`
/// says that the human asked for the Details panel and the window is too low for it.
pub(super) fn draw_header(frame: &mut Frame, view: &BoardView, area: Rect, details_hidden: bool) {
    let width = usize::from(area.width.saturating_sub(2));
    let mut block = Block::default()
        .borders(Borders::ALL)
        .title(title_line(view, width));
    // Both are in the border, where they take no room from results and errors.
    let mut room = width;
    let mut labels = push_labels(view);
    if let Some(shortest) = labels.pop() {
        let news = match view.new_version {
            true => shortest_new_version(view).width(),
            false => 0,
        };
        let mut labels = labels.into_iter();
        let label = labels.find(|label| label.width() + news <= width);
        let label = fit_line(label.unwrap_or(shortest), width);
        room -= label.width();
        add_push_target(view, area, label.width() as u16);
        block = block.title_bottom(label.right_aligned());
    }
    if view.new_version {
        block = block.title_bottom(new_version_line(view, room));
    }
    let line = status_line(view, width, details_hidden);
    let status = Paragraph::new(fit_line(line, width)).block(block);
    frame.render_widget(status, area);
}

/// Columns of a line that nothing has taken yet.
struct Room(usize);

impl Room {
    /// `text` and `separator` columns next to it, if there is room for `least` columns
    /// of it. It is cut to what there is. If there is not, nothing after it gets any
    /// room either: it matters less.
    fn take(&mut self, text: &str, separator: usize, least: usize) -> Option<String> {
        let room = self.0.saturating_sub(separator);
        if room < least.min(Span::raw(text).width()) {
            self.0 = 0;
            return None;
        }
        let text = fit_line(Line::from(text.to_string()), room);
        self.0 = room - text.width();
        Some(text.to_string())
    }

    fn take_whole(&mut self, text: &str, separator: usize) -> Option<String> {
        self.take(text, separator, usize::MAX)
    }
}

/// How much time a sprint has left.
pub(super) struct SprintDays {
    /// Such as `3d left` or `overdue 2d`.
    pub label: Option<String>,
    /// This is its last day, or it should have ended before.
    pub is_ending: bool,
}

pub(super) fn sprint_days(sprint: &Sprint, today: Date) -> SprintDays {
    let days_left = sprint.days_left(today);
    SprintDays {
        label: match sprint.days_overdue(today) {
            Some(days) => Some(fill("overdue {}d", &[days.to_string()])),
            None => days_left.map(|days| fill("{}d left", &[days.to_string()])),
        },
        is_ending: days_left.is_some_and(|days| days <= 1),
    }
}

/// That other Machines can see a board, and whether something is wrong with that: they wait
/// for a copy of it that could not be sent.
fn shared_label(shared: &SharedBoard) -> (&'static str, bool) {
    match shared.problem {
        None => (tr("shared"), false),
        Some(_) => (tr("shared, copy failed"), true),
    }
}

/// The board, the view and its sprint, in at most `width` columns.
///
/// What waits for the human, the progress of the sprint and the days left have their
/// room first. The others get what is left in this order: the filter and the view, the
/// key that closes an overdue sprint, the names of the sprint and the board, whether the
/// board is shared, the Product Goal, and the dates.
///
/// That a board can only be looked at, and how old its copy is, matters more than all of
/// these. In a window too narrow for both, what it says about a joined board is shown
/// before the days left, in a shorter form if it must; the warning that its copy is not
/// current stays.
///
/// Where the human can change to other boards, the name of this one matters more than
/// that of its sprint, and more than a view that is the usual one.
fn title_line(view: &BoardView, width: usize) -> Line<'static> {
    const SEPARATOR: &str = "  ·  ";
    const DOT: &str = " · ";
    /// Less than this says nothing about a goal or a name.
    const LEAST: usize = 12;
    const LONGEST_GOAL: usize = 48;

    let bold = Style::default().add_modifier(Modifier::BOLD);
    let badge = bold.fg(on_accent()).bg(accent());
    // What waits comes first, because everything after it can be long.
    let mut title = Line::from(vec![Span::styled(" Scrum ", badge), your_turn(view)]);

    let sprint = view.viewed_sprint();
    let today = ZonedDateTime::now().date();
    let active = sprint.filter(|sprint| sprint.state == SprintState::Active);
    let days = active.map(|sprint| sprint_days(sprint, today));
    let overdue = active.and_then(|sprint| sprint.days_overdue(today));
    // An active sprint in its last day gets a warning-coloured header.
    let (mark, sprint_style) = if days.as_ref().is_some_and(|days| days.is_ending) {
        ("⚠ ", bold.fg(yellow()))
    } else {
        ("", Style::default())
    };
    let days = days.and_then(|days| days.label);
    let progress = match sprint {
        Some(_) => view.progress.map(progress_label),
        None => Some(tr("no active sprint").to_string()),
    };
    let facts: Vec<String> = [progress.clone(), days.clone()]
        .into_iter()
        .flatten()
        .collect();

    let taken = [SEPARATOR, mark, &facts.join(DOT), " "];
    let taken: usize = taken.iter().map(|text| Span::raw(*text).width()).sum();

    let filter = if view.filter_mode {
        fill("filter: {}_", &[&view.filter]) + SEPARATOR
    } else if !view.filter.is_empty() {
        fill("filter: {}", &[&view.filter]) + SEPARATOR
    } else {
        String::new()
    };
    let shown = Line::from(vec![
        Span::raw(filter),
        Span::styled(sprint_view_label(view), bold),
    ]);
    const GAP: &str = "  ";
    let between = Span::raw(SEPARATOR).width();
    let dot = Span::raw(DOT).width();
    let has_others = view.boards.iter().any(|board| !board.is_open);
    let is_usual = shown.spans[0].content.is_empty() && view.sprint_view == SprintView::CurrentWork;
    let name = Span::raw(&view.board_name).width();
    let least = if is_usual {
        name.min(LEAST)
    } else {
        shown.width()
    };
    let wanted = [shown.width() + between + name, least].map(|names| taken + names);
    let left = width.saturating_sub(title.width() + GAP.len());
    title.push_span(turns_elsewhere(view, left, wanted));
    title.push_span(GAP);
    let mut room = Room(width.saturating_sub(title.width() + taken));
    let label = view
        .joined
        .as_ref()
        .map(|joined| joined_label(view, joined, view.now));
    let joined = label.as_ref().and_then(|label| {
        let least = name.min(LEAST) + dot;
        let mut texts = label.texts.iter();
        let text = texts.find(|text| Span::raw(*text).width() + least <= room.0)?;
        let style = if label.is_warning {
            bold.fg(yellow())
        } else {
            bold
        };
        Some(Span::styled(room.take_whole(text, dot)?, style))
    });
    if joined.is_none()
        && let Some(label) = &label
    {
        return compact_title_line(
            width,
            title,
            label,
            progress.as_deref(),
            days.as_deref(),
            mark,
            sprint_style,
        );
    }

    let mut board = None;
    let mut before = 0;
    if has_others && is_usual {
        board = room.take(&view.board_name, 0, LEAST);
        before = between;
    }
    let mut shown = if board.is_some() && room.0 < before + shown.width() {
        // Nobody needs a part of the usual.
        Line::default()
    } else {
        let shown = fit_line(shown, room.0);
        room.0 = room.0.saturating_sub(before + shown.width());
        shown
    };
    let close = overdue.filter(|_| view.joined.is_none());
    let close = close.and_then(|_| {
        let key = view.keymap.key(KeyAction::SprintClose)?;
        room.take_whole(&fill("{} to close", &[key]), dot)
    });
    // The view of a sprint names it already.
    let named = sprint.filter(|_| !matches!(view.sprint_view, SprintView::Sprint(_)));
    let name = named.and_then(|sprint| room.take(&sprint.name, dot, LEAST));
    let board = board.or_else(|| room.take(&view.board_name, between, LEAST));
    let shared = view.shared.as_ref().filter(|_| board.is_some());
    let shared = shared.and_then(|shared| {
        let (label, is_failing) = shared_label(shared);
        let style = if is_failing {
            bold.fg(yellow())
        } else {
            Style::default()
        };
        Some(Span::styled(room.take_whole(label, dot)?, style))
    });
    let board = board.map(Span::raw).into_iter();
    let named = board.chain(joined).chain(shared);
    let mut named: Vec<Span> = named.flat_map(|name| [Span::raw(DOT), name]).collect();
    if !named.is_empty() {
        let separator = if shown.width() > 0 { SEPARATOR } else { "" };
        named.push(Span::raw(separator));
        shown.spans.splice(0..0, named.into_iter().skip(1));
    }
    let goal = view.product_goal.as_ref().and_then(|goal| {
        let goal = fit_line(Line::from(format!("◆ {goal}")), LONGEST_GOAL);
        room.take(&goal.to_string(), between, LEAST)
    });
    let dates = sprint.and_then(|sprint| {
        let dates = format!("{} → {}", sprint.starts_on, sprint.ends_on);
        room.take_whole(&dates, dot)
    });

    title.spans.append(&mut shown.spans);
    if let Some(goal) = goal {
        title.push_span(SEPARATOR);
        title.push_span(Span::styled(goal, Style::default().fg(accent())));
    }
    let parts = [name, dates].into_iter().flatten();
    let parts: Vec<String> = parts.chain(facts).chain(close).collect();
    title.push_span(SEPARATOR);
    title.push_span(Span::styled(
        mark.to_string() + &parts.join(DOT),
        sprint_style,
    ));
    title.push_span(" ");
    fit_line(title, width)
}

/// The title of a joined board when the usual layout has no room for its label: what
/// the board says about where it can be changed, and any warning, come first; the
/// progress and then the days left get what is left.
fn compact_title_line(
    width: usize,
    prefix: Line<'static>,
    label: &JoinedLabel,
    progress: Option<&str>,
    days: Option<&str>,
    mark: &'static str,
    sprint_style: Style,
) -> Line<'static> {
    const SEPARATOR: &str = "  ·  ";
    const DOT: &str = " · ";

    let bold = Style::default().add_modifier(Modifier::BOLD);
    let style = if label.is_warning {
        bold.fg(yellow())
    } else {
        bold
    };
    let candidates: &[String] = if label.is_warning && !label.warnings.is_empty() {
        &label.warnings
    } else {
        &label.texts
    };
    let essential = candidates.last().expect("a joined label");
    let dot = Span::raw(DOT).width();
    let separator = Span::raw(SEPARATOR).width();
    let mark_width = Span::raw(mark).width();
    let right_width = |words: &[&str]| -> usize {
        if words.is_empty() {
            return 0;
        }
        let joined: usize = words
            .iter()
            .map(|word| Span::raw(*word).width())
            .sum::<usize>()
            + dot * (words.len() - 1);
        separator + mark_width + joined
    };
    let tries: [Vec<&str>; 4] = [
        [progress, days].into_iter().flatten().collect(),
        progress.into_iter().collect(),
        days.into_iter().collect(),
        Vec::new(),
    ];
    let mut facts: Vec<&str> = Vec::new();
    for try_facts in tries {
        let used = prefix.width() + Span::raw(essential.as_str()).width() + right_width(&try_facts);
        if used <= width {
            facts = try_facts;
            break;
        }
    }
    let room = width.saturating_sub(prefix.width() + right_width(&facts));
    let text = candidates
        .iter()
        .find(|text| Span::raw(text.as_str()).width() <= room)
        .unwrap_or(essential);
    let mut title = prefix;
    title.push_span(Span::styled(text.clone(), style));
    if !facts.is_empty() {
        title.push_span(Span::raw(SEPARATOR));
        title.push_span(Span::styled(
            mark.to_string() + &facts.join(DOT),
            sprint_style,
        ));
    }
    if title.width() < width {
        title.push_span(" ");
    }
    fit_line(title, width)
}

/// Such as `12/40pt`.
pub(super) fn progress_label(progress: SprintProgress) -> String {
    let (template, done, total) = match progress {
        SprintProgress::Points { done, total } => ("{}/{}pt", done, total),
        SprintProgress::Items { done, total } => ("{}/{} items", done, total),
    };
    fill(template, &[done.to_string(), total.to_string()])
}

/// How many items wait for the human, on the whole board, and the key that goes to
/// them. Empty if there are none.
fn your_turn(view: &BoardView) -> Span<'static> {
    let count = view.turns().count();
    if count == 0 {
        return Span::default();
    }
    let count = count.to_string();
    let text = match view.keymap.key(KeyAction::YourTurn) {
        Some(key) => fill("your turn: {} ({})", &[count, key]),
        None => fill("your turn: {}", &[count]),
    };
    let style = Style::default().fg(yellow()).add_modifier(Modifier::BOLD);
    Span::styled(format!("  ⚠ {text}"), style)
}

/// How many items wait for the human on the other boards, and the key that lists them.
/// Empty if there are none.
///
/// It gets shorter where it would not leave the first of `wanted` of the `room` to what
/// follows, and shorter still where that would not even get the second. It is left out
/// before a number in it would be cut.
fn turns_elsewhere(view: &BoardView, room: usize, wanted: [usize; 2]) -> Span<'static> {
    let count = view.turns_elsewhere();
    if count == 0 {
        return Span::default();
    }
    let mut values = vec![count.to_string()];
    let [long, short, shortest] = match view.keymap.key(KeyAction::Boards) {
        Some(key) => {
            values.push(key);
            ["other boards: {} ({})", "others: {} ({})", "+{} ({})"]
        }
        None => ["other boards: {}", "others: {}", "+{}"],
    };
    // The number of this board, if there is one, says what the shortest is about.
    let (before, shortest) = match view.turns().next() {
        Some(_) => (" · ", shortest),
        None => ("  ⚠ ", short),
    };
    let style = Style::default().fg(yellow()).add_modifier(Modifier::BOLD);
    let forms = [long, short, shortest].map(|template| {
        let text = fill(template, &values);
        Span::styled(format!("{before}{text}"), style)
    });
    let mut forms = forms.into_iter().zip([wanted[0], wanted[1], 0]);
    let fits = forms.find(|(form, rest)| form.width() + rest <= room);
    fits.map_or_else(Span::default, |(form, _)| form)
}

/// The board does not restart itself: something in it may not be finished. A narrow
/// pane gets fewer words, but always the key and what to do after it.
fn new_version_line(view: &BoardView, width: usize) -> Line<'static> {
    [
        "New version · press {} and reopen the board",
        "New version: {}, then reopen",
        "New: {}, then reopen",
    ]
    .into_iter()
    .map(|template| news_of_version(view, template))
    .find(|line| line.width() <= width)
    .unwrap_or_else(|| fit_line(shortest_new_version(view), width))
}

/// For a key with a long name: Space.
fn shortest_new_version(view: &BoardView) -> Line<'static> {
    news_of_version(view, "New: {}, reopen")
}

fn news_of_version(view: &BoardView, template: &'static str) -> Line<'static> {
    let style = Style::default().fg(yellow()).add_modifier(Modifier::BOLD);
    let text = fill(template, &[&key_label(view, KeyAction::Quit)]);
    Line::from(Span::styled(format!(" {text} "), style))
}

/// What lies between the parts of the status line.
const STATUS_SEPARATOR: &str = "  ·  ";

/// What the last action came to, then what is true at the moment. The end is
/// lost first if there is not enough room.
///
/// While columns are hidden, because one is expanded or the window is too narrow, they and
/// their numbers are on this line too, after what the last action came to.
fn status_line(view: &BoardView, width: usize, details_hidden: bool) -> Line<'static> {
    // Errors stand out in red so a failed action is not mistaken for the
    // normal item count.
    let style = |is_error| {
        if is_error {
            Style::default().fg(red()).add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        }
    };
    let before = [(view.status.to_string(), style(view.status_is_error))];
    let mut after = Vec::new();
    if !view.marked.is_empty() {
        let count = view.marked.len().to_string();
        after.push((fill("{} marked", &[count]), Style::default().fg(green())));
    }
    after.push((operations(&view.pending), Style::default().fg(yellow())));
    let joined = view.joined.as_ref();
    let problem = joined.and_then(|joined| joined_problem(view, joined));
    after.push((problem.unwrap_or_default().to_string(), style(true)));
    after.push((view.notice.to_string(), style(view.notice_is_error)));
    after.push((offline_machines(view), Style::default().fg(yellow())));
    after.push((work_elsewhere(view), Style::default().fg(yellow())));
    // It stays until somebody corrects the file, so it does not push out what is new.
    let ignored_keys = view.ignored_keys.to_string();
    after.push((ignored_keys, Style::default().fg(yellow())));
    let details = if details_hidden {
        tr("Enter opens details (window too low)").to_string()
    } else {
        String::new()
    };
    after.push((details, Style::default().fg(muted_text())));
    after.push((item_count(view), style(false)));

    let clean = |(text, style): (String, Style)| {
        // An error of Git or the store may have several lines.
        let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
        let text = lines.collect::<Vec<_>>().join(" · ");
        (!text.is_empty()).then_some((text, style))
    };
    let before: Vec<_> = before.into_iter().filter_map(clean).collect();
    let after: Vec<_> = after.into_iter().filter_map(clean).collect();
    // Everything else keeps its room, so what is chosen here fits the line whole and
    // no ellipsis can cut the number of a hidden column.
    let others: Vec<_> = before.iter().chain(&after).cloned().collect();
    let between = Span::raw(STATUS_SEPARATOR).width();
    let room = width.saturating_sub(parts_width(&others) + between);
    let hidden = hidden_columns_label(view, room);
    let hidden = hidden.map(|text| (text, Style::default().fg(gray())));

    let mut spans = Vec::new();
    let parts = before
        .iter()
        .cloned()
        .chain(hidden)
        .chain(after.iter().cloned());
    for (text, style) in parts {
        if !spans.is_empty() {
            spans.push(Span::raw(STATUS_SEPARATOR));
        }
        spans.push(Span::styled(text, style));
    }
    Line::from(spans)
}

/// The terminal columns that `parts` take, with what lies between them on the status
/// line.
fn parts_width(parts: &[(String, Style)]) -> usize {
    let texts = parts
        .iter()
        .map(|(text, _)| Span::raw(text.as_str()).width());
    texts.sum::<usize>() + Span::raw(STATUS_SEPARATOR).width() * parts.len().saturating_sub(1)
}

/// The columns that are not on the screen and how many items they have, such as
/// `hidden: Backlog 3 · Ready 5 · Blocked 1`, in at most `room` terminal columns.
/// Where the whole does not fit, a shorter form keeps the Blocked column if it has items.
fn hidden_columns_label(view: &BoardView, room: usize) -> Option<String> {
    let hidden = view.hidden_columns();
    if hidden.is_empty() {
        return None;
    }
    let count = |index: usize| view.items_in_column(index).len();
    let label =
        |(index, column): (usize, BoardColumn)| format!("{} {}", tr(column.label()), count(index));
    let blocked = hidden
        .iter()
        .copied()
        .find(|(_, column)| *column == BoardColumn::Status(Status::Blocked))
        .filter(|(index, _)| count(*index) > 0);
    let list = hidden
        .iter()
        .copied()
        .map(label)
        .collect::<Vec<_>>()
        .join(" · ");
    let mut forms = vec![fill("hidden: {}", &[list.as_str()])];
    let mut blocked_label = None;
    if let Some((index, column)) = blocked {
        let label = format!("{} {}", tr(column.label()), count(index));
        let others = (hidden.len() - 1).to_string();
        if hidden.len() > 1 {
            forms.push(fill("hidden: {} (+{})", &[label.as_str(), others.as_str()]));
        }
        forms.push(fill("hidden: {}", &[label.as_str()]));
        blocked_label = Some(label);
    }
    // The Blocked column has to stay, even where not even the prefix fits.
    if let Some(label) = &blocked_label {
        forms.push(label.clone());
    }
    let columns = hidden.len().to_string();
    let count_form = if hidden.len() == 1 {
        "hidden: {} column"
    } else {
        "hidden: {} columns"
    };
    forms.push(fill(count_form, &[columns.as_str()]));
    forms
        .into_iter()
        .find(|form| Span::raw(form.as_str()).width() <= room)
}

fn item_count(view: &BoardView) -> String {
    let archived = view.items.iter().filter(|item| item.archived_at.is_some());
    let archived = archived.count();
    let live = view.items.len() - archived;
    if archived > 0 {
        fill(
            "{} items · {} archived",
            &[live.to_string(), archived.to_string()],
        )
    } else {
        fill("{} items", &[live.to_string()])
    }
}

/// What the workers are doing, such as `starting S-1 (running setup)`.
pub(super) fn operations(pending: &HashMap<String, PendingOperation>) -> String {
    let operation = |(key, pending): (&String, &PendingOperation)| {
        if let Some(sent) = &pending.sent {
            return sent.what.to_string();
        }
        let kind = tr(pending.kind.label());
        match pending.step.as_ref().and_then(|(step, _)| step_label(step)) {
            Some(step) => format!("{kind} {key} ({step})"),
            None => format!("{kind} {key}"),
        }
    };
    let mut operations: Vec<String> = pending.iter().map(operation).collect();
    operations.sort_unstable();
    operations.join(", ")
}

pub(super) fn item_key_for_id(view: &BoardView, id: i64) -> Option<&str> {
    view.items
        .iter()
        .find(|item| item.id == id)
        .map(|item| item.key.as_str())
}

/// A card for a column that has `width` cells inside its frame, broken into lines
/// that fit.
#[cfg(test)]
fn card_lines(
    view: &BoardView,
    column: usize,
    row: usize,
    item: &Item,
    width: u16,
) -> Vec<Line<'static>> {
    let selected = column == view.selected_col && row == view.selected_row;
    let expanded = view.is_expanded(column);
    card_lines_in(
        view,
        view.columns()[column],
        expanded,
        selected,
        item,
        width,
    )
}

/// The same for a `column` that the board need not have.
pub(super) fn card_lines_in(
    view: &BoardView,
    column: BoardColumn,
    expanded: bool,
    selected: bool,
    item: &Item,
    width: u16,
) -> Vec<Line<'static>> {
    card_in(view, column, expanded, selected, item, width).lines
}

/// A card as it is drawn.
struct Card {
    lines: Vec<Line<'static>>,
    /// `None` if the light moves over none of it.
    lit: Option<LitBar>,
}

/// The part of a progress bar that the light moves over.
#[derive(Debug, Clone, Copy)]
struct LitBar {
    /// The line of the card.
    line: u16,
    /// How many cells behind [`CARD_INDENT`].
    cells: u16,
}

fn card_in(
    view: &BoardView,
    column: BoardColumn,
    expanded: bool,
    selected: bool,
    item: &Item,
    width: u16,
) -> Card {
    let style = if selected {
        // Its background is up to `draw_columns`, because the lines end with their text.
        Style::default().add_modifier(Modifier::BOLD)
    } else if column.is_dim() {
        dimmed()
    } else {
        Style::default()
    };
    let width = usize::from(width);

    let mut lines = vec![card_heading(view, item, selected, style, width)];
    let indent = Span::styled(CARD_INDENT, style);
    // One colour for all kinds: with more of them, those of the states would not stand out.
    // What is over does not need it.
    let is_over = matches!(
        column,
        BoardColumn::Status(Status::Done | Status::Cancelled) | BoardColumn::Archived
    );
    let kind_style = if is_over { style } else { style.fg(accent()) };
    let kind = Span::styled(tr(item.kind.label()), kind_style);
    // A narrow column leaves it out rather than cut it.
    let kind = Some(kind).filter(|kind| indent.width() + kind.width() <= width);
    let title = Span::styled(item.title.as_str(), style);
    let title = kind.into_iter().chain([title]);
    let title_rows = if expanded { usize::MAX } else { TITLE_ROWS };
    lines.extend(clamped_parts(indent, title, width, title_rows));
    let indent_text = if width < INDENTED_STATES_WIDTH {
        CARD_GUTTER
    } else {
        CARD_INDENT
    };
    let indent = indent_text;
    let machine = item.machine.as_ref();
    let machine = machine.map(|name| {
        let color = machine_color(view, name);
        let text = machine_on_card(view, item, name);
        (MACHINE.symbol, text, color, Pace::Unsaid)
    });
    let machine = machine.or_else(|| {
        let queued = view.queued_starts.get(&item.id)?;
        let (text, color) = chosen_on_card(view, queued)?;
        Some((MACHINE.symbol, text, color, Pace::Unsaid))
    });
    let state = |(mark, text, color, _): StateLine| {
        let style = style.fg(color);
        let first = Span::styled(format!("{indent}{mark}"), style);
        let further = Span::styled(" ".repeat(first.width()), style);
        hanging(first, further, &text, style, width)
    };
    let room = width.saturating_sub(indent.len());
    let rework = card_rework(view, item, room);
    let states = machine
        .into_iter()
        .chain(rework)
        .chain(card_warnings(view, item))
        .chain(card_now(view, item, room))
        .chain(card_agent(view, item, room));
    let states: Vec<StateLine> = states.collect();
    let rounds = card_rounds(view, item, room);
    let is_lit = view.animations && is_under_way(view, states.iter().chain(&rounds));
    lines.extend(states.into_iter().flat_map(state));
    let bar = card_bar(view, item, selected, is_lit, style, width);
    let lit = bar.as_ref().and_then(|(_, lit)| {
        Some(LitBar {
            line: u16::try_from(lines.len()).ok()?,
            cells: u16::try_from((*lit)?).ok()?,
        })
    });
    lines.extend(bar.map(|(line, _)| line));
    let indent = Span::styled(indent, style);
    lines.extend(card_changes(view, item, indent, style, width));
    lines.extend(rounds.into_iter().flat_map(state));
    if expanded {
        lines.extend(card_more_lines(
            view,
            column,
            item,
            indent_text,
            style,
            width,
        ));
    }
    Card { lines, lit }
}

/// A line of a card about the state of its item: the mark, the text, the colour, and what it says
/// about the work.
type StateLine = (&'static str, String, Color, Pace);

/// What a line of a card says about the work on its item. The light on the progress bar goes by
/// this, so that it never says anything else than the words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pace {
    /// Somebody is at work now.
    UnderWay,
    /// It waits for its turn or for the human, whatever else goes on.
    Waits,
    Unsaid,
}

/// Whether the lines of a card say that somebody is at work on its item, and none that it waits.
/// On the board of another Machine nobody knows that once new copies stop coming.
fn is_under_way<'a>(view: &BoardView, mut states: impl Iterator<Item = &'a StateLine>) -> bool {
    let joined = view.joined.as_ref();
    let mut is_at_work = false;
    let waits = states.any(|(_, _, _, pace)| {
        is_at_work |= *pace == Pace::UnderWay;
        *pace == Pace::Waits
    });
    is_at_work && !waits && joined.is_none_or(|joined| copy_is_current(joined, view.now))
}

/// Whether what the board knows of the agent of an item, and of the checks where that is, is how
/// it is now. The news about an agent at another Machine end when that goes offline.
fn agent_is_known(view: &BoardView, item: &Item) -> bool {
    let presence = |name: &str| view.hub.as_ref().map(|hub| hub.presence(name, view.now));
    match view.dispatches.get(&item.id) {
        Some(dispatch) => matches!(
            presence(&dispatch.machine),
            Some(Presence::Here | Presence::Online)
        ),
        // Its agent is on the Main Machine, in this Herdr session or as the copy says. But the card
        // can say that its Machine is offline.
        None => {
            let machine = item.machine.as_deref();
            let machine = machine.filter(|_| item.is_being_worked_on());
            !matches!(machine.and_then(presence), Some(Presence::Offline(_)))
        }
    }
}

/// What a card in an expanded column shows in addition to what every card of its column
/// shows: at most three lines, which differ by the column.
fn card_more_lines(
    view: &BoardView,
    column: BoardColumn,
    item: &Item,
    indent: &str,
    style: Style,
    width: usize,
) -> Vec<Line<'static>> {
    let Some(more) = view.card_more.get(&item.id) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    let row = |label: &'static str, text: &str| more_row(indent, label, text, style, width);
    match column {
        BoardColumn::Status(Status::Backlog | Status::Ready | Status::Cancelled)
        | BoardColumn::Archived => {
            if let Some(text) = &more.description {
                lines.extend(row("description: ", text));
            }
            if let Some(text) = &more.labels {
                lines.extend(row("labels: ", text));
            }
            if let Some(text) = &more.waits_for {
                lines.extend(row("waits for: ", text));
            }
        }
        BoardColumn::Status(Status::InProgress) => {
            if let Some(text) = &more.rework {
                lines.extend(row("rework: ", text));
            }
            if let Some((step, total)) = more.step {
                let text = fill("step {} of {}", &[step.to_string(), total.to_string()]);
                lines.extend(more_rows(indent, "", &text, style, style, width, 1));
            }
            if let Some(text) = &more.acceptance {
                lines.extend(row("acceptance: ", text));
            }
        }
        BoardColumn::Status(Status::Blocked) => {
            if let Some(text) = &more.rework {
                lines.extend(row("rework: ", text));
            }
            if let Some(reason) = &more.blocked {
                let mut message = reason.kind.and_then(|kind| kind.read_note(&reason.note));
                if let Some(message) = &mut message {
                    with_waiting_keys(message, &view.keymap);
                }
                let text = match message {
                    Some(message) => translate(&message),
                    None => reason.note.clone(),
                };
                let rows = if more.rework.is_some() { 2 } else { 3 };
                lines.extend(more_rows(
                    indent,
                    "blocked: ",
                    &text,
                    style.fg(muted_text()),
                    style.fg(yellow()),
                    width,
                    rows,
                ));
            }
        }
        BoardColumn::Status(Status::Review) => {
            if let Some(text) = &more.report {
                lines.extend(row("report: ", text));
            }
            if let Some(text) = &more.review {
                lines.extend(row("review: ", text));
            }
        }
        BoardColumn::Status(Status::Done) => {
            if let Some(text) = &more.report {
                lines.extend(row("report: ", text));
            }
            if let Some(completed) = item.completed_at.as_deref() {
                let time = format_timestamp(completed);
                lines.extend(row("completed: ", &time));
            }
        }
    }
    lines
}

/// One line of what an expanded card shows, or `None` if there is no room for it at all.
fn more_row(
    indent: &str,
    label: &'static str,
    value: &str,
    style: Style,
    width: usize,
) -> Option<Line<'static>> {
    more_rows(
        indent,
        label,
        value,
        style.fg(muted_text()),
        style,
        width,
        1,
    )
    .into_iter()
    .next()
}

/// `label` behind `indent` and `value` after it, in at most `max_rows` lines of at most
/// `width` columns. What continues on another line stays aligned behind the label, and a
/// value that does not fit ends its last line with `…`.
fn more_rows(
    indent: &str,
    label: &'static str,
    value: &str,
    label_style: Style,
    value_style: Style,
    width: usize,
    max_rows: usize,
) -> Vec<Line<'static>> {
    let label = tr(label);
    let first = format!("{indent}{label}");
    let aligned = " ".repeat(Span::raw(first.as_str()).width());
    let first = Span::styled(first, label_style);
    let further = Span::raw(aligned);
    clamped_hanging(
        first,
        further,
        [Span::styled(value.to_string(), value_style)],
        width,
        max_rows,
    )
}

/// How bright the light on a progress bar is at `cell`, from 0 to 1. At `phase`, also from 0 to
/// 1, it is on its way over the first `end` cells. It comes from before the bar and leaves behind
/// the last of these, so that it neither appears nor goes at once.
pub(super) fn light_at(cell: usize, phase: f64, end: usize) -> f64 {
    if cell >= end {
        return 0.0;
    }
    let center = phase * (end as f64 + 8.0) - 4.0;
    (1.0 - (cell as f64 - center).abs() / 3.2).max(0.0)
}

/// How far an item has come, such as `━━━━━━──── 3/5`, as wide as its title can be. If nobody
/// has said that, the bar is empty and has no number. If `is_lit`, a light moves over the first
/// cells of the bar, as many as are returned. It changes nothing but colours.
fn card_bar(
    view: &BoardView,
    item: &Item,
    selected: bool,
    is_lit: bool,
    style: Style,
    width: usize,
) -> Option<(Line<'static>, Option<usize>)> {
    /// A shorter one says nothing that its number does not.
    const LEAST_CELLS: usize = 4;

    let bar = view.progress_bar(item)?;
    let number = match bar {
        ProgressBar::Unknown => String::new(),
        ProgressBar::Done { done, total } => format!("{done}/{total}"),
    };
    let room = width.saturating_sub(CARD_INDENT.len());
    let taken = if number.is_empty() {
        0
    } else {
        number.len() + 1
    };
    let cells = room.saturating_sub(taken);
    let number = Span::styled(number, style.fg(gray()));
    if cells >= LEAST_CELLS {
        let full = bar.full_cells(cells);
        let color = |is_done, light| {
            let color = bar_color(is_done, selected, item.priority, light);
            style.fg(color)
        };
        let lit = is_lit.then(|| bar.light_end(cells));
        let mut spans = vec![Span::styled(CARD_INDENT, style)];
        if let Some(end) = lit {
            let phase = light_phase(view.now);
            spans.extend((0..cells).map(|cell| {
                let is_done = cell < full;
                let light = light_at(cell, phase, end);
                Span::styled(if is_done { "━" } else { "─" }, color(is_done, light))
            }));
        } else {
            spans.push(Span::styled("━".repeat(full), color(true, 0.0)));
            spans.push(Span::styled("─".repeat(cells - full), color(false, 0.0)));
        }
        spans.push(Span::styled(" ".repeat(taken.min(1)), style));
        spans.push(number);
        return Some((Line::from(spans), lit));
    }
    // Never a part of a number.
    let indents = [CARD_INDENT, CARD_GUTTER].into_iter();
    let mut lines =
        indents.map(|indent| Line::from(vec![Span::styled(indent, style), number.clone()]));
    let line = lines.find(|line| !number.content.is_empty() && line.width() <= width)?;
    Some((line, None))
}

/// How much an item in Review changes, such as `diff: +131 -36`, behind `indent`.
fn card_changes(
    view: &BoardView,
    item: &Item,
    indent: Span<'static>,
    style: Style,
    width: usize,
) -> Option<Line<'static>> {
    let changes = view.changes_of(item)?;
    let lines = [changes.added, changes.removed];
    let rounded = lines.map(|lines| match lines {
        ..1000 => lines.to_string(),
        _ => format!("{}k", (lines + 500) / 1000),
    });
    let exact = lines.map(|lines| lines.to_string());
    let label = tr("diff: ");
    // As in the heading, a narrow column gets a shorter form, never a part of a number. It
    // loses what the numbers are before any of their digits.
    let forms = [
        (label, &exact, " "),
        (label, &exact, ""),
        ("", &exact, " "),
        ("", &exact, ""),
        ("", &rounded, ""),
    ];
    let mut forms = forms.into_iter().map(|(label, [added, removed], between)| {
        Line::from(vec![
            indent.clone(),
            Span::styled(label, style.fg(gray())),
            Span::styled(format!("+{added}"), style.fg(green())),
            Span::styled(between, style),
            Span::styled(format!("-{removed}"), style.fg(red())),
        ])
    });
    forms.find(|line| line.width() <= width)
}

/// The first line of a card: its key, its marks, its points and priority, and for how
/// long its current step has gone on, or how long a Done item took in all.
fn card_heading(
    view: &BoardView,
    item: &Item,
    selected: bool,
    style: Style,
    width: usize,
) -> Line<'static> {
    // The arrow occupies the gutter only; the key always starts at the same
    // column, so switching rows cannot shift the card.
    let arrow = if selected { "▸" } else { " " };
    let marks = [
        (view.marked.contains(&item.key), MARKED),
        (has_open_blockers(view, item), WAITS),
        (item.goal_item, GOAL),
    ];
    let marks = marks.into_iter().filter(|(is_shown, _)| *is_shown);
    let marks = marks.map(|(_, mark)| mark);
    let marks: Vec<_> = marks.collect();
    let difficulty = item.difficulty.map(difficulty_mark);

    // A narrow column gets a shorter form, never a part of a number. The time is the
    // first to go if even the shortest form has no room for it.
    let (points, priority) = (points_label(item.points), item.priority_label());
    let bare_points = item.points.map(|points| points.to_string());
    let bare_points = bare_points.as_deref().unwrap_or("-");
    let forms = |time: Option<&str>| {
        let time = |dot| time.map_or(String::new(), |time| format!("{dot}{time}"));
        [
            (format!("  {points} · "), time(" · ")),
            (format!(" {points}·"), time("·")),
            (format!(" {bare_points}·"), time("·")),
        ]
    };
    // A Done item shows its whole cycle time, which no longer changes: with two units
    // while there is room, then with the largest one only. Other cards show the time of
    // their current step.
    let timed: Vec<_> = match view.cycle_time(item) {
        Some(cycle) => {
            let full = cycle_label(cycle.minutes(), false);
            let short = cycle_label(cycle.minutes(), true);
            let short = (short != full).then(|| forms(Some(&short)));
            let full = forms(Some(&full));
            full.into_iter()
                .chain(short.into_iter().flatten())
                .collect()
        }
        None => {
            let time = view.lasted(item).map(lasted_label);
            time.iter().flat_map(|time| forms(Some(time))).collect()
        }
    };
    let only_priority = (" ".to_string(), String::new());
    let meta = timed.into_iter().chain(forms(None)).chain([only_priority]);
    // Nobody has to look for what is urgent among items that are finished with.
    let is_over =
        item.archived_at.is_some() || matches!(item.status, Status::Done | Status::Cancelled);
    let color = if is_over {
        gray()
    } else {
        priority_color(item.priority)
    };
    let metas: Vec<Line<'static>> = meta
        .map(|(before, after)| {
            Line::from(vec![
                Span::styled(before, style.fg(gray())),
                Span::styled(priority.clone(), style.fg(color)),
                Span::styled(after, style.fg(gray())),
            ])
        })
        .collect();

    let build = |show_difficulty: bool| -> (Line<'static>, bool) {
        let mut heading = Line::from(vec![
            Span::styled(format!("{arrow} "), style.fg(accent())),
            Span::styled(item.key.clone(), style.fg(accent())),
        ]);
        let shown_difficulty = difficulty.filter(|_| show_difficulty);
        let marks = marks.iter().copied().chain(shown_difficulty);
        heading.extend(marks.map(|mark| mark.behind(style)));
        let room = width.saturating_sub(heading.width());
        let meta = metas.iter().find(|meta| meta.width() <= room).cloned();
        let has_meta = meta.is_some();
        if let Some(meta) = meta {
            heading.extend(meta);
        }
        (heading, has_meta)
    };

    // Where the priority does not fit next to the difficulty mark, the mark gives way
    // to it. If the priority has no room without the mark either, the mark stays.
    let mut heading = match difficulty {
        None => build(false).0,
        Some(_) => {
            let (with_difficulty, has_meta) = build(true);
            if has_meta {
                with_difficulty
            } else {
                let (without_difficulty, has_meta) = build(false);
                if has_meta {
                    without_difficulty
                } else {
                    with_difficulty
                }
            }
        }
    };
    let key = CARD_GUTTER.len() + Span::raw(&item.key).width();
    if heading.width() > width && width < key + 3 {
        // Not even the first mark has room behind the key next to the `…` for the others, so
        // it takes the gap before the key, which stays where it is.
        let mut marks = marks.into_iter();
        let gap = marks.next().map(|mark| mark.alone(style));
        heading = Line::from(vec![
            Span::styled(arrow, style.fg(accent())),
            gap.unwrap_or_else(|| Span::styled(" ", style)),
            Span::styled(item.key.clone(), style.fg(accent())),
        ]);
        // `…` right behind the key would look like the end of a longer one.
        if width == key + 2 {
            heading.extend(marks.chain(difficulty).map(|mark| mark.behind(style)));
        }
    }
    fit_line(heading, width)
}

fn has_open_blockers(view: &BoardView, item: &Item) -> bool {
    let is_open = |id: &i64| {
        let blocker = view.items.iter().find(|item| item.id == *id);
        blocker.is_some_and(|blocker| {
            blocker.archived_at.is_none()
                && !matches!(blocker.status, Status::Done | Status::Cancelled)
        })
    };
    let blockers = view.dependencies.get(&item.id);
    blockers.is_some_and(|blockers| blockers.iter().any(is_open))
}

/// An agent on a card, as marks and texts for `room` columns: of what kind it is and, if that
/// is known, what it is doing. If both are too long for one line, each has its own, because
/// neither is ever cut. `None` if there is no room for the kind.
fn agent_lines(
    kind: &str,
    status: Option<&str>,
    room: usize,
) -> Option<Vec<(&'static str, String)>> {
    let fits = |mark: &str, text: &str| Span::raw(mark).width() + Span::raw(text).width() <= room;
    let mut marks = [agent_mark(kind), ""].into_iter();
    let mark = marks.find(|mark| fits(mark, kind))?;
    let Some(status) = status else {
        return Some(vec![(mark, kind.to_string())]);
    };
    let on_one_line = [" · ", "·"].map(|dot| format!("{kind}{dot}{status}"));
    if let Some(text) = on_one_line.into_iter().find(|text| fits(mark, text)) {
        return Some(vec![(mark, text)]);
    }
    let mut lines = vec![(mark, kind.to_string())];
    let below = ["  ", ""].into_iter().find(|blank| fits(blank, status));
    lines.extend(below.map(|blank| (blank, status.to_string())));
    Some(lines)
}

/// The line that says an item was returned for Rework, in In Progress and Blocked.
/// It is red like a rejected review, not yellow: the agent is at work on it, and
/// nothing is asked of the human. It does not say that somebody is at work.
fn card_rework(view: &BoardView, item: &Item, room: usize) -> Option<StateLine> {
    if item.archived_at.is_some() || !matches!(item.status, Status::InProgress | Status::Blocked) {
        return None;
    }
    let current = view.reworks.get(&item.id)?;
    let room = room.saturating_sub(Span::raw(REWORK.symbol).width());
    Some((
        REWORK.symbol,
        rework_label(current, room),
        red(),
        Pace::Unsaid,
    ))
}

/// What a card says after `↩`: the count from the second return on and, while there
/// is room, why it came back. In a narrow column the reason goes first, then the
/// words get shorter, but no form cuts the count. An old record without a kind says
/// no reason.
fn rework_label(current: &CurrentRework, room: usize) -> String {
    let count = current.count;
    let reason = current.latest.kind.map(rework_kind_label);
    let number = count.to_string();
    let (full, bare, short) = match (count, reason) {
        (1, Some(kind)) => (
            fill("returned · {}", &[kind]),
            tr("returned").to_string(),
            tr("rework").to_string(),
        ),
        (1, None) => {
            let bare = tr("returned").to_string();
            (bare.clone(), bare, tr("rework").to_string())
        }
        (_, Some(kind)) => (
            fill("returned {}× · {}", &[number.as_str(), kind]),
            fill("returned {}×", &[&number]),
            fill("{}×", &[&number]),
        ),
        (_, None) => {
            let bare = fill("returned {}×", &[&number]);
            (bare.clone(), bare, fill("{}×", &[&number]))
        }
    };
    fitting_form(room, [full, bare, short])
}

/// What a card says right below its title, before anything else: what needs the
/// human, where a long card is least likely to be cut off.
fn card_warnings(view: &BoardView, item: &Item) -> Vec<StateLine> {
    const WARNING: &str = NEEDS_YOU.symbol;
    let mut states = Vec::new();

    if let Some(wait) = item.agent_wait() {
        let role = tr(wait.role.label());
        // On the board of another Machine, the key leads nowhere.
        let key = view.keymap.key(KeyAction::Focus);
        let text = match key.filter(|_| view.joined.is_none() && wait.machine.is_none()) {
            Some(key) => fill("{} waits for you: {}", &[role, &key]),
            None => fill("{} waits for you", &[role]),
        };
        states.push((WARNING, text, yellow(), Pace::Waits));
    }
    let auto_review = view.auto_review(item);
    // It says so once, whatever else needs the human.
    if let Some(review) = auto_review.filter(|review| !review.needs_process()) {
        let text = match review.waiting_agent() {
            Some(waiting) => {
                let focus = view.keymap.label(KeyAction::Focus);
                let then = KeyAction::for_assignment(waiting.assignment);
                let then = view.keymap.label(then);
                fill(
                    "{} waits for you in {}: {}, then {}",
                    &[
                        waiting.agent.as_str(),
                        waiting.repo_name(),
                        focus.as_str(),
                        then.as_str(),
                    ],
                )
            }
            None => tr(review.step.label()).to_string(),
        };
        states.push((WARNING, text, yellow(), Pace::Waits));
    } else if let Some(finalize) = view.stopped_finalize(item) {
        let text = tr(finalize.label()).to_string();
        states.push((WARNING, text, yellow(), Pace::Waits));
    }
    // These two say what is missing. Its agent can be at that already.
    if view.completions.get(&item.id) == Some(&Completion::Missing) {
        let text = tr("no report").to_string();
        states.push((WARNING, text, yellow(), Pace::Unsaid));
    }
    if view.not_ready.contains_key(&item.id) {
        let text = tr("not ready").to_string();
        states.push((WARNING, text, yellow(), Pace::Unsaid));
    }
    states
}

/// What a card in Review is doing or waiting for now: its review, the merge or the
/// merge queue, the step that this board is starting, the checks, or what Automatic
/// Review is doing. It comes right below what needs the human, and before the agent,
/// so that a card cut off at the bottom still shows it. Completed checks and a verdict
/// stay at the end of [`card_rounds`], where the bar already shows them.
///
/// Another kind of waiting line, such as queued checks, belongs here as a branch of
/// its own. `room` is what a line has behind its indent.
fn card_now(view: &BoardView, item: &Item, room: usize) -> Vec<StateLine> {
    if !item.is_in_review() {
        return Vec::new();
    }
    let mut states = Vec::new();

    let review = view.review(item.id);
    if let Some(review) = review.filter(|round| round.state == ReviewState::Pending) {
        let label = tr(review.state.label());
        let reviewer = view.agent_kinds.reviewers.get(&item.id);
        let reviewer = reviewer.and_then(|kind| agent_lines(kind, Some(label), room));
        let lines = reviewer.unwrap_or_else(|| vec![("", label.to_string())]);
        let lines = lines.into_iter();
        states.extend(lines.map(|(mark, text)| (mark, text, yellow(), Pace::UnderWay)));
    }
    let finalize = view.finalize(item.id);
    if let Some(round) = finalize.filter(|round| round.is_open()) {
        let text = match round.state {
            FinalizeState::Queued => merge_queue_label(round, room),
            _ => tr(round.label()).to_string(),
        };
        let color = match round.state {
            FinalizeState::Queued if !round.is_starting() && !is_prepared_now(round) => {
                muted_text()
            }
            _ => yellow(),
        };
        // While it is Prepared Ahead, a Finalizer is at work, but it is still in the queue.
        let pace = if round.has_stopped() || round.is_queued() && !round.is_starting() {
            Pace::Waits
        } else {
            Pace::UnderWay
        };
        states.push(("", text, color, pace));
    }
    // Worker operation in flight for this item, shown before SQLite knows
    // about it (herdr may take seconds to create the tab and boot the agent).
    if let Some(pending) = view.pending.get(&item.key) {
        // Once SQLite records the open review/finalize round, its own badge
        // already says the same thing, or more. Keep the optimistic line only until
        // then, so the card never shows "finalizing" twice.
        let already_shown = match pending.kind {
            SpawnKind::Finalize => finalize.is_some_and(ItemFinalize::is_open),
            SpawnKind::Review => review.is_some_and(|review| review.state == ReviewState::Pending),
            SpawnKind::Start
            | SpawnKind::Dispatch
            | SpawnKind::Rework
            | SpawnKind::Prompt
            | SpawnKind::Change => false,
        };
        if !already_shown {
            let pace = match pending.kind {
                SpawnKind::Review | SpawnKind::Finalize => Pace::UnderWay,
                SpawnKind::Start
                | SpawnKind::Dispatch
                | SpawnKind::Rework
                | SpawnKind::Prompt
                | SpawnKind::Change => Pace::Unsaid,
            };
            states.push(("", pending_label(pending), yellow(), pace));
        }
    }
    // Its agent waits for them, and the line about that says so already.
    if let Some(ahead) = view.checks_ahead(item.id) {
        let text = check_queue_label(ahead, room);
        states.push(("", text, muted_text(), Pace::Waits));
    } else if let Some(round) = view
        .checks
        .get(&item.id)
        .filter(|_| !waits_for_checks(view, item))
        .filter(|round| matches!(round.state, CheckState::Pending | CheckState::Running))
    {
        let text = tr(round.label()).to_string();
        states.push(("", text, check_color(round), Pace::UnderWay));
    } else {
        states.extend(checks_elsewhere(view, item));
    }
    let auto_review = view.auto_review(item);
    if let Some(review) = auto_review.filter(|review| review.needs_process()) {
        let text = tr(review.step.label()).to_string();
        states.push(("", text, yellow(), Pace::UnderWay));
    }
    states
}

/// The agent of an item and what it is doing. While the item waits in the Merge Queue
/// its `idle` says no more than the line above, and is left out; the same holds for
/// `queued` or `checking` while that line already shows the Check Queue.
fn card_agent(view: &BoardView, item: &Item, room: usize) -> Vec<StateLine> {
    let mut states = Vec::new();
    // Its name is in the details: it repeats the board and the key.
    let raw_status = view.agent_status.get(&item.id).map(String::as_str);
    let queued_merge =
        item.is_in_review() && view.finalize(item.id).is_some_and(ItemFinalize::is_queued);
    let queued_checks = item.is_in_review() && view.checks_ahead(item.id).is_some();
    let status = raw_status.filter(|status| {
        !(queued_merge && *status == "idle")
            && !(queued_checks && matches!(*status, AGENT_CHECKING | AGENT_QUEUED))
    });
    let color = match status.map(AgentStatus::parse) {
        _ if status == Some(AGENT_CHECKING) => yellow(),
        Some(AgentStatus::Working) => green(),
        Some(AgentStatus::Blocked) => yellow(),
        Some(AgentStatus::Done | AgentStatus::Idle | AgentStatus::Other(_)) | None => gray(),
    };
    let pace = match status.map(AgentStatus::parse) {
        _ if status == Some(AGENT_QUEUED) => Pace::Waits,
        Some(AgentStatus::Blocked) => Pace::Waits,
        Some(AgentStatus::Working) if agent_is_known(view, item) => Pace::UnderWay,
        _ if status == Some(AGENT_CHECKING) && agent_is_known(view, item) => Pace::UnderWay,
        _ => Pace::Unsaid,
    };
    let is_worked_on = item.archived_at.is_none()
        && matches!(
            item.status,
            Status::InProgress | Status::Blocked | Status::Review
        );
    let kind = view.agent_kinds.developers.get(&item.id);
    let agent = kind.filter(|_| is_worked_on).and_then(|kind| {
        // Herdr can also say that it does not know.
        let known = status.filter(|status| *status != "unknown");
        agent_lines(kind, known.map(agent_status_label), room)
    });
    match (agent, status) {
        (Some(lines), _) => {
            let lines = lines.into_iter();
            states.extend(lines.map(|(mark, text)| (mark, text, color, pace)));
        }
        (None, Some(status)) => {
            states.push(("● ", agent_status_label(status).to_string(), color, pace));
        }
        (None, None) => {}
    }
    states
}

/// Whether the agent of an item has ended its turn only until the checks are through.
fn waits_for_checks(view: &BoardView, item: &Item) -> bool {
    let status = view.agent_status.get(&item.id);
    status.is_some_and(|status| status == AGENT_CHECKING)
}

/// That the checks of an item run at another Machine, unless the line about its agent says so.
fn checks_elsewhere(view: &BoardView, item: &Item) -> Option<StateLine> {
    let checks = view.checks_elsewhere(item.id)?;
    let pace = match checks {
        OpenCheck::Queued { .. } => Pace::Waits,
        OpenCheck::Running if agent_is_known(view, item) => Pace::UnderWay,
        OpenCheck::Running => Pace::Unsaid,
    };
    let line = || ("", tr(checks.label()).to_string(), yellow(), pace);
    (!waits_for_checks(view, item)).then(line)
}

/// What a card says at its end, in the same form: the checks, the review, the merge and the
/// dates.
fn card_rounds(view: &BoardView, item: &Item, room: usize) -> Vec<StateLine> {
    let mut states = Vec::new();

    // A verdict describes the Review column, not the item forever. Once the
    // item leaves Review (changes requested, blocked, accepted, cancelled) the
    // badge is stale; the round itself stays in `item review show` history.
    let review = view.review(item.id);
    if let Some(review) = review
        && item.status == Status::Review
        && review.state != ReviewState::Cancelled
        && !(item.is_in_review() && review.state == ReviewState::Pending)
    {
        let color = match review.state {
            ReviewState::Pending => yellow(),
            ReviewState::Approved => green(),
            ReviewState::Rejected => red(),
            ReviewState::Cancelled => muted_text(),
        };
        let label = tr(review.state.label());
        let reviewer = view.agent_kinds.reviewers.get(&item.id);
        let reviewer = reviewer
            .filter(|_| review.is_pending())
            .and_then(|kind| agent_lines(kind, Some(label), room));
        let lines = reviewer.unwrap_or_else(|| vec![("", label.to_string())]);
        let lines = lines.into_iter();
        states.extend(lines.map(|(mark, text)| (mark, text, color, Pace::Unsaid)));
    }
    let finalize = view.finalize(item.id);
    if let Some(finalize) = finalize
        && finalize.state != FinalizeState::Cancelled
        && !(item.is_in_review() && finalize.is_open())
    {
        let color = match finalize.state {
            FinalizeState::Queued => muted_text(),
            FinalizeState::Pending => yellow(),
            FinalizeState::Completed => green(),
            FinalizeState::Failed => red(),
            FinalizeState::Cancelled => muted_text(),
        };
        states.push(("", merge_label(finalize), color, Pace::Unsaid));
    }
    // While this board starts it, the operation below says how far that is.
    let queued = view.queued_starts.get(&item.id);
    if let Some(queued) = queued.filter(|_| !view.pending.contains_key(&item.key)) {
        let (color, pace) = if queued.is_starting() {
            (yellow(), Pace::Unsaid)
        } else {
            (gray(), Pace::Waits)
        };
        states.push(("", start_label(view, queued), color, pace));
    }
    // Worker operation in flight for this item, shown before SQLite knows
    // about it (herdr may take seconds to create the tab and boot the agent).
    if let Some(pending) = view.pending.get(&item.key) {
        // Once SQLite records the open review/finalize round, its own badge
        // already says the same thing, or more. Keep the optimistic line only until
        // then, so the card never shows "finalizing" twice.
        let already_shown = match pending.kind {
            SpawnKind::Finalize => finalize.is_some_and(ItemFinalize::is_open),
            SpawnKind::Review => review.is_some_and(|review| review.state == ReviewState::Pending),
            SpawnKind::Start
            | SpawnKind::Dispatch
            | SpawnKind::Rework
            | SpawnKind::Prompt
            | SpawnKind::Change => false,
        };
        if !already_shown && !item.is_in_review() {
            states.push(("", pending_label(pending), yellow(), Pace::Unsaid));
        }
    }
    if let Some(due) = &item.due_on {
        let is_open =
            item.archived_at.is_none() && !matches!(item.status, Status::Done | Status::Cancelled);
        let (text, color) = due_state(due, is_open, ZonedDateTime::now().date());
        states.push(("", text, color, Pace::Unsaid));
    }
    if view.marks_sprint(item) {
        let text = tr("this sprint").to_string();
        states.push(("", text, accent(), Pace::Unsaid));
    }
    // Its agent waits for them, and the line about that says so already.
    let round = view.checks.get(&item.id);
    if let Some(ahead) = view.checks_ahead(item.id) {
        if !item.is_in_review() {
            let text = check_queue_label(ahead, usize::MAX);
            states.push(("", text, muted_text(), Pace::Waits));
        }
    } else if let Some(round) = round.filter(|_| !waits_for_checks(view, item)) {
        let active = matches!(round.state, CheckState::Pending | CheckState::Running);
        if !(item.is_in_review() && active) {
            let text = tr(round.label()).to_string();
            let pace = if active { Pace::UnderWay } else { Pace::Unsaid };
            states.push(("", text, check_color(round), pace));
        }
    } else if !item.is_in_review() {
        states.extend(checks_elsewhere(view, item));
    }
    let auto_review = view.auto_review(item);
    if let Some(review) = auto_review.filter(|review| review.needs_process())
        && !item.is_in_review()
    {
        let text = tr(review.step.label()).to_string();
        states.push(("", text, yellow(), Pace::UnderWay));
    }
    states
}

/// [`ItemFinalize::standing`] in fewer words. In a window that is 170 columns wide, a card
/// has 22 of them for a state. This and the next two fit into one line there.
fn merge_label(round: &ItemFinalize) -> String {
    merge_queue_label(round, usize::MAX)
}

/// Whether a Finalizer is at work for an item in the Merge Queue, although it is not its turn.
fn is_prepared_now(round: &ItemFinalize) -> bool {
    let prepared = round.waits_prepared().map(|prepared| prepared.state);
    matches!(prepared, Some(AheadState::Starting | AheadState::Preparing))
}

/// [`PreparedAhead::standing`] in as many words as fit into `room` cells.
fn prepared_ahead_label(prepared: &PreparedAhead, room: usize) -> String {
    let after = [prepared.after.as_str()];
    let forms = match prepared.state {
        AheadState::Ready => [
            fill("prepared ahead · waits for {}", &after),
            fill("prepared · after {}", &after),
            tr("prepared").to_string(),
        ],
        AheadState::Failed => [
            fill("prepare failed · after {}", &after),
            fill("prepare failed · {}", &after),
            tr("prepare failed").to_string(),
        ],
        _ => [
            fill("preparing ahead · after {}", &after),
            fill("preparing ahead · {}", &after),
            tr("preparing ahead").to_string(),
        ],
    };
    fitting_form(room, forms)
}

/// What a Merge Queue card says in a column with `room` cells behind its indent: the
/// full label if it fits, then shorter forms, such as `merge · 2 ahead` and `merge +2`
/// (in Chinese `合并 · 前面 2 项` and `合并 +2`). No form cuts the number of items ahead.
fn merge_queue_label(round: &ItemFinalize, room: usize) -> String {
    if round.is_starting() {
        return tr(round.label()).to_string();
    }
    if let Some(prepared) = round.waits_prepared() {
        return prepared_ahead_label(prepared, room);
    }
    match round.ahead {
        Some(0) => fitting_form(
            room,
            [
                tr("merge queue · next").to_string(),
                tr("merge · next").to_string(),
                tr("merge next").to_string(),
                tr("merge").to_string(),
            ],
        ),
        Some(ahead) => {
            let ahead = ahead.to_string();
            fitting_form(
                room,
                [
                    fill("merge queue · {} ahead", &[ahead.as_str()]),
                    fill("merge · {} ahead", &[ahead.as_str()]),
                    fill("merge +{}", &[ahead.as_str()]),
                ],
            )
        }
        None => tr(round.label()).to_string(),
    }
}

/// What a Check Queue card says in a column with `room` cells behind its indent: the
/// full label if it fits, then shorter forms, such as `check · 2 ahead` and `check +2`
/// (in Chinese `校验 · 前面 2 项` and `校验 +2`). No form cuts the number.
fn check_queue_label(ahead: u32, room: usize) -> String {
    let ahead = ahead.to_string();
    fitting_form(
        room,
        [
            fill("check queue · {} ahead", &[ahead.as_str()]),
            fill("check · {} ahead", &[ahead.as_str()]),
            fill("check +{}", &[ahead.as_str()]),
        ],
    )
}

/// The first of `forms` that fits into `room` columns, or the shortest if none does.
/// The forms go from the longest to the shortest, and none cuts a number.
fn fitting_form(room: usize, forms: impl IntoIterator<Item = String>) -> String {
    let mut last = String::new();
    for form in forms {
        if Span::raw(&form).width() <= room {
            return form;
        }
        last = form;
    }
    last
}

/// [`QueuedStart::standing`] in fewer words.
fn start_label(view: &BoardView, queued: &QueuedStart) -> String {
    if !queued.is_open() || queued.is_starting() {
        return translate_in(view, &queued.standing());
    }
    if !queued.waits_for.is_empty() {
        return fill("starts after {}", &[queued.waits_for.join(", ")]);
    }
    if queued.has_open_dependencies() {
        return fill("once {} is merged", &[queued.unmerged_items()]);
    }
    if let Some(machine) = queued.machine() {
        let shown = view.display_name(machine);
        return match queued.ahead {
            _ if queued.waits_until_online() => fill("once {} is online", &[shown]),
            0 => fill("next on {}", &[shown]),
            ahead => fill("on {} · {} ahead", &[shown, &ahead.to_string()]),
        };
    }
    match queued.choice.as_ref().and_then(|choice| choice.waits_for) {
        Some(Lack::Online) => return tr("once one is online").to_string(),
        Some(Lack::Machine) => return tr("no machine to choose").to_string(),
        Some(Lack::Room) | None => {}
    }
    match queued.ahead {
        0 => tr("start queue · next").to_string(),
        ahead => fill("start queue · {} ahead", &[ahead.to_string()]),
    }
}

/// When an item is due, and whether that is over although it `is_open`. The year is only
/// there if it is not that of `today`, and then takes the room of the dot.
fn due_state(due: &str, is_open: bool, today: Date) -> (String, Color) {
    let this_year = due.strip_prefix(&today.strftime("%Y-").to_string());
    let date = this_year.unwrap_or(due);
    if !is_open || due >= today.to_string().as_str() {
        return (fill("due {}", &[date]), gray());
    }
    let template = match this_year {
        Some(_) => "due {} · overdue",
        None => "due {} overdue",
    };
    (fill(template, &[date]), yellow())
}

/// A column on the screen.
pub(super) struct ShownColumn {
    /// Its place in [`BoardView::columns`].
    index: usize,
    pub column: BoardColumn,
    area: Rect,
    /// The area inside its frame.
    pub inner: Rect,
    pub cards: ColumnCards,
}

/// The cards of a column and which of them are on the screen.
pub(super) struct ColumnCards {
    /// The ids of their items.
    pub ids: Vec<i64>,
    pub cards: Vec<Vec<Line<'static>>>,
    /// Lines that each card takes.
    heights: Vec<u16>,
    /// What the light moves over on each card.
    lit: Vec<Option<LitBar>>,
    scroll: ColumnScroll,
}

impl ColumnCards {
    /// `inner` is the area inside the frame of the column at `index`.
    fn new(view: &BoardView, index: usize, column: BoardColumn, inner: Rect) -> Self {
        let items = view.items_in_column(index);
        let ids = items.iter().map(|item| item.id).collect();
        let expanded = view.is_expanded(index);
        let cards = items.into_iter().enumerate().map(|(row, item)| {
            let selected = index == view.selected_col && row == view.selected_row;
            card_in(view, column, expanded, selected, item, inner.width)
        });
        let (cards, lit): (Vec<_>, Vec<_>) = cards.map(|card| (card.lines, card.lit)).unzip();
        let height = |card: &Vec<_>| u16::try_from(card.len()).unwrap_or(u16::MAX);
        let heights: Vec<u16> = cards.iter().map(height).collect();
        let before = view.column_scroll.borrow().get(&column).copied();
        let selected = (index == view.selected_col).then_some(view.selected_row);
        let scroll = scrolled(
            before.unwrap_or_default(),
            &heights,
            selected,
            inner.as_size(),
        );
        Self {
            ids,
            cards,
            heights,
            lit,
            scroll,
        }
    }

    /// The rows on the screen, each with the line where its card begins. The end of
    /// the last card may be cut off.
    fn on_screen(&self) -> impl Iterator<Item = (usize, u16)> {
        let mut next = 0u16;
        let rows = self.heights.iter().enumerate().skip(self.scroll.top);
        rows.map(move |(row, height)| {
            let line = next;
            next = next.saturating_add(*height);
            (row, line)
        })
        .take_while(|(_, line)| *line < self.scroll.size.height)
    }

    /// The rows on the screen, each with the part of `inner`, the area inside the frame, that
    /// its card takes.
    pub fn areas(&self, inner: Rect) -> impl Iterator<Item = (usize, Rect)> {
        self.on_screen().map(move |(row, line)| {
            let card = Rect {
                y: inner.y.saturating_add(line),
                height: self.heights[row],
                ..inner
            };
            (row, card.intersection(inner))
        })
    }

    /// What the light moves over on the screen, if `inner` is the area inside the frame.
    fn lit_bars(&self, inner: Rect) -> impl Iterator<Item = Rect> {
        self.areas(inner).filter_map(move |(row, card)| {
            let bar = self.lit[row].filter(|bar| bar.line < card.height)?;
            Some(Rect {
                x: card.x + CARD_INDENT.len() as u16,
                y: card.y + bar.line,
                width: bar.cells,
                height: 1,
            })
        })
    }

    /// How many cards are out of sight above and below the screen.
    fn out_of_sight(&self) -> (usize, usize) {
        let above = self.scroll.top;
        (above, self.cards.len() - above - self.on_screen().count())
    }
}

/// Scroll a column only as far as its selected card needs to be on the screen as a
/// whole. A card that is taller than the column shows its beginning.
fn scrolled(
    before: ColumnScroll,
    heights: &[u16],
    selected: Option<usize>,
    size: Size,
) -> ColumnScroll {
    let cards = heights.len();
    let last = cards.saturating_sub(1);
    let mut top = before.top.min(last);
    // Fewer cards or more room: do not leave rows empty that cards above could take.
    // A card that only got shorter is no reason to move the others.
    if (before.cards, before.size) != (cards, size) {
        top = top.min(first_to_fit(heights, size.height));
    }
    if let Some(selected) = selected.map(|row| row.min(last)) {
        let through_selected = &heights[..cards.min(selected + 1)];
        top = top.clamp(first_to_fit(through_selected, size.height), selected);
    }
    ColumnScroll { top, cards, size }
}

/// The first row from which on all cards fit into `room` lines. The last card is
/// there even if it does not fit.
pub(super) fn first_to_fit(heights: &[u16], room: u16) -> usize {
    let mut lines = 0;
    let fits = |height: &&u16| {
        lines += usize::from(**height);
        lines <= usize::from(room)
    };
    let fitting = heights.iter().rev().take_while(fits).count();
    heights.len().saturating_sub(fitting.max(1))
}

/// How many items are out of sight above and below, in `width` terminal columns.
/// Both are in the lower border, because the title needs the upper one.
fn out_of_sight_label((above, below): (usize, usize), width: usize) -> Option<String> {
    let counts = [("↑", above), ("↓", below)].into_iter();
    let counts: Vec<_> = counts.filter(|(_, count)| *count > 0).collect();
    if counts.is_empty() {
        return None;
    }
    let label = |gap: &str, between: &str| {
        let parts = counts
            .iter()
            .map(|(mark, count)| format!("{mark}{gap}{count}"));
        parts.collect::<Vec<_>>().join(between)
    };
    // As in a card, never a part of a number.
    [
        format!(" {} ", label(" ", "  ")),
        label("", " "),
        label("", ""),
    ]
    .into_iter()
    .find(|label| Span::raw(label).width() <= width)
}

/// The status of a `column` and its number of items, in `width` terminal columns.
/// Without room for all of it, the blanks around it go first, then the end of the
/// status. If what is left of that could be another column of the board as well, the title has
/// a short name instead, and gives up the blank before the number for it. This goes by the hidden
/// columns too, so that a title stays the same while the columns move.
fn column_title(view: &BoardView, column: BoardColumn, count: usize, width: usize) -> String {
    let fits = |title: &String| Span::raw(title).width() <= width;
    let status = tr(column.label());
    let title = format!(" {status} ({count}) ");
    if fits(&title) {
        return title;
    }
    let cut = fit_count(status, count, width);
    let Some((beginning, _)) = cut.split_once('…') else {
        return cut;
    };
    let mut others = view.columns().into_iter().filter(|other| *other != column);
    if !beginning.is_empty() && !others.any(|other| tr(other.label()).starts_with(beginning)) {
        return cut;
    }
    let names = short_column_names(column).iter();
    let mut titles =
        names.flat_map(|name| [" ", ""].map(|blank| format!("{name}{blank}({count})")));
    titles.find(fits).unwrap_or(cut)
}

/// What moves in the columns that a frame shows.
pub(super) struct Moving {
    /// The cards that glide to one of them, which are to be drawn over everything else.
    pub gliding: Vec<GlidingCard>,
    /// The parts of progress bars that the light moves over.
    pub lit_bars: Vec<Rect>,
}

/// `areas` are those of the columns in [`board_layout`].
pub(super) fn draw_columns(frame: &mut Frame, view: &BoardView, areas: &[Rect]) -> Moving {
    let columns = view.visible_columns().into_iter().zip(areas);
    let mut columns: Vec<ShownColumn> = columns
        .map(|((index, column), area)| {
            let inner = Block::bordered().inner(*area);
            let cards = ColumnCards::new(view, index, column, inner);
            view.column_scroll.borrow_mut().insert(column, cards.scroll);
            ShownColumn {
                index,
                column,
                area: *area,
                inner,
                cards,
            }
        })
        .collect();
    let lit_bars = columns.iter().flat_map(|it| it.cards.lit_bars(it.inner));
    let lit_bars = lit_bars.collect();
    let gliding = take_gliding(view, &mut columns, frame.area());
    for column in columns {
        draw_column(frame, view, column);
    }
    Moving { gliding, lit_bars }
}

fn draw_column(frame: &mut Frame, view: &BoardView, shown: ShownColumn) {
    let ShownColumn {
        index,
        column,
        area: column_area,
        inner,
        cards,
    } = shown;
    let selected_column = index == view.selected_col;
    let border_style = if selected_column {
        Style::default().fg(accent())
    } else {
        Style::default().fg(muted_border())
    };
    let title_style = if selected_column {
        Style::default().fg(accent()).add_modifier(Modifier::BOLD)
    } else if view.is_expanded(index) {
        Style::default().fg(gray()).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(gray())
    };
    let width = usize::from(inner.width);
    let title = column_title(view, column, cards.cards.len(), width);
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style)
        .title(Span::styled(title, title_style));
    if let Some(label) = out_of_sight_label(cards.out_of_sight(), width) {
        let label = Line::from(Span::styled(label, title_style));
        block = block.title_bottom(label.right_aligned());
    }

    let mut selected_card = None;
    let mut landed = Vec::new();
    let mut targets = view.targets.borrow_mut();
    for (row, area) in cards.areas(inner) {
        targets.add(area, Target::Card(index, row));
        if selected_column && row == view.selected_row {
            selected_card = Some(area);
        }
        if view.has_landed(cards.ids[row]) {
            landed.push((cards.ids[row], area));
        }
    }
    targets.add(column_area, Target::Column(index));
    drop(targets);
    let mut lines: Vec<Line<'static>> = Vec::new();
    if cards.cards.is_empty() {
        let empty = Line::from(Span::styled(
            format!("  {}", tr("empty")),
            Style::default().fg(muted_text()),
        ));
        lines.extend(wrapped([empty], width));
    }
    for card in cards.cards.into_iter().skip(cards.scroll.top) {
        lines.extend(card);
    }

    frame.render_widget(Paragraph::new(lines).block(block), column_area);
    for (item_id, area) in landed {
        mark_landed(frame, view, item_id, area);
    }
    if let Some(area) = selected_card {
        frame.buffer_mut().set_style(area, selection_style());
    }
}

/// The arrows that lead to the columns without room in the window, at the sides that have some. A
/// click anywhere on that side counts.
pub(super) fn draw_arrows(frame: &mut Frame, view: &BoardView, areas: [Rect; 2]) {
    for (area, (step, arrow)) in areas.into_iter().zip([(-1, "‹"), (1, "›")]) {
        if area.is_empty() || view.hidden_beside(step).is_none() {
            continue;
        }
        view.targets.borrow_mut().add(area, Target::Arrow(step));
        let style = Style::default().fg(accent()).add_modifier(Modifier::BOLD);
        let arrow = Line::styled(arrow, style);
        // At the edge of the screen, away from the frame of the column.
        let arrow = if step < 0 {
            arrow
        } else {
            arrow.right_aligned()
        };
        let middle = Rect {
            y: area.y + area.height / 2,
            height: 1,
            ..area
        };
        frame.render_widget(arrow, middle);
    }
}

pub(super) fn check_color(round: &CheckRound) -> Color {
    match round.state {
        // As in the other queues.
        CheckState::Pending if round.ahead.is_some() => muted_text(),
        CheckState::Pending | CheckState::Running | CheckState::Cancelled => yellow(),
        CheckState::Passed => green(),
        CheckState::Failed => red(),
    }
}

/// A part of the board that can be scrolled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardPart {
    Column(usize),
    Details,
}

/// The part of the board that a terminal cell belongs to, frames included. `None` in the
/// header and the footer.
pub fn part_at(view: &BoardView, area: Rect, x: u16, y: u16) -> Option<BoardPart> {
    let layout = board_layout(view, area);
    if layout.details.is_some_and(|rect| contains(rect, x, y)) {
        return Some(BoardPart::Details);
    }
    let visible = view.visible_columns();
    let mut columns = layout.columns.iter();
    let shown = columns.position(|rect| contains(*rect, x, y))?;
    let (index, _) = visible.get(shown)?;
    Some(BoardPart::Column(*index))
}

pub(super) fn contains(rect: Rect, x: u16, y: u16) -> bool {
    rect.contains(Position { x, y })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;

    use ratatui::layout::Rect;

    use ratatui::text::Line;

    use std::time::Instant;

    use jiff::{SignedDuration, Timestamp};

    use crate::domain::dispatch::Dispatch;
    use crate::domain::machine_choice::Lack;
    use crate::domain::{
        AGENT_QUEUED, Absence, AgentRole, Assignment, AutoReviewStep, Difficulty, FailureKind,
        HubLink, ItemEvent, ItemFinalize, ItemKind, Message, OpenCheck, ReviewStages, ReviewState,
        Rework, ReworkBy, ReworkKind, Sprint, SprintState, StageState, Status, Steps, StopCause,
        Waiting,
    };
    use crate::service::PreparationStep;
    use crate::tui::app::{BoardColumn, BoardView, ItemDetailView, Keymap, SpawnKind, SprintView};
    use crate::tui::ui::i18n::{Locale, TEST_LOCALE};
    use crate::tui::ui::test_support::*;
    use crate::tui::ui::theme::{bar_rest, in_every_theme};
    use crate::tui::ui::{StatusText, draw, in_chinese};

    #[test]
    fn renders_empty_board_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let view = BoardView::default();

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    /// The column and the row of the card that a click on this cell of the last frame
    /// selects.
    fn card_at(view: &BoardView, x: u16, y: u16) -> Option<(usize, usize)> {
        match view.targets.borrow().at(x, y) {
            Some(Target::Card(column, row)) => Some((column, row)),
            _ => None,
        }
    }

    /// The first two rows of the board: its title and the status line.
    fn header(view: &BoardView, width: u16) -> [String; 2] {
        let cells = screen_cells(width, 24, |frame| draw(frame, view));
        [cells[0].concat(), cells[1].concat()]
    }

    const PROGRESS: SprintProgress = SprintProgress::Points {
        done: 12,
        total: 40,
    };

    /// A board with a long goal and sprint name, in both languages.
    fn crowded_views() -> [(Locale, BoardView); 2] {
        [
            (
                Locale::En,
                "Everybody can plan a sprint and ",
                "automatic-rework-and-review-",
            ),
            (
                Locale::Zh,
                "每个人都能在看板上规划冲刺并",
                "自动返工与自动审核的冲刺",
            ),
        ]
        .map(|(locale, goal, name)| {
            let sprint = Sprint {
                name: name.repeat(4),
                ..burndown_sprint()
            };
            let view = BoardView {
                product_goal: Some(goal.repeat(4)),
                sprints: vec![sprint.clone()],
                sprint: Some(sprint),
                progress: Some(PROGRESS),
                ..sample_view()
            };
            (locale, view)
        })
    }

    #[test]
    fn a_message_has_room_next_to_long_names() {
        for (locale, mut view) in crowded_views() {
            TEST_LOCALE.set(Some(locale));
            view.filter = "retry".to_string();
            let failure = "S-7 is Backlog; only an item in Review can be returned for Rework";
            view.error(StatusText::verbatim(failure));
            let sprint = view.sprint.clone().expect("sprint");
            for sprint_view in [SprintView::CurrentWork, SprintView::Sprint(sprint.id)] {
                view.sprint_view = sprint_view;
                let [title, status] = header(&view, 80);
                let count = fill("{} items", &["1"]);
                assert!(
                    status.starts_with(&format!("│{failure}  ·  {count} ")),
                    "{status}"
                );
                let label: String = sprint_view_label(&view).chars().take(10).collect();
                let start = format!("{}  ·  {label}", fill("filter: {}", &["retry"]));
                assert!(title.contains(&start), "{title}");
                let progress = fill("{}/{}pt", &["12", "40"]);
                assert!(title.contains(&format!("  ·  ⚠ {progress} · ")), "{title}");
            }
        }
    }

    /// The active sprint, which ends in `days` days: today with 1, yesterday with 0.
    fn sprint_with(days: i64) -> Sprint {
        let today = ZonedDateTime::now().date();
        let day = |offset: i64| {
            let day = today.checked_add(jiff::Span::new().days(offset));
            day.expect("a date").to_string()
        };
        Sprint {
            name: "sprint-12".to_string(),
            starts_on: day(days - 14),
            ends_on: day(days - 1),
            ..burndown_sprint()
        }
    }

    const GOALS: [(Locale, &str); 2] = [
        (
            Locale::En,
            "Plan, start and accept work without ever leaving the terminal",
        ),
        (
            Locale::Zh,
            "不离开终端就能规划、启动、审核并接受所有的工作，随时知道进展",
        ),
    ];

    /// A board with a Product Goal, whose active sprint ends in `days` days.
    fn sprint_board(goal: &str, days: i64) -> BoardView {
        let sprint = sprint_with(days);
        BoardView {
            board_name: "herdr-scrum".to_string(),
            product_goal: Some(goal.to_string()),
            sprints: vec![sprint.clone()],
            sprint: Some(sprint),
            progress: Some(PROGRESS),
            ..sample_view()
        }
    }

    /// The title of the board without its frame.
    fn title(view: &BoardView, width: u16) -> String {
        let [title, _] = header(view, width);
        title.trim_matches(['┌', '─', '┐']).trim().to_string()
    }

    #[test]
    fn the_header_shows_the_progress_and_the_days_left_in_a_narrow_window() {
        for ((locale, goal), lines) in GOALS.into_iter().zip([
            [
                "herdr-scrum  ·  Current work  ·  sprint-12 · 12/40pt · 3d left",
                "herdr-scrum  ·  Current work  ·  ◆ Plan, start and accept work without ev…  ·  \
                 sprint-12 · 12/40pt · 3d left",
                "⚠ your turn: 2 (y)  Current work  ·  sprint-12 · 12/40pt · 3d left",
                "⚠ your turn: 2 (y)  herdr-scrum  ·  Current work  ·  ◆ Plan, start and ac…  ·  \
                 sprint-12 · 12/40pt · 3d left",
                "⚠ your turn: 2 (y)  filter: retry  ·  Cu…  ·  ⚠ 12/40pt · overdue 2d",
                "⚠ your turn: 2 (y)  filter: retry  ·  Current work  ·  \
                 ⚠ sprint-12 · 12/40pt · overdue 2d · X to close",
            ],
            [
                "herdr-scrum  ·  当前工作  ·  sprint-12 · 12/40点 · 剩 3 天",
                "herdr-scrum  ·  当前工作  ·  ◆ 不离开终端就能规划、启动、审核并接受所有的…  ·  \
                 sprint-12 · 12/40点 · 剩 3 天",
                "⚠ 轮到你：2（y）  当前工作  ·  sprint-12 · 12/40点 · 剩 3 天",
                "⚠ 轮到你：2（y）  herdr-scrum  ·  当前工作  ·  ◆ 不离开终端就能规划、启动…  ·  \
                 sprint-12 · 12/40点 · 剩 3 天",
                "⚠ 轮到你：2（y）  过滤：retry  ·  当前…  ·  ⚠ 12/40点 · 已超期 2 天",
                "⚠ 轮到你：2（y）  过滤：retry  ·  当前工作  ·  \
                 ⚠ sprint-12 · 12/40点 · 已超期 2 天 · 按 X 关闭",
            ],
        ]) {
            TEST_LOCALE.set(Some(locale));
            let quiet = sprint_board(goal, 3);
            let mut waiting = sprint_board(goal, 3);
            waiting.your_turns = ["S-1", "S-2"].map(str::to_string).into();
            let mut overdue = sprint_board(goal, -1);
            overdue.your_turns = waiting.your_turns.clone();
            overdue.filter = "retry".to_string();
            let titles = [quiet, waiting, overdue].map(|view| [80, 120].map(|w| title(&view, w)));
            assert_eq!(
                titles.as_flattened(),
                lines.map(|it| format!("Scrum   {it}"))
            );
        }
    }

    #[test]
    fn the_header_names_the_key_that_closes_an_overdue_sprint() {
        TEST_LOCALE.set(Some(Locale::En));
        let mut view = sprint_board(GOALS[0].1, -1);
        assert!(title(&view, 200).contains("X to close"));
        let bind = |key: &str| {
            let keys = [("sprint_close".to_string(), key.to_string())];
            Keymap::from_config(&keys.into())
        };
        view.keymap = bind("K");
        let shown = title(&view, 200);
        assert!(shown.contains("K to close"), "{shown}");
        assert!(!shown.contains("X to close"), "{shown}");
        TEST_LOCALE.set(Some(Locale::Zh));
        let shown = title(&view, 200);
        assert!(shown.contains("按 K 关闭"), "{shown}");
        assert!(!shown.contains("按 X 关闭"), "{shown}");

        TEST_LOCALE.set(Some(Locale::En));
        view.keymap = bind("\t");
        let shown = title(&view, 200);
        assert!(!shown.contains("to close"), "{shown}");
        TEST_LOCALE.set(None);
    }

    #[test]
    fn the_header_says_whether_other_machines_can_see_the_board() {
        let failing = SharedBoard::default().failed(
            Timestamp::now(),
            "slow".to_string(),
            FailureKind::Temporary,
        );
        let failing = SharedBoard {
            problem: Some(failing),
            ..SharedBoard::default()
        };
        for ((locale, goal), [fine, failed]) in GOALS.into_iter().zip([
            [
                "demo · shared  ·  Current work  ·  sprint-12 · 12/40pt · 3d left",
                "demo · shared, copy failed  ·  Current work  ·  ",
            ],
            [
                "demo · 已共享  ·  当前工作  ·  sprint-12 · 12/40点 · 剩 3 天",
                "demo · 已共享，副本没有送到  ·  当前工作  ·  ",
            ],
        ]) {
            TEST_LOCALE.set(Some(locale));
            let mut view = sprint_board(goal, 3);
            view.board_name = "demo".to_string();
            assert!(!title(&view, 160).contains(shared_label(&failing).0));
            view.shared = Some(SharedBoard::default());
            assert_eq!(title(&view, 80), format!("Scrum   {fine}"));
            view.shared = Some(failing.clone());
            let shown = title(&view, 120);
            assert!(shown.starts_with(&format!("Scrum   {failed}")), "{shown}");

            // It is whole or not there, and takes nothing from the numbers.
            view.board_name = "a-board-with-quite-a-long-name-".repeat(3);
            let (label, _) = shared_label(&failing);
            let numbers = progress_label(view.progress.expect("progress"));
            let seen: Vec<bool> = (80..=220)
                .map(|width| {
                    let shown = title(&view, width);
                    assert!(shown.contains(&numbers), "{shown}");
                    let is_shown = shown.contains(label);
                    assert!(is_shown || !shown.contains(tr("shared")), "{shown}");
                    is_shown
                })
                .collect();
            assert_eq!([seen[0], seen[140]], [false, true]);
        }
    }

    #[test]
    fn the_header_gives_up_the_dates_first_and_then_the_product_goal() {
        for ((locale, goal), left) in GOALS
            .into_iter()
            .zip(["12/40pt · 3d left", "12/40点 · 剩 3 天"])
        {
            TEST_LOCALE.set(Some(locale));
            for goal in [goal, "Ship"] {
                let mut view = sprint_board(goal, 3);
                let dates = view.sprint.clone().expect("sprint").starts_on;
                for (turns, filter) in [(0, ""), (3, ""), (0, "retry"), (3, "retry")] {
                    view.your_turns = (0..turns).map(|id| format!("S-{id}")).collect();
                    view.filter = filter.to_string();
                    let title = |width| title(&view, width);
                    let shown = |part: &str| (80..=220).find(|width| title(*width).contains(part));
                    assert_eq!(shown(left), Some(80));
                    let board = shown("herdr-scrum").expect("the board");
                    let goal = shown("◆ ").expect("the goal");
                    let dates = shown(&dates).expect("the dates");
                    assert!(board <= goal && goal < dates, "{board}, {goal}, {dates}");
                    // They stay from that width on, next to the longest form of the goal.
                    let longest = title(220);
                    for width in dates..=220 {
                        assert_eq!(title(width), longest, "{width}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_header_has_room_for_the_progress_next_to_long_names() {
        for ((locale, mut view), [facts, filter]) in crowded_views().into_iter().zip([
            ["12/40pt · overdue", "filter: retry"],
            ["12/40点 · 已超期", "过滤：retry"],
        ]) {
            TEST_LOCALE.set(Some(locale));
            view.board_name = "a-board-with-quite-a-long-name-".repeat(3);
            view.your_turns = (1..=12).map(|id| format!("S-{id}")).collect();
            view.filter = "retry uploads and downloads ".repeat(3);
            for sprint_view in [SprintView::CurrentWork, SprintView::Sprint(1)] {
                view.sprint_view = sprint_view;
                for filter_mode in [false, true] {
                    view.filter_mode = filter_mode;
                    for width in 80..=200 {
                        let title = title(&view, width);
                        assert!(title.contains(facts), "{width}: {title}");
                        assert!(title.contains(filter), "{width}: {title}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_header_shows_the_result_of_a_past_sprint_and_nothing_without_one() {
        for (locale, [past, items, none]) in [
            (
                Locale::En,
                [
                    "Sprint older (closed)  ·  2026-12-01 → 2026-12-14 · 12/40pt",
                    "Sprint older (closed)  ·  2026-12-01 → 2026-12-14 · 3/5 items",
                    "Current work  ·  no active sprint",
                ],
            ),
            (
                Locale::Zh,
                [
                    "冲刺 older（已关闭）  ·  2026-12-01 → 2026-12-14 · 12/40点",
                    "冲刺 older（已关闭）  ·  2026-12-01 → 2026-12-14 · 3/5 项",
                    "当前工作  ·  无活跃冲刺",
                ],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let sprint = Sprint {
                name: "older".to_string(),
                state: SprintState::Closed,
                ..burndown_sprint()
            };
            let mut view = BoardView {
                sprints: vec![sprint],
                sprint_view: SprintView::Sprint(1),
                ..sample_view()
            };
            for width in [80, 120] {
                view.progress = Some(PROGRESS);
                assert_eq!(title(&view, width), format!("Scrum   demo  ·  {past}"));
            }
            view.progress = Some(SprintProgress::Items { done: 3, total: 5 });
            assert_eq!(title(&view, 120), format!("Scrum   demo  ·  {items}"));
            view.sprint_view = SprintView::CurrentWork;
            view.progress = None;
            assert_eq!(title(&view, 80), format!("Scrum   demo  ·  {none}"));
        }
    }

    #[test]
    fn the_header_counts_what_waits_for_the_human_at_any_width() {
        for ((locale, mut view), [text, other_key]) in crowded_views().into_iter().zip([
            ["  ⚠ your turn: 12 (y)  ", "  ⚠ your turn: 11 (x)  "],
            ["  ⚠ 轮到你：12（y）  ", "  ⚠ 轮到你：11（x）  "],
        ]) {
            TEST_LOCALE.set(Some(locale));
            view.board_name = "a-board-with-quite-a-long-name-".repeat(3);
            view.filter = "retry uploads and downloads ".repeat(3);
            let [title, _] = header(&view, 80);
            assert!(
                !title.contains("(y)") && !title.contains("（y）"),
                "{title}"
            );

            // Most of them are not on screen.
            view.your_turns = (1..=12).map(|id| format!("S-{id}")).collect();
            for width in [40, 80, 200] {
                let [title, _] = header(&view, width);
                assert!(title.contains(text), "{width}: {title}");
            }

            // The human has just begun with one of them.
            view.pending
                .insert("S-12".to_string(), SpawnKind::Finalize.into());
            let keys = [("your_turn".to_string(), "x".to_string())];
            view.keymap = Keymap::from_config(&keys.into());
            let [title, _] = header(&view, 80);
            assert!(title.contains(other_key), "{title}");
        }
    }

    /// Something waits on this board or on others, in an ordinary window.
    #[test]
    fn the_header_names_the_board_next_to_what_waits_on_others() {
        for ((locale, goal), lines) in GOALS.into_iter().zip([
            [
                "herdr-scrum  ·  Current work  ·  sprint-12 · 12/40pt · 3d left",
                "⚠ others: 5 (o)  herdr-scrum  ·  Current work  ·  12/40pt · 3d left",
                "⚠ your turn: 1 (y) · +5 (o)  herdr-scrum  ·  12/40pt · 3d left",
                "⚠ your turn: 1 (y) · +5 (o)  herdr-scrum  ·  ⚠ 12/40pt · overdue 3d",
            ],
            [
                "herdr-scrum  ·  当前工作  ·  sprint-12 · 12/40点 · 剩 3 天",
                "⚠ 其他看板：5（o）  herdr-scrum  ·  当前工作  ·  12/40点 · 剩 3 天",
                "⚠ 轮到你：1（y） · 其他：5（o）  herdr-scrum  ·  12/40点 · 剩 3 天",
                "⚠ 轮到你：1（y） · +5（o）  herdr-scrum  ·  ⚠ 12/40点 · 已超期 3 天",
            ],
        ]) {
            TEST_LOCALE.set(Some(locale));
            let mut view = sprint_board(goal, 3);
            view.product_goal = None;
            view.boards = (1..=3).map(|id| listed_board(id, "api")).collect();
            assert_eq!(title(&view, 80), format!("Scrum   {}", lines[0]));

            let turns = |keys: &[&str]| keys.iter().map(|key| key.to_string()).collect();
            view.boards[1].overview.your_turns = turns(&["S-1", "S-2", "S-3"]);
            view.boards[2].overview.your_turns = turns(&["S-1", "S-2", "S-4"]);
            // A worker has begun with one of them.
            let start = SpawnKind::Start.into();
            view.boards[2].pending.insert("S-4".to_string(), start);
            // This one is counted as `your turn`, and only there.
            view.boards[0].overview.your_turns = turns(&["S-1"]);
            assert_eq!(title(&view, 80), format!("Scrum   {}", lines[1]));
            view.your_turns = turns(&["S-1"]);
            assert_eq!(title(&view, 80), format!("Scrum   {}", lines[2]));
            let late = sprint_with(-2);
            view.sprint = Some(late.clone());
            view.sprints = vec![late];
            assert_eq!(title(&view, 80), format!("Scrum   {}", lines[3]));

            // A filter hides items, so it matters more than the name of the board.
            view.filter = "retry".to_string();
            let filter = fill("filter: {}", &["retry"]);
            assert!(title(&view, 100).contains(&filter), "{}", title(&view, 100));
        }
    }

    #[test]
    fn the_header_never_cuts_what_waits_on_other_boards() {
        for (locale, mut view) in crowded_views() {
            TEST_LOCALE.set(Some(locale));
            view.boards = vec![listed_board(1, "api"), listed_board(2, "web")];
            view.boards[1].overview.your_turns = (1..=57).map(|id| format!("S-{id}")).collect();
            let keys = [("boards".to_string(), "Z".to_string())];
            view.keymap = Keymap::from_config(&keys.into());
            let whole = ["57 (Z)", "57（Z）"];
            for turns in [0, 3] {
                view.your_turns = (1..=turns).map(|id| format!("S-{id}")).collect();
                for width in 20..=200 {
                    let [title, _] = header(&view, width);
                    let is_whole = whole.iter().any(|text| title.contains(text));
                    assert!(is_whole || !title.contains('5'), "{width}: {title}");
                    assert!(is_whole || width < 45, "{width}: {title}");
                }
            }
        }
    }

    #[test]
    fn a_message_that_is_too_long_ends_in_an_ellipsis() {
        for (locale, mut view) in crowded_views() {
            TEST_LOCALE.set(Some(locale));
            for start in ["", "x"] {
                view.error(StatusText::verbatim(format!(
                    "{start}{}",
                    "合并失败：".repeat(20)
                )));
                let [_, status] = header(&view, 80);
                assert!(
                    status.starts_with(&format!("│{start}合并失败：")),
                    "{status}"
                );
                let end = status.trim_end_matches([' ', '│']);
                assert!(end.ends_with('…'), "{status}");
                assert!(Span::raw(end).width() >= 78, "{status}");
            }
        }
    }

    #[test]
    fn a_new_version_is_announced_next_to_the_whole_message() {
        for ((locale, mut view), hints) in crowded_views().into_iter().zip([
            [
                (120, "New version · press q and reopen the board"),
                (46, "New version · press q and reopen the board"),
                (40, "New version: q, then reopen"),
                (30, "New: q, then reopen"),
                (24, "New: q, then reopen"),
            ],
            [
                (120, "有新版本 · 按 q 退出后重新打开看板"),
                (40, "有新版本 · 按 q 退出后重新打开看板"),
                (30, "有新版本：按 q 后重新打开"),
                (29, "有新版本：按 q 后重新打开"),
                (24, "新版：按 q 后重开"),
            ],
        ]) {
            TEST_LOCALE.set(Some(locale));
            let rows = |view: &BoardView, width| {
                let cells = screen_cells(width, 24, |frame| draw(frame, view));
                [cells[1].concat(), cells[2].concat()]
            };
            view.error(StatusText::verbatim(
                "merge failed: conflict in src/main.rs",
            ));
            view.notice = StatusText::verbatim("agents: herdr timed out");
            for (width, hint) in hints {
                view.new_version = false;
                let [message, border] = rows(&view, width);
                assert!(!border.contains(['q', '·']), "{border}");

                view.new_version = true;
                let [same, border] = rows(&view, width);
                assert_eq!(same, message, "the message keeps all of its room");
                assert!(border.starts_with(&format!("└ {hint} ")), "{border}");
                assert!(border.ends_with('┘'), "{border}");
            }

            // Both steps are there at every width, with the key from the config.
            for (key, name) in [("Q", "Q"), (" ", "Space")] {
                let keys = [("mark", "Z"), ("quit", key)];
                let keys = keys.map(|(name, key)| (name.to_string(), key.to_string()));
                view.keymap = Keymap::from_config(&keys.into());
                for width in 24..=120 {
                    let [_, border] = rows(&view, width);
                    assert!(border.contains(name), "{width}: {border}");
                    let reopen = ["reopen", "重新打开", "重开"];
                    assert!(reopen.iter().any(|it| border.contains(it)), "{border}");
                    assert!(!border.contains('…'), "{width}: {border}");
                }
            }
            let shortest = match locale {
                Locale::En => "New: Space, reopen",
                Locale::Zh => "新版：Space 后重开",
            };
            let [_, border] = rows(&view, 24);
            assert!(border.starts_with(&format!("└ {shortest} ")), "{border}");
        }
    }

    #[test]
    fn the_header_counts_without_a_key_that_goes_there() {
        for (locale, texts) in [
            (
                Locale::En,
                ["your turn: 1 · other boards: 1", "  ⚠ other boards: 1"],
            ),
            (Locale::Zh, ["轮到你：1 · 其他看板：1", "  ⚠ 其他看板：1"]),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = sample_view();
            let turns = || ["S-1".to_string()].into();
            view.boards = vec![listed_board(1, "api"), listed_board(2, "web")];
            view.boards[1].overview.your_turns = turns();
            let keys = [("start", "y"), ("done", "o")];
            let keys = keys.map(|(name, key)| (name.to_string(), key.to_string()));
            view.keymap = Keymap::from_config(&keys.into());
            for (text, own) in texts.into_iter().zip([turns(), Default::default()]) {
                view.your_turns = own;
                let [title, _] = header(&view, 120);
                assert!(title.contains(&format!("{text}  ")), "{title}");
            }
        }
    }

    #[test]
    fn the_status_line_warns_of_keys_next_to_what_else_there_is_to_say() {
        let mut view = sample_view();
        view.info(StatusText::verbatim("config read again"));
        view.notice = StatusText::verbatim("WIP over: Review 3/2");
        view.ignored_keys = StatusText::verbatim("check config.toml: x");
        let line = status_line(&view, 200, false);
        assert_eq!(
            line.to_string(),
            "config read again  ·  WIP over: Review 3/2  ·  check config.toml: x  ·  1 items"
        );
        let warning = line.iter().find(|span| span.content.contains("toml"));
        assert_eq!(warning.expect("the warning").style.fg, Some(yellow()));
    }

    #[test]
    fn the_status_line_shows_what_goes_on_after_the_message() {
        let mut view = sample_view();
        view.notice = StatusText::verbatim("WIP over: Review 3/2");
        view.marked.insert("S-1".to_string());
        let start = PendingOperation {
            kind: SpawnKind::Start,
            step: Some((PreparationStep::CopyFiles(3), Instant::now())),
            sent: None,
        };
        view.pending.insert("S-2".to_string(), start);
        view.pending
            .insert("S-1".to_string(), SpawnKind::Review.into());
        view.error(StatusText::verbatim("git failed:\n\n  not a repository\n"));
        assert_eq!(
            status_line(&view, 200, false).to_string(),
            "git failed: · not a repository  ·  1 marked  ·  reviewing S-1, \
             starting S-2 (copying ignored files (3))  ·  WIP over: Review 3/2  ·  1 items"
        );
        assert_eq!(
            status_line(&BoardView::default(), 200, false).to_string(),
            "0 items"
        );

        // What goes on elsewhere comes after what goes on here.
        let mut other = listed_board(2, "web");
        other.has_report = true;
        view = sample_view();
        view.boards = vec![listed_board(1, "demo"), other];
        view.info(StatusText::verbatim("switched to demo"));
        view.notice = StatusText::verbatim("WIP over: Review 3/2");
        assert_eq!(
            status_line(&view, 200, false).to_string(),
            "switched to demo  ·  WIP over: Review 3/2  ·  web: a result waits  ·  1 items"
        );
    }

    /// An item in each column, as many as the counts say: `(status, count)`. The sample
    /// item is the template of all of them.
    fn board_with(counts: &[(Status, usize)]) -> BoardView {
        let mut view = sample_view();
        let template = view.items[0].clone();
        view.items.clear();
        for (status, count) in counts {
            for _ in 0..*count {
                let id = view.items.len() as i64 + 1;
                view.items.push(Item {
                    id,
                    key: format!("S-{id}"),
                    title: "work".to_string(),
                    status: *status,
                    ..template.clone()
                });
            }
        }
        view.status = StatusText::default();
        view
    }

    /// The visible columns and their widths on a screen that is `width` wide.
    fn column_widths(view: &BoardView, width: u16) -> (Vec<usize>, Vec<u16>) {
        let layout = board_layout(view, Rect::new(0, 0, width, 30));
        let shown = view.visible_columns().into_iter().map(|(index, _)| index);
        let widths = layout.columns.iter().map(|rect| rect.width);
        (shown.collect(), widths.collect())
    }

    #[test]
    fn an_expanded_column_keeps_the_width_of_the_columns_it_hides() {
        let mut view = sample_view();
        assert_eq!(column_widths(&view, 120).1, [20; 6]);

        for (column, shown, widths) in [
            (0, vec![0, 1, 2], vec![80, 20, 20]),
            (1, vec![0, 1, 2], vec![20, 80, 20]),
            (2, vec![1, 2, 3], vec![20, 80, 20]),
            (3, vec![2, 3, 4], vec![20, 80, 20]),
            (4, vec![3, 4, 5], vec![20, 80, 20]),
            (5, vec![3, 4, 5], vec![20, 20, 80]),
        ] {
            view.select_column(column);
            view.toggle_expand();
            assert_eq!(
                column_widths(&view, 120),
                (shown.clone(), widths.clone()),
                "column {column}"
            );
            view.toggle_expand();
            assert_eq!(view.expanded_column(), None);
        }

        // 80 columns wide: the two next to it keep 80 / 6, and it gets the rest.
        view.select_column(1);
        view.toggle_expand();
        assert_eq!(column_widths(&view, 80), (vec![0, 1, 2], vec![13, 54, 13]));
        // Cancelled and Archived count as columns of the board as well.
        view.toggle_cancelled();
        assert_eq!(column_widths(&view, 120), (vec![0, 1, 2], vec![17, 86, 17]));
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Ready))
        );
        view.toggle_archived();
        assert_eq!(column_widths(&view, 120), (vec![0, 1, 2], vec![15, 90, 15]));
        view.toggle_cancelled();
        view.toggle_archived();
        assert_eq!(column_widths(&view, 120), (vec![0, 1, 2], vec![20, 80, 20]));

        // At the end of the board too.
        view.toggle_archived();
        view.toggle_cancelled();
        view.collapse_columns();
        view.select_column(7);
        view.toggle_expand();
        assert_eq!(view.expanded_column(), Some(BoardColumn::Archived));
        assert_eq!(column_widths(&view, 120), (vec![5, 6, 7], vec![15, 15, 90]));
    }

    #[test]
    fn two_or_three_columns_all_stay_and_one_column_cannot_expand() {
        let mut view = sample_view();
        view.columns = vec![Status::Backlog, Status::Ready];
        view.select_column(0);
        view.toggle_expand();
        assert_eq!(column_widths(&view, 120), (vec![0, 1], vec![60, 60]));
        assert!(view.hidden_columns().is_empty());

        view.collapse_columns();
        view.columns = vec![Status::Backlog, Status::Ready, Status::Done];
        view.select_column(0);
        view.toggle_expand();
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Backlog))
        );
        assert_eq!(column_widths(&view, 120), (vec![0, 1, 2], vec![40, 40, 40]));
        assert!(view.hidden_columns().is_empty());
        // The middle one gets the rest as well: there is none to hide.
        view.select_column(1);
        view.toggle_expand_column(1);
        assert_eq!(column_widths(&view, 120), (vec![0, 1, 2], vec![40, 40, 40]));

        view.columns = vec![Status::Backlog];
        view.select_column(0);
        view.toggle_expand();
        assert_eq!(view.expanded_column(), None);
        assert_eq!(column_widths(&view, 120), (vec![0], vec![120]));
    }

    #[test]
    fn a_tiny_screen_with_an_expanded_column_does_not_panic() {
        let mut view = sample_view();
        view.select_column(1);
        view.toggle_expand();
        for width in 1..48 {
            let (shown, widths) = column_widths(&view, width);
            // Each neighbour needs 8, and twice as much stays for the expanded one. That one was
            // alone before, so the first neighbour comes behind it.
            let expected = match width {
                1..28 => vec![1],
                28..36 => vec![1, 2],
                _ => vec![0, 1, 2],
            };
            assert_eq!(shown, expected, "{width}");
            assert_eq!(widths.len(), expected.len(), "{width}");
            let total: u32 = widths.iter().map(|width| u32::from(*width)).sum();
            assert!(total <= u32::from(width), "{width}: {widths:?}");
        }
        // Drawing them all is safe as well.
        for width in 1..48 {
            drawn(&view, Rect::new(0, 0, width, 20));
        }
    }

    #[test]
    fn the_status_line_names_the_hidden_columns_and_their_items() {
        let mut view = board_with(&[
            (Status::Backlog, 3),
            (Status::Ready, 5),
            (Status::InProgress, 2),
            (Status::Blocked, 1),
            (Status::Review, 4),
            (Status::Done, 2),
        ]);
        view.select_column(1);
        view.toggle_expand();
        let line = status_line(&view, 200, false).to_string();
        assert_eq!(line, "hidden: Blocked 1 · Review 4 · Done 2  ·  17 items");

        // What the last action came to comes first.
        view.info(StatusText::verbatim("cancelled column shown"));
        let line = status_line(&view, 200, false).to_string();
        assert!(
            line.starts_with("cancelled column shown  ·  hidden: Blocked 1"),
            "{line}"
        );

        // In Chinese the columns are named as their titles are.
        let chinese = in_chinese(|| status_line(&view, 200, false).to_string());
        assert!(
            chinese.contains("已隐藏：阻塞 1 · 评审 4 · 完成 2"),
            "{chinese}"
        );
        assert!(
            chinese.starts_with("cancelled column shown  ·  "),
            "{chinese}"
        );

        // The header shows it on the line above the columns, also at 80 columns.
        let [_, status] = header(&view, 120);
        assert!(
            status.contains("hidden: Blocked 1 · Review 4 · Done 2"),
            "{status}"
        );
        let [_, status] = header(&view, 80);
        assert!(status.contains("hidden: Blocked 1"), "{status}");
    }

    #[test]
    fn the_status_line_counts_a_separator_by_its_display_width() {
        let mut view = board_with(&[
            (Status::Backlog, 3),
            (Status::Ready, 5),
            (Status::InProgress, 2),
            (Status::Blocked, 1),
            (Status::Review, 4),
            (Status::Done, 2),
        ]);
        view.info(StatusText::verbatim("x"));
        view.select_column(1);
        view.toggle_expand();
        // 1 + 5 + 37 + 5 + 8 = 56: the hidden columns fit whole exactly here.
        let line = status_line(&view, 56, false);
        assert_eq!(
            line.to_string(),
            "x  ·  hidden: Blocked 1 · Review 4 · Done 2  ·  17 items"
        );
        assert_eq!(line.width(), 56);
    }

    #[test]
    fn a_hidden_column_line_that_just_fits_keeps_the_whole_blocked_number() {
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            // 84 columns wide, one item in every column, Done expanded with Cancelled
            // shown: the line with the last action's result nearly fills the header.
            let mut view = board_with(&[
                (Status::Backlog, 1),
                (Status::Ready, 1),
                (Status::InProgress, 1),
                (Status::Blocked, 1),
                (Status::Review, 1),
                (Status::Done, 1),
            ]);
            view.select_column(5);
            view.toggle_expand();
            view.toggle_cancelled();
            view.info(StatusText::verbatim("cancelled column shown"));
            for width in [80, 84] {
                let [_, status] = header(&view, width);
                assert!(!status.contains('…'), "{locale:?} {width}: {status}");
                let blocked = tr("Blocked");
                assert!(
                    status.contains(&format!("{blocked} 1")),
                    "{locale:?} {width}: {status}"
                );
            }
        }
        // 80 columns wide, ten items in Backlog, a marked Review card, Done expanded,
        // Cancelled shown; after the marks are cleared the same holds.
        TEST_LOCALE.set(Some(Locale::En));
        let mut view = board_with(&[
            (Status::Backlog, 10),
            (Status::Ready, 1),
            (Status::InProgress, 0),
            (Status::Blocked, 1),
            (Status::Review, 1),
            (Status::Done, 2),
        ]);
        view.select_column(5);
        view.toggle_expand();
        view.toggle_cancelled();
        view.marked.insert("S-13".to_string());
        let [_, status] = header(&view, 80);
        assert!(status.contains("Blocked 1"), "{status}");
        assert!(!status.contains('…'), "{status}");
        view.marked.clear();
        view.info(StatusText::verbatim("selection cleared"));
        let [_, status] = header(&view, 80);
        assert!(status.contains("Blocked 1"), "{status}");
        assert!(!status.contains('…'), "{status}");
    }

    #[test]
    fn an_expanded_column_is_where_the_pointer_finds_it() {
        let mut view = sample_view();
        view.select_column(1);
        view.toggle_expand();
        let area = Rect::new(0, 0, 120, 40);
        let part = |x, y| part_at(&view, area, x, y);
        // Backlog, Ready and In Progress, at 20, 80 and 20 columns.
        for (x, y, column) in [
            (0, 10, 0),
            (19, 38, 0),
            (20, 4, 1),
            (99, 30, 1),
            (50, 3, 1),
            (100, 3, 2),
            (119, 38, 2),
        ] {
            assert_eq!(part(x, y), Some(BoardPart::Column(column)), "{x},{y}");
        }
        assert_eq!(part(80, 0), None);
        assert_eq!(part(80, 39), None, "footer");

        // What can be clicked carries the place of its column in the board, and the
        // hidden ones have nothing on the screen.
        drawn(&view, area);
        let targets = view.targets.borrow();
        for x in 0..120 {
            assert_ne!(targets.at(x, 10), Some(Target::Column(3)));
            assert_ne!(targets.at(x, 10), Some(Target::Column(4)));
            assert_ne!(targets.at(x, 10), Some(Target::Column(5)));
        }
        assert_eq!(targets.at(50, 4), Some(Target::Card(1, 0)));
        assert_eq!(targets.at(10, 3), Some(Target::Column(0)));
        assert_eq!(targets.at(110, 3), Some(Target::Column(2)));
    }

    #[test]
    fn a_hidden_column_line_that_does_not_fit_keeps_blocked_when_it_has_items() {
        let mut view = board_with(&[
            (Status::Backlog, 3),
            (Status::Ready, 5),
            (Status::InProgress, 2),
            (Status::Blocked, 1),
            (Status::Review, 4),
            (Status::Done, 2),
        ]);
        view.select_column(1);
        view.toggle_expand();
        // Room for the whole line, then less.
        assert_eq!(
            hidden_columns_label(&view, 37).as_deref(),
            Some("hidden: Blocked 1 · Review 4 · Done 2")
        );
        assert_eq!(
            hidden_columns_label(&view, 23).as_deref(),
            Some("hidden: Blocked 1 (+2)")
        );
        assert_eq!(
            hidden_columns_label(&view, 17).as_deref(),
            Some("hidden: Blocked 1")
        );
        assert_eq!(
            hidden_columns_label(&view, 16).as_deref(),
            Some("Blocked 1")
        );
        assert_eq!(hidden_columns_label(&view, 9).as_deref(), Some("Blocked 1"));
        assert_eq!(hidden_columns_label(&view, 8), None);

        // Without a Blocked item, the shorter form only counts the columns.
        for item in &mut view.items {
            if item.status == Status::Blocked {
                item.status = Status::Done;
            }
        }
        assert_eq!(
            hidden_columns_label(&view, 17).as_deref(),
            Some("hidden: 3 columns")
        );
        assert_eq!(hidden_columns_label(&view, 16), None);

        // Two hidden columns.
        view.collapse_columns();
        view.columns = vec![
            Status::Backlog,
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ];
        view.select_column(1);
        view.toggle_expand();
        assert_eq!(
            hidden_columns_label(&view, 17).as_deref(),
            Some("hidden: 2 columns")
        );

        // One hidden column says "column".
        view.collapse_columns();
        view.columns = vec![
            Status::Backlog,
            Status::Ready,
            Status::InProgress,
            Status::Blocked,
        ];
        view.select_column(1);
        view.toggle_expand();
        assert_eq!(
            hidden_columns_label(&view, 16).as_deref(),
            Some("hidden: 1 column")
        );
        // And Blocked alone is the whole of the line.
        assert_eq!(
            hidden_columns_label(&view, 40).as_deref(),
            Some("hidden: Blocked 0")
        );

        // With an item in Blocked it stays even where only its name fits.
        view.collapse_columns();
        for item in &mut view.items {
            if item.status == Status::Ready {
                item.status = Status::Blocked;
                break;
            }
        }
        view.select_column(1);
        view.toggle_expand();
        assert_eq!(
            hidden_columns_label(&view, 40).as_deref(),
            Some("hidden: Blocked 1")
        );
        assert_eq!(
            hidden_columns_label(&view, 16).as_deref(),
            Some("Blocked 1")
        );
        assert_eq!(hidden_columns_label(&view, 8), None);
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
    fn the_header_names_the_view() {
        let mut view = sample_view();
        let [title, _] = header(&view, 200);
        assert!(title.contains("demo  ·  Current work  ·  no active sprint"));

        let mut active = burndown_sprint();
        active.ends_on = "2099-01-01".to_string();
        let mut closed = burndown_sprint();
        (closed.id, closed.name) = (2, "older".to_string());
        closed.state = SprintState::Closed;
        view.sprint = Some(active.clone());
        view.sprints = vec![active, closed];
        view.product_goal = Some("a goal that is longer than the header is wide ".repeat(3));

        for (sprint_view, label, sprint) in [
            (
                SprintView::CurrentWork,
                "Current work",
                "sprint-1 · 2026-12-01",
            ),
            (SprintView::All, "All items", "sprint-1 · 2026-12-01"),
            (
                SprintView::Sprint(1),
                "Sprint sprint-1 (active)",
                "2026-12-01",
            ),
            (SprintView::Sprint(2), "Sprint older (closed)", "2026-12-01"),
        ] {
            view.sprint_view = sprint_view;
            let [narrow, _] = header(&view, 80);
            assert!(
                narrow.contains(&format!("demo  ·  {label}  ·  ")),
                "{narrow}"
            );
            let [wide, _] = header(&view, 200);
            assert!(wide.contains(&format!("…  ·  {sprint}")), "{wide}");
        }
    }

    /// The lines of the only card of `view`, in a column that is wide enough.
    fn card(view: &BoardView) -> Vec<String> {
        let status = view.items[0].status.label();
        let mut columns = view.columns().into_iter();
        let column = columns.position(|column| column.label() == status);
        let column = column.expect("a column");
        let lines = card_lines(view, column, 0, &view.items[0], 60);
        lines.iter().map(Line::to_string).collect()
    }

    /// The same without its heading, its title and its bar.
    fn states(view: &BoardView) -> Vec<String> {
        let mut lines = card(view).split_off(2);
        lines.retain(|line| !is_bar(line));
        lines
    }

    fn is_bar(line: &str) -> bool {
        line.contains(['━', '─'])
    }

    /// An item that has passed its checks and waits for its review.
    fn checked() -> ReviewStages {
        ReviewStages {
            checks: Some(StageState::Passed(None)),
            review: Some(StageState::Open),
            is_accepted: false,
        }
    }

    #[test]
    fn a_backlog_card_says_that_it_is_in_the_active_sprint() {
        let mut view = sample_view();
        view.sprint = Some(burndown_sprint());
        view.items[0].status = Status::Backlog;
        assert!(states(&view).is_empty());
        view.items[0].sprint_id = Some(1);
        assert_eq!(states(&view), ["    this sprint"]);
    }

    #[test]
    fn a_pending_action_yields_to_the_recorded_finalize_round() {
        let mut view = sample_view();
        view.pending
            .insert("S-1".to_string(), SpawnKind::Finalize.into());
        assert_eq!(states(&view), ["    finalizing…"]);
        view.finalizes.insert(1, pending_finalize(1));
        assert_eq!(states(&view), ["    finalizing"]);
    }

    #[test]
    fn a_card_says_how_many_items_are_merged_before_it() {
        let mut view = sample_view();
        view.items[0].status = Status::Review;
        view.pending
            .insert("S-1".to_string(), SpawnKind::Finalize.into());
        // Automatic Review is accepting it, which is not all there is to say.
        let accepting = auto_review(1, AutoReviewStep::Accepting);
        view.auto_reviews.insert(1, accepting);
        let starting = ItemFinalize {
            opened_at: Some("2026-12-10T00:05:00Z".to_string()),
            ..queued_finalize(1, 0)
        };
        for (round, english, chinese) in [
            (
                queued_finalize(1, 2),
                "merge queue · 2 ahead",
                "排队合并 · 前面 2 项",
            ),
            (
                queued_finalize(1, 0),
                "merge queue · next",
                "排队合并 · 下一项",
            ),
            (starting, "starting a Finalizer", "正在启动收尾 Agent"),
        ] {
            view.finalizes.insert(1, round);
            assert_eq!(states(&view), [format!("    {english}")]);
            TEST_LOCALE.set(Some(Locale::Zh));
            let translated = states(&view).concat().replace(' ', "");
            assert_eq!(translated, chinese.replace(' ', ""));
            TEST_LOCALE.set(Some(Locale::En));
        }
    }

    #[test]
    fn a_card_in_review_says_what_it_does_now_right_below_what_needs_the_human() {
        for (locale, warning, now, agent, approved, passed) in [
            (
                Locale::En,
                "⚠ no report",
                "merge queue · 2 ahead",
                "✳ claude · working",
                "agent approved",
                "checks passed",
            ),
            (
                Locale::Zh,
                "⚠ 未报告完工",
                "排队合并 · 前面 2 项",
                "✳ claude · 工作中",
                "Agent 已通过",
                "校验已通过",
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = two_cards();
            view.items.truncate(1);
            view.items[0].status = Status::Review;
            view.items[0].title = "T".to_string();
            view.agent_kinds.developers.insert(1, "claude".to_string());
            view.agent_status.insert(1, "working".to_string());
            view.completions.insert(1, Completion::Missing);
            view.reviews
                .insert(1, finished_review(ReviewState::Approved));
            view.finalizes.insert(1, queued_finalize(1, 2));
            view.checks
                .insert(1, check_round(CheckState::Passed, "2026-12-26T00:00:00Z"));
            let lines = card(&view);
            let at = |text: &str| {
                lines
                    .iter()
                    .position(|line| line.contains(text))
                    .unwrap_or_else(|| panic!("{text} in {lines:#?}"))
            };
            assert_eq!(at(warning) + 1, at(now), "{lines:#?}");
            assert_eq!(at(now) + 1, at(agent), "{lines:#?}");
            let bar = lines.iter().position(|line| is_bar(line)).expect("a bar");
            assert!(at(agent) < bar, "{lines:#?}");
            assert!(bar < at(approved), "{lines:#?}");
            assert!(bar < at(passed), "{lines:#?}");
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_card_in_review_names_each_state_that_it_is_under_way_or_starting() {
        type Change = fn(&mut BoardView);
        let cases: [(&str, &str, Change); 14] = [
            (
                "merge queue · 2 ahead",
                "排队合并 · 前面 2 项",
                |view| {
                    view.finalizes.insert(1, queued_finalize(1, 2));
                },
            ),
            ("finalizing", "收尾中", |view| {
                view.finalizes.insert(1, pending_finalize(1));
            }),
            ("starting a Finalizer", "正在启动收尾 Agent", |view| {
                view.finalizes.insert(
                    1,
                    ItemFinalize {
                        opened_at: Some("2026-12-10T00:05:00Z".to_string()),
                        ..queued_finalize(1, 0)
                    },
                );
            }),
            ("reviewing", "审核中", |view| {
                view.reviews
                    .insert(1, finished_review(ReviewState::Pending));
            }),
            ("π pi · reviewing", "π pi · 审核中", |view| {
                view.agent_kinds.reviewers.insert(1, "pi".to_string());
                view.reviews
                    .insert(1, finished_review(ReviewState::Pending));
            }),
            ("checking", "校验中", |view| {
                view.checks
                    .insert(1, check_round(CheckState::Running, "2026-12-26T00:00:00Z"));
            }),
            ("reviewing…", "审核中…", |view| {
                view.pending
                    .insert("S-1".to_string(), SpawnKind::Review.into());
            }),
            ("finalizing…", "收尾中…", |view| {
                view.pending
                    .insert("S-1".to_string(), SpawnKind::Finalize.into());
            }),
            ("starting a Reviewer", "正在启动审核者", |view| {
                view.auto_reviews
                    .insert(1, auto_review(1, AutoReviewStep::Asking));
            }),
            ("returning for Rework", "正在退回返工", |view| {
                view.auto_reviews
                    .insert(1, auto_review(1, AutoReviewStep::Returning));
            }),
            ("accepting", "正在接受", |view| {
                view.auto_reviews
                    .insert(1, auto_review(1, AutoReviewStep::Accepting));
            }),
            ("checking", "校验中", |view| {
                view.checks
                    .insert(1, check_round(CheckState::Pending, "2026-12-26T00:00:00Z"));
            }),
            (
                "check queue · 2 ahead",
                "排队校验 · 前面 2 项",
                |view| {
                    let mut round = check_round(CheckState::Pending, "2026-12-26T00:00:00Z");
                    round.ahead = Some(2);
                    view.checks.insert(1, round);
                },
            ),
            (
                "check queue · 3 ahead",
                "排队校验 · 前面 3 项",
                |view| {
                    view.checks
                        .insert(1, check_round(CheckState::Failed, "2026-12-26T00:00:00Z"));
                    view.acceptances_ahead.insert(1, 3);
                },
            ),
        ];
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            for (english, chinese, change) in cases {
                let mut view = sample_view();
                view.items[0].status = Status::Review;
                change(&mut view);
                let expected = if locale == Locale::En {
                    english
                } else {
                    chinese
                };
                assert_eq!(states(&view), [format!("    {expected}")], "{expected}");
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_card_in_another_column_keeps_its_states_after_the_bar() {
        for (locale, pending, checking) in [
            (Locale::En, "reviewing…", "checking"),
            (Locale::Zh, "审核中…", "校验中"),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = sample_view();
            view.items[0].status = Status::InProgress;
            view.pending
                .insert("S-1".to_string(), SpawnKind::Review.into());
            view.checks
                .insert(1, check_round(CheckState::Running, "2026-12-26T00:00:00Z"));
            let lines = card(&view);
            let at = |text: &str| {
                lines
                    .iter()
                    .position(|line| line.contains(text))
                    .unwrap_or_else(|| panic!("{text} in {lines:#?}"))
            };
            let bar = lines.iter().position(|line| is_bar(line)).expect("a bar");
            assert!(bar < at(pending), "{lines:#?}");
            assert!(at(pending) < at(checking), "{lines:#?}");
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_merge_queue_card_is_readable_in_every_theme_and_mono() {
        let mut view = sample_view();
        view.items[0].status = Status::Review;
        view.finalizes.insert(1, queued_finalize(1, 2));
        for (locale, expected) in [
            (Locale::En, "merge queue · 2 ahead"),
            (Locale::Zh, "排队合并 · 前面 2 项"),
        ] {
            TEST_LOCALE.set(Some(locale));
            for selected in [false, true] {
                view.selected_col = if selected { 4 } else { 0 };
                in_every_theme(|theme| {
                    let lines = card_lines(&view, 4, 0, &view.items[0], 60);
                    let line = lines
                        .iter()
                        .find(|line| line.to_string().contains(expected))
                        .unwrap_or_else(|| panic!("{expected} in {lines:#?}"));
                    let text = line.to_string();
                    assert!(text.contains(expected), "{theme}: {text}");
                    let styled = line
                        .spans
                        .iter()
                        .filter(|span| !span.content.trim().is_empty());
                    let styled: Vec<_> = styled.collect();
                    assert!(!styled.is_empty(), "{theme}: {text}");
                    let modifier = if selected {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    };
                    for span in styled {
                        assert_eq!(span.style.fg, Some(muted_text()), "{theme}: {text}");
                        assert_eq!(span.style.add_modifier, modifier, "{theme}: {text}");
                    }
                    if theme == "mono" {
                        // No colour sets it apart; its words have to.
                        assert!(text.contains(expected), "{theme}: {text}");
                    }
                });
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_merge_queue_card_does_not_repeat_that_its_agent_is_idle() {
        let mut view = sample_view();
        view.items[0].status = Status::Review;
        view.finalizes.insert(1, queued_finalize(1, 2));
        view.agent_kinds.developers.insert(1, "claude".to_string());
        view.agent_status.insert(1, "idle".to_string());
        for (locale, now, agent, idle) in [
            (Locale::En, "merge queue · 2 ahead", "✳ claude", "idle"),
            (Locale::Zh, "排队合并 · 前面 2 项", "✳ claude", "空闲"),
        ] {
            TEST_LOCALE.set(Some(locale));
            let text = card(&view).join("\n");
            assert!(text.contains(now), "{text}");
            assert!(text.contains(agent), "{text}");
            assert!(!text.contains(idle), "{text}");
        }
        // Without a known kind the whole line of an idle agent is gone.
        view.agent_kinds.developers.clear();
        TEST_LOCALE.set(Some(Locale::En));
        let text = card(&view).join("\n");
        assert!(!text.contains("idle"), "{text}");
        assert!(!text.contains('●'), "{text}");
        // When it is not waiting to be merged, the card still says that it is idle.
        view.finalizes.clear();
        let text = card(&view).join("\n");
        assert!(text.contains("● idle"), "{text}");
        TEST_LOCALE.set(None);
    }

    /// A card has 22 columns for it in a window that is 170 wide.
    #[test]
    fn a_card_says_how_far_its_item_is_prepared_ahead() {
        let forms = |state| {
            let round = prepared_ahead(1, state);
            [60, 22, 15].map(|room| merge_queue_label(&round, room))
        };
        for (locale, state, expected) in [
            (
                Locale::En,
                AheadState::Preparing,
                [
                    "preparing ahead · after S-9",
                    "preparing ahead · S-9",
                    "preparing ahead",
                ],
            ),
            (
                Locale::En,
                AheadState::Ready,
                [
                    "prepared ahead · waits for S-9",
                    "prepared · after S-9",
                    "prepared",
                ],
            ),
            (
                Locale::En,
                AheadState::Failed,
                [
                    "prepare failed · after S-9",
                    "prepare failed · S-9",
                    "prepare failed",
                ],
            ),
            (
                Locale::Zh,
                AheadState::Preparing,
                [
                    "提前准备 · 前一项 S-9",
                    "提前准备 · 前一项 S-9",
                    "提前准备 · S-9",
                ],
            ),
            (
                Locale::Zh,
                AheadState::Ready,
                ["已提前准备好 · 等 S-9", "已提前准备好 · 等 S-9", "已准备好"],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            assert_eq!(forms(state), expected);
        }
        TEST_LOCALE.set(None);
        // Once it is its turn, nobody prepares it any more.
        let starting = ItemFinalize {
            opened_at: Some("2026-12-10T00:00:00Z".to_string()),
            ..prepared_ahead(1, AheadState::Ready)
        };
        assert_eq!(merge_queue_label(&starting, 60), starting.label());
    }

    #[test]
    fn a_merge_queue_label_gets_shorter_and_never_cuts_a_number() {
        let mut view = sample_view();
        view.items[0].status = Status::Review;
        view.finalizes.insert(1, queued_finalize(1, 2));
        let shown = |view: &BoardView, width: u16| {
            let lines = card_lines(view, 4, 0, &view.items[0], width);
            lines
                .into_iter()
                .map(|line| line.to_string())
                .find(|line| line.contains("merge") || line.contains("合并"))
        };
        for (locale, forms, next) in [
            (
                Locale::En,
                [
                    (40, "    merge queue · 2 ahead"),
                    (20, "    merge · 2 ahead"),
                    (11, "  merge +2"),
                ],
                (40, "    merge queue · next", 11, "  merge"),
            ),
            (
                Locale::Zh,
                [
                    (40, "    排队合并 · 前面 2 项"),
                    (20, "    合并 · 前面 2 项"),
                    (11, "  合并 +2"),
                ],
                (40, "    排队合并 · 下一项", 11, "  合并"),
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            view.finalizes.insert(1, queued_finalize(1, 2));
            for (width, expected) in forms {
                assert_eq!(shown(&view, width).as_deref(), Some(expected), "{width}");
            }
            for width in 11..=40 {
                let line = shown(&view, width).expect("a queue line");
                assert!(
                    Span::raw(&line).width() <= usize::from(width),
                    "{width}: {line}"
                );
                assert!(line.contains('2'), "{width}: {line}");
            }
            // A number is never cut, however many digits it has.
            view.finalizes.insert(1, queued_finalize(1, 1234));
            let lines: Vec<String> = card_lines(&view, 4, 0, &view.items[0], 11)
                .iter()
                .map(Line::to_string)
                .collect();
            let text = lines.join("\n");
            assert!(text.contains("+1234"), "{text:#?}");
            let queue: Vec<_> = lines
                .iter()
                .filter(|line| line.contains("merge") || line.contains("合并"))
                .collect();
            assert!(!queue.is_empty(), "{lines:#?}");
            assert!(queue.iter().all(|line| !line.contains('…')), "{lines:#?}");
            view.finalizes.insert(1, queued_finalize(1, 12));
            for width in 11..=40 {
                let line = shown(&view, width).expect("a queue line");
                assert!(
                    Span::raw(&line).width() <= usize::from(width),
                    "{width}: {line}"
                );
                assert!(line.contains("12"), "{width}: {line}");
            }
            let (width, expected, compact_width, compact) = next;
            view.finalizes.insert(1, queued_finalize(1, 0));
            assert_eq!(shown(&view, width).as_deref(), Some(expected), "{width}");
            assert_eq!(shown(&view, compact_width).as_deref(), Some(compact));
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_card_in_review_shows_queued_checks_at_the_top_and_not_twice() {
        for (locale, warning, now, kind, agent_queued, checking, failed, ahead3) in [
            (
                Locale::En,
                "⚠ no report",
                "check queue · 2 ahead",
                "✳ claude",
                "claude · queued",
                "checking",
                "checks failed",
                "check queue · 3 ahead",
            ),
            (
                Locale::Zh,
                "⚠ 未报告完工",
                "排队校验 · 前面 2 项",
                "✳ claude",
                "claude · 排队中",
                "校验中",
                "校验未通过",
                "排队校验 · 前面 3 项",
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = two_cards();
            view.items.truncate(1);
            view.items[0].status = Status::Review;
            view.items[0].title = "T".to_string();
            view.agent_kinds.developers.insert(1, "claude".to_string());
            view.agent_status.insert(1, AGENT_QUEUED.to_string());
            view.completions.insert(1, Completion::Missing);
            let mut round = check_round(CheckState::Pending, &view.now.to_string());
            round.ahead = Some(2);
            view.checks.insert(1, round);
            let lines = card(&view);
            let text = lines.join("\n");
            assert_eq!(text.matches(now).count(), 1, "{text}");
            assert!(text.contains(kind), "{text}");
            assert!(!text.contains(agent_queued), "{text}");
            assert!(!text.contains(checking), "{text}");
            let at = |needle: &str| {
                lines
                    .iter()
                    .position(|line| line.contains(needle))
                    .unwrap_or_else(|| panic!("{needle} in {lines:#?}"))
            };
            assert_eq!(at(warning) + 1, at(now), "{lines:#?}");
            assert_eq!(at(now) + 1, at(kind), "{lines:#?}");
            let bar = lines.iter().position(|line| is_bar(line)).expect("a bar");
            assert!(at(kind) < bar, "{lines:#?}");

            // Waiting to accept shows the queue instead of an earlier failed run.
            view.agent_status.clear();
            view.checks
                .insert(1, check_round(CheckState::Failed, &view.now.to_string()));
            view.acceptances_ahead.insert(1, 3);
            let text = card(&view).join("\n");
            assert!(text.contains(ahead3), "{text}");
            assert!(!text.contains(failed), "{text}");
            assert!(!text.contains(checking), "{text}");

            // Without a known kind, a repeated status takes its whole line with it.
            view.acceptances_ahead.clear();
            let mut round = check_round(CheckState::Pending, &view.now.to_string());
            round.ahead = Some(2);
            view.checks.insert(1, round);
            view.agent_status.insert(1, AGENT_QUEUED.to_string());
            view.agent_kinds.developers.clear();
            let text = card(&view).join("\n");
            assert!(!text.contains(agent_queued), "{text}");
            assert!(!text.contains("● "), "{text}");
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_check_queue_card_is_readable_in_every_theme_and_mono() {
        let mut view = sample_view();
        view.items[0].status = Status::Review;
        let mut round = check_round(CheckState::Pending, "2026-12-26T00:00:00Z");
        round.ahead = Some(2);
        assert_eq!(check_color(&round), muted_text());
        view.checks.insert(1, round);
        for (locale, expected) in [
            (Locale::En, "check queue · 2 ahead"),
            (Locale::Zh, "排队校验 · 前面 2 项"),
        ] {
            TEST_LOCALE.set(Some(locale));
            for selected in [false, true] {
                view.selected_col = if selected { 4 } else { 0 };
                in_every_theme(|theme| {
                    let lines = card_lines(&view, 4, 0, &view.items[0], 60);
                    let line = lines
                        .iter()
                        .find(|line| line.to_string().contains(expected))
                        .unwrap_or_else(|| panic!("{expected} in {lines:#?}"));
                    let text = line.to_string();
                    let styled = line
                        .spans
                        .iter()
                        .filter(|span| !span.content.trim().is_empty());
                    let styled: Vec<_> = styled.collect();
                    assert!(!styled.is_empty(), "{theme}: {text}");
                    let modifier = if selected {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    };
                    for span in styled {
                        assert_eq!(span.style.fg, Some(muted_text()), "{theme}: {text}");
                        assert_eq!(span.style.add_modifier, modifier, "{theme}: {text}");
                    }
                    assert!(text.contains(expected), "{theme}: {text}");
                });
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_check_queue_label_gets_shorter_and_never_cuts_a_number() {
        let mut view = sample_view();
        view.items[0].status = Status::Review;
        let set = |view: &mut BoardView, ahead: u32| {
            let mut round = check_round(CheckState::Pending, "2026-12-26T00:00:00Z");
            round.ahead = Some(ahead);
            view.checks.insert(1, round);
        };
        let shown = |view: &BoardView, width: u16| {
            let lines = card_lines(view, 4, 0, &view.items[0], width);
            lines
                .into_iter()
                .map(|line| line.to_string())
                .find(|line| line.contains("check") || line.contains("校验"))
        };
        for (locale, forms) in [
            (
                Locale::En,
                [
                    (40, "    check queue · 2 ahead"),
                    (20, "    check · 2 ahead"),
                    (11, "  check +2"),
                ],
            ),
            (
                Locale::Zh,
                [
                    (40, "    排队校验 · 前面 2 项"),
                    (20, "    校验 · 前面 2 项"),
                    (11, "  校验 +2"),
                ],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            set(&mut view, 2);
            for (width, expected) in forms {
                assert_eq!(shown(&view, width).as_deref(), Some(expected), "{width}");
            }
            for width in 11..=40 {
                let line = shown(&view, width).expect("a check queue line");
                assert!(
                    Span::raw(&line).width() <= usize::from(width),
                    "{width}: {line}"
                );
                assert!(line.contains('2'), "{width}: {line}");
            }
            // A number is never cut, however many digits it has.
            set(&mut view, 1234);
            let lines: Vec<String> = card_lines(&view, 4, 0, &view.items[0], 11)
                .iter()
                .map(Line::to_string)
                .collect();
            let text = lines.join("\n");
            assert!(text.contains("+1234"), "{text:#?}");
            let queue: Vec<_> = lines
                .iter()
                .filter(|line| line.contains("check") || line.contains("校验"))
                .collect();
            assert!(!queue.is_empty(), "{lines:#?}");
            assert!(queue.iter().all(|line| !line.contains('…')), "{lines:#?}");
            set(&mut view, 12);
            for width in 11..=40 {
                let line = shown(&view, width).expect("a check queue line");
                assert!(
                    Span::raw(&line).width() <= usize::from(width),
                    "{width}: {line}"
                );
                assert!(line.contains("12"), "{width}: {line}");
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_now_line_of_a_review_card_stays_visible_when_its_column_cuts_it_off() {
        for (locale, label) in [(Locale::En, "merge +2"), (Locale::Zh, "合并 +2")] {
            TEST_LOCALE.set(Some(locale));
            let mut view = sample_view();
            let template = view.items[0].clone();
            view.items = (1..=3)
                .map(|id| {
                    let mut item = template.clone();
                    item.id = id;
                    item.key = format!("S-{id}");
                    item.title = format!("item {id}");
                    item.status = Status::Review;
                    item
                })
                .collect();
            view.finalizes = (1..=3).map(|id| (id, queued_finalize(id, 2))).collect();
            view.selected_col = 4;
            view.selected_row = 0;
            let cells = screen_cells(120, 13, |frame| draw(frame, &view));
            let rows: Vec<String> = cells.iter().map(|row| row.concat()).collect();
            let screen = rows.join("\n");
            let key = rows
                .iter()
                .position(|row| row.contains("S-2"))
                .unwrap_or_else(|| panic!("S-2 in {screen}"));
            assert!(
                rows[key..].iter().any(|row| row.contains(label)),
                "{screen}"
            );
            // The rest of the card is below the border, and the next one is out of sight.
            assert!(!screen.contains("S-3"), "{screen}");
            assert!(screen.contains("S-2"), "{screen}");
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_card_says_what_its_item_waits_for_before_it_starts() {
        let mut view = sample_view();
        view.items[0].status = Status::Ready;
        for (queued, english, chinese) in [
            (
                queued_start(1, &["S-2", "S-3"], 1),
                "starts after S-2, S-3",
                "排队启动 · 等 S-2, S-3",
            ),
            (
                queued_behind(&["S-2"], queued_start(1, &[], 1)),
                "once S-2 is merged",
                "等 S-2 合并",
            ),
            (
                queued_behind(&["S-2"], queued_start(1, &["S-3"], 1)),
                "starts after S-3",
                "排队启动 · 等 S-3",
            ),
            (
                queued_start(1, &[], 1),
                "start queue · 1 ahead",
                "排队启动 · 前面 1 项",
            ),
            (
                queued_start(1, &[], 0),
                "start queue · next",
                "排队启动 · 下一项",
            ),
            (starting(1), "starting its agent", "正在启动 Agent"),
            (
                queued_on("mini", false, queued_start(1, &["S-2"], 0)),
                "starts after S-2",
                "排队启动 · 等 S-2",
            ),
            (
                queued_on("mini", false, queued_start(1, &[], 1)),
                "once mini is online",
                "等 mini 上线",
            ),
            (
                queued_on("mini", true, queued_start(1, &[], 1)),
                "on mini · 1 ahead",
                "排在 mini 上 · 前面 1 项",
            ),
            (
                queued_on("mini", true, queued_start(1, &[], 0)),
                "next on mini",
                "mini 有空位就启动",
            ),
        ] {
            view.queued_starts.insert(1, queued);
            assert_eq!(states(&view), [format!("    {english}")]);
            TEST_LOCALE.set(Some(Locale::Zh));
            let translated = states(&view).concat().replace(' ', "");
            assert_eq!(translated, chinese.replace(' ', ""));
            TEST_LOCALE.set(Some(Locale::En));
        }
        // This board starts it, and knows more.
        view.pending
            .insert("S-1".to_string(), SpawnKind::Start.into());
        assert_eq!(states(&view), ["    starting…"]);
    }

    /// The Machine has a line of its own, as that of an item which is assigned to one.
    #[test]
    fn a_card_says_that_the_queue_chooses_the_machine_and_which_one_it_would_be() {
        let mut view = sample_view();
        view.items[0].status = Status::Ready;
        let without = |lack, ahead| queued_without(lack, queued_start(1, &[], ahead));
        for (queued, english, chinese) in [
            (
                queued_anywhere("air", queued_start(1, &["S-2"], 0)),
                ["▣ any → air", "starts after S-2"],
                ["▣ 由队列选 → air", "排队启动 · 等 S-2"],
            ),
            (
                queued_anywhere("air", queued_start(1, &[], 0)),
                ["▣ any → air", "start queue · next"],
                ["▣ 由队列选 → air", "排队启动 · 下一项"],
            ),
            (
                without(Lack::Room, 0),
                ["▣ any machine", "start queue · next"],
                ["▣ 由队列选", "排队启动 · 下一项"],
            ),
            (
                without(Lack::Room, 12),
                ["▣ any machine", "start queue · 12 ahead"],
                ["▣ 由队列选", "排队启动 · 前面 12 项"],
            ),
            (
                without(Lack::Online, 0),
                ["▣ any machine", "once one is online"],
                ["▣ 由队列选", "等机器上线"],
            ),
            (
                without(Lack::Machine, 0),
                ["▣ any machine", "no machine to choose"],
                ["▣ 由队列选", "没有可选的机器"],
            ),
            // This computer, by now for good.
            (
                queued_anywhere("mac", starting(1)),
                ["▣ mac", "starting its agent"],
                ["▣ mac", "正在启动 Agent"],
            ),
        ] {
            view.queued_starts.insert(1, queued);
            for (locale, expected) in [(Locale::En, english), (Locale::Zh, chinese)] {
                TEST_LOCALE.set(Some(locale));
                let shown = states(&view);
                assert_eq!(shown.len(), 2, "{shown:#?}");
                for (line, expected) in shown.iter().zip(expected) {
                    assert_eq!(line.replace(' ', ""), expected.replace(' ', ""));
                    assert!(Span::raw(expected).width() <= 22, "{expected}");
                }
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_due_date_only_has_a_year_that_is_not_this_one() {
        let today = Date::constant(2026, 12, 28);
        for (due, is_open, english, chinese) in [
            (
                "2026-12-24",
                true,
                "due 12-24 · overdue",
                "截止 12-24 · 已超期",
            ),
            ("2026-12-24", false, "due 12-24", "截止 12-24"),
            ("2026-12-28", true, "due 12-28", "截止 12-28"),
            ("2027-01-15", true, "due 2027-01-15", "截止 2027-01-15"),
            (
                "2025-12-31",
                true,
                "due 2025-12-31 overdue",
                "截止 2025-12-31 已超期",
            ),
            ("2025-12-31", false, "due 2025-12-31", "截止 2025-12-31"),
        ] {
            let is_overdue = english.ends_with("overdue");
            for (locale, expected) in [(Locale::En, english), (Locale::Zh, chinese)] {
                TEST_LOCALE.set(Some(locale));
                let (text, color) = due_state(due, is_open, today);
                assert_eq!(text, expected);
                assert_eq!(color, if is_overdue { yellow() } else { gray() }, "{due}");
                assert!(Span::raw(&text).width() <= 22, "{text}");
            }
        }
    }

    #[test]
    fn a_queue_or_a_due_date_takes_one_line_of_22_columns() {
        /// Every column has as many as the narrowest of a window with 170.
        const WINDOW: u16 = 168;
        let mut ready = sample_view();
        ready.items[0].status = Status::Ready;
        ready.items[0].due_on = Some("2020-12-24".to_string());
        let mut review = sample_view();
        review.items[0].status = Status::Review;
        let columns = board_layout(&ready, Rect::new(0, 0, WINDOW, 40)).columns;
        for column in [1, 4] {
            let inner = Block::bordered().inner(columns[column]);
            assert_eq!(usize::from(inner.width), CARD_INDENT.len() + 22);
        }

        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            let before = column_rows(&ready, WINDOW, 1).len();
            for queued in [
                queued_start(1, &["S-2"], 0),
                queued_start(1, &["S-1234"], 0),
                queued_behind(&["S-1234"], queued_start(1, &[], 0)),
                queued_start(1, &[], 0),
                queued_start(1, &[], 12),
                starting(1),
                queued_on("mini", false, queued_start(1, &[], 0)),
                queued_on("mini", true, queued_start(1, &[], 0)),
            ] {
                ready.queued_starts.insert(1, queued);
                let rows = column_rows(&ready, WINDOW, 1);
                assert_eq!(rows.len(), before + 1, "{rows:#?}");
                assert!(rows[before].contains("2020-12-24"), "{rows:#?}");
            }
            ready.queued_starts.clear();

            let before = column_rows(&review, WINDOW, 4).len();
            for ahead in [0, 2, 12] {
                review.finalizes.insert(1, queued_finalize(1, ahead));
                let rows = column_rows(&review, WINDOW, 4);
                assert_eq!(rows.len(), before + 1, "{rows:#?}");
            }
            review.finalizes.clear();
        }
    }

    #[test]
    fn a_verdict_only_shows_while_the_item_is_in_review() {
        let mut view = sample_view();
        view.reviews
            .insert(1, finished_review(ReviewState::Rejected));
        view.items[0].status = Status::Review;
        assert_eq!(states(&view), ["    agent rejected"]);

        // Requesting changes moves the item out of Review; the stale verdict
        // must not keep painting the card. `item review show` keeps the round.
        view.items[0].status = Status::InProgress;
        assert!(states(&view).is_empty());
    }

    /// The bar on the first card of `view` in a column with room for `width` cells.
    fn bar(view: &BoardView, width: u16) -> Option<Line<'static>> {
        let column = match view.items[0].status {
            Status::InProgress => 2,
            _ => 4,
        };
        let lines = card_lines(view, column, 0, &view.items[0], width);
        let has_number = |line: &Line| line.spans.last().is_some_and(|it| it.content.contains('/'));
        let is_bar = |line: &Line| is_bar(&line.to_string()) || has_number(line);
        lines.into_iter().skip(2).find(is_bar)
    }

    #[test]
    fn only_a_card_in_progress_or_in_review_has_a_bar() {
        let mut view = two_cards();
        (view.show_cancelled, view.show_archived) = (true, true);
        view.steps.insert(1, Steps { done: 3, total: 5 });
        view.stages.insert(1, checked());
        let bars = |view: &BoardView, column: usize| {
            let item = &view.items[0];
            let lines = card_lines(view, column, 0, item, 20);
            let lines = lines.iter().map(Line::to_string);
            lines.filter(|line| is_bar(line)).collect::<Vec<_>>()
        };
        for (column, shown) in view.columns().into_iter().enumerate() {
            let BoardColumn::Status(status) = shown else {
                view.items[0].status = Status::Review;
                view.items[0].archived_at = Some("2026-12-30T00:00:00Z".to_string());
                assert!(bars(&view, column).is_empty(), "archived");
                continue;
            };
            view.items[0].status = status;
            let expected = match status {
                Status::InProgress => vec!["    ━━━━━━━───── 3/5"],
                Status::Review => vec!["    ━━━━──────── 1/3"],
                _ => Vec::new(),
            };
            assert_eq!(bars(&view, column), expected, "{status}");
        }
    }

    #[test]
    fn a_bar_without_reported_steps_is_empty_and_has_no_number() {
        let mut view = two_cards();
        let shown = |view: &BoardView| bar(view, 20).expect("a bar").to_string();
        let empty = format!("    {}", "─".repeat(16));
        assert_eq!(shown(&view), empty);
        // At another machine as well, which does not say how many there are.
        view.items[0].machine = Some("mini".to_string());
        assert_eq!(shown(&view), empty);
        // Here the agent has divided its work, but not done any of it.
        view.steps.insert(1, Steps { done: 0, total: 5 });
        assert_eq!(shown(&view), "    ──────────── 0/5");
        view.steps.insert(1, Steps { done: 5, total: 5 });
        assert_eq!(shown(&view), "    ━━━━━━━━━━━━ 5/5");
    }

    #[test]
    fn a_new_commit_takes_back_what_the_bar_of_an_item_in_review_has() {
        let mut view = two_cards();
        view.items[0].status = Status::Review;
        let passed = || Some(StageState::Passed(Some("a".to_string())));
        let stages = ReviewStages {
            checks: passed(),
            review: passed(),
            is_accepted: false,
        };
        view.stages.insert(1, stages);
        for (commit, shown) in [("a", "    ━━━━━━━━──── 2/3"), ("b", "    ──────────── 0/3")]
        {
            view.commits.insert(1, commit.to_string());
            assert_eq!(bar(&view, 20).expect("a bar").to_string(), shown);
        }
    }

    #[test]
    fn a_bar_has_the_colour_of_the_priority_as_far_as_it_is_done() {
        let mut view = two_cards();
        view.steps.insert(1, Steps { done: 3, total: 5 });
        in_every_theme(|theme| {
            for selected in [false, true] {
                (view.selected_col, view.selected_row) = (2, usize::from(!selected));
                let mut colors = Vec::new();
                for priority in 1..=5 {
                    view.items[0].priority = priority;
                    let bar = bar(&view, 20).expect("a bar");
                    let spans = bar.spans.iter();
                    let spans = spans.filter(|span| !span.content.trim().is_empty());
                    let spans: Vec<_> = spans
                        .map(|span| (span.content.as_ref(), span.style.fg))
                        .collect();
                    let expected = [
                        ("━━━━━━━", Some(priority_color(priority))),
                        ("─────", Some(bar_rest(selected))),
                        ("3/5", Some(gray())),
                    ];
                    assert_eq!(spans, expected, "{theme}, P{priority}, {selected}");
                    assert!(!colors.contains(&spans[0].1), "{theme}, P{priority}");
                    colors.push(spans[0].1);
                }
            }
        });
    }

    #[test]
    fn a_bar_gives_way_to_its_number_in_a_narrow_column_and_never_cuts_it() {
        let mut view = two_cards();
        for (steps, width, shown) in [
            ((1, 5), 12, Some("    ━─── 1/5")),
            ((1, 5), 11, Some("    1/5")),
            ((1, 5), 7, Some("    1/5")),
            ((1, 5), 6, Some("  1/5")),
            ((1, 5), 4, None),
            ((12, 15), 14, Some("    ━━━─ 12/15")),
            ((12, 15), 13, Some("    12/15")),
            ((12, 15), 8, Some("  12/15")),
            ((12, 15), 6, None),
            // There is always a part that is done, and one that is not.
            ((1, 99), 20, Some("    ━────────── 1/99")),
            ((98, 99), 20, Some("    ━━━━━━━━━─ 98/99")),
        ] {
            let (done, total) = steps;
            view.steps.insert(1, Steps { done, total });
            let line = bar(&view, width).map(|line| line.to_string());
            assert_eq!(line.as_deref(), shown, "{steps:?} in {width}");
        }
        view.steps.clear();
        assert_eq!(bar(&view, 8).expect("a bar").to_string(), "    ────");
    }

    #[test]
    fn a_card_in_review_says_how_much_its_item_changes() {
        let mut view = two_cards();
        view.changes.insert(1, changes(131, 36));
        let is_shown = |view: &BoardView| card(view).iter().any(|line| line.contains('+'));
        for status in Status::ALL {
            view.items[0].status = status;
            view.show_cancelled = true;
            assert_eq!(is_shown(&view), status == Status::Review, "{status}");
        }
        view.items[0].status = Status::Review;
        view.checks
            .insert(1, check_round(CheckState::Passed, "2026-12-26T00:00:00Z"));
        assert_eq!(
            states(&view),
            ["    ● working", "    diff: +131 -36", "    checks passed"]
        );
        for (locale, label) in [(Locale::En, "diff:"), (Locale::Zh, "改动：")] {
            TEST_LOCALE.set(Some(locale));
            in_every_theme(|theme| {
                let lines = card_lines(&view, 4, 0, &view.items[0], 60);
                let line = lines.iter().find(|line| line.to_string().contains('+'));
                let spans = line.expect("the changes").spans.iter();
                let colors = spans.map(|span| (span.content.trim(), span.style.fg));
                let colors: Vec<_> = colors.filter(|(text, _)| !text.is_empty()).collect();
                let expected = [
                    (label, Some(gray())),
                    ("+131", Some(green())),
                    ("-36", Some(red())),
                ];
                assert_eq!(colors, expected, "{theme}");
            });
        }
        TEST_LOCALE.set(None);
        // Nothing is known about it, for example because it has no branch.
        view.changes.clear();
        assert!(!is_shown(&view));
    }

    #[test]
    fn the_changes_on_a_card_get_shorter_but_never_cut_a_number() {
        /// Each form with the narrowest column that has it, for every width down to 8.
        type Forms = &'static [(u16, &'static str)];

        let mut view = sample_view();
        view.items[0].status = Status::Review;
        let forms: [((u64, u64), Forms); 4] = [
            (
                (0, 0),
                &[
                    (15, "    diff: +0 -0"),
                    (14, "    diff: +0-0"),
                    // From here on the line begins further to the left.
                    (13, "  diff: +0 -0"),
                    (12, "  diff: +0-0"),
                    (8, "  +0 -0"),
                ],
            ),
            (
                (131, 36),
                &[
                    (18, "    diff: +131 -36"),
                    (17, "    diff: +131-36"),
                    (14, "    +131 -36"),
                    (10, "  +131 -36"),
                    (9, "  +131-36"),
                ],
            ),
            (
                (1310, 366),
                &[
                    (20, "    diff: +1310 -366"),
                    (19, "    diff: +1310-366"),
                    (14, "    +1310 -366"),
                    (12, "  +1310 -366"),
                    (11, "  +1310-366"),
                    (9, "  +1k-366"),
                ],
            ),
            (
                (12_500, 1366),
                &[
                    (22, "    diff: +12500 -1366"),
                    (21, "    diff: +12500-1366"),
                    (16, "    +12500 -1366"),
                    (15, "    +12500-1366"),
                    (14, "    +13k-1k"),
                    (13, "  +12500-1366"),
                    (9, "  +13k-1k"),
                ],
            ),
        ];
        for (locale, label) in [(Locale::En, "diff: "), (Locale::Zh, "改动：")] {
            TEST_LOCALE.set(Some(locale));
            for ((added, removed), forms) in forms {
                view.changes.insert(1, changes(added, removed));
                for width in 8..=40 {
                    let form = forms.iter().find(|(narrowest, _)| width >= *narrowest);
                    let expected = form.map(|(_, text)| text.replace("diff: ", label));
                    let card = card_lines(&view, 4, 0, &view.items[0], width);
                    let mut card = card.iter().map(Line::to_string);
                    let line = card.find(|line| line.contains('+'));
                    assert_eq!(line, expected, "+{added} -{removed} in {width}");
                }
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_card_says_when_its_agent_stopped_without_a_report() {
        let mut view = sample_view();
        view.items[0].status = Status::Review;
        assert!(states(&view).is_empty());
        view.completions.insert(1, Completion::Missing);
        assert_eq!(states(&view), ["    ⚠ no report"]);
    }

    #[test]
    fn a_card_says_when_automatic_review_needs_the_human() {
        let mut view = sample_view();
        view.items[0].status = Status::Review;
        for (step, text) in [
            (AutoReviewStep::Checking, None),
            (AutoReviewStep::Asking, Some("    starting a Reviewer")),
            (AutoReviewStep::Reviewing, None),
            (
                AutoReviewStep::CheckingQuota,
                Some("    checking the quota"),
            ),
            (AutoReviewStep::Returning, Some("    returning for Rework")),
            (AutoReviewStep::Accepting, Some("    accepting")),
            (AutoReviewStep::Approved, None),
            (AutoReviewStep::Stopped, Some("    ⚠ needs you")),
        ] {
            view.auto_reviews.insert(1, auto_review(1, step));
            assert_eq!(states(&view), Vec::from_iter(text), "{step:?}");
        }
    }

    #[test]
    fn a_card_says_who_waits_for_an_answer_and_where() {
        let mut view = sample_view();
        view.items[0].status = Status::Review;
        let mut review = auto_review(1, AutoReviewStep::Stopped);
        review.stop_cause = Some(StopCause::Failed);
        let waiting = Waiting {
            assignment: Assignment::Review,
            agent: "codex".to_string(),
            repo: "~/work/demo".to_string(),
        };
        review.note = Some(waiting.to_string());
        view.auto_reviews.insert(1, review);
        assert_eq!(
            states(&view),
            ["    ⚠ codex waits for you in demo: f, then v"]
        );

        TEST_LOCALE.set(Some(Locale::Zh));
        assert_eq!(
            states(&view),
            ["    ⚠ codex 在 demo 等你确认：先按 f，再按 v"]
        );
    }

    #[test]
    fn a_card_names_the_keys_from_the_config_that_answer_a_waiter() {
        let keys = [
            ("focus", "g"),
            ("start", "h"),
            ("rework", "k"),
            ("review", "x"),
            ("done", "l"),
        ]
        .map(|(name, key)| (name.to_string(), key.to_string()));
        for (assignment, then) in [
            (Assignment::Start, "h"),
            (Assignment::Rework, "k"),
            (Assignment::Review, "x"),
            (Assignment::Finalize, "l"),
        ] {
            let mut view = sample_view();
            view.items[0].status = Status::Review;
            let mut review = auto_review(1, AutoReviewStep::Stopped);
            review.stop_cause = Some(StopCause::Failed);
            let waiting = Waiting {
                assignment,
                agent: "codex".to_string(),
                repo: "~/work/demo".to_string(),
            };
            review.note = Some(waiting.to_string());
            view.auto_reviews.insert(1, review);
            view.keymap = Keymap::from_config(&keys.clone().into());

            TEST_LOCALE.set(Some(Locale::En));
            assert_eq!(
                states(&view),
                [format!("    ⚠ codex waits for you in demo: g, then {then}")],
                "{assignment:?}"
            );
            TEST_LOCALE.set(Some(Locale::Zh));
            assert_eq!(
                states(&view),
                [format!("    ⚠ codex 在 demo 等你确认：先按 g，再按 {then}")],
                "{assignment:?}"
            );
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_card_does_not_say_reviewing_when_it_needs_the_human() {
        let mut view = sample_view();
        view.items[0].status = Status::Review;
        view.reviews
            .insert(1, finished_review(ReviewState::Pending));
        let card = |view: &BoardView| card(view).join("\n");
        let mut review = auto_review(1, AutoReviewStep::Reviewing);
        review.review_id = Some(1);
        view.auto_reviews.insert(1, review.clone());
        assert!(card(&view).contains("  reviewing"));

        review.step = AutoReviewStep::Stopped;
        review.stop_cause = Some(StopCause::NoVerdict);
        view.auto_reviews.insert(1, review);
        let text = card(&view);
        assert!(text.contains("⚠ needs you"), "{text}");
        assert!(!text.contains("reviewing"), "{text}");

        // The human has just asked for another Reviewer.
        view.pending
            .insert("S-1".to_string(), SpawnKind::Review.into());
        let text = card(&view);
        assert!(!text.contains("needs you"), "{text}");
        assert_eq!(text.matches("reviewing").count(), 1, "{text}");
    }

    #[test]
    fn a_card_does_not_say_finalizing_when_the_finalizer_needs_the_human() {
        let mut view = sample_view();
        view.items[0].status = Status::Review;
        let card = |view: &BoardView| card(view).join("\n");
        let mut finalize = pending_finalize(1);
        view.finalizes.insert(1, finalize.clone());
        let text = card(&view);
        assert!(text.contains("finalizing"), "{text}");
        assert!(!text.contains("needs you"), "{text}");

        finalize.stopped_at = Some("2026-12-10T00:05:00Z".to_string());
        view.finalizes.insert(1, finalize.clone());
        let text = card(&view);
        assert!(text.contains("⚠ needs you"), "{text}");
        assert!(!text.contains("finalizing"), "{text}");

        // It says so once, whatever else needs the human.
        view.auto_reviews
            .insert(1, auto_review(1, AutoReviewStep::Stopped));
        assert_eq!(card(&view).matches("needs you").count(), 1);
        view.auto_reviews.clear();

        // The human has just accepted it again.
        view.pending
            .insert("S-1".to_string(), SpawnKind::Finalize.into());
        let text = card(&view);
        assert!(!text.contains("needs you"), "{text}");
        assert_eq!(text.matches("finalizing").count(), 1, "{text}");
        view.pending.clear();

        // Its result came after all.
        finalize.state = FinalizeState::Failed;
        view.finalizes.insert(1, finalize);
        assert!(!card(&view).contains("needs you"));

        // Its agent has to change the item before it can be merged.
        view.auto_reviews
            .insert(1, auto_review(1, AutoReviewStep::Returning));
        let text = card(&view);
        for part in ["finalize failed", "returning for Rework"] {
            assert!(text.contains(part), "{part} in {text}");
        }
        assert!(!text.contains("needs you"), "{text}");
    }

    const TITLES: [&str; 2] = [
        "Sync as soon as an agent changes its status",
        "重排卡片：标题缩进、最多两行，不重复 Agent 名",
    ];

    /// Two cards in In Progress, one with a title in English and one in Chinese,
    /// whose agents are `working` and `blocked`.
    fn two_cards() -> BoardView {
        let mut view = sample_view();
        let template = view.items.remove(0);
        for (id, title, key, status) in [
            (1, TITLES[0], "S-5", "working"),
            (2, TITLES[1], "S-45", "blocked"),
        ] {
            let mut item = template.clone();
            (item.id, item.key, item.title) = (id, key.to_string(), title.to_string());
            (item.points, item.priority) = (Some(5), 1);
            item.status = Status::InProgress;
            item.goal_item = id == 1;
            item.agent_name = Some(format!("scrum-herdr-scrum-{}", key.to_lowercase()));
            item.pane_id = Some(format!("w1:p{id}"));
            view.agent_status.insert(id, status.to_string());
            view.items.push(item);
        }
        view
    }

    /// What is inside the frame of a column on a screen that is `width` wide,
    /// without the empty rows at its end.
    fn column_rows(view: &BoardView, width: u16, column: usize) -> Vec<String> {
        let cells = screen_cells(width, 40, |frame| draw(frame, view));
        let area = board_layout(view, Rect::new(0, 0, width, 40)).columns[column];
        let inner = Block::bordered().inner(area);
        let row = |y: u16| {
            let row = &cells[usize::from(y)][usize::from(inner.x)..usize::from(inner.right())];
            row.concat().trim_end().to_string()
        };
        let mut rows: Vec<String> = (inner.y..inner.bottom()).map(row).collect();
        while rows.last().is_some_and(String::is_empty) {
            rows.pop();
        }
        rows
    }

    /// The cards of `two_cards`, assigned to a machine.
    fn assigned_cards(names: [&str; 2]) -> BoardView {
        let mut view = two_cards();
        for (item, name) in view.items.iter_mut().zip(names) {
            item.title = "登录支持短信验证码".to_string();
            item.machine = Some(name.to_string());
        }
        view.machines = names.map(str::to_string).into();
        view
    }

    #[test]
    fn the_machine_of_an_item_is_right_below_its_title() {
        let mut view = assigned_cards(["mini", "m4-pro"]);
        view.completions.insert(1, Completion::Missing);
        assert_eq!(
            card(&view),
            [
                "  S-5 ◎  5pt · P1",
                "    task 登录支持短信验证码",
                "    ▣ mini",
                "    ⚠ no report",
                "    ● working",
                &format!("    {}", "─".repeat(56)),
            ]
        );
        view.show_cancelled = true;
        // Also once it is Done, where most of a card is gone.
        for status in Status::ALL {
            view.items[0].status = status;
            assert_eq!(states(&view)[0], "    ▣ mini", "{status}");
        }
        // Without one, a card is as it always was.
        view.items[0].machine = None;
        assert!(card(&view).iter().all(|line| !line.contains('▣')));
    }

    /// Work on `studio`, which was last heard from so many minutes ago and has been seen
    /// offline for the two minutes since, and on `air`, which is online.
    fn work_elsewhere_since(minutes: i64) -> BoardView {
        let mut view = assigned_cards(["studio", "air"]);
        view.now = Timestamp::now();
        let mut hub = HubLink::sample(view.now);
        let studio = &mut hub.machines[2];
        studio.last_seen_at = Some(view.now - SignedDuration::from_mins(minutes));
        studio.absence = Some(Absence {
            since: view.now - SignedDuration::from_mins(minutes),
            noticed_at: view.now - SignedDuration::from_mins(2),
            back_since: None,
        });
        view.hub = Some(hub);
        let work = [("studio", "S-5"), ("air", "S-45")];
        let work = work.map(|(name, key)| (name.to_string(), vec![key.to_string()]));
        view.work_by_machine = work.into();
        view
    }

    #[test]
    fn a_card_says_for_how_long_the_machine_at_work_on_it_is_offline() {
        let mut view = work_elsewhere_since(5);
        for (locale, offline) in [(Locale::En, "offline 5m"), (Locale::Zh, "离线 5分钟")] {
            TEST_LOCALE.set(Some(locale));
            let rows = column_rows(&view, 200, 2);
            assert_eq!(rows[2], format!("    ▣ studio · {offline}"), "{rows:?}");
            assert!(rows.contains(&"    ▣ air".to_string()), "{rows:?}");
        }
        TEST_LOCALE.set(Some(Locale::En));

        view.show_cancelled = true;
        for status in Status::ALL {
            view.items[0].status = status;
            let is_at_work = matches!(status, Status::InProgress | Status::Blocked);
            let expected = if is_at_work {
                "    ▣ studio · offline 5m"
            } else {
                "    ▣ studio"
            };
            assert_eq!(states(&view)[0], expected, "{status}");
        }
        view.items[0].status = Status::Blocked;
        // Time goes on, although nobody has written anything.
        assert!(view.advance_to(view.now + SignedDuration::from_mins(2)));
        assert_eq!(states(&view)[0], "    ▣ studio · offline 7m");
        // Then the list is too old: this computer does not reach the Hub itself.
        assert!(view.advance_to(view.now + SignedDuration::from_mins(1)));
        assert_eq!(states(&view)[0], "    ▣ studio");
        view.hub = None;
        assert_eq!(states(&view)[0], "    ▣ studio");
        TEST_LOCALE.set(None);
    }

    #[test]
    fn the_status_line_names_a_machine_that_is_offline_for_half_an_hour() {
        let mut view = work_elsewhere_since(29);
        view.status = StatusText::default();
        view.notice = StatusText::verbatim("WIP over: Review 3/2");
        let line = |view: &BoardView| {
            let cells = screen_cells(120, 40, |frame| draw(frame, view));
            cells[1].concat().trim_matches(['│', ' ']).to_string()
        };
        let quiet = "WIP over: Review 3/2  ·  2 items";
        assert_eq!(line(&view), quiet);
        assert!(view.advance_to(view.now + SignedDuration::from_mins(1)));
        view.work_by_machine.insert(
            "studio".to_string(),
            ["S-5", "S-7"].map(String::from).into(),
        );
        let offline = "WIP over: Review 3/2  ·  studio offline 30m: S-5, S-7  ·  2 items";
        assert_eq!(line(&view), offline);
        TEST_LOCALE.set(Some(Locale::Zh));
        let chinese = line(&view);
        TEST_LOCALE.set(None);
        assert!(
            chinese.contains("studio 离线 30分钟：S-5, S-7"),
            "{chinese}"
        );

        // Nobody works there any more.
        let work = view.work_by_machine.remove("studio").expect("work");
        assert_eq!(line(&view), quiet);
        view.work_by_machine.insert("studio".to_string(), work);
        // This computer does not reach the Hub itself.
        view.advance_to(view.now + SignedDuration::from_mins(2));
        assert_eq!(line(&view), quiet);
    }

    #[test]
    fn a_long_machine_name_wraps_in_a_narrow_column() {
        let name = "studio-of-the-second-floor-no-42";
        assert_eq!(name.len(), 32);
        let view = assigned_cards([name, "mini"]);
        for width in 8..=60 {
            let lines = card_lines(&view, 2, 1, &view.items[0], width);
            let rows: Vec<String> = lines.iter().map(Line::to_string).collect();
            assert!(
                lines.iter().all(|line| line.width() <= usize::from(width)),
                "{width}: {rows:?}"
            );
            assert!(rows[0].contains("S-5"), "{width}: {rows:?}");
            let from = rows.iter().position(|row| row.contains('▣')).expect("▣");
            let to = rows.iter().position(|row| row.contains('●')).expect("●");
            let shown: String = rows[from..to].iter().map(|row| row.trim()).collect();
            assert_eq!(shown.replace("▣ ", ""), name, "{width}: {rows:?}");
        }
    }

    #[test]
    fn a_card_shows_the_alias_and_keeps_the_colour_of_its_machine() {
        let plain = assigned_cards(["mini", "m4-pro"]);
        let mut aliased = assigned_cards(["mini", "m4-pro"]);
        aliased
            .machine_aliases
            .insert("mini".to_string(), "M6 主机".to_string());
        assert_eq!(states(&aliased)[0], "    ▣ M6 主机");
        let second: Vec<String> = card_lines(&aliased, 2, 1, &aliased.items[1], 60)
            .iter()
            .map(Line::to_string)
            .collect();
        assert!(
            second.iter().any(|line| line == "    ▣ m4-pro"),
            "{second:?}"
        );
        let color = |view: &BoardView, row: usize| {
            let lines = card_lines(view, 2, row, &view.items[row], 60);
            let line = lines.iter().find(|line| line.to_string().contains('▣'));
            line.expect("▣").spans.last().expect("the name").style.fg
        };
        assert_eq!(color(&plain, 0), color(&aliased, 0));
        assert_eq!(color(&plain, 1), color(&aliased, 1));
    }

    #[test]
    fn an_offline_machine_shows_its_alias_on_the_card_and_status_line() {
        let mut view = work_elsewhere_since(5);
        view.machine_aliases
            .insert("studio".to_string(), "工作台".to_string());
        for (locale, offline) in [(Locale::En, "offline 5m"), (Locale::Zh, "离线 5分钟")] {
            TEST_LOCALE.set(Some(locale));
            let rows = column_rows(&view, 200, 2);
            assert_eq!(rows[2], format!("    ▣ 工作台 · {offline}"), "{rows:?}");
        }
        TEST_LOCALE.set(None);

        let mut view = work_elsewhere_since(29);
        view.machine_aliases
            .insert("studio".to_string(), "工作台".to_string());
        view.status = StatusText::default();
        view.notice = StatusText::verbatim("WIP over: Review 3/2");
        assert!(view.advance_to(view.now + SignedDuration::from_mins(1)));
        view.work_by_machine.insert(
            "studio".to_string(),
            ["S-5", "S-7"].map(String::from).into(),
        );
        let line = |view: &BoardView| {
            let cells = screen_cells(120, 40, |frame| draw(frame, view));
            cells[1].concat().trim_matches(['│', ' ']).to_string()
        };
        let shown = line(&view);
        assert!(shown.contains("工作台 offline 30m: S-5, S-7"), "{shown}");
    }

    #[test]
    fn a_card_that_waits_for_a_machine_shows_its_alias() {
        let mut view = sample_view();
        view.items[0].status = Status::Ready;
        let aliases = [("mini", "M6 主机"), ("air", "主机")]
            .map(|(name, alias)| (name.to_string(), alias.to_string()));
        view.machine_aliases.extend(aliases);
        for (queued, english, chinese) in [
            (
                queued_anywhere("air", queued_start(1, &[], 0)),
                "▣ any → 主机",
                "▣ 由队列选 → 主机",
            ),
            (
                queued_on("mini", false, queued_start(1, &[], 0)),
                "once M6 主机 is online",
                "等 M6 主机 上线",
            ),
            (
                queued_on("mini", true, queued_start(1, &[], 0)),
                "next on M6 主机",
                "M6 主机 有空位就启动",
            ),
            (
                queued_on("mini", true, queued_start(1, &[], 2)),
                "on M6 主机 · 2 ahead",
                "排在 M6 主机 上 · 前面 2 项",
            ),
        ] {
            view.queued_starts.insert(1, queued);
            for (locale, expected) in [(Locale::En, english), (Locale::Zh, chinese)] {
                TEST_LOCALE.set(Some(locale));
                let shown = states(&view);
                assert!(
                    shown.iter().any(|line| line.trim() == expected),
                    "{locale:?}: {expected}: {shown:#?}"
                );
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_chinese_alias_fits_narrow_and_expanded_columns_in_both_languages() {
        let alias = "一二三四五六七八九十";
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            let mut view = assigned_cards(["next-m6", "mini"]);
            view.machine_aliases
                .insert("next-m6".to_string(), alias.to_string());
            assert_eq!(states(&view)[0], format!("    ▣ {alias}"));
            for width in 8..=60 {
                let lines = card_lines(&view, 2, 1, &view.items[0], width);
                let rows: Vec<String> = lines.iter().map(Line::to_string).collect();
                assert!(
                    lines.iter().all(|line| line.width() <= usize::from(width)),
                    "{locale:?} {width}: {rows:?}"
                );
                let from = rows.iter().position(|row| row.contains('▣')).expect("▣");
                let to = rows.iter().position(|row| row.contains('●')).expect("●");
                let shown: String = rows[from..to].iter().map(|row| row.trim()).collect();
                assert_eq!(
                    shown.replace("▣ ", ""),
                    alias,
                    "{locale:?} {width}: {rows:?}"
                );
            }

            // An expanded column has room for the whole alias.
            let mut view = expanded_item_view(Status::InProgress);
            view.items[0].machine = Some("next-m6".to_string());
            view.machine_aliases
                .insert("next-m6".to_string(), alias.to_string());
            view.refresh_card_more();
            let column = card_of(&view, Status::InProgress);
            view.expand_column(column);
            let inner = expanded_inner_width(&view, column);
            let lines = expanded_card_lines(&view, column, 1);
            for line in &lines {
                assert!(line.width() <= inner, "{locale:?}: {line}");
            }
            let text: Vec<String> = lines.iter().map(Line::to_string).collect();
            assert!(
                text.iter().any(|line| line.contains(&format!("▣ {alias}"))),
                "{locale:?}: {text:?}"
            );
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_machine_has_its_own_color_on_every_card() {
        let color = |view: &BoardView, row: usize| {
            let lines = card_lines(view, 2, row, &view.items[row], 60);
            let line = lines.iter().find(|line| line.to_string().contains('▣'));
            let span = line.expect("▣").spans.last().expect("the name");
            span.style.fg.expect("a colour")
        };
        in_every_theme(|theme| {
            let view = assigned_cards(["mini", "m4-pro"]);
            let colors = [color(&view, 0), color(&view, 1)];
            assert_ne!(colors[0], colors[1], "{theme}");
            for state in [red(), yellow(), green()] {
                assert!(!colors.contains(&state), "{theme}");
            }
            // The order of the cards does not matter.
            let turned = assigned_cards(["m4-pro", "mini"]);
            assert_eq!([color(&turned, 1), color(&turned, 0)], colors, "{theme}");
        });
    }

    #[test]
    fn a_card_has_its_title_below_the_key_and_a_line_for_its_agent() {
        let mut view = two_cards();
        view.items[0].kind = ItemKind::Story;
        view.steps.insert(1, Steps { done: 3, total: 5 });
        for (width, rows) in [
            (
                80,
                [
                    "  S-5 ◎ P1",
                    "    feature",
                    "    Sync a…",
                    "  ● working",
                    "    3/5",
                    "  S-45 5·P1",
                    "    task 重",
                    "    排卡片…",
                    "  ● blocked",
                    "    ───────",
                ],
            ),
            (
                120,
                [
                    "  S-5 ◎  5pt · P1",
                    "    feature Sync",
                    "    as soon as an…",
                    "    ● working",
                    "    ━━━━━━──── 3/5",
                    "  S-45  5pt · P1",
                    "    task 重排卡",
                    "    片：标题缩进…",
                    "    ● blocked",
                    "    ──────────────",
                ],
            ),
            (
                200,
                [
                    "  S-5 ◎  5pt · P1",
                    "    feature Sync as soon as an",
                    "    agent changes its status",
                    "    ● working",
                    "    ━━━━━━━━━━━━━━───────── 3/5",
                    "  S-45  5pt · P1",
                    "    task 重排卡片：标题缩进、最",
                    "    多两行，不重复 Agent 名",
                    "    ● blocked",
                    "    ───────────────────────────",
                ],
            ),
        ] {
            assert_eq!(column_rows(&view, width, 2), rows, "{width}");
        }
    }

    /// What the first of [`two_cards`] says about its agent, in a column with `width` cells.
    fn agent_rows(kind: &str, status: Option<&str>, width: u16) -> Vec<Line<'static>> {
        let mut view = two_cards();
        view.items[0].title = "T".to_string();
        view.agent_kinds.developers.insert(1, kind.to_string());
        view.agent_status.remove(&1);
        let status = status.map(|status| (1, status.to_string()));
        view.agent_status.extend(status);
        let mut lines = card_lines(&view, 2, 1, &view.items[0], width);
        // In a narrow column the title has a line of its own, below the kind.
        let title = lines
            .iter()
            .position(|line| line.to_string().ends_with('T'));
        let mut lines = lines.split_off(title.expect("the title") + 1);
        lines.retain(|line| !is_bar(&line.to_string()));
        lines
    }

    #[test]
    fn a_card_names_its_agent_and_never_cuts_the_name_or_the_status() {
        for (kind, status, width, rows) in [
            (
                "claude",
                Some("working"),
                26,
                &["    ✳ claude · working"][..],
            ),
            ("claude", Some("working"), 22, &["    ✳ claude · working"]),
            ("claude", Some("working"), 21, &["    ✳ claude·working"]),
            (
                "claude",
                Some("working"),
                19,
                &["    ✳ claude", "      working"],
            ),
            (
                "claude",
                Some("working"),
                11,
                &["  ✳ claude", "    working"],
            ),
            ("claude", Some("working"), 10, &["  ✳ claude", "  working"]),
            ("claude", Some("working"), 9, &["  claude", "  working"]),
            ("claude", Some("working"), 8, &["  claude"]),
            ("pi", Some("blocked"), 18, &["    π pi · blocked"]),
            ("cursor", None, 18, &["    ◇ cursor"]),
            // Herdr does not know it either.
            ("codex", Some("unknown"), 26, &["    ⬡ codex"]),
        ] {
            let shown = agent_rows(kind, status, width);
            let shown: Vec<String> = shown.iter().map(Line::to_string).collect();
            assert_eq!(shown, rows, "{kind} {status:?} {width}");
        }
        TEST_LOCALE.set(Some(Locale::Zh));
        let shown = agent_rows("claude", Some("working"), 26);
        TEST_LOCALE.set(None);
        assert_eq!(shown[0].to_string(), "    ✳ claude · 工作中");
    }

    #[test]
    fn the_color_of_an_agent_on_a_card_is_that_of_its_status() {
        in_every_theme(|theme| {
            for (status, color) in [
                (Some("working"), green()),
                (Some("blocked"), yellow()),
                (Some("idle"), gray()),
                (None, gray()),
            ] {
                for width in [26, 19] {
                    for line in agent_rows("claude", status, width) {
                        let is_colored = |span: &Span| span.style.fg == Some(color);
                        assert!(line.iter().all(is_colored), "{theme} {status:?}: {line:?}");
                    }
                }
            }
        });
    }

    #[test]
    fn a_card_only_names_its_agent_while_the_item_is_worked_on() {
        let mut view = two_cards();
        view.show_cancelled = true;
        view.agent_kinds.developers.insert(1, "claude".to_string());
        for status in Status::ALL {
            view.items[0].status = status;
            let expected = match status {
                Status::InProgress | Status::Blocked | Status::Review => "    ✳ claude · working",
                _ => "    ● working",
            };
            assert_eq!(states(&view), [expected], "{status}");
        }
    }

    #[test]
    fn a_card_names_the_reviewer_for_as_long_as_it_is_at_work() {
        let mut view = two_cards();
        view.items[0].status = Status::Review;
        view.agent_status.clear();
        let kinds = &mut view.agent_kinds;
        kinds.developers.insert(1, "claude".to_string());
        kinds.reviewers.insert(1, "pi".to_string());
        for (state, expected) in [
            (
                ReviewState::Pending,
                ["    π pi · reviewing", "    ✳ claude"],
            ),
            (
                ReviewState::Approved,
                ["    ✳ claude", "    agent approved"],
            ),
            (
                ReviewState::Rejected,
                ["    ✳ claude", "    agent rejected"],
            ),
        ] {
            view.reviews.insert(1, finished_review(state));
            assert_eq!(states(&view), expected);
        }

        view.reviews
            .insert(1, finished_review(ReviewState::Pending));
        // On a screen with 80 columns.
        let lines = card_lines(&view, 4, 1, &view.items[0], 11);
        let rows: Vec<String> = lines.iter().map(Line::to_string).collect();
        let bar = "    ───────";
        assert_eq!(rows[3..], ["  π pi", "  reviewing", "  ✳ claude", bar]);
        view.agent_kinds.reviewers.clear();
        assert_eq!(states(&view), ["    reviewing", "    ✳ claude"]);
    }

    #[test]
    fn a_card_without_an_agent_or_a_state_has_at_most_three_lines() {
        let mut view = two_cards();
        view.agent_status.clear();
        for item in &mut view.items {
            // The name stays when the agent is gone.
            item.pane_id = None;
            item.status = Status::Ready;
            item.title = item.title.repeat(3);
        }
        for width in [80, 120, 200] {
            let rows = column_rows(&view, width, 1);
            assert_eq!(rows.len(), 6, "{width}: {rows:#?}");
            assert!(
                rows[2].ends_with('…') && rows[5].ends_with('…'),
                "{rows:#?}"
            );
        }
        view.items[0].title = "Short".to_string();
        assert_eq!(column_rows(&view, 120, 1).len(), 5);
    }

    /// The kinds as the board has them in English and in Chinese.
    const KINDS: [(ItemKind, [&str; 2]); 6] = [
        (ItemKind::Story, ["feature", "功能"]),
        (ItemKind::Bug, ["fix", "修复"]),
        (ItemKind::Infra, ["infra", "基建"]),
        (ItemKind::Task, ["task", "任务"]),
        (ItemKind::Spike, ["spike", "调研"]),
        (ItemKind::Improvement, ["improve", "改进"]),
    ];

    /// The first card of [`two_cards`] in each of all columns, in the order of the columns.
    fn card_in_every_column() -> BoardView {
        let mut view = two_cards();
        (view.show_cancelled, view.show_archived) = (true, true);
        let template = view.items[0].clone();
        view.items = Status::ALL
            .map(|status| Item {
                status,
                ..template.clone()
            })
            .into();
        view.items.push(Item {
            archived_at: Some("2026-01-01T00:00:00Z".to_string()),
            ..template
        });
        view
    }

    #[test]
    fn a_card_has_its_kind_before_the_title_in_every_column() {
        assert_eq!(KINDS.len(), ItemKind::ALL.len());
        let mut view = card_in_every_column();
        assert_eq!(view.columns().len(), Status::ALL.len() + 1);
        for (kind, names) in KINDS {
            view.items.iter_mut().for_each(|item| item.kind = kind);
            for (locale, name) in [Locale::En, Locale::Zh].into_iter().zip(names) {
                TEST_LOCALE.set(Some(locale));
                for (index, column) in view.columns().into_iter().enumerate() {
                    let items = view.items_in_column(index);
                    assert_eq!(items.len(), 1, "{}", column.label());
                    let title = &card_lines(&view, index, 0, items[0], 60)[1];
                    let expected = format!("    {name} {}", TITLES[0]);
                    assert_eq!(title.to_string(), expected, "{}", column.label());
                }
            }
        }
    }

    #[test]
    fn a_card_never_cuts_its_kind_and_counts_it_among_the_lines_of_the_title() {
        let mut view = two_cards();
        view.agent_status.clear();
        // Without the bar of a card in In Progress.
        view.items[0].status = Status::Ready;
        for title in [
            TITLES[0],
            TITLES[1],
            "Short",
            "a/very/long/path/without/a/blank",
        ] {
            for (kind, names) in KINDS {
                (view.items[0].kind, view.items[0].title) = (kind, title.to_string());
                for (locale, name) in [Locale::En, Locale::Zh].into_iter().zip(names) {
                    TEST_LOCALE.set(Some(locale));
                    for width in 8..=60 {
                        let card = card_lines(&view, 1, 0, &view.items[0], width);
                        let rows: Vec<String> = card.iter().map(Line::to_string).collect();
                        let case = format!("{name}, {width} wide: {rows:?}");
                        assert!((2..=1 + TITLE_ROWS).contains(&rows.len()), "{case}");
                        let first = rows[1].strip_prefix(CARD_INDENT).expect("the indent");
                        let has_room = CARD_INDENT.len() + Span::raw(name).width() <= width.into();
                        let after = first.strip_prefix(name);
                        assert_eq!(after.is_some(), has_room, "{case}");
                        // The title begins behind a blank, or on the next line.
                        let text = after.unwrap_or(first);
                        assert_eq!(
                            text.starts_with(' '),
                            has_room && !text.is_empty(),
                            "{case}"
                        );
                        let text = [text, &rows[2..].concat()].concat().replace(' ', "");
                        let title = title.replace(' ', "");
                        assert!(title.starts_with(text.trim_end_matches('…')), "{case}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_kind_has_one_colour_and_looks_like_the_title_once_the_item_is_over() {
        // The styles of the kind and of the title.
        let styles = |view: &BoardView, column: usize| {
            let item = view.items_in_column(column)[0];
            let line = &card_lines(view, column, 0, item, 60)[1];
            let last = line.spans.last().expect("the title");
            assert!(last.content.ends_with(TITLES[0]), "{line}");
            let is_kind = |span: &&Span| span.content.contains(item.kind.label());
            let kind = line.spans.iter().find(is_kind).expect("the kind");
            (kind.style, last.style)
        };
        let mut view = card_in_every_column();
        in_every_theme(|theme| {
            for kind in ItemKind::ALL {
                view.items.iter_mut().for_each(|item| item.kind = kind);
                for (column, label) in view.columns().into_iter().enumerate() {
                    let label = label.label();
                    let case = format!("{theme}, {kind} in {label}");
                    for selected in [false, true] {
                        view.selected_col = if selected {
                            column
                        } else {
                            usize::from(column == 0)
                        };
                        let (kind, title) = styles(&view, column);
                        if ["Done", "Cancelled", "Archived"].contains(&label) {
                            assert_eq!(kind, title, "{case}");
                        } else {
                            assert_eq!(kind, title.fg(accent()), "{case}");
                            assert_ne!(kind, title, "{case}");
                        }
                        let is_dim = !selected && ["Cancelled", "Archived"].contains(&label);
                        assert_eq!(title == dimmed(), is_dim, "{case}");
                    }
                }
            }
        });
    }

    #[test]
    fn the_heading_of_a_card_gets_shorter_but_never_cuts_a_number() {
        let mut view = two_cards();
        let blocker = view.items[1].id;
        view.dependencies.insert(1, vec![blocker]);
        view.marked.insert("S-5".to_string());
        view.items[0].points = Some(13);
        let heading = |width| card_lines(&view, 2, 0, &view.items[0], width)[0].to_string();
        for (width, text) in [
            (31, "  S-5 ✓ ⛓ ◎  13pt · P1"),
            (22, "  S-5 ✓ ⛓ ◎  13pt · P1"),
            (21, "  S-5 ✓ ⛓ ◎ 13pt·P1"),
            (18, "  S-5 ✓ ⛓ ◎ 13·P1"),
            (16, "  S-5 ✓ ⛓ ◎ P1"),
            (11, "  S-5 ✓ ⛓ ◎"),
            (9, "  S-5 ✓ …"),
            (8, "  S-5 ✓…"),
            (7, " ✓S-5 …"),
            // `S-5…` could be the beginning of S-51.
            (6, " ✓S-5"),
            (5, " ✓S-5"),
            (4, " ✓S…"),
        ] {
            assert_eq!(heading(width), text, "{width}");
        }
    }

    #[test]
    fn the_first_mark_without_room_behind_the_key_is_before_it() {
        const KEY: u16 = 7;
        let mut view = two_cards();
        view.items[0].key = "S-372".to_string();
        view.selected_col = 2;
        let blocker = view.items[1].id;
        for (marks, difficulty, two_more, one_more, none_more) in [
            ("✓", None, "  S-372 ✓", " ✓S-372", " ✓S-372"),
            ("⛓", None, "  S-372 ⛓", " ⛓S-372", " ⛓S-372"),
            ("◎", None, "  S-372 ◎", " ◎S-372", " ◎S-372"),
            ("✓⛓", None, " ✓S-372 ⛓", " ✓S-372", " ✓S-372"),
            ("✓◎", None, " ✓S-372 ◎", " ✓S-372", " ✓S-372"),
            ("⛓◎", None, " ⛓S-372 ◎", " ⛓S-372", " ⛓S-372"),
            ("✓⛓◎", None, " ✓S-372 …", " ✓S-372", " ✓S-372"),
            ("✓", Some(()), " ✓S-372 ▲", " ✓S-372", " ✓S-372"),
            ("✓◎", Some(()), " ✓S-372 …", " ✓S-372", " ✓S-372"),
            // How hard it is has no place there.
            ("", Some(()), "  S-372 ▲", "  S-372", "  S-372"),
            ("", None, "  S-372", "  S-372", "  S-372"),
        ] {
            view.marked.clear();
            view.dependencies.clear();
            if marks.contains('✓') {
                view.marked.insert("S-372".to_string());
            }
            if marks.contains('⛓') {
                view.dependencies.insert(1, vec![blocker]);
            }
            view.items[0].goal_item = marks.contains('◎');
            view.items[0].difficulty = difficulty.map(|()| Difficulty::Hard);
            for (selected_row, arrow) in [(1, ' '), (0, '▸')] {
                view.selected_row = selected_row;
                for (width, text) in [(KEY + 2, two_more), (KEY + 1, one_more), (KEY, none_more)] {
                    let text = format!("{arrow}{}", &text[1..]);
                    assert_eq!(heading(&view, width), text, "{marks} {width}");
                }
                // With room for the first one, all of them are behind the key.
                for width in KEY + 3..40 {
                    let text = heading(&view, width);
                    let start = format!("{arrow} S-372");
                    let behind = text.strip_prefix(&start).expect("the key");
                    let first = marks.chars().next().map(|mark| format!(" {mark}"));
                    let first = first.unwrap_or_default();
                    assert!(behind.starts_with(&first), "{marks} {width}: {text}");
                }
            }
        }
    }

    #[test]
    fn a_mark_before_the_key_has_its_own_colour() {
        let mut view = two_cards();
        view.marked.insert("S-5".to_string());
        in_every_theme(|theme| {
            for width in [5, 40] {
                let heading = card_lines(&view, 2, 0, &view.items[0], width).remove(0);
                let color = |text: &str| {
                    let mut spans = heading.spans.iter();
                    let span = spans.find(|span| span.content.trim() == text);
                    span.expect(text).style.fg
                };
                assert_eq!(color("✓"), Some(green()), "{theme:?} {width}");
                assert_eq!(color("S-5"), Some(accent()), "{theme:?} {width}");
            }
        });
    }

    #[test]
    fn only_the_priority_on_a_card_has_the_colour_of_it() {
        let mut view = two_cards();
        let_pass(&mut view, 12);
        (view.show_cancelled, view.show_archived) = (true, true);
        // Each form of the heading, with the priority alone as the last one.
        let forms = [
            (40, "  S-5 ◎  5pt · P1 · 12m"),
            (18, "  S-5 ◎ 5pt·P1·12m"),
            (16, "  S-5 ◎ 5·P1·12m"),
            (14, "  S-5 ◎ 5pt·P1"),
            (12, "  S-5 ◎ 5·P1"),
            (10, "  S-5 ◎ P1"),
        ];
        for (width, text) in forms {
            assert_eq!(heading(&view, width), text, "{width}");
        }

        in_every_theme(|theme| {
            for (column, shown) in view.columns().into_iter().enumerate() {
                let mut item = view.items[0].clone();
                match shown {
                    BoardColumn::Status(status) => item.status = status,
                    BoardColumn::Archived => {
                        item.archived_at = Some("2026-12-20T00:00:00Z".to_string());
                    }
                }
                let is_over = matches!(
                    shown,
                    BoardColumn::Status(Status::Done | Status::Cancelled) | BoardColumn::Archived
                );
                for priority in 1..=5 {
                    item.priority = priority;
                    let expected = if is_over {
                        gray()
                    } else {
                        priority_color(priority)
                    };
                    for (width, _) in forms {
                        let place = format!("{theme}, {shown:?}, P{priority}, {width}");
                        let line = &card_lines(&view, column, 0, &item, width)[0];
                        let label = format!("P{priority}");
                        let is_label = |span: &Span| span.content == label;
                        let at = line.spans.iter().position(is_label).expect(&place);
                        assert_eq!(line.spans[at].style.fg, Some(expected), "{place}");
                        for other in [&line.spans[at - 1], &line.spans[at + 1]] {
                            assert_eq!(other.style.fg, Some(gray()), "{place}: {other:?}");
                        }
                    }
                }
            }
        });
    }

    #[test]
    fn a_card_marks_how_hard_its_item_is_if_anybody_has_said_that() {
        let mut view = two_cards();
        let marks = [
            (None, "  S-5 ◎  5pt · P1"),
            (Some(Difficulty::Easy), "  S-5 ◎ ▽  5pt · P1"),
            (Some(Difficulty::Medium), "  S-5 ◎ ◐  5pt · P1"),
            (Some(Difficulty::Hard), "  S-5 ◎ ▲  5pt · P1"),
        ];
        for (difficulty, text) in marks {
            view.items[0].difficulty = difficulty;
            assert_eq!(heading(&view, 40), text, "{difficulty:?}");
        }
        // In a narrow column it leaves the numbers their shorter forms.
        for (difficulty, mark) in [
            (Difficulty::Easy, "▽"),
            (Difficulty::Medium, "◐"),
            (Difficulty::Hard, "▲"),
        ] {
            view.items[0].difficulty = Some(difficulty);
            for (width, text) in [
                (19, format!("  S-5 ◎ {mark}  5pt · P1")),
                (18, format!("  S-5 ◎ {mark} 5pt·P1")),
                (16, format!("  S-5 ◎ {mark} 5pt·P1")),
                (15, format!("  S-5 ◎ {mark} 5·P1")),
                (14, format!("  S-5 ◎ {mark} 5·P1")),
                (13, format!("  S-5 ◎ {mark} P1")),
                (12, format!("  S-5 ◎ {mark} P1")),
                (11, "  S-5 ◎ P1".to_string()),
                (9, format!("  S-5 ◎ {mark}")),
            ] {
                assert_eq!(heading(&view, width), text, "{difficulty:?} {width}");
            }
        }
    }

    #[test]
    fn the_difficulty_mark_gives_way_to_the_priority_first() {
        let mut view = two_cards();
        view.items[0].key = "S-176".to_string();
        view.items[0].goal_item = false;
        for (locale, points) in [(Locale::En, "5pt"), (Locale::Zh, "5点")] {
            TEST_LOCALE.set(Some(locale));
            for (difficulty, mark) in [
                (Difficulty::Easy, "▽"),
                (Difficulty::Medium, "◐"),
                (Difficulty::Hard, "▲"),
            ] {
                view.items[0].difficulty = Some(difficulty);
                for (width, text) in [
                    (16, format!("  S-176 {mark} {points}·P1")),
                    (12, format!("  S-176 {mark} P1")),
                    (11, "  S-176 P1".to_string()),
                    (10, "  S-176 P1".to_string()),
                    (9, format!("  S-176 {mark}")),
                ] {
                    let case = format!("{locale:?}, {difficulty:?}, {width}");
                    assert_eq!(heading(&view, width), text, "{case}");
                }
            }
        }
        TEST_LOCALE.set(None);

        // The other marks keep their order, and the key is never cut.
        view.items[0].difficulty = Some(Difficulty::Medium);
        view.marked.insert("S-176".to_string());
        let blocker = view.items[1].id;
        view.dependencies.insert(1, vec![blocker]);
        view.items[0].goal_item = true;
        for (width, text) in [
            (16, "  S-176 ✓ ⛓ ◎ P1"),
            (15, "  S-176 ✓ ⛓ ◎ ◐"),
            (13, "  S-176 ✓ ⛓ …"),
        ] {
            assert_eq!(heading(&view, width), text, "{width}");
        }
    }

    #[test]
    fn the_details_say_how_hard_an_item_is() {
        let mut view = two_cards();
        view.selected_col = 2;
        let screen = |view: &BoardView| {
            let cells = screen_cells(200, 40, |frame| draw(frame, view));
            // The second half of a wide character is a cell of its own.
            cells.concat().concat().replace(' ', "")
        };
        for (difficulty, english, chinese) in [
            (None, "P1·5pt", "P1·5点"),
            (Some(Difficulty::Easy), "P1·5pt·▽easy", "P1·5点·▽简单"),
            (Some(Difficulty::Medium), "P1·5pt·◐medium", "P1·5点·◐中等"),
            (Some(Difficulty::Hard), "P1·5pt·▲hard", "P1·5点·▲困难"),
        ] {
            view.items[0].difficulty = difficulty;
            for (locale, text) in [(Locale::En, english), (Locale::Zh, chinese)] {
                TEST_LOCALE.set(Some(locale));
                let has = |screen: String, place| match difficulty {
                    None => assert!(!screen.contains(&format!("{text}·")), "{place}: {screen}"),
                    Some(_) => assert!(screen.contains(text), "{text} in {place}: {screen}"),
                };
                (view.show_details, view.item_detail) = (true, None);
                has(screen(&view), "the panel");
                view.show_details = false;
                view.item_detail = Some(ItemDetailView {
                    item: view.items[0].clone(),
                    events: Vec::new(),
                    scroll: Default::default(),
                });
                has(screen(&view), "the full details");
            }
        }
    }

    /// The heading of the first of [`two_cards`], in a column of `width`.
    fn heading(view: &BoardView, width: u16) -> String {
        card_lines(view, 2, 0, &view.items[0], width)[0].to_string()
    }

    #[test]
    fn a_card_says_for_how_long_its_step_has_gone_on() {
        let mut view = two_cards();
        assert_eq!(heading(&view, 40), "  S-5 ◎  5pt · P1");
        for (minutes, english, chinese) in [
            // The clock was set back.
            (-5, "0m", "0分钟"),
            (0, "0m", "0分钟"),
            (59, "59m", "59分钟"),
            (60, "1h", "1小时"),
            (24 * 60 - 1, "23h", "23小时"),
            (24 * 60, "1d", "1天"),
            (100 * 24 * 60, "100d", "100天"),
        ] {
            let_pass(&mut view, minutes);
            TEST_LOCALE.set(Some(Locale::En));
            assert_eq!(heading(&view, 40), format!("  S-5 ◎  5pt · P1 · {english}"));
            TEST_LOCALE.set(Some(Locale::Zh));
            assert_eq!(heading(&view, 40), format!("  S-5 ◎  5点 · P1 · {chinese}"));
        }
    }

    #[test]
    fn the_time_on_a_card_is_the_first_to_go_and_never_cut() {
        for (locale, time, texts) in [
            (
                Locale::En,
                "12m",
                [
                    (28, "  S-5 ✓ ⛓ ◎  13pt · P1 · 12m"),
                    (27, "  S-5 ✓ ⛓ ◎ 13pt·P1·12m"),
                    (22, "  S-5 ✓ ⛓ ◎ 13·P1·12m"),
                    (20, "  S-5 ✓ ⛓ ◎ 13pt·P1"),
                    (18, "  S-5 ✓ ⛓ ◎ 13·P1"),
                ],
            ),
            (
                Locale::Zh,
                "12分钟",
                [
                    (31, "  S-5 ✓ ⛓ ◎  13点 · P1 · 12分钟"),
                    (30, "  S-5 ✓ ⛓ ◎ 13点·P1·12分钟"),
                    (25, "  S-5 ✓ ⛓ ◎ 13·P1·12分钟"),
                    (23, "  S-5 ✓ ⛓ ◎  13点 · P1"),
                    (18, "  S-5 ✓ ⛓ ◎ 13·P1"),
                ],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let [mut view, without] = [(); 2].map(|()| {
                let mut view = two_cards();
                view.dependencies.insert(1, vec![view.items[1].id]);
                view.marked.insert("S-5".to_string());
                view.items[0].points = Some(13);
                view
            });
            let_pass(&mut view, 12);
            for (width, text) in texts {
                assert_eq!(heading(&view, width), text, "{width}");
            }
            // Without room for it, the card is as it would be without a time.
            for width in 1..40 {
                let text = heading(&view, width);
                assert!(Span::raw(&text).width() <= usize::from(width), "{text}");
                if !text.ends_with(time) {
                    assert_eq!(text, heading(&without, width), "{width}");
                }
            }
        }
    }

    #[test]
    fn a_done_card_says_how_long_it_took() {
        let mut view = two_cards();
        view.items[0].status = Status::Done;
        for (minutes, english, chinese) in [
            (0, "<1m", "<1分钟"),
            (1, "1m", "1分钟"),
            (45, "45m", "45分钟"),
            (59, "59m", "59分钟"),
            (60, "1h", "1小时"),
            (68, "1h8m", "1小时8分钟"),
            (24 * 60 - 1, "23h59m", "23小时59分钟"),
            (24 * 60, "1d", "1天"),
            (2 * 24 * 60 + 3 * 60, "2d3h", "2天3小时"),
            (2 * 24 * 60 + 3 * 60 + 55, "2d3h", "2天3小时"),
            (100 * 24 * 60, "100d", "100天"),
        ] {
            view.cycle_times.insert(1, cycle(minutes));
            TEST_LOCALE.set(Some(Locale::En));
            assert_eq!(
                heading(&view, 40),
                format!("  S-5 ◎  5pt · P1 · {english}"),
                "{minutes} minutes in English"
            );
            TEST_LOCALE.set(Some(Locale::Zh));
            assert_eq!(
                heading(&view, 40),
                format!("  S-5 ◎  5点 · P1 · {chinese}"),
                "{minutes} minutes in Chinese"
            );
        }
    }

    #[test]
    fn only_a_done_item_that_was_working_shows_its_cycle_time() {
        let mut view = two_cards();
        view.cycle_times.insert(1, cycle(68));
        // In Progress shows the time of its current step, not its cycle time.
        let_pass(&mut view, 12);
        TEST_LOCALE.set(Some(Locale::En));
        assert_eq!(heading(&view, 40), "  S-5 ◎  5pt · P1 · 12m");
        view.status_since.clear();

        // Cancelled and archived items have none, and neither has a Done item that
        // was never In Progress.
        view.items[0].status = Status::Cancelled;
        assert_eq!(heading(&view, 40), "  S-5 ◎  5pt · P1");
        view.items[0].status = Status::Done;
        view.items[0].archived_at = Some("2026-12-26T12:00:00Z".to_string());
        assert_eq!(heading(&view, 40), "  S-5 ◎  5pt · P1");
        view.items[0].archived_at = None;
        view.cycle_times.clear();
        assert_eq!(heading(&view, 40), "  S-5 ◎  5pt · P1");

        // The cycle time does not move when the clock goes on.
        view.cycle_times.insert(1, cycle(68));
        view.items[1].status = Status::Done;
        let before = heading(&view, 40);
        assert!(!view.advance_to(view.now + SignedDuration::from_hours(1)));
        assert_eq!(heading(&view, 40), before);
    }

    #[test]
    fn a_done_card_shortens_its_cycle_time_before_leaving_it_out() {
        let check = |locale: Locale, full: &str, short: &str, texts: &[(u16, &str)]| {
            TEST_LOCALE.set(Some(locale));
            let [mut view, without] = [(); 2].map(|()| {
                let mut view = two_cards();
                view.dependencies.insert(1, vec![view.items[1].id]);
                view.marked.insert("S-5".to_string());
                view.items[0].points = Some(13);
                view.items[0].status = Status::Done;
                view
            });
            view.cycle_times.insert(1, cycle(68));
            for &(width, text) in texts {
                assert_eq!(heading(&view, width), text, "{width}");
            }
            for width in 1..40 {
                let text = heading(&view, width);
                assert!(Span::raw(&text).width() <= usize::from(width), "{text}");
                if !text.ends_with(full) && !text.ends_with(short) {
                    assert_eq!(text, heading(&without, width), "{width}");
                }
            }
        };
        check(
            Locale::En,
            "1h8m",
            "1h",
            &[
                (29, "  S-5 ✓ ⛓ ◎  13pt · P1 · 1h8m"),
                (24, "  S-5 ✓ ⛓ ◎ 13pt·P1·1h8m"),
                (22, "  S-5 ✓ ⛓ ◎ 13·P1·1h8m"),
                (20, "  S-5 ✓ ⛓ ◎ 13·P1·1h"),
                (19, "  S-5 ✓ ⛓ ◎ 13pt·P1"),
                (17, "  S-5 ✓ ⛓ ◎ 13·P1"),
                (14, "  S-5 ✓ ⛓ ◎ P1"),
            ],
        );
        check(
            Locale::Zh,
            "1小时8分钟",
            "1小时",
            &[
                (35, "  S-5 ✓ ⛓ ◎  13点 · P1 · 1小时8分钟"),
                (30, "  S-5 ✓ ⛓ ◎ 13点·P1·1小时8分钟"),
                (28, "  S-5 ✓ ⛓ ◎ 13·P1·1小时8分钟"),
                (25, "  S-5 ✓ ⛓ ◎ 13点·P1·1小时"),
                (23, "  S-5 ✓ ⛓ ◎ 13·P1·1小时"),
                (22, "  S-5 ✓ ⛓ ◎  13点 · P1"),
                (19, "  S-5 ✓ ⛓ ◎ 13点·P1"),
                (17, "  S-5 ✓ ⛓ ◎ 13·P1"),
                (14, "  S-5 ✓ ⛓ ◎ P1"),
            ],
        );
    }

    #[test]
    fn an_expanded_done_column_has_room_for_the_whole_cycle_time() {
        TEST_LOCALE.set(Some(Locale::En));
        let mut view = two_cards();
        view.items[0].status = Status::Done;
        view.cycle_times.insert(1, cycle(68));
        let shown = |view: &BoardView| {
            let cells = screen_cells(90, 40, |frame| draw(frame, view));
            cells.concat().concat()
        };
        let narrow = shown(&view);
        assert!(!narrow.contains("1h8m"), "{narrow}");
        view.expand_column(5);
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Done))
        );
        let expanded = shown(&view);
        assert!(expanded.contains("  5pt · P1 · 1h8m"), "{expanded}");
    }

    #[test]
    fn only_the_time_changes_on_the_screen_when_it_goes_on() {
        let mut view = two_cards();
        let_pass(&mut view, 12);
        let screen = |view: &BoardView| screen_cells(200, 40, |frame| draw(frame, view));
        let before = screen(&view);
        let later = |seconds| view.now + jiff::SignedDuration::from_secs(seconds);
        let (same_minute, next_minute) = (later(59), later(60));

        assert!(!view.advance_to(same_minute));
        assert_eq!(screen(&view), before);
        assert!(view.advance_to(next_minute));
        let after = screen(&view);
        let changed = before.concat().into_iter().zip(after.concat());
        let changed: Vec<_> = changed.filter(|(before, after)| before != after).collect();
        // One digit on each card.
        assert_eq!(changed, vec![("2".to_string(), "3".to_string()); 2]);
    }

    #[test]
    fn a_card_says_once_that_its_agent_waits_for_the_checks() {
        let mut view = two_cards();
        view.agent_kinds.developers.insert(1, "claude".to_string());
        let asked = (view.now - jiff::SignedDuration::from_mins(3)).to_string();
        view.checks
            .insert(1, check_round(CheckState::Running, &asked));
        let says = |view: &BoardView| {
            let states = card(view).split_off(1);
            let text = states.join("\n");
            (text.matches("checking").count(), text)
        };
        let (count, text) = says(&view);
        assert!(count == 1 && text.contains("claude · working"), "{text}");

        view.agent_status.insert(1, AGENT_CHECKING.to_string());
        let (count, text) = says(&view);
        assert!(count == 1 && text.contains("claude · checking"), "{text}");
        view.agent_kinds.developers.clear();
        let (count, text) = says(&view);
        assert!(count == 1 && text.contains("● checking"), "{text}");
    }

    #[test]
    fn a_card_says_how_many_runs_come_before_its_checks() {
        let mut view = two_cards();
        view.agent_kinds.developers.insert(1, "claude".to_string());
        view.agent_status.insert(1, AGENT_QUEUED.to_string());
        let mut round = check_round(CheckState::Pending, &view.now.to_string());
        round.ahead = Some(2);
        assert_eq!(check_color(&round), muted_text());
        view.checks.insert(1, round);
        let text = card(&view).join("\n");
        assert!(text.contains("claude · queued"), "{text}");
        assert!(text.contains("check queue · 2 ahead"), "{text}");
        assert!(!text.contains("checking"), "{text}");
        let chinese = in_chinese(|| card(&view).join("\n"));
        assert!(chinese.contains("claude · 排队中"), "{chinese}");
        assert!(chinese.contains("排队校验 · 前面 2 项"), "{chinese}");

        // Whoever accepts it waits as well. What an earlier run has found says nothing new.
        view.agent_status.clear();
        view.checks
            .insert(1, check_round(CheckState::Failed, &view.now.to_string()));
        view.acceptances_ahead.insert(1, 3);
        let text = card(&view).join("\n");
        assert!(text.contains("check queue · 3 ahead"), "{text}");
        assert!(!text.contains("checks failed"), "{text}");
    }

    /// As one here, down to the bar.
    #[test]
    fn a_card_says_how_far_an_agent_at_another_machine_is_and_that_its_checks_run() {
        let mut view = two_cards();
        view.items[0].status = Status::InProgress;
        view.agent_kinds.developers.insert(1, "claude".to_string());
        view.steps.insert(1, Steps { done: 5, total: 5 });
        let says = |view: &BoardView| {
            let shown = || card(view).split_off(1).join("\n");
            (shown(), in_chinese(shown))
        };
        let mut with = |check: Option<OpenCheck>, status: &str| {
            let there = Dispatch {
                check,
                ..dispatch_to("mini")
            };
            view.dispatches.insert(1, there);
            view.agent_status.insert(1, status.to_string());
            says(&view)
        };

        let (text, chinese) = with(None, "working");
        assert!(
            text.contains("5/5") && text.contains("claude · working"),
            "{text}"
        );
        assert!(!text.contains("check"), "{text}");
        assert!(!chinese.contains("校验"), "{chinese}");

        let queued = Some(OpenCheck::Queued { ahead: 2 });
        let (text, chinese) = with(queued, AGENT_QUEUED);
        for part in ["5/5", "claude · queued", "check queue · 2 ahead"] {
            assert!(text.contains(part), "no {part} in {text}");
        }
        for part in ["claude · 排队中", "排队校验 · 前面 2 项"] {
            assert!(chinese.contains(part), "no {part} in {chinese}");
        }

        let running = Some(OpenCheck::Running);
        let (text, chinese) = with(running, AGENT_CHECKING);
        assert_eq!(text.matches("checking").count(), 1, "{text}");
        assert_eq!(chinese.matches("校验中").count(), 1, "{chinese}");
        // It waits for something else, or nobody knows how it is.
        let (text, chinese) = with(running, "blocked");
        assert_eq!(text.matches("checking").count(), 1, "{text}");
        assert_eq!(chinese.matches("校验中").count(), 1, "{chinese}");
        assert!(text.contains("claude · blocked"), "{text}");

        view.items[0].status = Status::Review;
        let (text, _) = says(&view);
        assert_eq!(text.matches("checking").count(), 1, "{text}");
    }

    #[test]
    fn a_review_or_a_merge_that_is_under_way_has_its_own_time() {
        let mut view = two_cards();
        let_pass(&mut view, 3 * 24 * 60);
        view.items[0].status = Status::Review;
        let ago = |minutes| (view.now - jiff::SignedDuration::from_mins(minutes)).to_string();
        let (checks, review, finalize) = (ago(2 * 60), ago(40), ago(5));
        let time = |view: &BoardView| {
            let heading = card(view)[0].clone();
            heading.rsplit(" · ").next().map(str::to_string)
        };
        let is = |text: &str| Some(text.to_string());
        assert_eq!(time(&view), is("3d"));

        // Each of them ends before the next one begins.
        for (state, text) in [(CheckState::Running, "2h"), (CheckState::Passed, "3d")] {
            view.checks.insert(1, check_round(state, &checks));
            assert_eq!(time(&view), is(text), "{state:?}");
        }
        for (state, text) in [
            (ReviewState::Pending, "40m"),
            (ReviewState::Approved, "3d"),
            (ReviewState::Rejected, "3d"),
        ] {
            let mut round = finished_review(state);
            round.requested_at = review.clone();
            view.reviews.insert(1, round);
            assert_eq!(time(&view), is(text), "{state:?}");
        }
        for (state, text) in [
            (FinalizeState::Pending, "5m"),
            (FinalizeState::Failed, "3d"),
        ] {
            let round = ItemFinalize {
                state,
                requested_at: finalize.clone(),
                ..pending_finalize(1)
            };
            view.finalizes.insert(1, round);
            assert_eq!(time(&view), is(text), "{state:?}");
        }

        // Nobody is at work any more: the item waits for the human.
        let stopped = ItemFinalize {
            requested_at: finalize,
            stopped_at: Some(view.now.to_string()),
            ..pending_finalize(1)
        };
        view.finalizes.insert(1, stopped);
        assert_eq!(time(&view), is("3d"));
    }

    #[test]
    fn the_details_name_the_agent_that_the_card_leaves_out() {
        const NAME: &str = "scrum-herdr-scrum-s-5";
        let mut view = two_cards();
        view.selected_col = 2;
        view.show_details = true;
        let card = column_rows(&view, 200, 2).concat();
        assert!(!card.contains("scrum"), "{card}");
        let screen = |view: &BoardView| {
            let cells = screen_cells(200, 40, |frame| draw(frame, view));
            cells.concat().concat()
        };
        let text = format!("agent={NAME} (working)");
        assert!(screen(&view).contains(&text), "the panel");

        view.show_details = false;
        assert!(!screen(&view).contains(NAME));
        view.item_detail = Some(ItemDetailView {
            item: view.items[0].clone(),
            events: Vec::new(),
            scroll: Default::default(),
        });
        assert!(screen(&view).contains(&text), "the full details");
        let kinds = &mut view.agent_kinds.developers;
        kinds.insert(1, "claude".to_string());
        let text = format!("agent={NAME} (✳ claude · working)");
        assert!(screen(&view).contains(&text), "with the kind");
        view.agent_status.clear();
        let text = format!("agent={NAME} (✳ claude)");
        assert!(screen(&view).contains(&text), "without a status");
    }

    /// The first card of [`two_cards`] in Review, with as much to say as possible.
    pub(in crate::tui::ui) fn busy_card() -> BoardView {
        let mut view = two_cards();
        view.items.truncate(1);
        view.items[0].status = Status::Review;
        view.items[0].due_on = Some("2020-01-15".to_string());
        let mut review = auto_review(1, AutoReviewStep::Stopped);
        review.stop_cause = Some(StopCause::Failed);
        let waiting = Waiting {
            assignment: Assignment::Review,
            agent: "codex".to_string(),
            repo: "~/work/demo".to_string(),
        };
        review.note = Some(waiting.to_string());
        view.auto_reviews.insert(1, review);
        view.completions.insert(1, Completion::Missing);
        view.not_ready
            .insert(1, vec![Message::new("not estimated", [])]);
        view.reviews
            .insert(1, finished_review(ReviewState::Rejected));
        let failed = ItemFinalize {
            state: FinalizeState::Failed,
            ..pending_finalize(1)
        };
        view.finalizes.insert(1, failed);
        view.changes.insert(1, changes(131, 36));
        view.stages.insert(1, checked());
        view
    }

    #[test]
    fn what_needs_the_human_is_right_below_the_title() {
        let view = busy_card();
        assert_eq!(
            card(&view),
            [
                "  S-5 ◎  5pt · P1",
                "    task Sync as soon as an agent changes its status",
                "    ⚠ codex waits for you in demo: f, then v",
                "    ⚠ no report",
                "    ⚠ not ready",
                "    ● working",
                &format!("    {}{} 1/3", "━".repeat(17), "─".repeat(35)),
                "    diff: +131 -36",
                "    agent rejected",
                "    finalize failed",
                "    due 2020-01-15 overdue",
            ]
        );
    }

    #[test]
    fn the_states_of_a_card_are_aligned_when_they_take_several_lines() {
        let view = busy_card();
        for (locale, width, rows) in [
            (
                Locale::En,
                120,
                [
                    "    ⚠ codex waits",
                    "      for you in",
                    "      demo: f,",
                    "      then v",
                    "    ⚠ no report",
                ]
                .as_slice(),
            ),
            (
                Locale::Zh,
                120,
                &[
                    "    ⚠ codex 在",
                    "      demo 等你确",
                    "      认：先按 f，",
                    "      再按 v",
                    "    ⚠ 未报告完工",
                ],
            ),
            (
                Locale::Zh,
                200,
                &[
                    "    ⚠ codex 在 demo 等你确认：先",
                    "      按 f，再按 v",
                    "    ⚠ 未报告完工",
                ],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let all = column_rows(&view, width, 4);
            assert_eq!(&all[3..3 + rows.len()], rows, "{all:#?}");
        }
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            for (width, indent) in [(80, 2), (120, 4), (200, 4)] {
                let rows = column_rows(&view, width, 4);
                let mut text_at = indent;
                for row in &rows[3..] {
                    let text = row.trim_start_matches(' ');
                    let at = row.len() - text.len();
                    // Behind a mark, or below the text of the row before.
                    assert!(at == indent || at == text_at, "{width}: {rows:#?}");
                    if at == indent {
                        let marked = text.starts_with(['⚠', '●']);
                        text_at = indent + if marked { 2 } else { 0 };
                    }
                }
            }
        }
    }

    #[test]
    fn the_selection_moves_without_moving_the_text() {
        let mut view = two_cards();
        view.selected_col = 2;
        for width in [80, 120, 200] {
            let [first, second] = [0, 1].map(|row| {
                view.selected_row = row;
                column_rows(&view, width, 2)
            });
            assert!(first[0].starts_with("▸ S-5"), "{first:#?}");
            assert!(second[5].starts_with("▸ S-45"), "{second:#?}");
            let bare = |rows: Vec<String>| rows.join("\n").replace('▸', " ");
            assert_eq!(bare(first), bare(second), "{width}");
        }
    }

    fn drawn(view: &BoardView, screen: Rect) -> Buffer {
        frame_buffer(screen, |frame| draw(frame, view))
    }

    /// The cells of `screen` with the background of a selected card.
    fn highlighted(view: &BoardView, screen: Rect) -> Vec<Position> {
        highlighted_cells(&drawn(view, screen))
    }

    /// The cells of the rows in which a click selects the card that is selected already.
    /// `inner` is the area inside the frame of its column.
    fn selected_card(view: &BoardView, inner: Rect) -> Vec<Position> {
        let selected = Some((view.selected_col, view.selected_row));
        let is_selected = |row: &Rect| card_at(view, row.x, row.y) == selected;
        let rows = inner.rows().filter(is_selected);
        rows.flat_map(Rect::positions).collect()
    }

    #[test]
    fn the_selected_card_is_highlighted_from_border_to_border() {
        in_every_theme(|theme| {
            for (mut view, column) in [(two_cards(), 2), (uneven_column(), READY)] {
                view.selected_col = column;
                for (locale, width) in [(Locale::En, 80), (Locale::Zh, 120), (Locale::En, 200)] {
                    TEST_LOCALE.set(Some(locale));
                    let screen = Rect::new(0, 0, width, 30);
                    let inner =
                        Block::bordered().inner(board_layout(&view, screen).columns[column]);
                    for row in 0..view.items_in_column(column).len() {
                        view.selected_row = row;
                        let item = view.items_in_column(column)[row];
                        let height = card_lines(&view, column, row, item, inner.width).len();
                        let cells = highlighted(&view, screen);
                        let case = format!("{theme}, {width} wide, card {row}");
                        assert_eq!(cells.len(), height * usize::from(inner.width), "{case}");
                        assert_eq!(cells, selected_card(&view, inner), "{case}");
                    }
                }
            }
        });
    }

    #[test]
    fn the_highlight_of_a_card_that_is_cut_off_ends_above_the_border() {
        let mut view = busy_card();
        for id in [2, 3] {
            let mut item = view.items[0].clone();
            (item.id, item.key) = (id, format!("S-{id}"));
            item.title = "a title that needs more than one line".to_string();
            item.due_on = Some("2099-01-15".to_string());
            view.items.push(item);
        }
        (view.selected_col, view.selected_row) = (4, 1);
        let screen = Rect::new(0, 0, 120, 7);
        let inner = Block::bordered().inner(board_layout(&view, screen).columns[4]);
        let item = view.items_in_column(4)[1];
        let height = card_lines(&view, 4, 1, item, inner.width).len();
        assert!(height > usize::from(inner.height), "{height} in {inner}");

        in_every_theme(|theme| {
            let cells = highlighted(&view, screen);
            assert_eq!(cells, inner.positions().collect::<Vec<_>>(), "{theme}");
        });
        let cells = screen_cells(screen.width, screen.height, |frame| draw(frame, &view));
        let border = cells[usize::from(inner.bottom())].concat();
        assert!(border.contains(" ↑ 1  ↓ 1 ┘"), "{border}");
    }

    /// Apart from the rest of a bar, which has a colour that is nearly that of the background.
    #[test]
    fn the_highlight_changes_nothing_but_the_background() {
        in_every_theme(|theme| {
            let mut view = two_cards();
            view.selected_col = 2;
            for width in [80, 120, 200] {
                let [first, second] = [0, 1].map(|row| {
                    view.selected_row = row;
                    drawn(&view, Rect::new(0, 0, width, 40))
                });
                for at in first.area.positions() {
                    let (one, other) = (&first[at], &second[at]);
                    let bare = |symbol: &str| symbol.replace('▸', " ");
                    let case = format!("{theme}, {width} wide, {at}");
                    assert_eq!(bare(one.symbol()), bare(other.symbol()), "{case}");
                    let is_rest = |fg| fg == bar_rest(true) || fg == bar_rest(false);
                    let is_same = if one.symbol() == "─" {
                        is_rest(one.fg) == is_rest(other.fg)
                    } else {
                        one.fg == other.fg
                    };
                    assert!(is_same, "{case}");
                }
            }
        });
    }

    #[test]
    fn nothing_is_highlighted_without_a_selected_card() {
        let screen = Rect::new(0, 0, 120, 30);
        let empty_column = sample_view();
        assert!(
            empty_column
                .items_in_column(empty_column.selected_col)
                .is_empty()
        );
        let mut no_match = long_column();
        assert!(!highlighted(&no_match, screen).is_empty());
        no_match.edit_filter(|filter| filter.push_str("nowhere"));
        for view in [empty_column, no_match, BoardView::default()] {
            in_every_theme(|theme| assert_eq!(highlighted(&view, screen), [], "{theme}"));
        }
    }

    #[test]
    fn a_click_on_any_line_selects_the_card() {
        let mut busy = busy_card();
        let mut second = busy.items[0].clone();
        (second.id, second.key) = (2, "S-6".to_string());
        busy.items.push(second);
        for (mut view, column) in [(two_cards(), 2), (busy, 4)] {
            for (width, selected_col) in [(80, 0), (120, 0), (200, 0), (80, column)] {
                view.selected_col = selected_col;
                let rows = column_rows(&view, width, column);
                let area = Rect::new(0, 0, width, 40);
                let inner = Block::bordered().inner(board_layout(&view, area).columns[column]);
                let mut card = None;
                for (y, row) in (inner.y..).zip(&rows) {
                    if row.contains(" S-") {
                        card = Some(card.map_or(0, |card: usize| card + 1));
                    }
                    for x in [inner.x, inner.right() - 1] {
                        let hit = card_at(&view, x, y);
                        assert_eq!(hit, card.map(|card| (column, card)), "{width}: {row}");
                    }
                }
                assert_eq!(card, Some(1), "{rows:#?}");
                let below = inner.y + rows.len() as u16;
                assert_eq!(card_at(&view, inner.x, below), None);
            }
        }
    }

    #[test]
    fn selection_arrow_keeps_card_text_aligned() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        let mut second = view.items[0].clone();
        second.id = 2;
        second.key = "S-2".to_string();
        second.title = "second item".to_string();
        view.items.push(second);

        // Both keys start at the same column whether or not their row owns
        // the arrow; the gutter is reserved for every card.
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let first_x = text_x(&terminal, "S-1");
        let second_x = text_x(&terminal, "S-2");
        assert_eq!(first_x, second_x);

        view.selected_row = 1;
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        assert_eq!(text_x(&terminal, "S-1"), first_x);
        assert_eq!(text_x(&terminal, "S-2"), second_x);
    }

    /// 30 cards in the Ready column, the 26th selected.
    fn long_column() -> BoardView {
        let mut view = sample_view();
        let template = view.items[0].clone();
        view.items = (1..=30)
            .map(|n| {
                let mut item = template.clone();
                item.id = n;
                item.key = format!("S-{n}");
                item.title = format!("item {n}");
                item.status = Status::Ready;
                item
            })
            .collect();
        view.selected_col = 1; // Ready is the second column
        view.selected_row = 25;
        view
    }

    /// The Ready column of [`long_column`] on a screen of 120 by 30.
    const READY: usize = 1;
    const SCREEN: Rect = Rect::new(0, 0, 120, 30);

    /// The keys in a column with the screen rows they are in, and what its lower
    /// border says.
    fn cards_on_screen(view: &BoardView, column: usize) -> (Vec<(String, usize)>, String) {
        let cells = screen_cells(SCREEN.width, SCREEN.height, |frame| draw(frame, view));
        let area = board_layout(view, SCREEN).columns[column];
        let row =
            |y: usize| cells[y][usize::from(area.x) + 1..usize::from(area.right()) - 1].concat();
        let last = usize::from(area.bottom()) - 1;
        let key = |y: usize| {
            let row = row(y);
            let key = row.split_whitespace().find(|word| word.starts_with("S-"));
            key.map(|key| (key.to_string(), y))
        };
        let keys = (usize::from(area.y) + 1..last).filter_map(key).collect();
        (keys, row(last).trim_matches('─').to_string())
    }

    fn keys(cards: &[(String, usize)]) -> Vec<&str> {
        cards.iter().map(|(key, _)| key.as_str()).collect()
    }

    /// 30 cards of two to four lines in the Ready column, the first selected.
    fn uneven_column() -> BoardView {
        let mut view = long_column();
        view.selected_row = 0;
        for item in &mut view.items {
            if item.id % 3 == 0 {
                item.title = "a title that needs a second line".to_string();
            }
            if item.id % 4 == 0 {
                item.due_on = Some("2099-01-15".to_string());
            }
        }
        view
    }

    #[test]
    fn a_column_only_scrolls_when_the_selected_card_leaves_the_screen() {
        for show_details in [false, true] {
            let mut view = uneven_column();
            view.show_details = show_details;
            let inner = Block::bordered().inner(board_layout(&view, SCREEN).columns[READY]);
            let end = usize::from(inner.bottom());
            let height = |view: &BoardView, row: usize| {
                let item = view.items_in_column(READY)[row];
                card_lines(view, READY, row, item, inner.width).len()
            };
            let (mut before, _) = cards_on_screen(&view, READY);
            let (mut stayed, mut scrolled) = ([0, 0], [0, 0]);
            let down = (1..30).map(|row| (0, row));
            let up = (0..29).rev().map(|row| (1, row));
            for (direction, row) in down.chain(up) {
                view.selected_row = row;
                let key = format!("S-{}", row + 1);
                let was_whole = before
                    .iter()
                    .any(|(shown, y)| *shown == key && y + height(&view, row) <= end);
                let (now, _) = cards_on_screen(&view, READY);
                if was_whole {
                    assert_eq!(now, before, "{key} was on the screen");
                    stayed[direction] += 1;
                } else {
                    assert_ne!(now, before, "{key} was not on the screen");
                    scrolled[direction] += 1;
                }
                let (_, y) = now.iter().find(|(shown, _)| *shown == key).expect("shown");
                assert!(y + height(&view, row) <= end, "{key} is cut off");
                if direction == 1 && !was_whole {
                    assert_eq!(*y, usize::from(inner.y), "{key} came in at the top");
                }
                before = now;
            }
            assert!(stayed.iter().chain(&scrolled).all(|steps| *steps > 2));
        }
    }

    #[test]
    fn a_card_taller_than_its_column_shows_its_beginning() {
        let size = Size::new(18, 4);
        let before = ColumnScroll::default();
        let at = |selected| scrolled(before, &[2, 9, 2], Some(selected), size).top;
        assert_eq!([at(0), at(1), at(2)], [0, 1, 2]);
        assert_eq!(scrolled(before, &[], Some(0), size).top, 0);
        assert_eq!(scrolled(before, &[2, 2], Some(1), Size::new(18, 0)).top, 1);
    }

    #[test]
    fn a_column_says_how_many_items_are_out_of_sight() {
        let mut view = uneven_column();
        let (cards, label) = cards_on_screen(&view, READY);
        assert_eq!(label, format!(" ↓ {} ", 30 - cards.len()));

        for row in (0..30).chain((0..30).rev()) {
            view.selected_row = row;
            let (cards, label) = cards_on_screen(&view, READY);
            let number = |key: &str| key[2..].parse::<usize>().expect("a number");
            let above = number(&cards[0].0) - 1;
            let below = 30 - number(&cards[cards.len() - 1].0);
            let expected = match (above, below) {
                (0, below) => format!(" ↓ {below} "),
                (above, 0) => format!(" ↑ {above} "),
                (above, below) => format!(" ↑ {above}  ↓ {below} "),
            };
            assert_eq!(label, expected);
        }

        view.items.truncate(4);
        view.selected_row = 0;
        assert_eq!(
            cards_on_screen(&view, READY).1,
            "",
            "everything is in sight"
        );
        assert_eq!(cards_on_screen(&view, 0).1, "", "an empty column");
    }

    #[test]
    fn the_numbers_out_of_sight_are_never_cut() {
        for (counts, width, label) in [
            ((0, 0), 18, None),
            ((2, 13), 13, Some(" ↑ 2  ↓ 13 ")),
            ((2, 13), 10, Some("↑2 ↓13")),
            ((12, 34), 8, Some("↑12 ↓34")),
            ((1000, 23), 8, Some("↑1000↓23")),
            ((1000, 2345), 8, None),
            ((0, 7), 5, Some(" ↓ 7 ")),
            ((7, 0), 4, Some("↑7")),
        ] {
            let actual = out_of_sight_label(counts, width);
            assert_eq!(actual.as_deref(), label, "{counts:?} in {width}");
        }
    }

    #[test]
    fn a_refresh_leaves_the_cards_where_they_are() {
        type Change = fn(&mut Vec<Item>);
        let changes: [(&str, Change); 6] = [
            ("nothing", |_| {}),
            ("a new item above", |items| {
                let mut item = items[0].clone();
                (item.id, item.key) = (31, "S-31".to_string());
                items.insert(3, item);
            }),
            ("a new item right above", |items| {
                let mut item = items[0].clone();
                (item.id, item.key) = (31, "S-31".to_string());
                let first = items.iter().position(|item| item.key == "S-12");
                items.insert(first.expect("S-12"), item);
            }),
            ("items above that leave the column", |items| {
                items[2].status = Status::InProgress;
                items[5].status = Status::Done;
            }),
            ("a taller card above", |items| {
                items[1].due_on = Some("2099-01-15".to_string());
            }),
            ("items above in another order", |items| items.swap(0, 7)),
        ];
        for (name, change) in changes {
            // Ready has the selection, or keeps its place without it.
            for selected_col in [READY, 0] {
                let mut view = long_column();
                cards_on_screen(&view, READY);
                view.select(READY, 15);
                view.selected_row = 11;
                cards_on_screen(&view, READY);
                view.select_column(selected_col);
                let selected = view.selected_item().map(|item| item.id);
                let (before, _) = cards_on_screen(&view, READY);
                assert_eq!(before[0].0, "S-12");

                let mut items = view.items.clone();
                change(&mut items);
                view.refresh_items(items);
                let (now, label) = cards_on_screen(&view, READY);
                assert_eq!(now, before, "{name}");
                let above = view.items_in_column(READY);
                let above = above.iter().position(|item| item.key == "S-12");
                let label_start = format!(" ↑ {} ", above.expect("S-12"));
                assert!(label.starts_with(&label_start), "{name}: {label}");
                assert_eq!(view.selected_item().map(|item| item.id), selected);
            }
        }
    }

    #[test]
    fn the_item_that_is_being_merged_is_on_top_without_scrolling() {
        const REVIEW: usize = 4;
        // The selection is further down in Review, or in another column.
        for selected_col in [REVIEW, READY] {
            let mut view = long_column();
            for item in &mut view.items {
                item.status = Status::Review;
            }
            view.finalizes = [(28, pending_finalize(28))].into();
            view.arrange();
            view.select(REVIEW, 3);
            view.select_column(selected_col);
            let selected = view.selected_item().map(|item| item.key.clone());
            let (cards, label) = cards_on_screen(&view, REVIEW);
            assert_eq!(keys(&cards)[..4], ["S-28", "S-1", "S-2", "S-3"]);
            assert!(!label.contains('↑'), "{label}");

            // It is Done, and the next one is merged.
            let mut items = view.items.clone();
            items[27].status = Status::Done;
            view.refresh_items(items);
            view.finalizes = [(25, pending_finalize(25))].into();
            view.arrange();
            let (cards, label) = cards_on_screen(&view, REVIEW);
            assert_eq!(keys(&cards)[..4], ["S-25", "S-1", "S-2", "S-3"]);
            assert!(!label.contains('↑'), "{label}");
            let now = view.selected_item().map(|item| item.key.clone());
            assert_eq!(now, selected);

            // A click means what is on the screen.
            let area = board_layout(&view, SCREEN).columns[REVIEW];
            let hit = card_at(&view, area.x + 1, cards[0].1 as u16);
            let (column, row) = hit.expect("a card");
            assert_eq!(view.items_in_column(column)[row].key, "S-25");
        }
    }

    #[test]
    fn a_refresh_at_the_end_of_a_column_only_fills_what_items_left_empty() {
        let mut view = uneven_column();
        view.selected_row = 29;
        let (before, label) = cards_on_screen(&view, READY);
        assert_eq!(before[before.len() - 1].0, "S-30");
        assert!(!label.contains('↓'), "{label}");

        // The cards are shorter now. The one above them would fit, but it would push
        // all of them down.
        let mut items = view.items.clone();
        for item in &mut items[20..] {
            item.title = "short".to_string();
            item.due_on = None;
        }
        view.refresh_items(items);
        let (now, _) = cards_on_screen(&view, READY);
        assert_eq!(keys(&now), keys(&before));
        assert_eq!(now[0], before[0]);
        let [end_before, end_now] = [&before, &now].map(|cards| cards[cards.len() - 1].1);
        assert!(end_now + 4 <= end_before, "{before:?} {now:?}");

        // Without its last items the column has room for others.
        let mut items = view.items.clone();
        items.truncate(26);
        view.refresh_items(items);
        let (now, _) = cards_on_screen(&view, READY);
        assert_eq!(now[now.len() - 1].0, "S-26");
        assert!(now.len() >= before.len() - 1, "{now:?}");
        assert_eq!(view.selected_item().expect("selected").key, "S-26");
    }

    #[test]
    fn hiding_the_details_fills_the_column() {
        let mut view = long_column();
        view.selected_row = 29;
        view.show_details = true;
        let (small, _) = cards_on_screen(&view, READY);
        view.show_details = false;
        let (large, label) = cards_on_screen(&view, READY);
        assert!(large.len() > small.len());
        assert_eq!(large[large.len() - 1].0, "S-30");
        assert_eq!(label, format!(" ↑ {} ", 30 - large.len()));
    }

    #[test]
    fn a_filter_shows_what_it_finds_from_the_top() {
        let mut view = long_column();
        cards_on_screen(&view, READY);
        view.select_column(0);
        assert_ne!(cards_on_screen(&view, READY).0[0].0, "S-1");
        view.edit_filter(|filter| filter.push_str("item"));
        assert_eq!(cards_on_screen(&view, READY).0[0].0, "S-1");
    }

    #[test]
    fn the_item_that_a_filter_finds_in_another_column_is_on_the_screen() {
        for (width, show_details) in [(60, false), (80, false), (80, true), (200, true)] {
            let mut view = long_column();
            view.show_details = show_details;
            view.toggle_cancelled();
            view.toggle_archived();
            let mut found = view.items[0].clone();
            (found.id, found.key) = (31, "S-31".to_string());
            found.status = Status::Review;
            view.items.push(found);
            column_rows(&view, width, READY);

            view.edit_filter(|filter| filter.push_str("s-31"));
            let rows = column_rows(&view, width, 4);
            assert!(rows[0].starts_with("▸ S-31"), "{width}: {rows:#?}");

            // Among all the others again, further down than the column is high.
            let mut view = long_column();
            view.show_details = show_details;
            view.selected_row = 0;
            column_rows(&view, width, READY);
            view.edit_filter(|filter| filter.push_str("s-28"));
            view.clear_filter();
            let rows = column_rows(&view, width, READY);
            let selected = rows.iter().any(|row| row.starts_with("▸ S-28"));
            assert!(selected, "{width}: {rows:#?}");
        }
    }

    #[test]
    fn a_click_after_scrolling_selects_the_card_under_the_pointer() {
        // Scrolled down, then up a little, and again without the selection.
        let mut view = uneven_column();
        view.selected_row = 25;
        cards_on_screen(&view, READY);
        view.selected_row = 20;
        for selected_col in [READY, 0] {
            view.select_column(selected_col);
            let (cards, label) = cards_on_screen(&view, READY);
            assert!(label.contains('↑') && label.contains('↓'), "{label}");
            let area = board_layout(&view, SCREEN).columns[READY];
            for (index, (key, y)) in cards.iter().enumerate() {
                let end = usize::from(area.bottom()) - 1;
                let next = cards.get(index + 1).map_or(end, |(_, y)| *y);
                for y in *y..next {
                    let hit = card_at(&view, area.x + 1, y as u16);
                    let (column, row) = hit.expect("a card");
                    assert_eq!(column, READY);
                    assert_eq!(view.items_in_column(READY)[row].key, *key, "row {y}");
                }
            }
        }

        // The click itself does not scroll either.
        let (before, _) = cards_on_screen(&view, READY);
        let area = board_layout(&view, SCREEN).columns[READY];
        let (key, y) = &before[1];
        let (column, row) = card_at(&view, area.x + 1, *y as u16).expect("a card");
        view.select(column, row);
        assert_eq!(view.selected_item().expect("selected").key, *key);
        assert_eq!(cards_on_screen(&view, READY).0, before);
    }

    #[test]
    fn long_columns_scroll_to_the_selected_card() {
        let mut view = long_column();
        // Layout: header 3 rows, columns 26 rows, footer 1 row. The Details
        // panel takes the last 9 rows of the columns and also shows "S-26", so
        // only the rows of the columns prove that the card itself is visible.
        for (show_details, columns_end) in [(false, 29), (true, 20)] {
            view.show_details = show_details;
            let mut terminal = Terminal::new(TestBackend::new(120, 30)).expect("terminal");
            terminal
                .draw(|frame| draw(frame, &view))
                .expect("draw should succeed");
            assert!(
                text_in_rows(&terminal, "S-26", 3, columns_end),
                "selected card must be visible inside the columns area"
            );
            assert!(text_in_rows(&terminal, "└", columns_end - 1, columns_end));
            assert_eq!(
                text_in_rows(&terminal, "┌ Details ", columns_end, 30),
                show_details
            );
        }
    }

    #[test]
    fn a_click_selects_the_card_under_the_pointer() {
        let mut view = long_column();
        let area = Rect::new(0, 0, 120, 30);
        let mut cards = Vec::new();
        for show_details in [false, true] {
            view.show_details = show_details;
            let cells = screen_cells(area.width, area.height, |frame| draw(frame, &view));
            let columns_end = if show_details { 20 } else { 29 };
            let mut seen = 0;
            for (y, row) in cells.iter().enumerate() {
                // The Ready column inside its frame.
                let text = row[21..39].concat();
                let key = text.split_whitespace().find(|word| word.starts_with("S-"));
                let hit = card_at(&view, 25, y as u16);
                if y >= columns_end {
                    assert_eq!(hit, None, "row {y}");
                } else if let Some(key) = key {
                    let (column, card) = hit.expect("a card");
                    assert_eq!(view.items_in_column(column)[card].key, key, "row {y}");
                    seen += 1;
                }
            }
            cards.push(seen);
        }
        assert!(cards[0] > cards[1] && cards[1] > 3, "{cards:?}");
    }

    #[test]
    fn an_item_in_review_whose_agent_waits_is_in_blocked_and_says_which_one() {
        const BLOCKED: usize = 3;
        const REVIEW: usize = 4;
        for (role, english, chinese) in [
            (
                AgentRole::Developer,
                "⚠ Developer Agent waits for you",
                "⚠ 等你确认：实现 Agent",
            ),
            (
                AgentRole::Reviewer,
                "⚠ Reviewer waits for you",
                "⚠ 等你确认：审核者",
            ),
            (
                AgentRole::Finalizer,
                "⚠ Finalizer waits for you",
                "⚠ 等你确认：收尾 Agent",
            ),
        ] {
            let mut view = sample_view();
            view.items[0].status = Status::Review;
            view.items[0].waiting = Some(waits(role));
            view.arrange();
            assert_eq!(view.items_in_column(BLOCKED).len(), 1);
            assert_eq!(view.items_in_column(REVIEW).len(), 0);
            let screen = |view: &BoardView| {
                let cells = screen_cells(320, 30, |frame| draw(frame, view));
                let text = cells.concat().concat();
                // Wide characters take two cells.
                text.replace(' ', "")
            };
            let squeezed = |text: &str| text.replace(' ', "");
            let shown = screen(&view);
            assert!(
                shown.contains(&squeezed(&format!("{english}: f"))),
                "{shown}"
            );
            let shown = in_chinese(|| screen(&view));
            assert!(
                shown.contains(&squeezed(&format!("{chinese}（f）"))),
                "{shown}"
            );

            // The key does not lead to another computer.
            let wait = view.items[0].waiting.as_mut().expect("it waits");
            wait.machine = Some("mini".to_string());
            let shown = screen(&view);
            assert!(shown.contains(&squeezed(english)), "{shown}");
            assert!(
                !shown.contains(&squeezed(&format!("{english}: f"))),
                "{shown}"
            );
        }
    }

    #[test]
    fn a_card_that_needs_the_human_says_so_without_the_details() {
        let mut view = sample_view();
        view.items[0].status = Status::Review;
        view.auto_reviews
            .insert(1, auto_review(1, AutoReviewStep::Stopped));
        for selected_col in [0, 4] {
            view.selected_col = selected_col;
            let cells = screen_cells(120, 30, |frame| draw(frame, &view));
            let screen = cells.concat().concat();
            assert!(!screen.contains("┌ Details "), "{screen}");
            assert!(screen.contains("⚠ needs you"), "{screen}");
        }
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
    fn renders_archived_column_only_when_enabled() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        let mut archived = view.items[0].clone();
        archived.id = 3;
        archived.key = "S-3".to_string();
        archived.title = "stashed".to_string();
        archived.archived_at = Some("2026-01-01T00:00:00Z".to_string());
        view.items.push(archived);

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
        assert!(!hidden.contains("stashed"));
        assert!(!hidden.contains("Archived"));

        view.show_archived = true;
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
        assert!(shown.contains("Archived"));
        assert!(shown.contains("stashed"));
    }

    /// The column titles of a board with `counts[i]` items in the column at `i`:
    /// what stands in the top border between the corners of each column.
    fn column_titles(width: u16, counts: &[usize]) -> Vec<String> {
        let mut view = sample_view();
        let item = view.items.remove(0);
        view.show_cancelled = counts.len() > 6;
        view.show_archived = counts.len() > 7;
        for (column, count) in view.columns().into_iter().zip(counts) {
            let mut item = item.clone();
            match column {
                BoardColumn::Status(status) => item.status = status,
                BoardColumn::Archived => {
                    item.archived_at = Some("2026-12-20T00:00:00Z".to_string());
                }
            }
            view.items.extend(std::iter::repeat_n(item, *count));
        }
        let area = Rect::new(0, 0, width, 24);
        let columns = board_layout(&view, area).columns;
        assert_eq!(columns.len(), counts.len());
        let cells = screen_cells(width, area.height, |frame| draw(frame, &view));
        let title = |column: Rect| {
            let row = &cells[usize::from(column.y)];
            let border = &row[usize::from(column.left())..usize::from(column.right())];
            assert_eq!((&*border[0], &*border[border.len() - 1]), ("┌", "┐"));
            let title = border[1..border.len() - 1].concat();
            title.trim_end_matches('─').to_string()
        };
        columns.into_iter().map(title).collect()
    }

    #[test]
    fn a_narrow_column_cuts_its_status_and_keeps_its_count() {
        let six = [5, 12, 12, 0, 103, 1000];
        let eight = [5, 12, 12, 0, 103, 1000, 7, 48];
        for (locale, in_six, in_eight) in [
            (
                Locale::En,
                [
                    "Backlog (5)",
                    " Ready (12) ",
                    "In Pr… (12)",
                    "Blocked (0)",
                    "Review (103)",
                    "Done (1000)",
                ],
                [
                    "Bac… (5)",
                    "Rdy (12)",
                    "In… (12)",
                    "Blo… (0)",
                    "Rev(103)",
                    "Do(1000)",
                    "Can… (7)",
                    "Ar… (48)",
                ],
            ),
            (
                Locale::Zh,
                [
                    " 待办 (5) ",
                    " 就绪 (12) ",
                    "进行中 (12)",
                    " 阻塞 (0) ",
                    " 评审 (103) ",
                    "完成 (1000)",
                ],
                [
                    "待办 (5)",
                    "就… (12)",
                    "进… (12)",
                    "阻塞 (0)",
                    "评 (103)",
                    "完(1000)",
                    "取消 (7)",
                    "归档(48)",
                ],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            assert_eq!(column_titles(80, &six), in_six);
            assert_eq!(column_titles(80, &eight), in_eight);
        }
    }

    /// Also next to a column that is one cell wider or narrower, as in most windows.
    #[test]
    fn the_title_of_a_column_is_never_that_of_another_one() {
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            for (cancelled, archived) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                let mut view = sample_view();
                (view.show_cancelled, view.show_archived) = (cancelled, archived);
                let columns = view.columns();
                for count in [0, 7, 12, 103, 1000] {
                    let number = format!("({count})");
                    // The least that `column_needs` leaves for a title.
                    for width in number.len() + 2..30 {
                        let name = |column: BoardColumn, width| {
                            let title = column_title(&view, column, count, width);
                            let case = format!("{locale:?} {width}: {title}");
                            assert!(Span::raw(&title).width() <= width, "{case}");
                            let name = title.trim_end().strip_suffix(&number).expect(&case);
                            let name = name.trim();
                            assert!(!name.trim_end_matches('…').is_empty(), "{case}");
                            name.to_string()
                        };
                        for &column in &columns {
                            let own = name(column, width);
                            let beginning = own.trim_end_matches('…');
                            for &other in columns.iter().filter(|other| **other != column) {
                                let whole = tr(other.label());
                                assert!(!whole.starts_with(beginning), "{own}: {whole}");
                                for width in [width, width + 1] {
                                    assert_ne!(own, name(other, width), "{locale:?} {width}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_wide_column_has_its_whole_status_and_count() {
        let counts = [5, 12, 12, 0, 103, 7, 1, 48];
        for (locale, titles) in [
            (
                Locale::En,
                [
                    " Backlog (5) ",
                    " Ready (12) ",
                    " In Progress (12) ",
                    " Blocked (0) ",
                    " Review (103) ",
                    " Done (7) ",
                    " Cancelled (1) ",
                    " Archived (48) ",
                ],
            ),
            (
                Locale::Zh,
                [
                    " 待办 (5) ",
                    " 就绪 (12) ",
                    " 进行中 (12) ",
                    " 阻塞 (0) ",
                    " 评审 (103) ",
                    " 完成 (7) ",
                    " 已取消 (1) ",
                    " 已归档 (48) ",
                ],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            assert_eq!(column_titles(120, &counts[..6]), titles[..6]);
            assert_eq!(column_titles(160, &counts), titles);
        }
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
    fn every_cell_between_the_header_and_the_footer_is_in_a_part_of_the_board() {
        let mut view = sample_view();
        let area = Rect::new(0, 0, 120, 40);
        let part = |view: &BoardView, x, y| part_at(view, area, x, y);
        for (x, column) in [(0, 0), (19, 0), (20, 1), (119, 5)] {
            // The frame, a cell without a card and the lower frame.
            for y in [3, 20, 38] {
                assert_eq!(part(&view, x, y), Some(BoardPart::Column(column)));
            }
            for y in [0, 2, 39] {
                assert_eq!(part(&view, x, y), None, "header and footer");
            }
        }

        view.show_details = true;
        for (y, expected) in [
            (29, Some(BoardPart::Column(1))),
            (30, Some(BoardPart::Details)),
            (38, Some(BoardPart::Details)),
            (39, None),
        ] {
            assert_eq!(part(&view, 25, y), expected, "{y}");
        }
    }

    #[test]
    fn a_click_hits_a_card_or_else_the_column_around_it() {
        let mut view = sample_view();
        let hits = |view: &BoardView, cells: &[(u16, u16)]| -> Vec<_> {
            drawn(view, Rect::new(0, 0, 120, 40));
            let targets = view.targets.borrow();
            cells.iter().map(|(x, y)| targets.at(*x, *y)).collect()
        };
        for (x, y) in [(21, 4), (38, 4), (25, 5)] {
            assert_eq!(hits(&view, &[(x, y)]), [Some(Target::Card(1, 0))]);
        }
        // The title, the frame on each side and below, and the blank space.
        let around = [(25, 3), (20, 4), (39, 4), (25, 20), (25, 38)];
        assert_eq!(hits(&view, &around), [Some(Target::Column(1)); 5]);
        // A column without any card, and the last one.
        assert_eq!(hits(&view, &[(5, 3), (5, 4)]), [Some(Target::Column(0)); 2]);
        assert_eq!(hits(&view, &[(119, 38)]), [Some(Target::Column(5))]);
        // The header, the footer and the Details panel.
        assert_eq!(hits(&view, &[(25, 0), (25, 2), (25, 39)]), [None; 3]);
        view.show_details = true;
        let expected = [Some(Target::Column(1)), None, None];
        assert_eq!(hits(&view, &[(25, 29), (25, 30), (25, 38)]), expected);
    }

    #[test]
    fn renders_a_due_date_on_the_card() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.items[0].due_on = Some("2099-01-15".to_string());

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
        assert!(contents.contains("due 2099-01-15"), "contents: {contents}");
    }
    /// A view with one item that has everything an expanded card can show, and the two
    /// items that it waits for: S-2, which is open, and S-3, which is Done.
    fn expanded_item_view(status: Status) -> BoardView {
        let mut view = sample_view();
        let mut item = view.items.remove(0);
        item.id = 1;
        item.key = "S-1".to_string();
        item.status = status;
        item.title = "title".to_string();
        item.description = Some(
            "First **paragraph** with `code`.\nstill the same paragraph.\n\nSecond paragraph."
                .to_string(),
        );
        item.labels = vec!["tui".to_string(), "board".to_string()];
        item.acceptance = Some("- one\n- two\n- three".to_string());
        item.completed_at = Some("2026-12-31T10:26:00Z".to_string());
        item.sprint_id = None;
        item.due_on = None;
        item.machine = None;
        item.agent_name = None;
        item.pane_id = None;
        item.workspace_id = None;
        item.tab_id = None;
        item.difficulty = None;
        item.goal_item = false;
        item.archived_at = None;
        view.items.push(item);
        for (id, key, status) in [(2, "S-2", Status::Ready), (3, "S-3", Status::Done)] {
            let mut blocker = view.items[0].clone();
            blocker.id = id;
            blocker.key = key.to_string();
            blocker.status = status;
            blocker.title = "blocker".to_string();
            blocker.description = None;
            blocker.labels.clear();
            view.items.push(blocker);
        }
        view.dependencies.insert(1, vec![2, 3]);
        view.blocked_reasons.insert(
            1,
            ItemEvent {
                id: 5,
                item_id: 1,
                at: "2026-12-31T09:00:00Z".to_string(),
                kind: "blocked".to_string(),
                from_status: Some(Status::InProgress),
                to_status: Some(Status::Blocked),
                note: Some("waiting for the API key".to_string()),
                edit: None,
                extra_changes: None,
                from_machine: None,
                rework: None,
            },
        );
        view.completions.insert(
            1,
            Completion::Reported {
                event_id: 9,
                at: "2026-12-31T10:26:00Z".to_string(),
                summary: "Added **retry** for login.\n\n- tests pass".to_string(),
            },
        );
        let mut review = finished_review(ReviewState::Rejected);
        review.note = Some("Tests are **missing**.\n\nAdd one.".to_string());
        view.reviews.insert(1, review);
        view.steps.insert(1, Steps { done: 2, total: 5 });
        view.refresh_card_more();
        view
    }

    /// The lines of the card of item `id` in `column`, at the width that an expanded column
    /// has on a screen of 120 columns.
    fn expanded_card_lines(view: &BoardView, column: usize, id: i64) -> Vec<Line<'static>> {
        let layout = board_layout(view, Rect::new(0, 0, 120, 40));
        let shown = view.visible_columns();
        let position = shown
            .iter()
            .position(|(index, _)| *index == column)
            .expect("a visible column");
        let inner = Block::bordered().inner(layout.columns[position]);
        let items = view.items_in_column(column);
        let row = items.iter().position(|item| item.id == id).expect("item");
        card_lines(view, column, row, items[row], inner.width)
    }

    fn card_of(view: &BoardView, status: Status) -> usize {
        let column = BoardColumn::Status(status);
        let columns = view.columns();
        columns.iter().position(|it| *it == column).expect("column")
    }

    /// The lines after the card without the extra rows of an expanded column. `width` is the
    /// width that the card has when the column is expanded.
    fn base_card_lines(view: &BoardView, column: usize, id: i64, width: usize) -> Vec<String> {
        let items = view.items_in_column(column);
        let row = items.iter().position(|item| item.id == id).expect("item");
        card_lines(
            view,
            column,
            row,
            items[row],
            u16::try_from(width).expect("width"),
        )
        .iter()
        .map(Line::to_string)
        .collect()
    }

    #[test]
    fn an_expanded_card_shows_more_content_that_differs_by_column() {
        let time = format_timestamp("2026-12-31T10:26:00Z");
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            let zh = locale == Locale::Zh;
            let backlog: Vec<String> = [
                if zh {
                    "    描述：First paragraph with code. still the same paragraph."
                } else {
                    "    description: First paragraph with code. still the same paragraph."
                },
                if zh {
                    "    标签：tui, board"
                } else {
                    "    labels: tui, board"
                },
                if zh {
                    "    等待：S-2"
                } else {
                    "    waits for: S-2"
                },
            ]
            .map(str::to_string)
            .to_vec();
            let mut cases: Vec<(Status, bool, bool, Vec<String>)> = vec![
                (Status::Backlog, false, false, backlog.to_vec()),
                (Status::Ready, false, false, backlog.to_vec()),
                (
                    Status::InProgress,
                    false,
                    false,
                    vec![
                        if zh {
                            "    第 3 步，共 5 步".to_string()
                        } else {
                            "    step 3 of 5".to_string()
                        },
                        if zh {
                            "    验收标准：0/3".to_string()
                        } else {
                            "    acceptance: 0/3".to_string()
                        },
                    ],
                ),
                (
                    Status::Blocked,
                    false,
                    false,
                    vec![if zh {
                        "    阻塞：waiting for the API key".to_string()
                    } else {
                        "    blocked: waiting for the API key".to_string()
                    }],
                ),
                (
                    Status::Review,
                    false,
                    false,
                    vec![
                        if zh {
                            "    完工报告：Added retry for login.".to_string()
                        } else {
                            "    report: Added retry for login.".to_string()
                        },
                        if zh {
                            "    审核：Tests are missing.".to_string()
                        } else {
                            "    review: Tests are missing.".to_string()
                        },
                    ],
                ),
                (
                    Status::Done,
                    false,
                    false,
                    vec![
                        if zh {
                            "    完工报告：Added retry for login.".to_string()
                        } else {
                            "    report: Added retry for login.".to_string()
                        },
                        if zh {
                            format!("    完成时间：{time}")
                        } else {
                            format!("    completed: {time}")
                        },
                    ],
                ),
                (Status::Cancelled, true, false, backlog.to_vec()),
                (Status::Backlog, false, true, backlog.to_vec()),
            ];
            for (status, cancelled, archived, expected) in cases.drain(..) {
                let mut view =
                    expanded_item_view(if cancelled { Status::Cancelled } else { status });
                if cancelled {
                    view.show_cancelled = true;
                }
                if archived {
                    view.show_archived = true;
                    view.items[0].archived_at = Some("2026-12-31T11:00:00Z".to_string());
                }
                let column = if archived {
                    let columns = view.columns();
                    columns
                        .iter()
                        .position(|it| *it == BoardColumn::Archived)
                        .expect("Archived")
                } else {
                    card_of(&view, if cancelled { Status::Cancelled } else { status })
                };
                view.refresh_card_more();
                view.expand_column(column);
                let inner_width = expanded_inner_width(&view, column);
                let expanded: Vec<String> = expanded_card_lines(&view, column, 1)
                    .iter()
                    .map(Line::to_string)
                    .collect();
                view.collapse_columns();
                let base = base_card_lines(&view, column, 1, inner_width);
                assert!(expected.len() <= 3, "at most three lines: {expected:?}");
                assert_eq!(
                    expanded.len(),
                    base.len() + expected.len(),
                    "{locale:?} {status:?} {archived}: {expanded:#?}"
                );
                assert_eq!(&expanded[..base.len()], &base[..], "{locale:?} {status:?}");
                assert_eq!(
                    &expanded[base.len()..],
                    &expected[..],
                    "{locale:?} {status:?}"
                );
                for line in &expanded {
                    assert!(!line.contains('*') && !line.contains('`'), "{line}");
                }
            }
        }
        TEST_LOCALE.set(None);
    }

    fn expanded_inner_width(view: &BoardView, column: usize) -> usize {
        let layout = board_layout(view, Rect::new(0, 0, 120, 40));
        let shown = view.visible_columns();
        let position = shown
            .iter()
            .position(|(index, _)| *index == column)
            .expect("a visible column");
        usize::from(Block::bordered().inner(layout.columns[position]).width)
    }

    #[test]
    fn an_expanded_card_keeps_its_whole_title() {
        for (locale, kind, title) in [
            (
                Locale::En,
                "task",
                "Sync as soon as an agent changes its status and every other thing that happens "
                    .repeat(3),
            ),
            (
                Locale::Zh,
                "任务",
                "重试全部失败时用户能看到原因并且再次尝试直到成功".repeat(4),
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = sample_view();
            view.items[0].status = Status::Backlog;
            view.items[0].title = title.clone();
            view.items[0].description = None;
            view.items[0].labels.clear();
            view.refresh_card_more();
            let column = card_of(&view, Status::Backlog);
            view.expand_column(column);
            let lines = expanded_card_lines(&view, column, 1);
            let text: Vec<String> = lines.iter().map(Line::to_string).collect();
            assert!(text.len() > 3, "a long title takes more than two rows");
            let all = text.join("");
            assert!(!all.contains('…'), "{locale:?}: {all}");
            let compact: String = all.chars().filter(|ch| !ch.is_whitespace()).collect();
            let wanted: String = format!("{kind}{title}")
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect();
            assert!(compact.contains(&wanted), "{locale:?}: {all}");
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn long_words_and_chinese_end_in_an_ellipsis_and_fit_the_card() {
        for (locale, long) in [
            (Locale::En, "averyveryverylongwordwithoutanyspace".repeat(8)),
            (
                Locale::Zh,
                "很长的描述没有空格用来检查中文不会超出卡片".repeat(8),
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let zh = locale == Locale::Zh;
            // The description stays on one line.
            let mut view = expanded_item_view(Status::Backlog);
            view.items[0].description = Some(long.clone());
            view.refresh_card_more();
            let column = card_of(&view, Status::Backlog);
            view.expand_column(column);
            let inner = expanded_inner_width(&view, column);
            let lines = expanded_card_lines(&view, column, 1);
            for line in &lines {
                assert!(line.width() <= inner, "{locale:?}: {line}");
            }
            let text: Vec<String> = lines.iter().map(Line::to_string).collect();
            let row = text
                .iter()
                .find(|line| {
                    line.trim_start()
                        .starts_with(if zh { "描述：" } else { "description: " })
                })
                .expect("description row");
            assert!(row.ends_with('…'), "{locale:?}: {row}");
            let used = Span::raw(row.as_str()).width();
            assert!(
                used <= inner && used + 1 >= inner,
                "{locale:?}: {used} in {inner}: {row}"
            );

            // A blocked reason has at most three lines.
            let mut view = expanded_item_view(Status::Blocked);
            view.blocked_reasons.get_mut(&1).expect("reason").note = Some(long.clone());
            view.refresh_card_more();
            let column = card_of(&view, Status::Blocked);
            view.expand_column(column);
            let inner = expanded_inner_width(&view, column);
            let expanded = expanded_card_lines(&view, column, 1);
            view.collapse_columns();
            let base = base_card_lines(&view, column, 1, inner);
            let extra: Vec<Line<'static>> = expanded[base.len()..].to_vec();
            assert_eq!(extra.len(), 3, "{locale:?}: {extra:#?}");
            for line in &expanded {
                assert!(line.width() <= inner, "{locale:?}: {line}");
            }
            let last = Line::to_string(extra.last().expect("last"));
            assert!(last.ends_with('…'), "{locale:?}: {last}");
            for line in &extra {
                let text = Line::to_string(line);
                assert!(
                    text.starts_with("     ") || text.starts_with("    "),
                    "{text}"
                );
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_program_note_of_a_block_is_shown_in_the_language_of_the_tui() {
        for (locale, expected) in [
            (Locale::En, "    blocked: agent blocked"),
            (Locale::Zh, "    阻塞：Agent 等待确认"),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = expanded_item_view(Status::Blocked);
            view.blocked_reasons.insert(
                1,
                ItemEvent {
                    id: 5,
                    item_id: 1,
                    at: "2026-12-31T09:00:00Z".to_string(),
                    kind: "agent_sync".to_string(),
                    from_status: Some(Status::InProgress),
                    to_status: Some(Status::Blocked),
                    note: Some("agent blocked".to_string()),
                    edit: None,
                    extra_changes: None,
                    from_machine: None,
                    rework: None,
                },
            );
            view.refresh_card_more();
            let column = card_of(&view, Status::Blocked);
            view.expand_column(column);
            let inner = expanded_inner_width(&view, column);
            let expanded: Vec<String> = expanded_card_lines(&view, column, 1)
                .iter()
                .map(Line::to_string)
                .collect();
            view.collapse_columns();
            let base = base_card_lines(&view, column, 1, inner);
            assert_eq!(&expanded[base.len()..], &[expected.to_string()]);
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn only_the_expanded_column_shows_more_content() {
        let mut view = expanded_item_view(Status::Ready);
        let mut in_backlog = view.items[0].clone();
        in_backlog.id = 4;
        in_backlog.key = "S-4".to_string();
        in_backlog.status = Status::Backlog;
        let mut in_progress = view.items[0].clone();
        in_progress.id = 5;
        in_progress.key = "S-5".to_string();
        in_progress.status = Status::InProgress;
        view.items.push(in_backlog);
        view.items.push(in_progress);
        view.refresh_card_more();

        let columns = view.columns();
        let collapsed: Vec<Vec<String>> = (0..columns.len())
            .map(|column| column_rows(&view, 120, column))
            .collect();
        view.refresh_card_more();
        let again: Vec<Vec<String>> = (0..columns.len())
            .map(|column| column_rows(&view, 120, column))
            .collect();
        assert_eq!(collapsed, again, "no column is expanded");

        view.expand_column(1);
        assert_eq!(column_rows(&view, 120, 0), collapsed[0], "Backlog");
        assert_eq!(column_rows(&view, 120, 2), collapsed[2], "In Progress");
        assert_ne!(column_rows(&view, 120, 1), collapsed[1], "Ready");
    }

    #[test]
    fn rows_without_content_take_no_space() {
        for status in Status::ALL {
            let mut view = sample_view();
            view.show_cancelled = true;
            view.items[0].status = status;
            view.items[0].description = None;
            view.items[0].labels.clear();
            view.items[0].acceptance = None;
            view.items[0].completed_at = None;
            view.items[0].agent_name = None;
            view.refresh_card_more();
            let column = card_of(&view, status);
            view.expand_column(column);
            let inner = expanded_inner_width(&view, column);
            let expanded: Vec<String> = expanded_card_lines(&view, column, 1)
                .iter()
                .map(Line::to_string)
                .collect();
            view.collapse_columns();
            let base = base_card_lines(&view, column, 1, inner);
            assert_eq!(expanded, base, "{status}");
        }
        // A description that holds nothing but marks is no content either.
        let mut view = sample_view();
        view.items[0].description = Some("---\n\n***\n".to_string());
        view.items[0].labels.clear();
        view.refresh_card_more();
        assert!(view.card_more[&1].description.is_none());
        // All steps done: no step is being done.
        let mut view = expanded_item_view(Status::InProgress);
        view.steps.insert(1, Steps { done: 5, total: 5 });
        view.refresh_card_more();
        assert!(view.card_more[&1].step.is_none());
        // A missing report is said already, and has no report to show.
        let mut view = expanded_item_view(Status::Review);
        view.completions.insert(1, Completion::Missing);
        view.refresh_card_more();
        assert!(view.card_more[&1].report.is_none());
    }

    /// Twelve cards of four lines each, in the Backlog column, which is expanded.
    fn tall_expanded_column() -> BoardView {
        let mut view = sample_view();
        let template = view.items.remove(0);
        view.items = (1..=12)
            .map(|n| {
                let mut item = template.clone();
                item.id = n;
                item.key = format!("S-{n}");
                item.title = format!("item {n}");
                item.status = Status::Backlog;
                item.description = Some(format!("details for item {n}"));
                item.labels = vec!["ui".to_string()];
                item.agent_name = None;
                item
            })
            .collect();
        view.refresh_card_more();
        view.selected_col = 0;
        view.selected_row = 0;
        view.expand_column(0);
        view
    }

    #[test]
    fn taller_cards_of_an_expanded_column_scroll_and_catch_the_mouse() {
        let mut view = tall_expanded_column();
        let inner = Block::bordered().inner(board_layout(&view, SCREEN).columns[0]);
        let (cards, label) = cards_on_screen(&view, 0);
        assert!(cards.len() < 12);
        assert_eq!(label, format!(" ↓ {} ", 12 - cards.len()));

        // Every row of every card on the screen belongs to that card.
        let check_clicks = |view: &BoardView, cards: &[(String, usize)]| {
            let end = usize::from(inner.bottom()) - 1;
            for (index, (key, y)) in cards.iter().enumerate() {
                let next = cards.get(index + 1).map_or(end, |(_, y)| *y);
                for y in *y..next {
                    let hit = card_at(view, inner.x + 1, y as u16);
                    let (column, row) = hit.unwrap_or_else(|| panic!("{key} at row {y}"));
                    assert_eq!(column, 0, "{key}");
                    assert_eq!(view.items_in_column(0)[row].key, *key, "{key} at row {y}");
                }
            }
        };
        check_clicks(&view, &cards);

        // The last card comes into sight as a whole, and the border counts what is above.
        view.selected_row = 11;
        let (cards, label) = cards_on_screen(&view, 0);
        assert_eq!(keys(&cards).last(), Some(&"S-12"));
        assert_eq!(label, format!(" ↑ {} ", 12 - cards.len()));
        let (_, y) = cards.iter().find(|(key, _)| key == "S-12").expect("S-12");
        let height = expanded_card_lines(&view, 0, 12).len();
        assert!(*y + height <= usize::from(inner.bottom()), "{y} {height}");
        check_clicks(&view, &cards);

        // A click selects the card under the pointer after the scroll as well.
        let (key, y) = &cards[1];
        let (column, row) = card_at(&view, inner.x + 1, *y as u16).expect("a card");
        assert_eq!(column, 0);
        view.select(column, row);
        assert_eq!(&view.items_in_column(0)[row].key, key);
    }
    /// A board whose only item is returned for Rework with `kind`.
    fn returned(
        status: Status,
        by: ReworkBy,
        kind: Option<ReworkKind>,
        agent_kind: Option<&str>,
        count: usize,
    ) -> BoardView {
        let mut view = sample_view();
        view.items[0].status = status;
        view.reworks.insert(
            1,
            CurrentRework {
                latest: Rework {
                    at: "2026-12-26T10:00:00Z".to_string(),
                    by,
                    kind,
                    agent_kind: agent_kind.map(str::to_string),
                    reason: "缺少测试\n第二行".to_string(),
                },
                count,
            },
        );
        view
    }

    #[test]
    fn a_returned_card_names_the_kind_and_the_count() {
        let auto = ReworkBy::AutomaticReview;
        let human = ReworkBy::Human;
        let cases = [
            (
                Locale::En,
                ReworkKind::Review,
                auto,
                Some("claude"),
                1,
                "    ↩ returned · review",
            ),
            (
                Locale::En,
                ReworkKind::Checks,
                auto,
                None,
                1,
                "    ↩ returned · checks",
            ),
            (
                Locale::En,
                ReworkKind::Merge,
                auto,
                None,
                1,
                "    ↩ returned · merge",
            ),
            (
                Locale::En,
                ReworkKind::Human,
                human,
                None,
                1,
                "    ↩ returned · by you",
            ),
            (
                Locale::En,
                ReworkKind::Merge,
                auto,
                None,
                2,
                "    ↩ returned 2× · merge",
            ),
            (
                Locale::Zh,
                ReworkKind::Review,
                auto,
                Some("claude"),
                1,
                "    ↩ 已退回 · 审核未通过",
            ),
            (
                Locale::Zh,
                ReworkKind::Checks,
                auto,
                None,
                1,
                "    ↩ 已退回 · 校验未通过",
            ),
            (
                Locale::Zh,
                ReworkKind::Merge,
                auto,
                None,
                1,
                "    ↩ 已退回 · 合并失败",
            ),
            (
                Locale::Zh,
                ReworkKind::Human,
                human,
                None,
                1,
                "    ↩ 已退回 · 你退回的",
            ),
            (
                Locale::Zh,
                ReworkKind::Merge,
                auto,
                None,
                2,
                "    ↩ 第 2 次退回 · 合并失败",
            ),
        ];
        for (locale, kind, by, agent_kind, count, expected) in cases {
            TEST_LOCALE.set(Some(locale));
            let view = returned(Status::InProgress, by, Some(kind), agent_kind, count);
            assert_eq!(states(&view), [expected], "{locale:?} {kind:?} {count}");
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn an_old_return_without_a_kind_says_only_that_it_was_returned() {
        let auto = ReworkBy::AutomaticReview;
        let human = ReworkBy::Human;
        for (locale, by, count, expected) in [
            (Locale::En, human, 1, "    ↩ returned"),
            (Locale::En, auto, 2, "    ↩ returned 2×"),
            (Locale::Zh, human, 1, "    ↩ 已退回"),
            (Locale::Zh, auto, 2, "    ↩ 第 2 次退回"),
        ] {
            TEST_LOCALE.set(Some(locale));
            let view = returned(Status::InProgress, by, None, None, count);
            assert_eq!(states(&view), [expected], "{locale:?} {by:?} {count}");
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn the_return_is_below_the_machine_and_above_the_agent() {
        let mut view = assigned_cards(["mini", "m4-pro"]);
        view.reworks.insert(
            1,
            CurrentRework {
                latest: Rework {
                    at: "2026-12-26T10:00:00Z".to_string(),
                    by: ReworkBy::AutomaticReview,
                    kind: Some(ReworkKind::Review),
                    agent_kind: Some("claude".to_string()),
                    reason: "no tests".to_string(),
                },
                count: 1,
            },
        );
        let states = states(&view);
        assert_eq!(
            &states[..3],
            ["    ▣ mini", "    ↩ returned · review", "    ● working"]
        );
    }

    #[test]
    fn a_return_is_on_the_card_only_while_the_item_is_worked_on_again() {
        let auto = ReworkBy::AutomaticReview;
        for status in Status::ALL {
            let mut view = returned(status, auto, Some(ReworkKind::Review), Some("claude"), 1);
            view.show_cancelled = true;
            view.show_archived = true;
            let is_returned = matches!(status, Status::InProgress | Status::Blocked);
            let shown = states(&view).iter().any(|line| line.contains('↩'));
            assert_eq!(shown, is_returned, "{status}");
        }
        // In Review it is still on its way there when its Reviewer waits, in Blocked.
        let mut view = returned(Status::Review, auto, Some(ReworkKind::Review), None, 1);
        view.items[0].waiting = Some(waits(AgentRole::Reviewer));
        assert_eq!(view.items[0].column(), Status::Blocked);
        assert!(states(&view).iter().all(|line| !line.contains('↩')));
        // An archived item keeps its status but belongs to Archived.
        let mut view = returned(Status::InProgress, auto, Some(ReworkKind::Review), None, 1);
        view.show_archived = true;
        view.items[0].archived_at = Some("2026-12-26T09:00:00Z".to_string());
        assert!(states(&view).iter().all(|line| !line.contains('↩')));
    }

    #[test]
    fn the_return_is_red_and_does_not_start_the_light() {
        let mut view = returned(
            Status::InProgress,
            ReworkBy::AutomaticReview,
            Some(ReworkKind::Review),
            Some("claude"),
            1,
        );
        view.animations = true;
        view.steps.insert(1, Steps { done: 2, total: 5 });
        let column = BoardColumn::Status(Status::InProgress);
        let card = card_in(&view, column, false, false, &view.items[0], 60);
        assert!(card.lit.is_none(), "the return alone lights nothing");
        let line = card
            .lines
            .iter()
            .find(|line| line.to_string().contains('↩'))
            .expect("the return line");
        let mark = line
            .spans
            .iter()
            .find(|span| span.content.contains('↩'))
            .expect("the mark");
        assert_eq!(mark.style.fg, Some(red()));
        assert_ne!(mark.style.fg, Some(yellow()));

        // Its agent at work still does.
        view.agent_status.insert(1, "working".to_string());
        let card = card_in(&view, column, false, false, &view.items[0], 60);
        assert!(card.lit.is_some());
    }

    #[test]
    fn a_narrow_card_drops_the_reason_then_shortens_without_cutting_the_count() {
        let auto = ReworkBy::AutomaticReview;
        for (locale, width, expected) in [
            (Locale::En, 25, "    ↩ returned 2× · merge"),
            (Locale::En, 24, "    ↩ returned 2×"),
            (Locale::En, 12, "  ↩ 2×"),
            (Locale::Zh, 28, "    ↩ 第 2 次退回 · 合并失败"),
            (Locale::Zh, 20, "    ↩ 第 2 次退回"),
            (Locale::Zh, 10, "  ↩ 2 次"),
        ] {
            TEST_LOCALE.set(Some(locale));
            let view = returned(Status::InProgress, auto, Some(ReworkKind::Merge), None, 2);
            let lines = card_lines_in(
                &view,
                BoardColumn::Status(Status::InProgress),
                false,
                false,
                &view.items[0],
                width,
            );
            let line = lines
                .iter()
                .map(Line::to_string)
                .find(|line| line.contains('↩'))
                .expect("the return line");
            assert_eq!(line, expected, "{locale:?}, {width}");
            assert!(line.contains('2'), "{locale:?}, {width}: {line}");
        }
        // Whatever the width, the count is never cut in part.
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            let view = returned(Status::InProgress, auto, Some(ReworkKind::Merge), None, 2);
            for width in 8..=40 {
                let lines = card_lines_in(
                    &view,
                    BoardColumn::Status(Status::InProgress),
                    false,
                    false,
                    &view.items[0],
                    width,
                );
                let shown: String = lines.iter().map(Line::to_string).collect();
                assert!(shown.contains('2'), "{locale:?}, {width}: {shown:?}");
                assert!(shown.contains('↩'), "{locale:?}, {width}: {shown:?}");
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn an_expanded_card_adds_the_first_line_of_the_return_reason() {
        for (locale, label) in [(Locale::En, "rework: "), (Locale::Zh, "退回：")] {
            TEST_LOCALE.set(Some(locale));
            let mut view = expanded_item_view(Status::InProgress);
            view.reworks.insert(
                1,
                CurrentRework {
                    latest: Rework {
                        at: "2026-12-26T10:00:00Z".to_string(),
                        by: ReworkBy::AutomaticReview,
                        kind: Some(ReworkKind::Review),
                        agent_kind: Some("claude".to_string()),
                        reason: "缺少测试\n第二行".to_string(),
                    },
                    count: 1,
                },
            );
            view.refresh_card_more();
            let column = card_of(&view, Status::InProgress);
            let inner = expanded_inner_width(&view, column);
            view.expand_column(column);
            let expanded: Vec<String> = expanded_card_lines(&view, column, 1)
                .iter()
                .map(Line::to_string)
                .collect();
            view.collapse_columns();
            let base = base_card_lines(&view, column, 1, inner);
            let extra = &expanded[base.len()..];
            assert_eq!(extra[0], format!("    {label}缺少测试"), "{extra:?}");
            assert_eq!(extra.len(), 3, "the return, the step and the acceptance");
            assert!(
                extra.iter().all(|line| !line.contains("第二行")),
                "{extra:?}"
            );
        }
        TEST_LOCALE.set(None);

        // Blocked keeps its blocked reason, and the return comes first.
        let mut view = expanded_item_view(Status::Blocked);
        view.reworks.insert(
            1,
            CurrentRework {
                latest: Rework {
                    at: "2026-12-26T10:00:00Z".to_string(),
                    by: ReworkBy::AutomaticReview,
                    kind: Some(ReworkKind::Checks),
                    agent_kind: None,
                    reason: "tests failed".to_string(),
                },
                count: 1,
            },
        );
        view.refresh_card_more();
        let column = card_of(&view, Status::Blocked);
        let inner = expanded_inner_width(&view, column);
        view.expand_column(column);
        let expanded: Vec<String> = expanded_card_lines(&view, column, 1)
            .iter()
            .map(Line::to_string)
            .collect();
        view.collapse_columns();
        let base = base_card_lines(&view, column, 1, inner);
        assert_eq!(
            &expanded[base.len()..],
            [
                "    rework: tests failed",
                "    blocked: waiting for the API key"
            ]
        );
    }

    #[test]
    fn a_details_panel_without_room_for_a_line_leaves_its_rows_to_the_columns() {
        TEST_LOCALE.set(Some(Locale::En));
        for (width, height) in [(40, 8), (40, 12), (80, 9), (120, 12)] {
            let mut view = sample_view();
            view.selected_col = 1;
            view.show_details = true;
            assert!(view.selected_item().is_some(), "{width}x{height}");
            let cells = screen_cells(width, height, |frame| draw(frame, &view));
            let shown = cells
                .iter()
                .map(|row| row.concat())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                !shown.contains("┌ Details "),
                "{width}x{height}: the panel took rows without showing anything:\n{shown}"
            );
            assert!(
                cells[1].concat().contains("Enter opens details"),
                "{width}x{height}: nothing says how to see the details:\n{shown}"
            );
            let above_footer = cells[usize::from(height) - 2].concat();
            assert!(
                above_footer.contains('└') && above_footer.contains('┘'),
                "{width}x{height}: the columns do not reach the footer:\n{shown}"
            );
            let chinese = in_chinese(|| {
                let cells = screen_cells(width, height, |frame| draw(frame, &view));
                cells[1].concat()
            });
            assert!(
                chinese.contains("按 Enter 打开完整详情"),
                "{width}x{height}: the hint is not translated:\n{chinese}"
            );
        }

        // A window with room for the panel shows it as before.
        let mut view = sample_view();
        view.selected_col = 1;
        view.show_details = true;
        let cells = screen_cells(120, 30, |frame| draw(frame, &view));
        let shown = cells
            .iter()
            .map(|row| row.concat())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(shown.contains("┌ Details "), "{shown}");
        assert!(!shown.contains("Enter opens details"), "{shown}");
        TEST_LOCALE.set(None);
    }
}
