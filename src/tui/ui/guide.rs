//! What the board says in place of its cards while there are none: how to begin, or
//! that the filter hides them.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Padding, Paragraph};

use super::help::key_label;
use super::i18n::{fill, tr};
use super::theme::{accent, muted_border};
use super::wrap::wrapped;
use super::{centered_rect_fixed, clear_popup};
use crate::tui::app::{BoardView, KeyAction, NoCards};

/// `areas` are those of the columns, across which this is centred.
pub(super) fn draw_guide(frame: &mut Frame, view: &BoardView, areas: &[Rect]) {
    let Some(reason) = view.no_cards() else {
        return;
    };
    let Some(area) = areas.iter().copied().reduce(Rect::union) else {
        return;
    };
    let (title, lines) = guide(view, reason);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(muted_border()))
        .padding(Padding::horizontal(1))
        .title(Line::styled(title, Modifier::BOLD));
    // What the border and the padding take.
    let around = 4;
    let longest = lines.iter().map(Line::width).max().unwrap_or_default();
    let width = longest.min(usize::from(area.width.saturating_sub(around)));
    let lines = wrapped(lines, width);
    let popup = centered_rect_fixed(width as u16 + around, lines.len() as u16 + 2, area);
    clear_popup(frame, popup);
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

fn guide(view: &BoardView, reason: NoCards) -> (&'static str, Vec<Line<'static>>) {
    let mut lines = Vec::new();
    match reason {
        NoCards::NoItems => {
            // A sprint that is over takes no new item.
            if !view.read_only() && view.offers(KeyAction::NewItem) {
                lines.push(key_line(
                    view,
                    "Press {} to create an item",
                    KeyAction::NewItem,
                ));
            }
            if view.joined.is_none() {
                lines.push(key_line(
                    view,
                    "Press {} to plan a sprint with the planner",
                    KeyAction::Planner,
                ));
            }
            lines.push(key_line(view, "Press {} to see all keys", KeyAction::Help));
            (tr(" No items yet "), lines)
        }
        NoCards::NoCopy => {
            let machine = view.joined.iter();
            let machine = machine.map(|joined| view.display_name(&joined.main_machine));
            let machine: Vec<&str> = machine.collect();
            lines.push(Line::from(fill(
                "The board appears here once {} has sent its first copy",
                &machine,
            )));
            (tr(" No copy yet "), lines)
        }
        NoCards::Filtered => {
            lines.push(Line::from(tr("No item in this view matches the filter")));
            // While the filter is being typed, the key is a part of it.
            if !view.filter_mode {
                lines.push(key_line(
                    view,
                    "Press {} to clear the filter",
                    KeyAction::ClearFilter,
                ));
            }
            (tr(" Filter "), lines)
        }
    }
}

/// `template` with the key of `action`, as the human has bound it, for its `{}`.
fn key_line(view: &BoardView, template: &'static str, action: KeyAction) -> Line<'static> {
    let text = tr(template);
    let (before, after) = text.split_once("{}").unwrap_or((text, ""));
    let key = Style::default().fg(accent()).add_modifier(Modifier::BOLD);
    Line::from(vec![
        Span::raw(before),
        Span::styled(key_label(view, action), key),
        Span::raw(after),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{Sprint, SprintState};
    use crate::tui::app::{Keymap, Modal, SprintView};
    use crate::tui::ui::draw;
    use crate::tui::ui::i18n::{Locale, TEST_LOCALE};
    use crate::tui::ui::modal_hints::tests::{MODALS, open};
    use crate::tui::ui::test_support::*;

    fn new_board() -> BoardView {
        BoardView {
            items: Vec::new(),
            no_items: true,
            ..sample_view()
        }
    }

    fn filtered() -> BoardView {
        BoardView {
            filter: "nomatch".to_string(),
            ..sample_view()
        }
    }

    /// The title of the guide and its rows. Empty if it is not on the screen.
    fn guide_in(view: &BoardView, width: u16, height: u16) -> Vec<String> {
        let cells = screen_cells(width, height, |frame| draw(frame, view));
        let corner = |row: &Vec<String>| row.iter().position(|cell| cell == "╭");
        let Some((top, left)) = (0..)
            .zip(&cells)
            .find_map(|(y, row)| Some((y, corner(row)?)))
        else {
            return Vec::new();
        };
        let right = cells[top].iter().position(|cell| cell == "╮");
        let right = right.expect("the whole upper border");
        let title = cells[top][left + 1..right].concat();
        let mut guide = vec![title.trim_matches(['─', ' ']).to_string()];
        for row in &cells[top + 1..] {
            if row[left] == "╰" {
                assert_eq!(row[right], "╯", "{width}x{height}");
                return guide;
            }
            assert_eq!((&*row[left], &*row[right]), ("│", "│"), "{width}x{height}");
            guide.push(row[left + 1..right].concat().trim().to_string());
        }
        panic!("no lower border at {width}x{height}");
    }

    fn bound(keys: &[(&str, &str)]) -> Keymap {
        let keys = keys
            .iter()
            .map(|(name, key)| (name.to_string(), key.to_string()));
        Keymap::from_config(&keys.collect())
    }

    #[test]
    fn a_new_board_says_how_to_begin() {
        for (locale, keys, expected) in [
            (
                Locale::En,
                bound(&[]),
                [
                    "No items yet",
                    "Press n to create an item",
                    "Press G to plan a sprint with the planner",
                    "Press ? to see all keys",
                ],
            ),
            (
                Locale::Zh,
                bound(&[]),
                [
                    "还没有工作项",
                    "按 n 新建工作项",
                    "按 G 和规划器一起规划冲刺",
                    "按 ? 查看所有按键",
                ],
            ),
            (
                Locale::En,
                bound(&[
                    ("new_item", "N"),
                    ("planner", "+"),
                    ("mark", "x"),
                    ("help", " "),
                ]),
                [
                    "No items yet",
                    "Press N to create an item",
                    "Press + to plan a sprint with the planner",
                    "Press Space to see all keys",
                ],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = new_board();
            view.keymap = keys;
            for show_details in [false, true] {
                view.show_details = show_details;
                for (width, height) in [(80, 24), (200, 50)] {
                    assert_eq!(guide_in(&view, width, height), expected);
                }
            }
        }
    }

    #[test]
    fn it_goes_with_the_first_item() {
        assert!(guide_in(&sample_view(), 80, 24).is_empty());
        // The board has items that this view lacks.
        let view = BoardView {
            no_items: false,
            ..new_board()
        };
        assert!(guide_in(&view, 80, 24).is_empty());
    }

    #[test]
    fn a_filter_without_a_match_says_so() {
        for (locale, expected) in [
            (
                Locale::En,
                [
                    "Filter",
                    "No item in this view matches the filter",
                    "Press z to clear the filter",
                ],
            ),
            (
                Locale::Zh,
                [
                    "过滤",
                    "当前视图里没有匹配过滤条件的工作项",
                    "按 z 清除过滤",
                ],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = filtered();
            view.keymap = bound(&[("clear_filter", "z")]);
            assert_eq!(guide_in(&view, 80, 24), expected);
            // A `z` would become a part of it.
            view.filter_mode = true;
            assert_eq!(guide_in(&view, 80, 24), expected[..2]);
            view.filter = "render".to_string();
            assert!(guide_in(&view, 80, 24).is_empty());
        }
    }

    #[test]
    fn a_closed_sprint_does_not_offer_a_new_item() {
        let mut view = new_board();
        view.sprints = vec![Sprint {
            state: SprintState::Closed,
            ..burndown_sprint()
        }];
        view.sprint_view = SprintView::Sprint(1);
        let rows = guide_in(&view, 80, 24);
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert!(rows[1].starts_with("Press G "), "{rows:?}");
    }

    #[test]
    fn a_narrow_board_still_has_all_of_it() {
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            for view in [new_board(), filtered()] {
                let text = |width| guide_in(&view, width, 40)[1..].concat().replace(' ', "");
                let whole = text(200);
                for width in 24..200 {
                    assert_eq!(text(width), whole, "{width}");
                }
            }
        }
    }

    #[test]
    fn a_tiny_window_is_no_problem() {
        for view in [new_board(), filtered()] {
            for (width, height) in (1..30).flat_map(|width| [(width, 1), (width, 7), (width, 12)]) {
                screen_cells(width, height, |frame| draw(frame, &view));
            }
        }
    }

    /// Its keys belong to the board, which does not get them then.
    #[test]
    fn an_overlay_takes_its_place() {
        for modal in MODALS {
            let mut view = sample_view();
            open(&mut view, modal);
            view.items.clear();
            view.no_items = true;
            let cells = screen_cells(120, 40, |frame| draw(frame, &view));
            let is_there = cells
                .iter()
                .any(|row| row.concat().contains("No items yet"));
            assert!(!is_there, "{modal:?}");
        }
        assert!(MODALS.contains(&Modal::Help));
    }
}
