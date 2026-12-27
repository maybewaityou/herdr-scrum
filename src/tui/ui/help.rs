//! The key hint footer and the key binding help overlay.

use std::cell::Cell;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use super::i18n::tr;
use super::modal_hints::modal_hints;
use super::theme::{accent, hint_key, hint_text};
use super::{centered_rect_fixed, clear_popup, keep_in_range, padded};
use crate::domain::{FollowUp, Item, Sprint, Status};
use crate::service::ScopeChange;
use crate::tui::app::{BoardView, KeyAction, Modal};

/// A key as the footer shows it, and what it does.
pub(super) type Hint = (String, &'static str);

pub(super) fn key_label(view: &BoardView, action: KeyAction) -> String {
    view.keymap.label(action)
}

fn hint(view: &BoardView, action: KeyAction, description: &'static str) -> Hint {
    (key_label(view, action), description)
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
        let actions = batch_actions(&marked, view.sprint.as_ref());
        hints.extend(actions.into_iter().map(bound));
    }
    if let Some(description) = esc_clears(view) {
        hints.push(("Esc".to_string(), description));
    }
    if let Some(item) = view.selected_item() {
        let mut own = item_actions(item, view.read_only());
        if batch {
            // These two are about the marked items now.
            own.retain(|(action, _)| !matches!(action, KeyAction::Start | KeyAction::Move));
        }
        hints.extend(own.into_iter().map(bound));
    }
    if view.turns().next().is_some() {
        hints.push(hint(view, KeyAction::YourTurn, "Your turn"));
    }
    if view.selected_item().is_some() {
        hints.push(("⏎".to_string(), "Full details"));
        hints.push(hint(view, KeyAction::ToggleDetails, "Details"));
    }
    if !view.read_only() {
        hints.push(hint(view, KeyAction::NewItem, "New"));
    }
    if view.follow_ups.iter().any(FollowUp::is_open) {
        hints.push(hint(view, KeyAction::FollowUps, "Follow-ups"));
    }
    hints.push(hint(view, KeyAction::Filter, "Filter"));
    hints.push(("hjkl".to_string(), "Navigate"));
    if view.boards.len() > 1 {
        hints.push(hint(view, KeyAction::Boards, "Boards"));
    }
    hints.push(hint(view, KeyAction::Reload, "Reload"));
    hints
}

/// What `Esc` clears before it quits: one thing at a time, in this order. While
/// a filter is being typed it only ends the input.
fn esc_clears(view: &BoardView) -> Option<&'static str> {
    if view.filter_mode {
        return None;
    }
    match (!view.marked.is_empty(), !view.filter.is_empty()) {
        (true, true) => Some("Clear marks, filter"),
        (true, false) => Some("Clear"),
        (false, true) => Some("Clear filter"),
        (false, false) => None,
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
    for (key, description) in hints {
        if !spans.is_empty() {
            spans.push(Span::styled("  • ", Style::default().fg(hint_text())));
        }
        spans.push(Span::styled(key.clone(), Style::default().fg(hint_key())));
        spans.push(Span::styled(
            format!(" {}", tr(description)),
            Style::default().fg(hint_text()),
        ));
    }
    Line::from(spans)
}

fn footer_line(view: &BoardView, width: u16) -> Line<'static> {
    let last = [
        hint(view, KeyAction::Help, "Help"),
        hint(view, KeyAction::Quit, "Quit"),
    ];
    fitted_line(hints(view), &last, width)
}

/// As many of the `hints` as fit into `width`, which depends on the language. The
/// `last` ones are always there.
fn fitted_line(mut hints: Vec<Hint>, last: &[Hint], width: u16) -> Line<'static> {
    loop {
        let line = hint_line(&[hints.as_slice(), last].concat());
        if line.width() <= usize::from(width) || hints.pop().is_none() {
            return line;
        }
    }
}

pub(super) fn draw_footer(frame: &mut Frame, view: &BoardView, area: Rect) {
    // Only the most-used keys fit in the footer; the complete, grouped list
    // lives behind `?`. Hints stay packed to the left: stretching them across
    // a wide terminal would leave huge, uneven-looking gaps.
    frame.render_widget(Paragraph::new(footer_line(view, area.width)), area);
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
    let (hints, close) = modal_hints(view, modal, scrolls);
    // In a very low window the columns reach down to here.
    clear_popup(frame, area);
    let line = fitted_line(hints, &[close], area.width);
    frame.render_widget(Paragraph::new(line), area);
}

struct HelpSection {
    title: &'static str,
    keys: &'static [(&'static str, &'static str)],
}

const HELP_SECTIONS: &[HelpSection] = &[
    HelpSection {
        title: "Navigate",
        keys: &[
            ("h / l  ← / →", "previous / next column"),
            ("j / k  ↓ / ↑", "next / previous item"),
            ("y", "next item that is your turn"),
            ("o", "all boards: what waits there, and switch"),
            ("Enter", "full details (read-only)"),
            ("i", "show / hide details"),
            ("J / K  PgDn / PgUp", "scroll details (when shown)"),
            ("Home / End", "details top / bottom (when shown)"),
            ("C", "toggle Cancelled column"),
            ("H", "toggle Archived column"),
            ("/", "filter items"),
            ("c", "clear filter"),
        ],
    },
    HelpSection {
        title: "Items",
        keys: &[
            ("n", "new item"),
            ("e", "edit item in $EDITOR"),
            ("m", "move item (or marked items)"),
            ("Space", "mark / unmark for batch actions"),
            ("A", "archive / restore marked items"),
            ("[ / ]", "move within the priority group"),
            ("s", "start Ready item (or marked items), one agent each"),
            ("v", "request an independent agent review"),
            ("D", "show the item's changes in a pane"),
            ("w", "return Review item for rework, with the reason"),
            ("p", "prompt the item's linked agent"),
            (
                "d",
                "mark Done (human confirm; runs finalize when configured)",
            ),
            ("v / d", "while a review / merge goes on: see or cancel it"),
            ("b / u", "block (reason) / unblock (note)"),
            ("R", "rename item"),
            ("L / U", "link workspace/tab/pane/agent / unlink"),
            ("f", "jump to the item's agent, tab or worktree"),
            ("a", "choose what the item depends on"),
            ("P", "into sprint / back to backlog (or marked items)"),
        ],
    },
    HelpSection {
        title: "Sprints & reports",
        keys: &[
            ("S", "start or plan a sprint"),
            ("E", "edit the active sprint, or the viewed one"),
            ("X", "close sprint"),
            ("V", "view current work, all items or one sprint"),
            ("t", "daily standup"),
            ("B", "burndown for the active/closed sprint"),
            ("F", "cumulative flow for the active/closed sprint"),
            ("W", "swimlanes by kind/label/agent"),
            ("I", "sprint review: increment + feedback"),
            ("T", "retrospective: what happened + your notes"),
            ("O", "follow-ups: what agents left for later"),
            ("G", "requirements → sprint planner"),
        ],
    },
    HelpSection {
        title: "General",
        keys: &[
            ("r", "reload board"),
            ("Ctrl-Z", "undo the last single-item move"),
            ("?", "toggle this help"),
            ("Esc", "clear the marks, then the filter, then quit"),
            ("q", "quit"),
            ("Ctrl-C", "quit"),
        ],
    },
    HelpSection {
        title: "Planner (G)",
        keys: &[
            ("Enter", "send message"),
            ("Ctrl-G", "generate sprint plan"),
            ("Ctrl-L", "clear conversation"),
            ("↑ / ↓  PgUp / PgDn", "scroll transcript"),
            ("Esc", "close planner; twice to discard an unsent message"),
        ],
    },
    HelpSection {
        title: "Planner preview",
        keys: &[
            ("y / Enter", "accept plan and create sprint"),
            ("n / Esc / q", "close preview"),
            ("j / k  ↑ / ↓", "scroll"),
        ],
    },
    HelpSection {
        title: "Standup (t)",
        keys: &[
            ("j / k  ↑ / ↓", "scroll"),
            ("r", "refresh"),
            ("w", "write Markdown"),
            ("Esc / q / t", "close"),
        ],
    },
    HelpSection {
        title: "Sprint Review (I)",
        keys: &[
            ("j / k  ↑ / ↓", "scroll"),
            ("a", "add feedback to the Product Backlog"),
            ("w", "write docs/review, counts as held"),
            ("r", "refresh"),
            ("Esc / q / I", "close"),
        ],
    },
    HelpSection {
        title: "Retrospective (T)",
        keys: &[
            ("j / k  ↑ / ↓", "scroll"),
            ("d", "draft the notes with the planner"),
            ("e", "edit the notes in $EDITOR"),
            ("Tab / Shift-Tab", "next / previous action"),
            ("Space", "select the action for the Product Backlog"),
            ("w", "write docs/retro, counts as held"),
            ("r", "refresh"),
            ("Esc / q / T", "close"),
        ],
    },
    HelpSection {
        title: "Follow-ups (O)",
        keys: &[
            ("j / k  ↑ / ↓", "choose"),
            ("PgUp / PgDn", "scroll"),
            ("n", "make it an item in the Product Backlog"),
            ("x", "dismiss it"),
            ("a", "show all / only the open ones"),
            ("Esc / q / O", "close"),
        ],
    },
    HelpSection {
        title: "Details (Enter)",
        keys: &[
            ("j / k  ↑ / ↓", "scroll"),
            ("PgUp / PgDn", "scroll faster"),
            ("Home / End", "top / bottom"),
            ("Esc / q / Enter", "close"),
        ],
    },
    HelpSection {
        title: "Dependencies (a)",
        keys: &[
            ("type", "filter by key, title"),
            ("↑ / ↓", "choose item"),
            ("Space", "add / remove the dependency, saved at once"),
            ("Backspace / Ctrl-U", "delete character / clear"),
            ("Enter / Esc", "close"),
        ],
    },
    HelpSection {
        title: "Forms & pickers",
        keys: &[
            ("Tab / Shift-Tab", "next / previous field"),
            ("↑ / ↓  j / k", "choose option"),
            ("Enter / Space", "open / select / confirm"),
            ("← / →", "cycle option"),
            ("Esc", "cancel; twice to discard what you entered"),
        ],
    },
    HelpSection {
        title: "Filter mode (/)",
        keys: &[
            (
                "type",
                "filter by key, title, agent, label, description, ref",
            ),
            ("Backspace / Ctrl-U", "delete character / clear"),
            ("Enter / Esc", "end the input, keep the filter"),
        ],
    },
];

pub(super) fn draw_help(frame: &mut Frame, scroll: &Cell<u16>, area: Rect) -> bool {
    const KEY_WIDTH: usize = 18;

    let mut lines = Vec::new();
    for (index, section) in HELP_SECTIONS.iter().enumerate() {
        if index > 0 {
            lines.push(Line::from(""));
        }
        lines.push(Line::from(Span::styled(
            tr(section.title),
            Style::default().fg(accent()).add_modifier(Modifier::BOLD),
        )));
        for (key, description) in section.keys {
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    padded(tr(key), KEY_WIDTH),
                    Style::default().fg(accent()).add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::raw(tr(description).to_string()),
            ]));
        }
    }
    let total = lines.len() as u16;

    let width = (area.width.saturating_mul(84) / 100).clamp(1, 78);
    let height = total
        .saturating_add(2) // borders
        .min(area.height.saturating_sub(2))
        .min(area.height.saturating_mul(80) / 100)
        .max(6);
    let popup = centered_rect_fixed(width, height, area);
    clear_popup(frame, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("Help · key bindings")));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let max_scroll = total.saturating_sub(inner.height);
    let offset = keep_in_range(scroll, max_scroll);
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), inner);
    max_scroll > 0
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::footer_line;
    use crate::domain::Status;
    use crate::tui::app::{BoardView, Keymap};
    use crate::tui::ui::draw;
    use crate::tui::ui::i18n::{Locale, TEST_LOCALE};
    use crate::tui::ui::test_support::*;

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
                     • r Reload  • ? Help  • q Quit"
                )
            );
        }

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
    fn without_a_selected_item_the_footer_has_no_keys_for_one() {
        let mut view = view_of(Status::Review);
        view.selected_col = 0;
        assert_eq!(
            footer(&view, 200),
            "n New  • / Filter  • hjkl Navigate  • r Reload  • ? Help  • q Quit"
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
            assert!(row.next().is_some_and(|row| row.contains("  y  ")));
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
            "s Start  • m Move  • A Archive  • Esc Clear  • D Changes  • ? Help  • q Quit"
        );

        // Not all of them can start now.
        view.marked.insert("S-1".to_string());
        let line = footer(&view, 200);
        assert!(
            line.starts_with("m Move  • A Archive  • Esc Clear  • "),
            "{line}"
        );
        assert!(!line.contains("Start"), "{line}");

        view.items[1].archived_at = Some("2026-12-20T00:00:00Z".to_string());
        assert!(footer(&view, 200).starts_with("A Restore  • Esc Clear  • "));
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
        for (locale, clear_filter, clear_both) in [
            (Locale::En, "Esc Clear filter", "Esc Clear marks, filter"),
            (Locale::Zh, "Esc 清除过滤", "Esc 先清除标记，再清除过滤"),
        ] {
            TEST_LOCALE.set(Some(locale));
            for status in Status::BOARD {
                let mut view = view_of(status);
                view.filter = "render".to_string();
                assert!(view.selected_item().is_some());
                let line = footer(&view, 80);
                assert!(line.starts_with(&format!("{clear_filter}  • ")), "{line}");

                view.marked.insert("S-1".to_string());
                let line = footer(&view, 80);
                assert!(line.contains(&format!("  • {clear_both}  • ")), "{line}");
                view.marked.clear();

                // It is most needed when nothing matches.
                view.filter = "nomatch".to_string();
                let line = footer(&view, 80);
                assert!(line.starts_with(&format!("{clear_filter}  • ")), "{line}");

                // `Esc` ends the input first.
                view.filter_mode = true;
                assert!(!footer(&view, 200).contains("Esc"));
            }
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
    fn a_narrow_footer_keeps_what_matters_for_the_item() {
        for (locale, last, review) in [
            (
                Locale::En,
                "? Help  • q Quit",
                "D Changes  • w Rework  • v Agent review  • d Accept  • ? Help  • q Quit",
            ),
            (
                Locale::Zh,
                "? 帮助  • q 退出",
                "D 改动  • w 返工  • v 审核  • d 接受  • f 跳转  • p 消息  • ? 帮助  • q 退出",
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            for status in Status::BOARD {
                let view = view_of(status);
                for width in 16..=200 {
                    let line = footer_line(&view, width);
                    assert!(line.width() <= usize::from(width), "{width}: {line}");
                    assert!(line.to_string().ends_with(last), "{width}: {line}");
                }
                assert_eq!(footer(&view, 1), last);
            }
            // The usual width of a terminal.
            assert_eq!(footer(&view_of(Status::Review), 80), review);
        }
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

    #[test]
    fn renders_the_key_binding_help_overlay() {
        let backend = TestBackend::new(120, 70);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.help_open = true;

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
        assert!(rendered.contains("Help · key bindings"));
        assert!(rendered.contains("toggle this help"));
        assert!(rendered.contains("mark Done"));
        assert!(
            rendered.contains("start Ready item"),
            "help should list the start key: {rendered}"
        );
        assert!(rendered.contains("jump to the item's agent, tab or worktree"));
    }
}
