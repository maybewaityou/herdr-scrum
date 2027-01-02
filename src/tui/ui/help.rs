//! The key hint footer, and the help overlay with the key bindings and the marks of the cards.

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use super::i18n::{fill, tr};
use super::marks::all_marks;
use super::modal_hints::modal_hints;
use super::theme::{accent, hint_key, hint_text};
use super::wrap::{blanks, hanging, hanging_lines, wrapped};
use super::{centered_rect_fixed, clear_popup, keep_in_range, padded};
use crate::domain::{FollowUp, Item, Sprint, Status};
use crate::service::ScopeChange;
use crate::tui::app::{BoardView, KeyAction, Keymap, Modal, Target};

/// What the footer says about a key.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Hint {
    /// The key, or several that do the same.
    pub keys: String,
    pub description: &'static str,
    /// The key that a click on it is. `None` if it stands for keys that do different things, such
    /// as `hjkl`, or quits: without a keyboard, nobody gets back to the board.
    pub target: Option<Target>,
}

impl Hint {
    /// How wide it is on the screen.
    fn width(&self) -> u16 {
        let text = format!("{} {}", self.keys, tr(self.description));
        u16::try_from(Span::raw(text).width()).unwrap_or(u16::MAX)
    }
}

/// A key without Ctrl, for [`Hint::target`].
pub(super) const fn press(code: KeyCode) -> Option<Target> {
    Some(Target::Key(code, KeyModifiers::NONE))
}

/// What stands between two hints.
const SEPARATOR: &str = "  • ";

pub(super) fn key_label(view: &BoardView, action: KeyAction) -> String {
    view.keymap.label(action)
}

/// `None` while the action has no key.
fn hint(view: &BoardView, action: KeyAction, description: &'static str) -> Option<Hint> {
    Some(Hint {
        keys: view.keymap.key(action)?,
        description,
        target: press(KeyCode::Char(view.keymap.get(action))),
    })
}

/// What helps most with the selected item comes first: a narrow footer loses its
/// hints from the end.
fn hints(view: &BoardView) -> Vec<Hint> {
    let mut hints = Vec::new();
    let bound = |(action, description)| hint(view, action, description);
    let marked: Vec<&Item> = view
        .items
        .iter()
        .filter(|item| view.marked.contains(&item.key))
        .collect();
    let batch = !marked.is_empty() && !view.read_only();
    if batch {
        let mut actions = batch_actions(&marked, view.sprint.as_ref());
        // Another Machine is only asked to change one item at a time.
        let is_possible = view.joined.is_none() || marked.len() == 1;
        actions.retain(|(action, _)| is_possible && view.offers(*action));
        hints.extend(actions.into_iter().filter_map(bound));
    }
    if let Some(item) = view.selected_item() {
        let mut own = item_actions(item, view.read_only());
        if view.joined.is_some() {
            // The code and the agents are on the Main Machine.
            own.retain(|(action, _)| action.can_be_asked_for());
        }
        if batch {
            // These two are about the marked items now.
            own.retain(|(action, _)| !matches!(action, KeyAction::Start | KeyAction::Move));
        }
        hints.extend(own.into_iter().filter_map(bound));
    }
    if view.turns().next().is_some() {
        hints.extend(hint(view, KeyAction::YourTurn, "Your turn"));
    }
    if view.selected_item().is_some() {
        hints.push(Hint {
            keys: "⏎".to_string(),
            description: "Full details",
            target: press(KeyCode::Enter),
        });
        hints.extend(hint(view, KeyAction::ToggleDetails, "Details"));
    }
    if !view.read_only() && view.offers(KeyAction::NewItem) {
        hints.extend(hint(view, KeyAction::NewItem, "New"));
    }
    if view.follow_ups.iter().any(FollowUp::is_open) {
        hints.extend(hint(view, KeyAction::FollowUps, "Follow-ups"));
    }
    hints.extend(hint(view, KeyAction::Filter, "Filter"));
    hints.push(Hint {
        keys: "hjkl".to_string(),
        description: "Navigate",
        target: None,
    });
    if view.boards.len() > 1 {
        hints.extend(hint(view, KeyAction::Boards, "Boards"));
    }
    hints.extend(hint(view, KeyAction::Reload, "Reload"));
    if view.columns().len() > 1 {
        hints.extend(hint(view, KeyAction::ToggleExpand, "Expand"));
    }
    hints
}

/// What the quit key does at the outermost layer.
const QUIT: &str = "Quit";

/// What the quit key does now: step back one layer, or quit at the outermost.
fn leave_description(view: &BoardView) -> &'static str {
    if !view.marked.is_empty() {
        "Clear marks"
    } else if !view.filter.is_empty() {
        "Clear filter"
    } else if view.expanded_column().is_some() {
        "Restore columns"
    } else if view.viewing_closed_sprint() {
        "Back to current work"
    } else {
        QUIT
    }
}

/// The hint for the quit key, which is always there: it names what the key does this time.
fn leave_hint(view: &BoardView) -> Hint {
    let description = leave_description(view);
    let hint = hint(view, KeyAction::Quit, description).unwrap_or_else(|| Hint {
        keys: "Esc".to_string(),
        description,
        target: press(KeyCode::Esc),
    });
    Hint {
        target: hint.target.filter(|_| description != QUIT),
        ..hint
    }
}

fn batch_actions(marked: &[&Item], active: Option<&Sprint>) -> Vec<(KeyAction, &'static str)> {
    if marked.iter().any(|item| item.archived_at.is_some()) {
        return vec![(KeyAction::Archive, "Restore")];
    }
    let mut actions = Vec::new();
    if marked.iter().all(|item| item.status == Status::Ready) {
        actions.push((KeyAction::Start, "Start"));
    }
    actions.push((KeyAction::Move, "Move"));
    let change = active.map(|sprint| ScopeChange::of(marked.iter().copied(), sprint));
    if let Some(change) = change.filter(|change| !change.items.is_empty()) {
        let to = if change.to_sprint {
            "To sprint"
        } else {
            "To backlog"
        };
        actions.push((KeyAction::Plan, to));
    }
    actions.push((KeyAction::Archive, "Archive"));
    actions
}

/// The keys that do something for an item in its present state.
fn item_actions(item: &Item, read_only: bool) -> Vec<(KeyAction, &'static str)> {
    use KeyAction::*;

    let mut actions = match item.status {
        Status::Backlog => vec![(Move, "Move"), (Edit, "Edit"), (Depend, "Dependencies")],
        Status::Ready => vec![
            (Start, "Start"),
            (Move, "Move"),
            (Edit, "Edit"),
            (Depend, "Dependencies"),
        ],
        Status::InProgress => vec![
            (Diff, "Changes"),
            (Focus, "Focus"),
            (Prompt, "Prompt"),
            (Move, "Move"),
            (Block, "Block"),
        ],
        Status::Blocked => vec![
            (Focus, "Focus"),
            (Unblock, "Unblock"),
            (Prompt, "Prompt"),
            (Diff, "Changes"),
            (Move, "Move"),
        ],
        Status::Review => vec![
            (Diff, "Changes"),
            (Rework, "Rework"),
            (Review, "Agent review"),
            (Done, "Accept"),
            (Focus, "Focus"),
            (Prompt, "Prompt"),
            (Move, "Move"),
        ],
        Status::Done => vec![(Diff, "Changes"), (Move, "Move")],
        Status::Cancelled => vec![(Move, "Move")],
    };
    if item.agent_wait().is_some() {
        // Its agent goes on once it has an answer.
        actions.sort_by_key(|(action, _)| *action != Focus);
    }
    if read_only || item.archived_at.is_some() {
        // Looking at the changes is all that is left.
        actions.retain(|(action, _)| *action == Diff);
    }
    if item.agent_name.is_none() {
        actions.retain(|(action, _)| *action != Prompt);
    }
    actions
}

fn hint_line(hints: &[Hint]) -> Line<'static> {
    let mut spans = Vec::with_capacity(hints.len() * 3);
    for hint in hints {
        if !spans.is_empty() {
            spans.push(Span::styled(SEPARATOR, Style::default().fg(hint_text())));
        }
        spans.push(Span::styled(
            hint.keys.clone(),
            Style::default().fg(hint_key()),
        ));
        spans.push(Span::styled(
            format!(" {}", tr(hint.description)),
            Style::default().fg(hint_text()),
        ));
    }
    Line::from(spans)
}

/// What the last line can show.
struct Footer {
    /// The most useful ones come first: a narrow window loses them from the end.
    hints: Vec<Hint>,
    /// These two are there as well if there is any room for them.
    machines: Option<Hint>,
    help: Option<Hint>,
    /// The one that leads out of what is open.
    close: Hint,
}

impl Footer {
    fn of_board(view: &BoardView) -> Self {
        if view.filter_mode {
            // All other keys are typed into the filter.
            let clear = Hint {
                keys: "Ctrl-U".to_string(),
                description: "Clear filter",
                target: Some(Target::Key(KeyCode::Char('u'), KeyModifiers::CONTROL)),
            };
            let end = Hint {
                keys: "⏎/Esc".to_string(),
                description: "End input",
                target: press(KeyCode::Enter),
            };
            let clear = (!view.filter.is_empty()).then_some(clear);
            return Self::of_overlay((clear.into_iter().collect(), end));
        }
        Self {
            hints: hints(view),
            machines: machines_hint(view),
            help: hint(view, KeyAction::Help, "Help"),
            close: leave_hint(view),
        }
    }

    fn of_overlay((hints, close): (Vec<Hint>, Hint)) -> Self {
        Self {
            hints,
            machines: None,
            help: None,
            close,
        }
    }

    /// As many of the hints as fit into `width`, which depends on the language. If one of those
    /// that `is_missed` is not among them, there is a way to all of them.
    fn fitted(&self, width: u16, is_missed: impl Fn(&Hint) -> bool) -> Vec<Hint> {
        // How many of the hints there is room for in front of the `last` ones, and all of these.
        let line = |last: &[&Option<Hint>]| {
            let last: Vec<Hint> = last.iter().copied().flatten().cloned().collect();
            (0..=self.hints.len()).rev().find_map(|count| {
                let all = [&self.hints[..count], &last].concat();
                let fits = hint_line(&all).width() <= usize::from(width);
                fits.then_some((count, all))
            })
        };
        let (machines, help) = (&self.machines, &self.help);
        let close = Some(self.close.clone());
        let plain = line(&[machines, help, &close]).unwrap_or_else(|| {
            let last = [machines, help, &close];
            (0, last.into_iter().flatten().cloned().collect())
        });
        if !self.hints[plain.0..].iter().any(is_missed) {
            return plain.1;
        }

        let more = Some(Hint {
            keys: "⋯".to_string(),
            description: "More",
            target: Some(Target::More),
        });
        // `Quit` is only there to read, so it gives way.
        let close = close.filter(|hint| hint.target.is_some());
        // What is left out of these is in the list, too.
        let choices = [(machines, help), (machines, &None), (&None, help)];
        let mut choices = choices.into_iter().chain([(&None, &None)]);
        let shown = choices.find_map(|(machines, help)| line(&[machines, &more, help, &close]));
        shown.unwrap_or(plain).1
    }
}

/// The hints of the board that fit into `width`.
fn footer_hints(view: &BoardView, width: u16) -> Vec<Hint> {
    Footer::of_board(view).fitted(width, |hint| hint.target.is_some())
}

/// The lines of the list behind `⋯`: all that a click on a hint can do in a wide window. The one
/// that leads out is not among them, because it always has its place in the last line.
pub(super) fn hints_behind_more(view: &BoardView) -> Vec<Hint> {
    let footer = match view.below_more() {
        Some(modal) => Footer::of_overlay(modal_hints(view, modal, false)),
        None => Footer::of_board(view),
    };
    let all = footer.hints.into_iter().chain(footer.machines);
    let all = all.chain(footer.help);
    all.filter(|hint| hint.target.is_some()).collect()
}

/// The keys of these lines.
pub fn keys_behind_more(view: &BoardView) -> Vec<(KeyCode, KeyModifiers)> {
    let hints = hints_behind_more(view).into_iter();
    let keys = hints.filter_map(|hint| match hint.target? {
        Target::Key(code, modifiers) => Some((code, modifiers)),
        _ => None,
    });
    keys.collect()
}

/// The hint for the list of the Machines, where there are any.
fn machines_hint(view: &BoardView) -> Option<Hint> {
    let has_machines = view.hub.is_some() || !view.machines.is_empty();
    let has_items = !view.marked.is_empty()
        || view
            .selected_item()
            .is_some_and(|item| item.archived_at.is_none());
    let is_possible = !view.read_only() && view.offers(KeyAction::Assign);
    let is_useful = has_machines && has_items && is_possible && !view.filter_mode;
    is_useful.then(|| hint(view, KeyAction::Assign, "Machines"))?
}

/// Show the `hints` in `area`, and note where a click hits each of them.
fn draw_hints(frame: &mut Frame, view: &BoardView, hints: &[Hint], area: Rect) {
    /// A finger is not precise, so the blanks around a hint belong to it: these after it, and the
    /// one before it. What is left of the [`SEPARATOR`] belongs to none.
    const BLANKS_AFTER: u16 = 2;

    frame.render_widget(Paragraph::new(hint_line(hints)), area);
    let separator = u16::try_from(Span::raw(SEPARATOR).width()).unwrap_or_default();
    let mut left = area.x;
    let mut targets = view.targets.borrow_mut();
    for hint in hints {
        let width = hint.width();
        let before = u16::from(left > area.x);
        let place = Rect {
            x: left - before,
            width: before.saturating_add(width).saturating_add(BLANKS_AFTER),
            ..area
        };
        if let Some(target) = hint.target {
            targets.add(place.intersection(area), target);
        }
        left = left.saturating_add(width).saturating_add(separator);
    }
}

pub(super) fn draw_footer(frame: &mut Frame, view: &BoardView, area: Rect) {
    // Only the most-used keys fit in the footer; the complete, grouped list
    // lives behind `?`. Hints stay packed to the left: stretching them across
    // a wide terminal would leave huge, uneven-looking gaps.
    draw_hints(frame, view, &footer_hints(view, area.width), area);
}

/// The keys of the overlay on top, in place of those of the board: they do nothing
/// now, or something else. See [`modal_hints`] for `scrolls`.
pub(super) fn draw_modal_footer(
    frame: &mut Frame,
    view: &BoardView,
    modal: Modal,
    scrolls: bool,
    area: Rect,
) {
    let footer = Footer::of_overlay(modal_hints(view, modal, scrolls));
    let hints = footer.fitted(area.width, |hint| match hint.target {
        // A double click on an entry and a click on a field do the same as these.
        None | Some(Target::Key(KeyCode::Enter | KeyCode::Tab | KeyCode::BackTab, _)) => false,
        // So does the button for it, if the overlay has one.
        Some(target) => !view.targets.borrow().has(target),
    });
    // In a very low window the columns reach down to here.
    clear_popup(frame, area);
    draw_hints(frame, view, &hints, area);
}

/// Keys and what they do. The keys are a template: each `{}` stands for the key of one of
/// the actions. Alternatives for the same come after two blanks.
type HelpEntry = (&'static str, &'static [KeyAction], &'static str);

/// The name of an overlay, and its keys.
type OverlayHelp = (&'static str, &'static [HelpEntry]);

/// The board itself, one line for each entry. All that `[keys]` can change belongs here.
const BOARD_HELP: &[(&str, &[HelpEntry])] = {
    use KeyAction::*;
    &[
        (
            "Navigate",
            &[
                ("h / l  ← / →", &[], "previous / next column"),
                ("j / k  ↓ / ↑", &[], "next / previous item"),
                ("{}", &[YourTurn], "next item that is your turn"),
                ("{}", &[Boards], "all boards: what waits there, and switch"),
                ("Enter", &[], "open / close full details"),
                ("{}", &[ToggleDetails], "show / hide details"),
                ("J / K  PgDn / PgUp", &[], "scroll details (when shown)"),
                ("Home / End", &[], "details top / bottom (when shown)"),
                (
                    "{} / {} / {}",
                    &[ToggleCancelled, ToggleArchived, ToggleExpand],
                    "show/hide Cancelled / Archived, expand a column for more",
                ),
                (
                    "{} / {}",
                    &[Filter, ClearFilter],
                    "filter items / clear the filter",
                ),
            ],
        ),
        (
            "Items",
            &[
                (
                    "{} / {} / {}",
                    &[NewItem, Edit, Rename],
                    "new item / edit it in $EDITOR / only its title",
                ),
                ("{}", &[Mark], "mark / unmark for batch actions"),
                ("{}", &[Move], "move item (or marked items)"),
                (
                    "{}",
                    &[Plan],
                    "into sprint / back to backlog (or marked items)",
                ),
                ("{}", &[Archive], "archive / restore marked items"),
                (
                    "{} / {}",
                    &[RankUp, RankDown],
                    "up / down within the priority group",
                ),
                ("{}", &[Depend], "choose what the item depends on"),
                (
                    "{}",
                    &[Assign],
                    "assign item(s) to a machine; Ctrl-E: alias, colour",
                ),
                (
                    "{}",
                    &[Start],
                    "start Ready item (or marked items) or queue it",
                ),
                (
                    "{} / {}",
                    &[Prompt, Focus],
                    "prompt the agent / jump to it, its tab or its worktree",
                ),
                (
                    "{} / {}",
                    &[Diff, Review],
                    "show the changes in a pane / request an agent review",
                ),
                (
                    "{}",
                    &[Rework],
                    "return Review item for rework, with the reason",
                ),
                (
                    "{} / {}",
                    &[Done, Push],
                    "mark Done (you confirm; may merge) / push what is merged",
                ),
                (
                    "{} / {} / {}",
                    &[Start, Review, Done],
                    "once it is under way or queued: see or cancel it",
                ),
                (
                    "{} / {}",
                    &[Block, Unblock],
                    "block (reason) / unblock (note)",
                ),
                (
                    "{} / {}",
                    &[Link, Unlink],
                    "link workspace/tab/pane/agent / unlink",
                ),
            ],
        ),
        (
            "Sprints & reports",
            &[
                (
                    "{} / {} / {}",
                    &[SprintStart, SprintEdit, SprintClose],
                    "start or plan / edit / close a sprint",
                ),
                (
                    "{}",
                    &[SprintHistory],
                    "view current work, all items or one sprint",
                ),
                (
                    "{} / {}",
                    &[Planner, Standup],
                    "requirements → sprint planner / daily standup",
                ),
                (
                    "{} / {} / {} / {}",
                    &[Burndown, Cfd, Flow, Swimlane],
                    "burndown / cumulative flow / flow / swimlanes",
                ),
                (
                    "{} / {}",
                    &[SprintReview, Retro],
                    "sprint review + feedback / retrospective + your notes",
                ),
                ("{}", &[FollowUps], "follow-ups: what agents left for later"),
            ],
        ),
        (
            "General",
            &[
                ("{}", &[Help], "show / hide this help"),
                (
                    "{} / {}",
                    &[Reload, EditConfig],
                    "reload board / edit the settings of this computer",
                ),
                ("Ctrl-Z", &[], "undo the last single-item move"),
                (
                    "Esc / {}",
                    &[Quit],
                    "clear marks, filter, columns, closed sprint; then quit",
                ),
                ("Ctrl-C", &[], "quit at once"),
            ],
        ),
    ]
};

/// What the mouse does, at the end of the section "General". It has one line because the
/// whole help has to fit into a window of 160 by 45.
const MOUSE_HELP: OverlayHelp = (
    "Mouse",
    &[
        ("Wheel", &[], "scroll"),
        ("Click", &[], "choose"),
        ("Double-click", &[], "expand / open"),
    ],
);

/// What takes the keys while it is open, with its own keys behind the name. These are
/// fixed, except for actions of the board that work there as well.
const OVERLAY_HELP: &[(&str, &[OverlayHelp])] = {
    use KeyAction::*;
    &[
        (
            "Overlays",
            &[
                (
                    "All of them",
                    &[
                        ("↑ / ↓  k / j", &[], "scroll or choose"),
                        ("PgUp / PgDn", &[], "scroll"),
                        ("Esc / {}", &[Quit], "close; where you write it is a letter"),
                    ],
                ),
                (
                    "Help",
                    &[
                        ("Home / End", &[], "top / bottom"),
                        ("{}", &[Help], "close"),
                    ],
                ),
                (
                    "Full details",
                    &[
                        ("{} / {}", &[Edit, Reload], "edit / refresh"),
                        ("Home / End", &[], "top / bottom"),
                    ],
                ),
                (
                    "Boards",
                    &[("Enter", &[], "switch"), ("{}", &[Boards], "close")],
                ),
                (
                    "Sprint history",
                    &[("Enter", &[], "view"), ("V", &[], "close")],
                ),
                (
                    "Standup",
                    &[
                        ("w", &[], "write Markdown"),
                        ("r", &[], "refresh"),
                        ("Home", &[], "top"),
                        ("t", &[], "close"),
                    ],
                ),
                ("Swimlanes", &[("g", &[], "change grouping")]),
                (
                    "Sprint Review",
                    &[
                        ("a", &[], "add feedback"),
                        ("w", &[], "write docs/review"),
                        ("r", &[], "refresh"),
                        ("Home", &[], "top"),
                        ("I", &[], "close"),
                    ],
                ),
                (
                    "Retrospective",
                    &[
                        ("d", &[], "draft"),
                        ("e", &[], "edit in $EDITOR"),
                        ("w", &[], "write"),
                        ("x", &[], "discard notes"),
                        ("Tab / Shift-Tab", &[], "next / previous action"),
                        ("Space", &[], "select it"),
                        ("r", &[], "refresh"),
                        ("Home / End", &[], "top / bottom"),
                        ("T", &[], "close"),
                    ],
                ),
                (
                    "Follow-ups",
                    &[
                        ("n", &[], "new item from it"),
                        ("x", &[], "dismiss it"),
                        ("a", &[], "show all / open only"),
                        ("O", &[], "close"),
                    ],
                ),
                (
                    "Review, merge",
                    &[("c", &[], "cancel it"), ("f", &[], "jump to the agent")],
                ),
            ],
        ),
        (
            "Input & questions",
            &[
                (
                    "Filter",
                    &[
                        (
                            "type",
                            &[],
                            "a key, title, agent, machine, label, description or ref",
                        ),
                        ("Backspace / Ctrl-U", &[], "delete character / clear"),
                        ("Enter / Esc", &[], "end the input, keep the filter"),
                    ],
                ),
                (
                    "Forms",
                    &[
                        ("Tab / Shift-Tab", &[], "next / previous field"),
                        ("← / →", &[], "change"),
                        ("Enter / Space", &[], "open / select / confirm"),
                        ("Esc", &[], "cancel; twice to discard what you entered"),
                    ],
                ),
                (
                    "Lists",
                    &[
                        ("↑ / ↓ k / j", &[], "choose"),
                        ("Enter/Space", &[], "select"),
                        ("Esc / {}", &[Quit], "cancel"),
                    ],
                ),
                (
                    "Dependencies",
                    &[
                        ("type", &[], "a key or title"),
                        ("Ctrl-U", &[], "clear"),
                        ("↑ / ↓", &[], "choose"),
                        ("Space", &[], "add / remove, saved at once"),
                        ("Enter / Esc", &[], "close"),
                    ],
                ),
                (
                    "Questions",
                    &[
                        ("y", &[], "yes"),
                        ("n / {} / Esc", &[Quit], "no"),
                        ("g", &[], "change goal outcome"),
                        ("k", &[], "keep the document"),
                        ("s", &[], "skip to Retrospective"),
                    ],
                ),
                (
                    "Planner",
                    &[
                        ("Enter", &[], "send"),
                        ("Ctrl-G", &[], "generate plan"),
                        ("Ctrl-L", &[], "clear chat"),
                        ("↑ / ↓  PgUp / PgDn", &[], "scroll"),
                        ("Esc", &[], "close; twice to discard an unsent message"),
                    ],
                ),
                (
                    "Planner preview",
                    &[
                        ("y / Enter", &[], "create sprint"),
                        ("n / {} / Esc", &[Quit], "close"),
                    ],
                ),
            ],
        ),
    ]
};

/// Before "General", so that both columns are about as long in a window of 160 by 45.
const MARKS_AT: usize = BOARD_HELP.len() - 1;

/// Wide enough for the keys of nearly every entry, and for the names of the overlays.
const KEY_WIDTH: usize = 18;
/// A longer line is hard to read, and a narrower one has too little room behind the keys.
const COLUMN_WIDTHS: std::ops::RangeInclusive<u16> = 56..=78;
const COLUMN_GAP: u16 = 2;

/// `keys` of the board, as the human has bound them.
fn board_keys(keymap: &Keymap, (keys, actions, _): HelpEntry) -> String {
    let mut actions = actions.iter();
    let keys = keys.split(' ').map(|part| {
        let mut characters = part.chars();
        match (characters.next(), characters.next()) {
            (Some('{'), _) => {
                let key = actions.next().and_then(|action| keymap.key(*action));
                key.unwrap_or_else(|| tr("no key").to_string())
            }
            // It moves only while no action is bound to it.
            (Some(letter), None)
                if letter.is_ascii_alphabetic() && keymap.action_for(letter).is_some() =>
            {
                "–".to_string()
            }
            _ => part.to_string(),
        }
    });
    keys.collect::<Vec<_>>().join(" ")
}

/// What the keys of an entry of the board do, and which names in `[keys]` give one to the
/// actions that have none.
fn board_text(keymap: &Keymap, (_, actions, text): HelpEntry) -> String {
    let unbound = actions
        .iter()
        .filter(|action| keymap.key(**action).is_none());
    let names: Vec<&str> = unbound.map(|action| Keymap::name(*action)).collect();
    if names.is_empty() {
        return tr(text).to_string();
    }
    fill(
        "{} (set `{}` in `[keys]`)",
        &[tr(text), &names.join("`, `")],
    )
}

/// The key of a board action that an overlay takes as well. Its own keys come first there.
pub(super) fn overlay_key(keymap: &Keymap, action: KeyAction) -> Option<String> {
    let key = keymap.key(action)?;
    let character = keymap.get(action);
    let scrolls = matches!(character, 'j' | 'k');
    let quits = keymap.quit_key() == Some(character);
    (!scrolls && !quits).then_some(key)
}

fn overlay_keys(keymap: &Keymap, (keys, actions, _): HelpEntry) -> String {
    if actions.is_empty() {
        return tr(keys).to_string();
    }
    let mut actions = actions.iter();
    let keys = keys.split(' ').map(|part| {
        if part == "{}" {
            let key = actions.next().and_then(|action| {
                if *action == KeyAction::Quit {
                    keymap.key(*action)
                } else {
                    overlay_key(keymap, *action)
                }
            });
            key.unwrap_or_else(|| tr("no key").to_string())
        } else {
            tr(part).to_string()
        }
    });
    keys.collect::<Vec<_>>().join(" ")
}

/// `entries` behind each other in lines of at most `width` columns. One that does not fit
/// any more starts a line.
fn flowing(entries: impl IntoIterator<Item = Line<'static>>, width: usize) -> Vec<Line<'static>> {
    const SEPARATOR: &str = " · ";
    let between = Span::raw(SEPARATOR).width();
    let mut rows: Vec<Line<'static>> = Vec::new();
    for entry in entries {
        match rows.last_mut() {
            Some(row) if row.width() + between + entry.width() <= width => {
                row.push_span(SEPARATOR);
                row.spans.extend(entry.spans);
            }
            _ => rows.extend(wrapped([entry], width)),
        }
    }
    rows
}

fn key_style() -> Style {
    Style::default().fg(accent()).add_modifier(Modifier::BOLD)
}

/// Each section in lines of at most `width` columns, below its title.
fn help_sections(view: &BoardView, width: usize) -> Vec<Vec<Line<'static>>> {
    let keymap = &view.keymap;
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let title = |title: &'static str| Line::styled(tr(title), key_style());
    let first = |text: &str, style| Span::styled(format!("  {}  ", padded(text, KEY_WIDTH)), style);
    let named = |(name, entries): OverlayHelp| {
        let name = first(tr(name), bold);
        let further = blanks(&name);
        let entries = entries.iter().map(|entry| {
            Line::from(vec![
                Span::styled(overlay_keys(keymap, *entry), key_style()),
                Span::raw(format!(" {}", tr(entry.2))),
            ])
        });
        let entries = flowing(entries, width.saturating_sub(name.width()));
        hanging_lines(name, further, entries, width)
    };
    let board = BOARD_HELP.iter().map(|(name, entries)| {
        let mut lines = vec![title(name)];
        for entry in *entries {
            let keys = first(&board_keys(keymap, *entry), key_style());
            let further = blanks(&keys);
            let text = board_text(keymap, *entry);
            lines.extend(hanging(keys, further, &text, Style::default(), width));
        }
        // Without the mouse, the terminal does something else with it.
        if view.mouse && *name == "General" {
            lines.extend(named(MOUSE_HELP));
        }
        lines
    });
    let overlays = OVERLAY_HELP.iter().map(|(name, overlays)| {
        let entries = overlays.iter().flat_map(|overlay| named(*overlay));
        [title(name)].into_iter().chain(entries).collect()
    });
    let mut sections: Vec<_> = board.chain(overlays).collect();
    sections.insert(MARKS_AT, mark_lines(width));
    sections
}

/// The section about the marks of a card.
fn mark_lines(width: usize) -> Vec<Line<'static>> {
    let indent = Span::raw("  ");
    let mut lines = vec![Line::styled(tr("Marks on the cards"), key_style())];
    for marks in all_marks() {
        let marks = marks
            .into_iter()
            .map(|mark| Line::from_iter(mark.explained()));
        let marks = flowing(marks, width.saturating_sub(indent.width()));
        lines.extend(hanging_lines(indent.clone(), indent.clone(), marks, width));
    }
    lines
}

/// `sections` below each other, with a blank line between them.
fn stacked(sections: &[Vec<Line<'static>>]) -> Vec<Line<'static>> {
    sections.join(&Line::default())
}

/// `sections` in two columns of about the same height.
fn in_two(sections: &[Vec<Line<'static>>]) -> Vec<Vec<Line<'static>>> {
    let splits = (1..sections.len()).map(|at| {
        let (left, right) = sections.split_at(at);
        vec![stacked(left), stacked(right)]
    });
    let height = |columns: &Vec<Vec<_>>| columns.iter().map(Vec::len).max();
    splits.min_by_key(height).unwrap_or_default()
}

/// All keys, as the human has bound them. In a wide window they are in two columns, which
/// scroll together.
pub(super) fn draw_help(frame: &mut Frame, view: &BoardView, area: Rect) -> bool {
    let borders = 2;
    let half = (area.width.saturating_sub(borders + COLUMN_GAP)) / 2;
    let is_wide = half >= *COLUMN_WIDTHS.start();
    let width = if is_wide {
        half
    } else {
        area.width.saturating_sub(borders)
    };
    let width = width.min(*COLUMN_WIDTHS.end());
    let sections = help_sections(view, usize::from(width));
    let columns = if is_wide {
        in_two(&sections)
    } else {
        vec![stacked(&sections)]
    };
    let total = columns.iter().map(Vec::len).max().unwrap_or(0) as u16;

    let gaps = COLUMN_GAP * (columns.len() as u16 - 1);
    let popup_width = width * columns.len() as u16 + gaps + borders;
    let height = total.saturating_add(borders).min(area.height);
    let popup = centered_rect_fixed(popup_width, height, area);
    clear_popup(frame, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("Help · keys and marks")));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let max_scroll = total.saturating_sub(inner.height);
    let offset = keep_in_range(&view.help_scroll, max_scroll);
    let areas = Layout::horizontal(columns.iter().map(|_| Constraint::Length(width)))
        .spacing(COLUMN_GAP)
        .split(inner);
    for (lines, area) in columns.into_iter().zip(areas.iter()) {
        frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), *area);
    }
    max_scroll > 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{
        AgentRole, Completion, CurrentRework, Rework, ReworkBy, ReworkKind, Sprint, SprintState,
        Status,
    };
    use crate::service::joined_boards::MayChange;
    use crate::tui::app::{BoardView, Keymap, SprintView};
    use crate::tui::ui::draw;
    use crate::tui::ui::i18n::{Locale, TEST_LOCALE};
    use crate::tui::ui::marks::{MACHINE, Mark};
    use crate::tui::ui::test_support::*;
    use crate::tui::ui::theme::{in_every_theme, machine_colors};

    /// The sample item in `status`, selected and linked to an agent.
    fn view_of(status: Status) -> BoardView {
        let mut view = sample_view();
        view.items[0].status = status;
        view.selected_col = Status::BOARD
            .iter()
            .position(|column| *column == status)
            .expect("column");
        view
    }

    fn footer_line(view: &BoardView, width: u16) -> Line<'static> {
        hint_line(&footer_hints(view, width))
    }

    fn footer(view: &BoardView, width: u16) -> String {
        footer_line(view, width).to_string()
    }

    #[test]
    fn the_footer_has_the_keys_for_the_selected_item() {
        for (status, keys) in [
            (Status::Backlog, "m Move  • e Edit  • a Dependencies  • "),
            (
                Status::Ready,
                "s Start  • m Move  • e Edit  • a Dependencies  • ",
            ),
            (
                Status::InProgress,
                "D Changes  • f Focus  • p Prompt  • m Move  • b Block  • ",
            ),
            (
                Status::Blocked,
                "f Focus  • u Unblock  • p Prompt  • D Changes  • m Move  • ",
            ),
            (
                Status::Review,
                "D Changes  • w Rework  • v Agent review  • d Accept  • f Focus  • p Prompt  \
                 • m Move  • ",
            ),
            (Status::Done, "D Changes  • m Move  • "),
        ] {
            assert_eq!(
                footer(&view_of(status), 200),
                format!(
                    "{keys}⏎ Full details  • i Details  • n New  • / Filter  • hjkl Navigate  \
                     • r Reload  • z Expand  • ? Help  • q Quit"
                )
            );
        }

        // One of its agents waits for an answer.
        let mut view = view_of(Status::Review);
        view.items[0].waiting = Some(waits(AgentRole::Reviewer));
        view.selected_col = 3;
        assert!(footer(&view, 200).starts_with("f Focus  • D Changes  • w Rework  • "));

        // Nobody to send a prompt to.
        let mut view = view_of(Status::Review);
        view.items[0].agent_name = None;
        assert!(!footer(&view, 200).contains("Prompt"));
        // An archived item is frozen.
        view.items[0].archived_at = Some("2026-12-20T00:00:00Z".to_string());
        view.show_archived = true;
        view.selected_col = Status::BOARD.len();
        assert!(footer(&view, 200).starts_with("D Changes  • ⏎ Full details  • "));
    }

    #[test]
    fn the_footer_of_a_joined_board_only_has_keys_that_work_there() {
        for status in Status::BOARD {
            let mut view = view_of(status);
            show_joined(&mut view, "mac");
            assert_eq!(
                footer(&view, 200),
                "⏎ Full details  • i Details  • / Filter  • hjkl Navigate  • r Reload  \
                 • z Expand  • ? Help  • q Quit"
            );
        }
    }

    /// What needs the code or an agent is done on the Main Machine.
    #[test]
    fn the_footer_has_the_keys_that_a_joined_board_may_be_changed_with() {
        for (status, keys) in [
            (Status::Backlog, "m Move  • e Edit  • a Dependencies  • "),
            (Status::Ready, "m Move  • e Edit  • a Dependencies  • "),
            (Status::InProgress, "m Move  • b Block  • "),
            (Status::Blocked, "u Unblock  • m Move  • "),
            (Status::Review, "w Rework  • d Accept  • m Move  • "),
            (Status::Done, "m Move  • "),
        ] {
            let mut view = view_of(status);
            show_joined(&mut view, "mac");
            view.joined.as_mut().expect("joined").may_change = MayChange::Yes;
            let others = "⏎ Full details  • i Details  • n New  • / Filter  • hjkl Navigate  \
                          • r Reload  • z Expand  • ? Help  • q Quit";
            assert_eq!(footer(&view, 200), format!("{keys}{others}"), "{status}");

            view.marked.insert("S-1".to_string());
            assert!(footer(&view, 200).contains("A Archive"), "{status}");
            let mut other = view.items[0].clone();
            (other.id, other.key) = (77, "S-77".to_string());
            view.items.push(other);
            view.marked.insert("S-77".to_string());
            let footer = footer(&view, 200);
            assert!(!footer.contains("A Archive"), "one at a time: {footer}");
            assert!(!footer.contains("m Move"), "one at a time: {footer}");
        }
    }

    #[test]
    fn a_board_with_one_column_has_no_expand_hint() {
        for (locale, expand) in [(Locale::En, "Expand"), (Locale::Zh, "展开")] {
            TEST_LOCALE.set(Some(locale));
            let mut view = view_of(Status::Review);
            view.columns = vec![Status::Review];
            view.selected_col = 0;
            let line = footer(&view, 200);
            assert!(!line.contains(expand), "{line}");
            // With two columns there is something to expand again.
            view.columns = vec![Status::Ready, Status::Review];
            view.selected_col = 1;
            let line = footer(&view, 200);
            assert!(line.contains(expand), "{line}");
        }
    }

    #[test]
    fn without_a_selected_item_the_footer_has_no_keys_for_one() {
        let mut view = view_of(Status::Review);
        view.selected_col = 0;
        assert_eq!(
            footer(&view, 200),
            "n New  • / Filter  • hjkl Navigate  • r Reload  • z Expand  • ? Help  • q Quit"
        );
    }

    #[test]
    fn the_footer_has_the_key_for_your_turn_while_something_waits() {
        for (locale, hint, help) in [
            (Locale::En, "Your turn", "next item that is your turn"),
            (Locale::Zh, "轮到你", "下一个轮到你的工作项"),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = view_of(Status::InProgress);
            assert!(!footer(&view, 200).contains(hint));

            // Wherever it is, and whatever is selected.
            view.your_turns.insert("S-9".to_string());
            let line = footer(&view, 100);
            assert!(line.contains(&format!("  • y {hint}  • ")), "{line}");
            view.selected_col = 0;
            assert!(footer(&view, 80).starts_with(&format!("y {hint}  • ")));
            let keys = [("your_turn".to_string(), "x".to_string())];
            view.keymap = Keymap::from_config(&keys.into());
            assert!(footer(&view, 80).starts_with(&format!("x {hint}  • ")));

            view.help_open = true;
            let cells = screen_cells(120, 70, |frame| draw(frame, &view));
            let row = cells.iter().map(|row| row.concat());
            let mut row = row.filter(|row| row.contains(help));
            assert!(row.next().is_some_and(|row| row.contains("  x  ")));
        }
    }

    #[test]
    fn the_footer_has_the_key_for_open_follow_ups() {
        for (locale, hint) in [(Locale::En, "Follow-ups"), (Locale::Zh, "遗留事项")] {
            TEST_LOCALE.set(Some(locale));
            let mut view = view_of(Status::Done);
            view.follow_ups = follow_ups();
            let line = footer(&view, 200);
            assert!(line.contains(&format!("  • O {hint}  • ")), "{line}");
            // Nobody waits for the human because of them.
            assert_eq!(view.turns().count(), 0);

            // The others are dealt with.
            view.follow_ups.remove(0);
            assert!(!footer(&view, 200).contains(hint));
        }
    }

    #[test]
    fn marks_bring_their_own_keys() {
        let mut view = view_of(Status::Review);
        let mut ready = view.items[0].clone();
        ready.id = 2;
        ready.key = "S-2".to_string();
        ready.status = Status::Ready;
        view.items.push(ready);
        view.marked.insert("S-2".to_string());
        assert_eq!(
            footer(&view, 80),
            "s Start  • m Move  • A Archive  • D Changes  • ⋯ More  • ? Help  • q Clear marks"
        );

        // Not all of them can start now.
        view.marked.insert("S-1".to_string());
        let line = footer(&view, 200);
        assert!(line.starts_with("m Move  • A Archive  • "), "{line}");
        assert!(line.ends_with("? Help  • q Clear marks"), "{line}");
        assert!(!line.contains("Esc Clear"), "{line}");
        assert!(!line.contains("Start"), "{line}");

        view.items[1].archived_at = Some("2026-12-20T00:00:00Z".to_string());
        assert!(footer(&view, 200).starts_with("A Restore  • "));
    }

    #[test]
    fn marks_bring_the_key_that_plans_them_in_its_direction() {
        for (locale, to_sprint, to_backlog) in [
            (Locale::En, "P To sprint", "P To backlog"),
            (Locale::Zh, "P 加入冲刺", "P 移回 Backlog"),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = view_of(Status::Ready);
            view.marked.insert("S-1".to_string());
            assert!(!footer(&view, 200).contains(" P "), "no active sprint");
            view.sprint = Some(burndown_sprint());
            assert!(footer(&view, 80).contains(&format!("  • {to_sprint}  • ")));
            view.items[0].sprint_id = Some(burndown_sprint().id);
            assert!(footer(&view, 80).contains(&format!("  • {to_backlog}  • ")));
            view.items[0].status = Status::Done;
            assert!(!footer(&view, 200).contains(" P "), "nothing to plan");
        }
    }

    #[test]
    fn a_filter_brings_the_key_that_clears_it() {
        for (locale, clear_filter, clear_marks) in [
            (Locale::En, "q Clear filter", "q Clear marks"),
            (Locale::Zh, "q 清除过滤", "q 清除标记"),
        ] {
            TEST_LOCALE.set(Some(locale));
            for status in Status::BOARD {
                let mut view = view_of(status);
                view.filter = "render".to_string();
                assert!(view.selected_item().is_some());
                let line = footer(&view, 80);
                assert!(line.ends_with(clear_filter), "{line}");
                assert!(!line.contains("Esc Clear"), "{line}");

                view.marked.insert("S-1".to_string());
                let line = footer(&view, 80);
                assert!(line.ends_with(clear_marks), "{line}");
                view.marked.clear();

                // It is most needed when nothing matches.
                view.filter = "nomatch".to_string();
                let line = footer(&view, 80);
                assert!(line.ends_with(clear_filter), "{line}");
            }
        }
    }

    #[test]
    fn an_expanded_column_brings_the_key_that_restores_it() {
        for (locale, restore, clear_filter, clear_marks) in [
            (
                Locale::En,
                "q Restore columns",
                "q Clear filter",
                "q Clear marks",
            ),
            (Locale::Zh, "q 恢复全部列", "q 清除过滤", "q 清除标记"),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = view_of(Status::Review);
            view.select_column(4);
            view.toggle_expand();
            let line = footer(&view, 300);
            assert!(
                line.contains("z Expand") || line.contains("z 展开"),
                "{line}"
            );
            let line = footer(&view, 80);
            assert!(line.ends_with(restore), "{line}");

            view.filter = "render".to_string();
            let line = footer(&view, 80);
            assert!(line.ends_with(clear_filter), "{line}");

            view.marked.insert("S-1".to_string());
            let line = footer(&view, 300);
            assert!(line.ends_with(clear_marks), "{line}");
        }
    }

    #[test]
    fn the_footer_shows_the_keys_from_the_config() {
        let mut view = view_of(Status::Review);
        let keys = [
            ("diff", "x"),
            ("done", "z"),
            ("mark", "+"),
            ("filter", " "),
            ("toggle_details", "Z"),
        ]
        .map(|(name, key)| (name.to_string(), key.to_string()));
        view.keymap = Keymap::from_config(&keys.into());
        let line = footer(&view, 200);
        assert!(
            line.starts_with("x Changes  • w Rework  • v Agent review  • z Accept  • "),
            "{line}"
        );
        assert!(line.contains("Space Filter"), "{line}");
        assert!(line.contains("⏎ Full details  • Z Details  • "), "{line}");
        view.keymap = Keymap::from_config(&[("quit".to_string(), "Q".to_string())].into());
        assert!(footer(&view, 1).ends_with("Q Quit"));
    }

    #[test]
    fn the_footer_names_what_the_quit_key_does_now() {
        for (locale, clear_marks, clear_filter, restore, history, quit, history_x, quit_x) in [
            (
                Locale::En,
                "q Clear marks",
                "q Clear filter",
                "q Restore columns",
                "q Back to current work",
                "q Quit",
                "x Back to current work",
                "x Quit",
            ),
            (
                Locale::Zh,
                "q 清除标记",
                "q 清除过滤",
                "q 恢复全部列",
                "q 回到当前工作",
                "q 退出",
                "x 回到当前工作",
                "x 退出",
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = view_of(Status::Review);
            assert!(footer(&view, 200).ends_with(quit));

            view.select_column(4);
            view.toggle_expand();
            assert!(footer(&view, 200).ends_with(restore));
            assert!(!footer(&view, 200).contains("Esc Restore"));

            view.filter = "render".to_string();
            assert!(footer(&view, 200).ends_with(clear_filter));

            view.marked.insert("S-1".to_string());
            assert!(footer(&view, 200).ends_with(clear_marks));
            assert!(!footer(&view, 200).contains("Esc Clear"));

            view.marked.clear();
            view.filter.clear();
            view.collapse_columns();
            let sprint = Sprint {
                state: SprintState::Closed,
                ..burndown_sprint()
            };
            view.sprints.push(sprint.clone());
            view.sprint_view = SprintView::Sprint(sprint.id);
            assert!(footer(&view, 200).ends_with(history));

            let keys = [("quit".to_string(), "x".to_string())];
            view.keymap = Keymap::from_config(&keys.into());
            assert!(footer(&view, 200).ends_with(history_x));
            view.sprint_view = SprintView::CurrentWork;
            assert!(footer(&view, 200).ends_with(quit_x));
        }
    }

    #[test]
    fn a_narrow_footer_keeps_what_matters_for_the_item() {
        for (locale, last, review) in [
            (
                Locale::En,
                "⋯ More  • ? Help",
                "D Changes  • w Rework  • v Agent review  • d Accept  • ⋯ More  • ? Help",
            ),
            (
                Locale::Zh,
                "⋯ 更多  • ? 帮助",
                "D 改动  • w 返工  • v 审核  • d 接受  • f 跳转  • p 消息  • ⋯ 更多  • ? 帮助",
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            for status in Status::BOARD {
                let view = view_of(status);
                for width in 16..=100 {
                    let line = footer_line(&view, width);
                    assert!(line.width() <= usize::from(width), "{width}: {line}");
                    assert!(line.to_string().ends_with(last), "{width}: {line}");
                }
            }
            // The usual width of a terminal.
            assert_eq!(footer(&view_of(Status::Review), 80), review);
        }
    }

    /// Only the window in which something is missing has a way to it.
    #[test]
    fn a_footer_with_room_for_everything_is_as_it_was_without_a_list() {
        for (locale, more, quit) in [
            (Locale::En, "⋯ More", "q Quit"),
            (Locale::Zh, "⋯ 更多", "q 退出"),
        ] {
            TEST_LOCALE.set(Some(locale));
            for status in Status::BOARD {
                let mut marked = view_of(status);
                marked.marked.insert("S-1".to_string());
                for (view, leaves) in [(view_of(status), true), (marked, false)] {
                    let mut all = hints(&view);
                    all.extend(hint(&view, KeyAction::Help, "Help"));
                    all.push(leave_hint(&view));
                    let (all, width) = (hint_line(&all).to_string(), hint_line(&all).width());
                    let width = u16::try_from(width).expect("a width");
                    assert_eq!(all.ends_with(quit), leaves, "{all}");
                    for width in [width, width + 1, 300] {
                        assert_eq!(footer(&view, width), all, "{width}");
                    }
                    let line = footer(&view, width - 1);
                    assert!(line.contains(more), "{line}");
                    assert!(!line.contains(quit), "{line}");
                }
            }
        }
    }

    /// The way to what a narrow window has no room for, the one back and the hint for the Machines
    /// matter more than the help, and all that is left out is in the list.
    #[test]
    fn a_narrow_footer_with_marks_and_machines_keeps_the_way_to_everything() {
        let mut view = view_of(Status::Ready);
        view.machines = ["air".to_string()].into();
        assert_eq!(footer(&view, 34), "M Machines  • ⋯ More  • ? Help");
        view.marked.insert("S-1".to_string());
        assert_eq!(footer(&view, 34), "⋯ More  • ? Help  • q Clear marks");
        assert_eq!(footer(&view, 40), "M Machines  • ⋯ More  • q Clear marks");
        let listed = hints_behind_more(&view);
        let listed: Vec<&str> = listed.iter().map(|hint| hint.description).collect();
        assert_eq!(listed[listed.len() - 2..], ["Machines", "Help"]);

        // The longest hint that leads back is there as well, also if only Esc does that.
        let sprint = Sprint {
            state: SprintState::Closed,
            ..burndown_sprint()
        };
        let mut view = view_of(Status::Review);
        view.sprints.push(sprint.clone());
        view.sprint_view = SprintView::Sprint(sprint.id);
        assert_eq!(footer(&view, 34), "⋯ More  • q Back to current work");
        view.keymap = bound(&[("quit", "\t")]);
        assert_eq!(footer(&view, 34), "⋯ More  • Esc Back to current work");
    }

    #[test]
    fn the_key_for_the_details_is_explained_in_both_languages() {
        for (locale, hints, help) in [
            (
                Locale::En,
                "⏎ Full details  • i Details  • ",
                "show / hide details",
            ),
            (Locale::Zh, "⏎ 完整详情  • i 详情  • ", "显示 / 隐藏详情"),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = view_of(Status::Ready);
            let line = footer(&view, 200);
            assert!(line.contains(hints), "{line}");

            view.help_open = true;
            let cells = screen_cells(120, 70, |frame| draw(frame, &view));
            let row = cells.iter().map(|row| row.concat());
            let mut row = row.filter(|row| row.contains(help));
            assert!(row.next().is_some_and(|row| row.contains("  i  ")));
        }
    }

    fn bound(keys: &[(&str, &str)]) -> Keymap {
        let keys = keys
            .iter()
            .map(|(name, key)| (name.to_string(), key.to_string()));
        Keymap::from_config(&keys.collect())
    }

    /// The columns of the help in a window of this size, from top to bottom and
    /// [`squeezed`], and whether they can be scrolled.
    fn help(view: &BoardView, width: u16, height: u16) -> (Vec<String>, bool) {
        let mut scrolls = false;
        let cells = screen_cells(width, height, |frame| {
            scrolls = draw_help(frame, view, frame.area());
        });
        let at = |corner| {
            let mut found = cells
                .iter()
                .map(|row| row.iter().position(|it| it == corner));
            found.find_map(|column| column).expect("a frame")
        };
        let (left, right) = (at("╭") + 1, at("╮"));
        let count = if width >= 116 { 2 } else { 1 };
        let column = |index| {
            let half = (right - left) / count;
            let start = left + index * half;
            let rows = cells.iter().filter(|row| row[left - 1] == "│");
            squeezed(
                &rows
                    .map(|row| row[start..start + half].concat())
                    .collect::<String>(),
            )
        };
        ((0..count).map(column).collect(), scrolls)
    }

    /// Without blanks, so that it does not matter where a line ends.
    fn squeezed(text: &str) -> String {
        text.split_whitespace().collect()
    }

    /// With the mouse, which is on by default.
    fn mouse_view() -> BoardView {
        BoardView {
            mouse: true,
            ..sample_view()
        }
    }

    /// All that the help of [`mouse_view`] says, [`squeezed`], with the default keys.
    fn help_texts() -> Vec<String> {
        let keymap = Keymap::default();
        let board = BOARD_HELP.iter().flat_map(|(title, entries)| {
            let entries = entries.iter();
            let entries = entries.map(|entry| board_keys(&keymap, *entry) + tr(entry.2));
            [tr(title).to_string()].into_iter().chain(entries)
        });
        let named = |(name, entries): &OverlayHelp| {
            let entries = entries.iter();
            let mut entries: Vec<String> = entries
                .map(|entry| overlay_keys(&keymap, *entry) + tr(entry.2))
                .collect();
            entries[0].insert_str(0, tr(name));
            entries
        };
        let overlays = OVERLAY_HELP.iter().flat_map(|(title, overlays)| {
            let overlays = overlays.iter().flat_map(named);
            [tr(title).to_string()].into_iter().chain(overlays)
        });
        let marks = all_marks().concat().into_iter().map(Mark::label);
        let marks = [tr("Marks on the cards").to_string()]
            .into_iter()
            .chain(marks);
        let all = board.chain(named(&MOUSE_HELP)).chain(marks);
        let all = all.chain(overlays);
        all.map(|text| squeezed(&text)).collect()
    }

    #[test]
    fn every_action_with_a_configurable_key_is_in_the_help() {
        let entries = BOARD_HELP.iter().flat_map(|(_, entries)| *entries);
        let listed: Vec<KeyAction> = entries
            .flat_map(|(_, actions, _)| *actions)
            .copied()
            .collect();
        for (name, action) in Keymap::configurable() {
            assert!(
                listed.contains(action),
                "add `{name}` to BOARD_HELP in src/tui/ui/help.rs"
            );
        }
    }

    #[test]
    fn the_help_shows_the_keys_from_the_config() {
        // Another key for each action, which is nowhere else on the screen.
        let actions = Keymap::configurable();
        let keys: Vec<String> = ('α'..).take(actions.len()).map(String::from).collect();
        let names = actions.iter().map(|(name, _)| name.to_string());
        let keymap = Keymap::from_config(&names.zip(keys.iter().cloned()).collect());
        let mut view = BoardView {
            keymap: keymap.clone(),
            ..sample_view()
        };
        let shown = help(&view, 160, 45).0.concat();
        for ((name, _), key) in actions.iter().zip(&keys) {
            assert!(shown.contains(key), "{name}: {shown}");
        }

        for (keys, actions, _) in BOARD_HELP.iter().flat_map(|(_, entries)| *entries) {
            assert_eq!(keys.matches("{}").count(), actions.len(), "{keys}");
            // No action has its default key there.
            let mut parts = keys.split(' ').filter(|part| *part != "/");
            let default = Keymap::default();
            let fixed = parts.find(|part| match part.parse() {
                Ok(key) => default.action_for(key).is_some(),
                Err(_) => false,
            });
            assert_eq!(fixed, None, "{keys}");
        }
        for (keys, actions, _) in OVERLAY_HELP
            .iter()
            .flat_map(|(_, overlays)| *overlays)
            .flat_map(|(_, entries)| *entries)
        {
            assert_eq!(keys.matches("{}").count(), actions.len(), "{keys}");
        }

        view.keymap = bound(&[("mark", "x"), ("filter", " "), ("start", "e")]);
        let shown = help(&view, 160, 45).0.concat();
        for text in [
            "xmark/unmark",
            "Space/cfilteritems",
            "sstartReady",
            "n/e/Rnewitem/edititin$EDITOR",
        ] {
            assert!(shown.contains(text), "{text}: {shown}");
        }
    }

    #[test]
    fn the_help_says_what_the_quit_key_clears() {
        for (locale, text) in [
            (
                Locale::En,
                "clearmarks,filter,columns,closedsprint;thenquit",
            ),
            (
                Locale::Zh,
                "清除标记、过滤，再恢复全部列，离开已关闭冲刺，最后退出",
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let shown = help(&mouse_view(), 160, 45).0.concat();
            assert!(shown.contains(&squeezed(text)), "{shown}");
        }
        // The old abbreviation named clearing a column, which is not what the key does.
        TEST_LOCALE.set(Some(Locale::Zh));
        let shown = help(&mouse_view(), 160, 45).0.concat();
        assert!(!shown.contains("清除列"), "{shown}");
        assert!(!shown.contains("清除标记、过滤、列"), "{shown}");
    }

    #[test]
    fn the_help_says_what_has_no_key() {
        for (locale, texts) in [
            (
                Locale::En,
                [
                    "nokey/cfilteritems",
                    "[/nokeyup/down",
                    "–/l←/→previous/nextcolumn",
                    "–/k↓/↑next/previousitem",
                    "Fulldetailse/nokeyedit/refresh",
                ],
            ),
            (
                Locale::Zh,
                [
                    "未绑定/c过滤工作项",
                    "[/未绑定在同一优先级组内",
                    "–/l←/→上一列/下一列",
                    "–/k↓/↑下一项/上一项",
                    "完整详情e/未绑定编辑/刷新",
                ],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = sample_view();
            // No key sends these two, and an action takes `h` and `j` from the moves.
            view.keymap = bound(&[
                ("filter", "\t"),
                ("rank_down", "\n"),
                ("start", "h"),
                ("reload", "j"),
            ]);
            let shown = help(&view, 160, 45).0.concat();
            for text in texts {
                assert!(shown.contains(text), "{text}: {shown}");
            }
        }
    }

    #[test]
    fn the_help_says_how_to_give_an_action_a_key() {
        for (locale, texts) in [
            (
                Locale::En,
                [
                    "nokeyreturnReviewitemforrework,withthereason(set`rework`in`[keys]`)",
                    "nokey/nokeyreloadboard/editthesettingsofthiscomputer\
                     (set`reload`,`edit_config`in`[keys]`)",
                    "wstartReadyitem(ormarkeditems)orqueueit",
                ],
            ),
            (
                Locale::Zh,
                [
                    "未绑定附上原因，把评审中的工作项退回返工（可以在`[keys]`里设置`rework`）",
                    "未绑定/未绑定刷新看板/修改这台电脑的配置\
                     （可以在`[keys]`里设置`reload`,`edit_config`）",
                    "w启动就绪项(或已标记项),还不能启动的先排队",
                ],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = sample_view();
            let help_of = |view: &BoardView| help(view, 160, 100).0.concat();
            assert!(!help_of(&view).contains("`[keys]`"));
            view.keymap = bound(&[("start", "w"), ("done", ","), ("reload", "\t")]);
            let shown = help_of(&view);
            for text in texts {
                assert!(shown.contains(text), "{text}: {shown}");
            }
        }
    }

    #[test]
    fn the_footer_leaves_out_what_has_no_key() {
        let mut view = view_of(Status::Review);
        view.follow_ups = follow_ups();
        view.boards = vec![listed_board(1, "api"), listed_board(2, "web")];
        view.your_turns.insert("S-9".to_string());
        view.keymap = bound(&[
            ("start", "w"),
            ("move", "D"),
            ("edit", "y"),
            ("plan", "i"),
            ("archive", "O"),
            ("block", "o"),
        ]);
        assert_eq!(
            footer(&view, 200),
            "v Agent review  • d Accept  • f Focus  • p Prompt  • D Move  • ⏎ Full details  \
             • n New  • / Filter  • hjkl Navigate  • r Reload  • z Expand  • ? Help  • q Quit"
        );
        view.keymap = bound(&[("help", "\t")]);
        assert!(footer(&view, 1).ends_with("q Quit"));
        assert!(!footer(&view, 1).contains("Help"));
    }

    #[test]
    fn a_wide_window_shows_the_whole_help_in_two_columns() {
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            let view = BoardView {
                help_open: true,
                ..mouse_view()
            };
            let mut scrolls = true;
            screen_cells(160, 45, |frame| {
                // As the board draws it: the footer takes the last line.
                let area = frame.area();
                scrolls = draw_help(frame, &view, Rect { height: 44, ..area });
            });
            assert!(!scrolls);
            let cells = screen_cells(160, 45, |frame| draw(frame, &view));
            let footer = cells[44].concat();
            assert_eq!(footer.trim_end(), format!("?/q/Esc {}", tr("Close")));

            // One column scrolls, down to its last line.
            for (width, height) in [(80, 24), (100, 45), (115, 45)] {
                view.help_scroll.set(0);
                let (top, scrolls) = help(&view, width, height);
                assert!(scrolls && top.len() == 1, "{width}x{height}");
                assert!(top[0].starts_with(tr("Navigate")), "{}", top[0]);
                view.help_scroll.set(u16::MAX);
                let (end, _) = help(&view, width, height);
                let last = help_texts().pop().expect("a last entry");
                assert!(end[0].ends_with(&last), "{}", end[0]);
            }
        }
    }

    #[test]
    fn nothing_in_the_help_is_cut() {
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            let texts = help_texts();
            for width in 40..=200 {
                let (columns, scrolls) = help(&mouse_view(), width, 300);
                assert!(!scrolls, "{width}");
                for text in &texts {
                    let shown = columns.iter().any(|column| column.contains(text));
                    assert!(shown, "{width}, {text}: {columns:#?}");
                }
            }
        }
    }

    #[test]
    fn the_help_says_what_the_marks_mean() {
        for (locale, texts) in [
            (
                Locale::En,
                [
                    "Marksonthecards✓marked·⛓waitsforotheritems·◎servestheSprintGoal",
                    "▽easy·◐medium·▲hard·▣machine·⚠needsyou·↩returnedforRework",
                    "✳claude·⬡codex·πpi·Ωomp·✦gemini·✦agy·◇otheragents",
                ],
            ),
            (
                Locale::Zh,
                [
                    "卡片上的标记✓已标记·⛓等待其他工作项·◎服务于冲刺目标",
                    "▽简单·◐中等·▲困难·▣机器·⚠需要你处理·↩被退回返工",
                    "✳claude·⬡codex·πpi·Ωomp·✦gemini·✦agy·◇其他Agent",
                ],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let shown = help(&mouse_view(), 160, 44).0.concat();
            for text in texts {
                assert!(shown.contains(text), "{text}: {shown}");
            }
        }
    }

    #[test]
    fn the_marks_in_the_help_are_on_cards_and_have_the_same_colours() {
        in_every_theme(|theme| {
            let color = |draw: &dyn Fn(&mut Frame), symbol: &str| {
                let buffer = frame_buffer(Rect::new(0, 0, 200, 44), draw);
                let mut cells = buffer.content().iter();
                cells
                    .find(|cell| cell.symbol() == symbol)
                    .map(|cell| cell.fg)
            };
            let mut view = view_of(Status::InProgress);
            view.marked.insert("S-1".to_string());
            view.completions.insert(1, Completion::Missing);
            view.items[0].goal_item = true;
            view.items[0].machine = Some("mini".to_string());
            view.reworks.insert(
                1,
                CurrentRework {
                    latest: Rework {
                        at: "2026-12-10T00:00:00Z".to_string(),
                        by: ReworkBy::Human,
                        kind: Some(ReworkKind::Human),
                        agent_kind: None,
                        reason: "no tests".to_string(),
                    },
                    count: 1,
                },
            );
            let mut blocker = sample_view().items.remove(0);
            (blocker.id, blocker.key) = (2, "S-2".to_string());
            view.items.push(blocker);
            view.dependencies.insert(1, vec![2]);

            for mark in all_marks().concat() {
                // Each has the kinds and the difficulties to itself.
                view.items[0].difficulty = mark.meaning.parse().ok();
                let kind = mark.meaning.to_string();
                view.agent_kinds.developers.insert(1, kind);

                let symbol = mark.symbol.trim_end();
                let on_card = color(&|frame| draw(frame, &view), symbol);
                let in_help = color(
                    &|frame| {
                        draw_help(frame, &view, frame.area());
                    },
                    symbol,
                );
                assert!(on_card.is_some(), "{theme}: {symbol} on a card");
                // Each machine has a colour of its own.
                if symbol == MACHINE.symbol.trim_end() {
                    for color in [on_card, in_help] {
                        assert!(machine_colors().map(Some).contains(&color), "{theme}");
                    }
                } else {
                    assert_eq!(in_help, on_card, "{theme}: {symbol}");
                }
            }
        });
    }

    #[test]
    fn the_help_has_the_mouse_only_while_the_board_uses_it() {
        for (locale, texts) in [
            (
                Locale::En,
                ["MouseWheelscroll", "Clickchoose", "Double-clickexpand/open"],
            ),
            (Locale::Zh, ["鼠标滚轮滚动", "单击选择", "双击展开/打开"]),
        ] {
            TEST_LOCALE.set(Some(locale));
            let with = help(&mouse_view(), 160, 45).0.concat();
            let without = help(&sample_view(), 160, 45).0.concat();
            for text in texts {
                assert!(with.contains(text), "{text}: {with}");
                assert!(!without.contains(text), "{text}: {without}");
            }
            // Nothing else is missing then.
            for text in help_texts() {
                let is_mouse = texts.contains(&text.as_str());
                assert_eq!(without.contains(&text), !is_mouse, "{text}: {without}");
            }
        }
    }

    /// Without a keyboard, this is the only way to the Machines.
    #[test]
    fn the_hint_for_the_machines_is_there_at_any_width_and_a_click_on_it_is_the_key() {
        let with_machines = |status| BoardView {
            machines: ["air".to_string()].into(),
            ..view_of(status)
        };
        let key = Target::Key(KeyCode::Char('M'), KeyModifiers::NONE);
        for (locale, machines) in [(Locale::En, "M Machines"), (Locale::Zh, "M 机器")] {
            TEST_LOCALE.set(Some(locale));
            for width in [40, 80, 200] {
                let view = with_machines(Status::Ready);
                let cells = screen_cells(width, 24, |frame| draw(frame, &view));
                let footer = &cells[23];
                let targets = view.targets.borrow();
                let hit = |x: &usize| targets.at(*x as u16, 23) == Some(key);
                let clicked: Vec<usize> = (0..footer.len()).filter(hit).collect();
                let text: String = clicked.iter().map(|x| footer[*x].as_str()).collect();
                // With the blanks on both sides, but without the bullets.
                let text = text.replace("  ", " ");
                assert_eq!(text.trim(), machines, "{width}: {footer:?}");
            }

            // Where it would do nothing, it is not there.
            let mut archived = with_machines(Status::Ready);
            archived.items[0].archived_at = Some("2026-12-28T12:00:00Z".parse().expect("a time"));
            let mut joined = with_machines(Status::Ready);
            show_joined(&mut joined, "mac");
            let mut filter = with_machines(Status::Ready);
            filter.filter_mode = true;
            for view in [view_of(Status::Ready), archived, joined, filter] {
                let _ = screen_cells(200, 24, |frame| draw(frame, &view));
                assert!(!footer(&view, 200).contains(machines));
                let targets = view.targets.borrow();
                assert!(!(0..200).any(|x| targets.at(x, 23) == Some(key)));
            }
        }
    }

    #[test]
    fn while_a_filter_is_typed_the_footer_has_the_keys_for_that() {
        for (locale, clear, end) in [
            (Locale::En, "Ctrl-U Clear filter", "⏎/Esc End input"),
            (Locale::Zh, "Ctrl-U 清除过滤", "⏎/Esc 结束输入"),
        ] {
            TEST_LOCALE.set(Some(locale));
            for status in Status::BOARD {
                let mut view = view_of(status);
                view.marked.insert("S-1".to_string());
                view.your_turns.insert("S-1".to_string());
                view.filter_mode = true;
                assert_eq!(footer(&view, 200), end);
                view.filter = "render".to_string();
                assert_eq!(footer(&view, 200), format!("{clear}  • {end}"));
                assert_eq!(footer(&view, 20), end);
            }
        }
    }
}
