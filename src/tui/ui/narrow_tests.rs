//! The board in windows that are too narrow for all of its columns.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use super::board::board_layout;
use super::draw;
use super::i18n::{Locale, TEST_LOCALE, tr};
use super::test_support::*;
use crate::domain::{Difficulty, Status};
use crate::tui::app::test_support::test_app;
use crate::tui::app::{App, BoardColumn, BoardView, Target};
use crate::tui::input::Came;

const LOW: Rect = Rect::new(0, 0, 34, 12);
const SMALL: Rect = Rect::new(0, 0, 40, 12);
const MEDIUM: Rect = Rect::new(0, 0, 60, 20);
const USUAL: Rect = Rect::new(0, 0, 80, 24);

const BACKLOG: usize = 0;
const REVIEW: usize = 4;
const DONE: usize = 5;

/// How many items each column has, with Cancelled and Archived at the end.
const COUNTS: [usize; 8] = [12, 5, 3, 1, 4, 40, 2, 7];

/// A board with six columns, or eight, and keys from S-100 on. Every other item has a mark.
fn board(columns: usize) -> BoardView {
    let mut view = sample_view();
    let template = view.items.remove(0);
    (view.show_cancelled, view.show_archived) = (columns > 6, columns > 7);
    view.status = Default::default();
    for (column, count) in view.columns().into_iter().zip(COUNTS) {
        for row in 0..count {
            let id = 100 + view.items.len() as i64;
            let mut item = template.clone();
            (item.id, item.key) = (id, format!("S-{id}"));
            item.goal_item = row % 2 == 0;
            match column {
                BoardColumn::Status(status) => item.status = status,
                BoardColumn::Archived => {
                    item.status = Status::Done;
                    item.archived_at = Some("2026-12-20T00:00:00Z".to_string());
                }
            }
            view.items.push(item);
        }
    }
    view
}

/// The places of the columns on the screen.
fn visible(view: &BoardView) -> Vec<usize> {
    let columns = view.visible_columns().into_iter();
    columns.map(|(index, _)| index).collect()
}

fn rows(view: &BoardView, screen: Rect) -> Vec<String> {
    let cells = screen_cells(screen.width, screen.height, |frame| draw(frame, view));
    cells.iter().map(|row| row.concat()).collect()
}

/// Whether the arrow is at this key, with or without a mark between them.
fn is_selected_on(screen: &str, key: &str) -> bool {
    let gaps = [" ", "✓", "⛓", "◎"].into_iter();
    gaps.map(|gap| format!("▸{gap}{key}"))
        .any(|heading| screen.contains(&heading))
}

/// A board in a window of this size, and a hand on its keys and its mouse.
struct Desk {
    app: App,
    screen: Rect,
    now: Instant,
}

impl Desk {
    fn new(view: BoardView, screen: Rect) -> Self {
        let mut app = test_app();
        app.view = view;
        let desk = Self {
            app,
            screen,
            now: Instant::now(),
        };
        desk.draw();
        desk
    }

    fn draw(&self) -> Vec<String> {
        rows(&self.app.view, self.screen)
    }

    fn press(&mut self, code: KeyCode) {
        self.app.handle_key(code, KeyModifiers::NONE);
        self.draw();
    }

    /// The columns on the screen after each of these keys.
    fn after(&mut self, keys: &str) -> Vec<Vec<usize>> {
        let after = |key| {
            self.press(KeyCode::Char(key));
            visible(&self.app.view)
        };
        keys.chars().map(after).collect()
    }

    fn mouse(&mut self, kind: MouseEventKind, (column, row): (u16, u16), later: u64) -> bool {
        self.now += Duration::from_millis(later);
        let mouse = MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        };
        let came = Came {
            after: self.now,
            read: self.now,
        };
        let changed = self.app.handle_mouse(mouse, came, self.screen);
        self.draw();
        changed
    }

    /// Click `later` than the last time, in milliseconds.
    fn click(&mut self, at: (u16, u16), later: u64) -> bool {
        self.mouse(MouseEventKind::Down(MouseButton::Left), at, later)
    }

    /// The cells that a click hits `target` in.
    fn cells(&self, target: Target) -> Vec<(u16, u16)> {
        let targets = self.app.view.targets.borrow();
        let cells = self.screen.positions().map(|at| (at.x, at.y));
        let is_hit = |at: &(u16, u16)| targets.at(at.0, at.1) == Some(target);
        cells.filter(is_hit).collect()
    }

    /// The column with the selection, and nothing else than the board is on the screen.
    fn selected(&self) -> usize {
        assert!(self.app.view.open_modals().is_empty());
        let selected = self.app.view.selected_col;
        assert!(visible(&self.app.view).contains(&selected), "{selected}");
        selected
    }
}

/// What 80 columns showed before narrower windows began to hide some.
#[test]
fn a_usual_window_shows_all_six_columns_as_ever() {
    let desk = Desk::new(board(6), USUAL);
    let shown = desk.draw();
    let top = [
        "┌Backl… (12)┐┌ Ready (5) ─┐┌In Pro… (3)┐┌Blocked (1)┐┌ Review (4) ┐┌ Done (40) ┐",
        "│▸ S-100 ◎  ││  S-112 ◎ P2││  S-117 ◎  ││  S-120 ◎  ││  S-121 ◎ P2││  S-125 ◎  │",
        "│    task   ││    task    ││    task   ││    task   ││    task    ││    task   │",
        "│    render…││    render …││    render…││    render…││    render …││    render…│",
        "│  S-101 P2 ││  S-113 3·P2││    ───────││           ││    ────────││  S-126 P2 │",
    ];
    assert_eq!(shown[3..8], top);
    let bottom = "└────── ↓ 6 ┘└────────────┘└───────────┘└───────────┘└────────────┘└───── ↓ 34 ┘";
    assert_eq!(shown[22], bottom);

    for width in [54, 80, 120, 200] {
        let view = board(6);
        let layout = board_layout(&view, Rect::new(0, 0, width, 24));
        assert_eq!(visible(&view), [0, 1, 2, 3, 4, 5], "{width}");
        assert!(view.hidden_columns().is_empty(), "{width}");
        assert!(layout.arrows.iter().all(|area| area.is_empty()), "{width}");
        let left = layout.columns.iter().map(|area| area.x);
        let sixth = |column| f64::from(width) * f64::from(column) / 6.0;
        let even = (0..6).map(|column| sixth(column).round() as u16);
        assert!(left.eq(even), "{width}: {:?}", layout.columns);
    }
}

#[test]
fn keys_and_numbers_are_whole_in_every_window() {
    for locale in [Locale::En, Locale::Zh] {
        TEST_LOCALE.set(Some(locale));
        for (screen, columns) in [LOW, SMALL, MEDIUM, USUAL]
            .into_iter()
            .flat_map(|screen| [(screen, 6), (screen, 8)])
        {
            for selected in 0..columns {
                for is_expanded in [false, true] {
                    let case = format!("{locale:?} {screen} {columns} {selected} {is_expanded}");
                    let mut view = board(columns);
                    // Marks that have no room must not cost a part of the key.
                    view.items[0].difficulty = Some(Difficulty::Hard);
                    view.marked.insert("S-100".to_string());
                    view.select_column(selected);
                    if is_expanded {
                        view.toggle_expand();
                    }
                    assert_whole(&view, screen, &case);
                    assert!(visible(&view).contains(&selected), "{case}");
                    assert_eq!(view.is_expanded(selected), is_expanded, "{case}");
                }
            }
        }
    }
}

/// Each column has the number of its items in its title, and each card its key.
#[track_caller]
fn assert_whole(view: &BoardView, screen: Rect, case: &str) {
    let cells = screen_cells(screen.width, screen.height, |frame| draw(frame, view));
    let text = |y: u16, area: Rect| {
        let inner = usize::from(area.x + 1)..usize::from(area.right() - 1);
        cells[usize::from(y)][inner].concat()
    };
    let targets = view.targets.borrow();
    let layout = board_layout(view, screen);
    let columns = view.visible_columns();
    assert_eq!(columns.len(), layout.columns.len(), "{case}");
    let mut names = Vec::new();
    for ((index, column), area) in columns.into_iter().zip(layout.columns) {
        let title = text(area.y, area);
        let count = format!("({})", COUNTS[index]);
        let (name, _) = title.split_once(&count).expect(case);
        // It says of which column, and not only how many items.
        let name = name.trim().trim_end_matches('…').to_string();
        assert!(!name.is_empty(), "{case}: {title}");
        for other in view.columns().into_iter().filter(|other| *other != column) {
            let other = tr(other.label());
            assert!(!other.starts_with(&name), "{case}: {title}, {other}");
        }
        assert!(!names.contains(&name), "{case}: {title}");
        names.push(name);

        let items = view.items_in_column(index);
        let mut cards = 0;
        let mut last = None;
        for y in area.y + 1..area.bottom() - 1 {
            let Some(Target::Card(_, row)) = targets.at(area.x + 1, y) else {
                continue;
            };
            if last.replace(row) == Some(row) {
                continue;
            }
            cards += 1;
            let heading = text(y, area);
            let (gutter, key) = heading.split_at(heading.char_indices().nth(2).unwrap().0);
            let is_selected = (index, row) == (view.selected_col, view.selected_row);
            let arrow = if is_selected { '▸' } else { ' ' };
            assert!(gutter.starts_with(arrow), "{case}: {heading}");
            let key = key.split(' ').next();
            assert_eq!(key, Some(items[row].key.as_str()), "{case}: {heading}");
            let is_marked = view.marked.contains(&items[row].key);
            assert_eq!(heading.contains('✓'), is_marked, "{case}: {heading}");
        }
        assert!(cards > 0, "{case}");
    }
}

/// Before an action on all marked items, the board has to say which ones these are.
#[test]
fn a_marked_card_says_so_in_a_very_narrow_column() {
    for screen in [LOW, SMALL] {
        for row in [0, 1] {
            let case = format!("{screen} {row}");
            let mut view = board(6);
            view.items
                .iter_mut()
                .for_each(|item| item.goal_item = false);
            view.select(BACKLOG, row);
            let before = rows(&view, screen);
            view.marked.insert("S-100".to_string());
            view.marked.insert("S-112".to_string());
            let marked = rows(&view, screen);
            // Nothing else changes below the header, so no key has moved.
            let (arrow, other) = if row == 0 { ('▸', ' ') } else { (' ', '▸') };
            let heading = &marked[4];
            let start = format!("  │{arrow}✓S-100");
            assert!(heading.starts_with(&start), "{case}: {heading}");
            assert!(heading.contains("│ ✓S-112"), "{case}: {heading}");
            assert_eq!(heading.replace('✓', " "), before[4], "{case}");
            assert_eq!(marked[3], before[3], "{case}");
            // The last row has the keys for what is marked.
            assert_eq!(marked[5..11], before[5..11], "{case}");
            let next = format!("{other} S-101");
            assert!(marked.concat().contains(&next), "{case}");
        }
    }
}

/// As it was before very narrow columns had a mark at another place.
#[test]
fn marks_with_room_behind_the_key_stay_there() {
    for (locale, expected) in [
        (
            Locale::En,
            [
                "┌Backl… (12)┐┌ Ready (5) ─┐┌In Pro… (3)┐┌Blocked (1)┐┌ Review (4) ┐┌ Done (40) ┐",
                "│▸ S-100 ✓ …││  S-112 ◎ P2││  S-117 ◎  ││  S-120 ◎  ││  S-121 ◎ P2││  S-125 ◎  │",
                "│  S-101 ✓ ⛓││  S-113 ✓ P2││    ───────││           ││    ────────││  S-126 P2 │",
                "│  S-103 ✓  ││  S-115 3·P2││    task   ││           ││    task    ││  S-128 P2 │",
            ],
        ),
        (
            Locale::Zh,
            [
                "┌ 待办 (12) ┐┌ 就绪 (5) ──┐┌进行中 (3)─┐┌ 阻塞 (1) ─┐┌ 评审 (4) ──┐┌ 完成 (40) ┐",
                "│▸ S-100 ✓ …││  S-112 ◎ P2││  S-117 ◎  ││  S-120 ◎  ││  S-121 ◎ P2││  S-125 ◎  │",
                "│  S-101 ✓ ⛓││  S-113 ✓ P2││    ───────││           ││    ────────││  S-126 P2 │",
                "│  S-103 ✓  ││  S-115 3·P2││    任务   ││           ││    任务    ││  S-128 P2 │",
            ],
        ),
    ] {
        TEST_LOCALE.set(Some(locale));
        let mut view = board(6);
        for key in ["S-100", "S-101", "S-103", "S-113", "S-114"] {
            view.marked.insert(key.to_string());
        }
        view.dependencies.insert(101, vec![102]);
        view.items[0].difficulty = Some(Difficulty::Hard);
        let shown = rows(&view, USUAL);
        for row in expected {
            assert!(shown.iter().any(|shown| shown == row), "{row}: {shown:#?}");
        }
    }
}

#[test]
fn similar_columns_have_different_titles_in_a_narrow_window() {
    for (locale, screen, columns, selected, titles) in [
        (
            Locale::En,
            SMALL,
            6,
            BACKLOG,
            "Bac(12) Rdy (5) In… (3) Bl… (1)",
        ),
        (
            Locale::En,
            SMALL,
            6,
            DONE,
            "In… (3) Bl… (1) Rev (4) D… (40)",
        ),
        (Locale::En, LOW, 6, REVIEW, "In … (3) Blo… (1) Rev… (4)"),
        (
            Locale::Zh,
            SMALL,
            6,
            BACKLOG,
            "待办 (12) 就绪 (5) 进行中 (3)",
        ),
        (Locale::Zh, LOW, 6, REVIEW, "进… (3) 阻塞 (1) 评审 (4)"),
        (Locale::Zh, LOW, 8, 7, "完… (40) 取消 (2) 归档 (7)"),
    ] {
        TEST_LOCALE.set(Some(locale));
        let mut view = board(columns);
        view.select_column(selected);
        let top = rows(&view, screen).swap_remove(3);
        let shown = top.split(['┌', '┐', '─']).map(str::trim);
        let shown: Vec<_> = shown.filter(|title| !title.is_empty()).collect();
        assert_eq!(shown.join(" "), titles, "{locale:?} {screen}");
    }
}

#[test]
fn the_columns_move_only_when_the_selection_leaves_them() {
    let mut desk = Desk::new(board(6), LOW);
    assert_eq!(visible(&desk.app.view), [0, 1, 2]);
    let way = desk.after("lllll");
    let first = [[0, 1, 2], [0, 1, 2], [1, 2, 3], [2, 3, 4], [3, 4, 5]];
    assert_eq!(way, first);
    // On the way back they stay until it gets to the other end.
    let way = desk.after("hhhhh");
    let back = [[3, 4, 5], [3, 4, 5], [2, 3, 4], [1, 2, 3], [0, 1, 2]];
    assert_eq!(way, back);
    // To and fro within them.
    desk.after("lll");
    assert_eq!(desk.after("hlhhll"), [[1, 2, 3]; 6]);

    let mut desk = Desk::new(board(6), SMALL);
    let way = desk.after("lllllhhhh");
    let shown = [0, 0, 0, 1, 2, 2, 2, 2, 1].map(|first| [first, first + 1, first + 2, first + 3]);
    assert_eq!(way, shown);
}

#[test]
fn what_is_found_in_a_hidden_column_is_shown() {
    let mut view = board(6);
    let turns = ["S-101", "S-121", "S-125"];
    view.your_turns = turns.map(str::to_string).into();
    let mut desk = Desk::new(view, LOW);
    for (key, columns) in [
        ("S-101", [0, 1, 2]),
        ("S-121", [2, 3, 4]),
        ("S-125", [3, 4, 5]),
        ("S-101", [0, 1, 2]),
    ] {
        desk.press(KeyCode::Char('y'));
        let item = desk.app.view.selected_item().expect("an item");
        assert_eq!(item.key, key);
        assert_eq!(visible(&desk.app.view), columns, "{key}");
        let is_there = is_selected_on(&desk.draw().concat(), key);
        assert!(is_there, "{key}");
    }

    // The filter: first to an item on the right, then to one that is on the screen already.
    desk.after("/");
    desk.app.handle_paste("S-122");
    desk.draw();
    assert_eq!(desk.selected(), REVIEW);
    assert_eq!(visible(&desk.app.view), [2, 3, 4]);
    desk.press(KeyCode::Enter);
    desk.after("/");
    desk.app.handle_paste("S-118");
    desk.draw();
    assert_eq!(visible(&desk.app.view), [2, 3, 4]);
    // Nothing is found, so the selection is back where it was. The numbers in the titles are
    // shorter now, but that does not make room for more columns.
    desk.app.handle_paste("x");
    desk.draw();
    assert_eq!(visible(&desk.app.view), [2, 3, 4]);
    assert!(desk.draw()[3].contains("(0)"));
}

/// What it leaves would have room for all six columns here.
#[test]
fn a_filter_makes_no_room_for_more_columns() {
    let screen = Rect::new(0, 0, 49, 12);
    let mut desk = Desk::new(board(6), screen);
    assert_eq!(visible(&desk.app.view), [0, 1, 2, 3, 4]);
    desk.after("/");
    for text in ["S-10", "5", "x"] {
        desk.app.handle_paste(text);
        desk.draw();
        assert_eq!(visible(&desk.app.view), [0, 1, 2, 3, 4], "{text}");
    }
}

#[test]
fn taps_alone_lead_to_every_column() {
    // Slower and faster than a double click.
    for (later, columns) in [(1000, 6), (200, 6), (1000, 8), (200, 8)] {
        for (screen, is_expanded) in [LOW, SMALL, MEDIUM]
            .into_iter()
            .flat_map(|screen| [(screen, false), (screen, true)])
        {
            let case = format!("{screen} {columns} {is_expanded} {later} ms");
            let mut view = board(columns);
            if is_expanded {
                view.toggle_expand();
            }
            let mut desk = Desk::new(view, screen);
            for (step, end) in [(1, columns - 1), (-1, BACKLOG)] {
                while let Some(hidden) = desk.app.view.hidden_beside(step) {
                    // In a window with room for all, an expanded column has its neighbours to
                    // click on.
                    let arrow = desk.cells(Target::Arrow(step));
                    let Some(at) = arrow.get(arrow.len() / 2).copied() else {
                        assert!(is_expanded && screen == MEDIUM && columns == 6, "{case}");
                        break;
                    };
                    assert!(desk.click(at, later), "{case}");
                    assert_eq!(desk.selected(), hidden, "{case}");
                    assert_eq!(desk.app.view.is_expanded(hidden), is_expanded, "{case}");
                }
                if screen == MEDIUM && columns == 6 {
                    continue;
                }
                assert_eq!(desk.selected(), end, "{case}");
                // There is nothing more on this side, however often somebody taps there.
                assert_eq!(desk.cells(Target::Arrow(step)), [], "{case}");
                let side = if step > 0 { screen.width - 1 } else { 0 };
                for _ in 0..3 {
                    assert!(!desk.click((side, 7), later), "{case}");
                    assert_eq!(desk.selected(), end, "{case}");
                }
            }
        }
    }
}

/// They are wide and high enough for a finger, and take nothing from the columns.
#[test]
fn the_arrows_are_beside_the_columns() {
    for locale in [Locale::En, Locale::Zh] {
        TEST_LOCALE.set(Some(locale));
        for screen in [LOW, SMALL] {
            let mut view = board(6);
            view.select_column(REVIEW);
            let desk = Desk::new(view, screen);
            let layout = board_layout(&desk.app.view, screen);
            let middle = usize::from(3 + (screen.height - 4) / 2);
            let row = &desk.draw()[middle];
            assert!(row.starts_with("‹ │") && row.ends_with("│ ›"), "{row}");
            for (step, area) in [(-1, layout.arrows[0]), (1, layout.arrows[1])] {
                assert_eq!((area.width, area.height), (2, screen.height - 4));
                let cells = area.positions().map(|at| (at.x, at.y));
                let cells: Vec<_> = cells.collect();
                assert_eq!(
                    desk.cells(Target::Arrow(step)),
                    cells,
                    "{locale:?} {screen}"
                );
            }
        }
    }
}

#[test]
fn the_columns_stay_between_two_clicks() {
    let mut view = board(6);
    view.select_column(REVIEW);
    let mut desk = Desk::new(view, LOW);
    assert_eq!(visible(&desk.app.view), [2, 3, 4]);
    for column in [2, 3, REVIEW] {
        let at = desk.cells(Target::Card(column, 0))[0];
        desk.click(at, 1000);
        assert_eq!(visible(&desk.app.view), [2, 3, 4], "{column}");
        assert_eq!(desk.app.view.expanded_column(), None, "{column}");
        desk.click(at, 100);
        assert!(desk.app.view.is_expanded(column), "{column}");
        desk.press(KeyCode::Char('z'));
        assert_eq!(visible(&desk.app.view), [2, 3, 4], "{column}");
    }
}

#[test]
fn an_expanded_column_keeps_the_neighbours_that_have_room() {
    let widths = |view: &BoardView, screen| -> Vec<u16> {
        let columns = board_layout(view, screen).columns;
        columns.iter().map(|area| area.width).collect()
    };
    let expanded = |column: usize| {
        let mut view = board(6);
        view.select_column(column);
        view.toggle_expand();
        view
    };
    // As wide as without an expanded one, as in every wider window.
    assert_eq!(widths(&expanded(2), MEDIUM), [10, 40, 10]);
    for (width, column, shown, expected) in [
        (54, 2, vec![1, 2, 3], vec![9, 36, 9]),
        // A column does not get narrower than what it needs.
        (53, 2, vec![1, 2, 3], vec![9, 31, 9]),
        (40, 0, vec![0, 1, 2], vec![18, 9, 9]),
        (40, 2, vec![1, 2, 3], vec![9, 18, 9]),
        (40, 5, vec![3, 4, 5], vec![9, 9, 18]),
        (39, 0, vec![0, 1], vec![26, 9]),
        (34, 2, vec![1, 2], vec![9, 21]),
        (34, 5, vec![4, 5], vec![9, 21]),
        (30, 2, vec![2], vec![26]),
        (12, 2, vec![2], vec![10]),
        (9, 2, vec![2], vec![9]),
    ] {
        let view = expanded(column);
        let case = format!("{width} {column}");
        assert_eq!(
            widths(&view, Rect::new(0, 0, width, 12)),
            expected,
            "{case}"
        );
        assert_eq!(visible(&view), shown, "{case}");
    }
}

#[test]
fn an_expanded_column_moves_the_others_as_little_as_it_can() {
    let mut view = board(6);
    view.select_column(3);
    let mut desk = Desk::new(view, LOW);
    assert_eq!(visible(&desk.app.view), [1, 2, 3]);
    let way = desk.after("zllhhhlz");
    let with_expanded = [
        vec![2, 3],
        vec![3, 4],
        vec![4, 5],
        vec![4, 5],
        vec![3, 4],
        vec![2, 3],
        vec![2, 3],
    ];
    assert_eq!(way[..7], with_expanded);
    // All are back at the places that they had before.
    assert_eq!(way[7], [1, 2, 3]);
    assert_eq!(desk.selected(), 3);

    // A click on the neighbour expands that one, and nothing moves.
    desk.after("z");
    let at = desk.cells(Target::Column(2))[0];
    desk.click(at, 1000);
    assert!(desk.app.view.is_expanded(2));
    assert_eq!(visible(&desk.app.view), [2, 3]);
}

/// A filter can select an item in a neighbour of the expanded column.
#[test]
fn the_selection_stays_on_the_screen_when_the_window_gets_narrower() {
    let mut view = board(6);
    view.toggle_expand();
    view.select(2, 1);
    rows(&view, USUAL);
    assert_eq!(visible(&view), [0, 1, 2]);
    assert!(view.is_expanded(BACKLOG));
    for (screen, shown) in [(LOW, vec![1, 2]), (Rect::new(0, 0, 20, 12), vec![2])] {
        rows(&view, screen);
        assert_eq!(visible(&view), shown, "{screen}");
        assert!(view.is_expanded(2), "{screen}");
    }
    rows(&view, USUAL);
    assert_eq!(visible(&view), [0, 1, 2]);
    assert!(view.is_expanded(BACKLOG));
}

#[test]
fn a_wide_window_in_between_moves_nothing() {
    let mut view = board(6);
    view.select_column(DONE);
    rows(&view, LOW);
    view.select_column(3);
    rows(&view, LOW);
    assert_eq!(visible(&view), [3, 4, 5]);
    rows(&view, USUAL);
    assert_eq!(visible(&view), [0, 1, 2, 3, 4, 5]);
    rows(&view, LOW);
    assert_eq!(visible(&view), [3, 4, 5]);
}

#[test]
fn a_window_without_room_for_a_column_shows_the_selected_one() {
    for (width, height) in (1..18).flat_map(|width| [(width, 12), (width, 3)]) {
        for column in 0..6 {
            let mut view = board(6);
            view.select_column(column);
            rows(&view, Rect::new(0, 0, width, height));
            assert_eq!(visible(&view), [column], "{width}");
            if (9..18).contains(&width) && height == 12 {
                let case = format!("{width} {column}");
                let shown = rows(&view, Rect::new(0, 0, width, height)).concat();
                let key = &view.selected_item().expect("an item").key;
                assert!(is_selected_on(&shown, key), "{case}: {shown}");
            }
        }
    }
}

#[test]
fn the_line_above_the_columns_names_the_hidden_ones() {
    for (locale, whole, short) in [
        (
            Locale::En,
            "hidden: Blocked 1 · Review 4 · Done 40  ·  65 items",
            "hidden: Blocked 1",
        ),
        (
            Locale::Zh,
            "已隐藏：阻塞 1 · 评审 4 · 完成 40  ·  65 项",
            "已隐藏：阻塞 1",
        ),
    ] {
        TEST_LOCALE.set(Some(locale));
        let mut view = board(6);
        rows(&view, LOW);
        assert_eq!(visible(&view), [0, 1, 2]);
        let line = |view: &BoardView, screen| rows(view, screen)[1].clone();
        let shown = line(&view, SMALL);
        // Blocked is on the screen of 40 columns in English, and the others are only counted.
        let has_blocked = visible(&view).contains(&3);
        assert_eq!(shown.contains(short), !has_blocked, "{shown}");
        let shown = line(&view, LOW);
        assert!(shown.contains(short), "{shown}");

        // Longer keys leave room for three columns only, also in this window.
        for item in &mut view.items {
            item.key = format!("S-123456789{}", item.id);
        }
        let shown = line(&view, Rect::new(0, 0, 60, 12));
        assert_eq!(visible(&view), [0, 1, 2]);
        assert!(shown.contains(whole), "{shown}");
    }
}

/// As over the header: an arrow is no column of its own.
#[test]
fn the_wheel_over_an_arrow_scrolls_the_selected_column() {
    let mut desk = Desk::new(board(6), LOW);
    let at = desk.cells(Target::Arrow(1))[0];
    assert!(desk.mouse(MouseEventKind::ScrollDown, at, 1000));
    assert_eq!(desk.selected(), BACKLOG);
    assert_eq!(desk.app.view.selected_row, 1);
    assert_eq!(visible(&desk.app.view), [0, 1, 2]);
}

/// Only what is on top can be clicked.
#[test]
fn an_overlay_covers_the_arrows() {
    let mut desk = Desk::new(board(6), LOW);
    assert!(!desk.cells(Target::Arrow(1)).is_empty());
    desk.press(KeyCode::Char('?'));
    assert!(desk.cells(Target::Arrow(1)).is_empty());
}
