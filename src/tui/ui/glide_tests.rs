//! Cards on their way to another column, frame by frame at given times.

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use ratatui::buffer::{Buffer, Cell, CellWidth};
use ratatui::layout::{Position, Rect};

use super::draw;
use super::i18n::in_chinese;
use super::test_support::{burndown_sprint, frame_buffer, sample_view, waits};
use super::theme::{in_every_theme, landed_bg, selection_bg};
use crate::domain::{AgentRole, Completion, Item, Status};
use crate::tui::app::{BoardColumn, BoardView, MovePicker, SprintView, Target};

/// Six columns of 20 cells each.
const SCREEN: Rect = Rect::new(0, 0, 120, 40);
/// When a card that sets out in the frame at 0 has arrived.
const ARRIVED: i64 = 450;
/// When it does not stand out any more.
const OVER: i64 = 1450;

fn at(ms: i64) -> Timestamp {
    let start: Timestamp = "2026-12-31T12:00:00Z".parse().expect("a time");
    start + SignedDuration::from_millis(ms)
}

/// S-1, S-2 and so on with these titles.
fn board(items: &[(Status, &str)]) -> BoardView {
    let mut view = sample_view();
    let item = view.items.remove(0);
    let items = (1..).zip(items).map(|(id, (status, title))| Item {
        id,
        key: format!("S-{id}"),
        title: title.to_string(),
        status: *status,
        ..item.clone()
    });
    view.items = items.collect();
    view.animations = true;
    view
}

/// Give all items what only the cards of an expanded column show.
fn tell_more(view: &mut BoardView) {
    for item in &mut view.items {
        item.description = Some("描述 of **what** to do，不会错位".repeat(9));
        item.acceptance = Some("- one\n- two".to_string());
        let report = Completion::Reported {
            event_id: 7,
            at: "2026-12-31T10:26:00Z".to_string(),
            summary: "完工报告 says what is done".repeat(9),
        };
        view.completions.insert(item.id, report);
    }
    view.refresh_card_more();
}

/// Have these items be in these columns, as after a reload.
fn move_items(view: &mut BoardView, moves: &[(i64, Status)]) {
    let mut items = view.items.clone();
    for (id, status) in moves {
        let item = items.iter_mut().find(|item| item.id == *id);
        item.expect("the item").status = *status;
    }
    view.refresh_items(items);
}

/// The board on a terminal that gets nothing but what differs from one frame to the next.
struct Film {
    view: BoardView,
    screen: Rect,
    last: Buffer,
    terminal: Buffer,
}

impl Film {
    /// Begins with a frame just before 0.
    fn new(view: BoardView, screen: Rect) -> Self {
        let mut film = Self {
            view,
            screen,
            last: Buffer::empty(screen),
            terminal: Buffer::empty(screen),
        };
        film.frame(-100);
        film
    }

    fn frame(&mut self, ms: i64) -> &Buffer {
        self.view.advance_to(at(ms));
        self.view.arrange();
        let next = frame_buffer(self.screen, |frame| draw(frame, &self.view));
        assert_no_half_characters(&next, ms);
        for (x, y, cell) in self.last.diff(&next) {
            write(&mut self.terminal, x, y, cell);
        }
        let mut fresh = Buffer::empty(self.screen);
        for (x, y, cell) in Buffer::empty(self.screen).diff(&next) {
            write(&mut fresh, x, y, cell);
        }
        assert_looks_like(&self.terminal, &fresh, ms);
        self.last = next;
        &self.last
    }

    /// Move the items just before the frame at `ms`.
    fn frame_after(&mut self, moves: &[(i64, Status)], ms: i64) -> &Buffer {
        move_items(&mut self.view, moves);
        self.frame(ms)
    }

    /// Nothing moves or stands out, and nothing is going to.
    #[track_caller]
    fn assert_still(&mut self) {
        let rest = at_rest(&mut self.view, self.screen);
        let differs = |at: &Position| self.last[*at] != rest[*at];
        let at = rest.area.positions().find(differs);
        assert_eq!(at.map(|at| (at, &self.last[at], &rest[at])), None);
        assert_eq!(self.view.next_frame(self.view.now), None);
    }

    fn landed(&self) -> Vec<i64> {
        let ids = self.view.items.iter().map(|item| item.id);
        ids.filter(|id| self.view.has_landed(*id)).collect()
    }
}

/// What a terminal does with a character: half of a wide one that it covers becomes a blank.
fn write(terminal: &mut Buffer, x: u16, y: u16, cell: &Cell) {
    let right = terminal.area.right();
    let is_wide = |terminal: &Buffer, x: u16| terminal[(x, y)].cell_width() > 1;
    if x > 0 && is_wide(terminal, x - 1) {
        terminal[(x - 1, y)].set_symbol(" ");
    }
    if cell.cell_width() > 1 {
        assert!(x + 1 < right, "{} beyond the screen", cell.symbol());
        let style = cell.style();
        terminal[(x + 1, y)].set_symbol(" ").set_style(style);
    }
    terminal[(x, y)] = cell.clone();
}

fn assert_no_half_characters(buffer: &Buffer, ms: i64) {
    for position in buffer.area.positions() {
        if buffer[position].cell_width() < 2 {
            continue;
        }
        let behind = Position {
            x: position.x + 1,
            ..position
        };
        let behind = buffer.cell(behind).map(Cell::symbol);
        assert_eq!(behind, Some(" "), "{ms} ms, {position:?}");
    }
}

/// The colour of a blank does not matter, but its background does.
fn assert_looks_like(terminal: &Buffer, fresh: &Buffer, ms: i64) {
    for position in fresh.area.positions() {
        let (is, wanted) = (&terminal[position], &fresh[position]);
        let place = format!("{ms} ms, {position:?}: {is:?}, not {wanted:?}");
        assert_eq!(is.symbol(), wanted.symbol(), "{place}");
        assert_eq!(is.bg, wanted.bg, "{place}");
        if is.symbol() != " " {
            assert_eq!(
                (is.fg, is.modifier),
                (wanted.fg, wanted.modifier),
                "{place}"
            );
        }
    }
}

/// The upper left corners of the cards on their way.
fn corners(buffer: &Buffer) -> Vec<(u16, u16)> {
    let positions = buffer.area.positions();
    let corners = positions.filter(|at| buffer[*at].symbol() == "┏");
    corners.map(|at| (at.x, at.y)).collect()
}

/// Where every `key` begins.
fn find(buffer: &Buffer, key: &str) -> Vec<(u16, u16)> {
    let positions = buffer.area.positions();
    let is_there = |at: &Position| {
        let row = (at.x..buffer.area.right()).map(|x| buffer[(x, at.y)].symbol());
        row.take(key.len()).collect::<String>() == key
    };
    let found = positions.filter(is_there);
    found.map(|at| (at.x, at.y)).collect()
}

/// What the board shows without animations. It goes on as if that had not been drawn.
fn at_rest(view: &mut BoardView, screen: Rect) -> Buffer {
    let before = (view.animations, view.motion.take());
    view.animations = false;
    let buffer = frame_buffer(screen, |frame| draw(frame, view));
    view.animations = before.0;
    view.motion.replace(before.1);
    buffer
}

const READY: usize = 1;
const IN_PROGRESS: usize = 2;
const REVIEW: usize = 4;

/// S-4 is the last of four cards in Ready, and Review has S-5.
fn four_and_one() -> BoardView {
    board(&[
        (Status::Ready, "a"),
        (Status::Ready, "b"),
        (Status::Ready, "c"),
        (Status::Ready, "glide"),
        (Status::Review, "d"),
    ])
}

/// The numbers are those that the demo comes to with which the user has agreed.
#[test]
fn a_card_glides_along_a_flat_curve_and_is_highlighted_where_it_lands() {
    let mut film = Film::new(four_and_one(), SCREEN);
    let agreed = [
        (0, (20, 9)),
        (50, (22, 8)),
        (100, (28, 6)),
        (150, (36, 4)),
        (200, (45, 2)),
        (250, (55, 1)),
        (300, (64, 1)),
        (350, (72, 2)),
        (400, (78, 3)),
    ];
    move_items(&mut film.view, &[(4, Status::Review)]);
    for (ms, (x, y)) in agreed {
        let frame = film.frame(ms);
        assert_eq!(corners(frame), [(x, y)], "{ms} ms");
        // It is nowhere else, and its place is free.
        assert_eq!(find(frame, "S-4"), [(x + 3, y + 1)], "{ms} ms");
        if ms <= 300 {
            assert_eq!(find(frame, "S-5"), [(83, 7)], "{ms} ms");
        }
        assert!(film.landed().is_empty(), "{ms} ms");
    }

    for ms in [ARRIVED, OVER - 1] {
        let frame = film.frame(ms).clone();
        assert_eq!(corners(&frame), [], "{ms} ms");
        assert_eq!(find(&frame, "S-4"), [(83, 4)], "{ms} ms");
        assert_eq!(film.landed(), [4], "{ms} ms");
        for y in 3..9 {
            let is_landed = (4..7).contains(&y);
            for x in [80, 99] {
                assert_eq!(
                    frame[(x, y)].symbol() == "┃",
                    is_landed,
                    "{ms} ms, {x}, {y}"
                );
            }
            let has_background = frame[(90, y)].bg == landed_bg();
            assert_eq!(has_background, is_landed, "{ms} ms, {y}");
        }
    }
    film.frame(OVER);
    film.assert_still();
}

/// On a slow computer there are fewer frames, but it does not take longer.
#[test]
fn the_time_decides_and_not_the_number_of_frames() {
    let mut film = Film::new(four_and_one(), SCREEN);
    film.frame_after(&[(4, Status::Review)], 0);
    assert_eq!(corners(film.frame(300)), [(64, 1)]);
    film.frame(700);
    assert_eq!(film.landed(), [4]);
    film.frame(OVER);
    film.assert_still();

    film.frame_after(&[(4, Status::Done)], 2000);
    film.frame(2000 + OVER);
    film.assert_still();
}

#[test]
fn only_a_board_with_a_card_on_its_way_has_to_be_drawn_more_often() {
    let mut film = Film::new(four_and_one(), SCREEN);
    let next = |film: &Film, ms: i64| film.view.next_frame(at(ms));
    let millis = |ms| Some(Duration::from_millis(ms));
    assert_eq!(next(&film, -50), None);
    assert!(!film.view.advance_to(at(-20)));

    film.frame_after(&[(4, Status::Review)], 0);
    assert_eq!(next(&film, 0), millis(25));
    assert_eq!(next(&film, 210), millis(15));
    assert!(
        !film.view.advance_to(at(24)),
        "that would be the same frame"
    );
    assert!(film.view.advance_to(at(25)));
    assert!(film.view.advance_to(at(ARRIVED)));
    film.frame(ARRIVED);
    assert_eq!(next(&film, ARRIVED), millis(1000));
    assert!(!film.view.advance_to(at(OVER - 1)));
    assert!(film.view.advance_to(at(OVER)));
    film.frame(OVER);
    assert_eq!(next(&film, OVER), None);
    assert!(!film.view.advance_to(at(OVER + 1000)));
}

/// A clock that is set must not leave a card in the air.
#[test]
fn a_clock_that_is_set_back_ends_the_way() {
    let mut film = Film::new(four_and_one(), SCREEN);
    film.frame_after(&[(4, Status::Review)], 0);
    film.frame(100);
    assert!(film.view.advance_to(at(-3_600_000)));
    let frame = film.frame(-3_600_000);
    assert_eq!(corners(frame), []);
    film.assert_still();
}

/// The keys, the wheel and the mouse find everything where it will be.
#[test]
fn the_selection_and_the_mouse_go_by_the_final_places() {
    let mut view = four_and_one();
    (view.selected_col, view.selected_row) = (REVIEW, 0);
    let mut film = Film::new(view, SCREEN);
    move_items(&mut film.view, &[(4, Status::Review)]);
    film.view.selected_row = 0;
    for ms in [0, 200, 425] {
        let frame = film.frame(ms).clone();
        assert_eq!(corners(&frame).len(), 1, "{ms} ms");
        let targets = film.view.targets.borrow();
        assert_eq!(targets.at(90, 5), Some(Target::Card(REVIEW, 0)), "{ms} ms");
        assert_eq!(targets.at(90, 8), Some(Target::Card(REVIEW, 1)), "{ms} ms");
        assert_eq!(targets.at(30, 9), Some(Target::Card(READY, 2)), "{ms} ms");
        assert_eq!(targets.at(30, 12), Some(Target::Column(READY)), "{ms} ms");
        // Until the card itself is over it.
        if ms <= 200 {
            assert_eq!(frame[(98, 5)].bg, selection_bg(), "{ms} ms");
        }
    }
    // The card below is selected in the very next frame.
    film.view.selected_row = 1;
    let frame = film.frame(430);
    assert_eq!(
        (frame[(98, 5)].bg, frame[(98, 8)].bg),
        (Default::default(), selection_bg())
    );
    // One that has landed and is selected has the look of both.
    film.view.selected_row = 0;
    let frame = film.frame(500);
    assert_eq!(
        (frame[(98, 5)].bg, frame[(99, 5)].symbol()),
        (selection_bg(), "┃")
    );
}

#[test]
fn of_many_cards_three_glide_and_the_others_are_highlighted_at_once() {
    let ready = [(Status::Ready, "one of many"); 6];
    let mut film = Film::new(board(&ready), SCREEN);
    let moves: Vec<_> = (1..=5).map(|id| (id, Status::Review)).collect();
    let frame = film.frame_after(&moves, 0);
    assert_eq!(corners(frame).len(), 3);
    for key in ["S-1", "S-2", "S-3", "S-4", "S-5"] {
        assert_eq!(find(frame, key).len(), 1, "{key}");
    }
    assert_eq!(film.landed(), [4, 5]);
    // One that is on its way already takes the room of another.
    film.frame_after(&[(1, Status::Done), (6, Status::Review)], 100);
    assert_eq!(film.landed(), [4, 5, 6]);
    assert_eq!(corners(film.frame(200)).len(), 3);
    film.frame(ARRIVED);
    assert_eq!(film.landed(), [2, 3, 4, 5, 6]);
    film.frame(1100);
    assert_eq!(film.landed(), [1, 2, 3]);
    film.frame(100 + OVER);
    film.assert_still();
}

#[test]
fn a_card_that_moves_again_goes_on_from_where_it_is() {
    for to in [Status::Backlog, Status::Ready, Status::Done] {
        let mut film = Film::new(four_and_one(), SCREEN);
        film.frame_after(&[(4, Status::Review)], 0);
        assert_eq!(corners(film.frame(200)), [(45, 2)]);
        let frame = film.frame_after(&[(4, to)], 200);
        assert_eq!(corners(frame), [(45, 2)], "{to:?}");
        // The whole time from there.
        let mut last = 45;
        for ms in (225..200 + ARRIVED).step_by(25) {
            let [(x, _)] = corners(film.frame(ms))[..] else {
                panic!("{to:?}, {ms} ms");
            };
            let goes_on = if to == Status::Done {
                x >= last
            } else {
                x <= last
            };
            assert!(
                goes_on && x.abs_diff(last) < 12,
                "{to:?}, {ms} ms: {last}, {x}"
            );
            last = x;
        }
        film.frame(200 + ARRIVED);
        assert_eq!(film.landed(), [4], "{to:?}");
        film.frame(200 + OVER);
        film.assert_still();
    }
}

/// While it is highlighted, it sets out like any other.
#[test]
fn a_card_that_has_just_landed_can_move_again() {
    let mut film = Film::new(four_and_one(), SCREEN);
    film.frame_after(&[(4, Status::Review)], 0);
    film.frame(600);
    assert_eq!(film.landed(), [4]);
    let frame = film.frame_after(&[(4, Status::Done)], 700);
    assert_eq!(corners(frame), [(80, 3)]);
    assert!(film.landed().is_empty());
}

/// Such as a card above it that has just been added, or a click that scrolls the column.
#[test]
fn a_card_on_its_way_follows_its_place() {
    let mut film = Film::new(four_and_one(), SCREEN);
    film.frame_after(&[(4, Status::Review)], 0);
    let last = |film: &mut Film| corners(film.frame(449));
    assert_eq!(last(&mut film), [(80, 3)]);
    let mut items = film.view.items.clone();
    items.swap(3, 4);
    film.view.refresh_items(items);
    assert_eq!(last(&mut film), [(80, 6)]);
    // One that is gone leaves nothing behind.
    let mut items = film.view.items.clone();
    items.retain(|item| item.id != 4);
    film.view.refresh_items(items);
    film.frame(449);
    film.assert_still();
}

/// `many` items in Ready and as many in Review.
fn long_columns(many: usize) -> BoardView {
    let ready = vec![(Status::Ready, "x"); many];
    let review = vec![(Status::Review, "y"); many];
    board(&[ready, review].concat())
}

#[test]
fn what_is_scrolled_out_of_sight_glides_from_and_to_the_edge_of_its_column() {
    // Cards are 2 rows high in Ready, 3 in Review, and there is room for 34.
    let mut film = Film::new(long_columns(20), SCREEN);
    // From below.
    let frame = film.frame_after(&[(20, Status::InProgress)], 0);
    assert_eq!(corners(frame), [(20, 35)]);
    // To below, behind all of Review.
    let mut items = film.view.items.clone();
    let mut first = items.remove(0);
    first.status = Status::Review;
    items.push(first);
    film.view.refresh_items(items);
    let frame = film.frame(1000);
    assert_eq!(corners(frame), [(20, 3)]);
    assert_eq!(corners(film.frame(1449)), [(80, 34)]);
    let frame = film.frame(1450).clone();
    assert_eq!((corners(&frame), find(&frame, "S-1 ")), (vec![], vec![]));
    film.frame(1000 + OVER);
    film.assert_still();

    // From above, once the column is scrolled.
    let mut view = long_columns(20);
    (view.selected_col, view.selected_row) = (READY, 19);
    let mut film = Film::new(view, SCREEN);
    assert_eq!(find(&film.last, "S-1 "), []);
    let frame = film.frame_after(&[(1, Status::InProgress)], 0);
    assert_eq!(corners(frame), [(20, 3)]);
}

#[test]
fn nothing_glides_if_neither_end_is_in_sight() {
    let mut film = Film::new(long_columns(20), SCREEN);
    let mut items = film.view.items.clone();
    let mut last = items.remove(19);
    last.status = Status::Review;
    items.push(last);
    film.view.refresh_items(items);
    film.frame(0);
    assert!(film.landed().is_empty());
    film.assert_still();
}

/// In Progress is expanded, between Ready and Blocked. The other three are hidden.
fn expanded(items: &[(Status, &str)]) -> BoardView {
    let mut view = board(items);
    view.selected_col = IN_PROGRESS;
    view.toggle_expand();
    assert_eq!(view.visible_columns().len(), 3);
    view
}

/// The rows of a card that is on its way, without its sides beyond the screen.
fn sides(buffer: &Buffer) -> Vec<u16> {
    let mut sides: Vec<u16> = buffer
        .area
        .positions()
        .filter_map(|at| {
            let symbol = buffer[at].symbol();
            matches!(symbol, "┏" | "┓").then_some(at.x)
        })
        .collect();
    sides.sort_unstable();
    sides
}

#[test]
fn a_hidden_column_is_beyond_the_edge_of_the_screen() {
    let items = [
        (Status::Backlog, "from the left"),
        (Status::InProgress, "to the right"),
        (Status::Backlog, "nobody sees it"),
        (Status::InProgress, "stays"),
    ];
    let mut view = expanded(&items);
    // The expanded column goes where the selected item goes.
    view.selected_row = 1;
    let mut film = Film::new(view, SCREEN);
    film.frame_after(&[(1, Status::InProgress)], 0);
    assert!(sides(&film.last).is_empty(), "it is beside the screen");
    let mut last = 0;
    for ms in [100, 200, 300, 400] {
        let right = *sides(film.frame(ms)).last().expect("its right side");
        assert!(right > last, "{ms} ms");
        last = right;
    }
    film.frame(ARRIVED);
    assert_eq!(film.landed(), [1]);

    film.frame_after(&[(2, Status::Done)], 2000);
    // Of the width of the column that it leaves.
    assert_eq!(sides(&film.last), [20, 99]);
    let left = |frame: &Buffer| sides(frame)[0];
    assert!(left(film.frame(2200)) > 40);
    assert!(left(film.frame(2400)) > 100);
    let frame = film.frame(2000 + ARRIVED).clone();
    assert_eq!((sides(&frame), find(&frame, "S-2")), (vec![], vec![]));
    film.frame(2000 + OVER);
    film.assert_still();

    // Both are hidden.
    film.frame_after(&[(3, Status::Done)], 4000);
    film.assert_still();
}

/// Four of six columns have room there, between the arrows.
const NARROW: Rect = Rect::new(0, 0, 40, 12);

#[test]
fn a_column_without_room_in_the_window_is_beyond_its_edge() {
    let items = [
        (Status::Backlog, "stays"),
        (Status::Ready, "out"),
        (Status::Done, "in"),
        (Status::Review, "nobody sees it"),
    ];
    let mut film = Film::new(board(&items), NARROW);
    assert_eq!(film.view.visible_columns().len(), 4);
    film.frame_after(&[(2, Status::Done)], 0);
    let left = |frame: &Buffer| sides(frame).first().copied();
    // It sets out from the second column, and goes past the arrow on the right.
    assert_eq!(left(&film.last), Some(11));
    assert!(left(film.frame(300)) > Some(25));
    let frame = film.frame(ARRIVED).clone();
    assert_eq!((sides(&frame), find(&frame, "S-2")), (vec![], vec![]));
    film.frame(OVER);
    film.assert_still();

    film.frame_after(&[(3, Status::Backlog)], 2000);
    assert!(sides(&film.last).is_empty(), "it is beside the screen");
    let first = *sides(film.frame(2200)).first().expect("its left side");
    assert!(sides(film.frame(2350))[0] < first);
    film.frame(2000 + ARRIVED);
    assert_eq!(film.landed(), [3]);
    film.frame(2000 + OVER);
    film.assert_still();

    film.frame_after(&[(4, Status::Done)], 4000);
    film.assert_still();
}

/// A card arrives at its place also if the human goes to a hidden column meanwhile.
#[test]
fn the_columns_can_move_while_a_card_glides() {
    let items = [(Status::Backlog, "a"), (Status::InProgress, "b")];
    let mut film = Film::new(board(&items), NARROW);
    film.frame_after(&[(1, Status::Blocked)], 0);
    film.frame(200);
    film.view.select_column(5);
    film.frame(225);
    assert_eq!(film.view.visible_columns()[0].0, 2);
    assert!(!sides(film.frame(300)).is_empty());
    film.frame(ARRIVED);
    assert_eq!(film.landed(), [1]);
    film.frame(OVER);
    film.assert_still();

    // To go to another column alone is no movement of a card.
    film.view.select_column(0);
    film.frame(2000);
    film.assert_still();
}

/// It is as wide as the column that it comes from and gets as wide as the one it goes to.
#[test]
fn a_card_takes_the_width_of_an_expanded_column_on_its_way() {
    let mut film = Film::new(
        expanded(&[(Status::Ready, "wider"), (Status::Blocked, "b")]),
        SCREEN,
    );
    let width = |frame: &Buffer| {
        let sides = sides(frame);
        sides[1] - sides[0] + 1
    };
    let mut last = width(film.frame_after(&[(1, Status::InProgress)], 0));
    assert_eq!(last, 20);
    for ms in (25..ARRIVED).step_by(25) {
        let now = width(film.frame(ms));
        assert!(now >= last, "{ms} ms");
        last = now;
    }
    assert!(last >= 79, "{last}");
}

/// On its way it already shows what it is going to show there.
#[test]
fn only_a_card_that_glides_to_an_expanded_column_shows_more() {
    let items = [
        (Status::Ready, "gets expanded"),
        (Status::InProgress, "gets hidden"),
        (Status::InProgress, "stays"),
    ];
    let mut view = expanded(&items);
    tell_more(&mut view);
    view.selected_row = 1;
    let mut film = Film::new(view, SCREEN);
    let more = |frame: &Buffer| find(frame, "acceptance: 0/2").len();
    assert_eq!(more(&film.last), 2);
    film.frame_after(&[(1, Status::InProgress)], 0);
    assert_eq!(more(film.frame(400)), 3);
    assert_eq!(more(film.frame(OVER)), 3);

    film.frame_after(&[(2, Status::Done)], 2000);
    // It has left the place that the card below it gets.
    let frame = film.frame(2200).clone();
    assert_eq!((find(&frame, "S-2").len(), more(&frame)), (1, 2));
    assert_eq!(find(&frame, "report: "), vec![]);
    film.frame(2000 + OVER);
    film.assert_still();
}

/// The selection stays on the item, so its new column is expanded in the same frame.
#[test]
fn a_selected_card_glides_when_the_expanded_column_changes_with_it() {
    let items = [(Status::InProgress, "a"), (Status::InProgress, "b")];
    let mut film = Film::new(expanded(&items), SCREEN);
    let frame = film.frame_after(&[(1, Status::Review)], 0).clone();
    assert_eq!(
        film.view.expanded_column(),
        Some(BoardColumn::Status(Status::Review))
    );
    // In Progress is hidden now, on the left of Blocked.
    assert!(sides(&frame).is_empty());
    assert!(*sides(film.frame(300)).last().expect("a side") > 40);
    film.frame(ARRIVED);
    assert_eq!(film.landed(), [1]);
    film.frame(OVER);
    film.assert_still();
}

/// Cancelled is not on the board by itself, and Backlog is not among these columns.
#[test]
fn a_column_that_the_board_does_not_have_is_where_it_would_have_it() {
    let mut view = board(&[
        (Status::Ready, "a"),
        (Status::Done, "b"),
        (Status::Backlog, "c"),
    ]);
    view.columns = vec![Status::Ready, Status::Review, Status::Done];
    let mut film = Film::new(view, SCREEN);
    film.frame_after(&[(1, Status::Cancelled)], 0);
    let left = |frame: &Buffer| sides(frame).first().copied();
    assert_eq!(left(&film.last), Some(0));
    assert!(left(film.frame(300)) > Some(60));
    film.frame(OVER);
    film.assert_still();

    film.frame_after(&[(2, Status::Backlog)], 2000);
    assert_eq!(left(&film.last), Some(80));
    assert!(left(film.frame(2200)) < Some(60));
    film.frame(2000 + OVER);
    film.assert_still();
    film.frame_after(&[(3, Status::Ready)], 4000);
    let right = |frame: &Buffer| sides(frame).last().copied();
    assert!(right(film.frame(4200)) < Some(40));
}

/// An item whose agent waits in Review keeps its status, but belongs in Blocked.
#[test]
fn the_column_counts_and_not_the_status() {
    let mut film = Film::new(four_and_one(), SCREEN);
    let mut items = film.view.items.clone();
    items[4].waiting = Some(waits(AgentRole::Reviewer));
    film.view.refresh_items(items.clone());
    assert_eq!(corners(film.frame(0)), [(80, 3)]);
    film.frame(ARRIVED);
    assert_eq!(film.landed(), [5]);
    assert_eq!(find(&film.last, "S-5"), [(63, 4)]);

    items[4].waiting = None;
    film.view.refresh_items(items);
    assert_eq!(corners(film.frame(1000)), [(60, 3)]);
}

#[test]
fn another_order_in_a_column_is_no_movement() {
    let mut film = Film::new(four_and_one(), SCREEN);
    let mut items = film.view.items.clone();
    items[..4].reverse();
    film.view.refresh_items(items);
    film.frame(0);
    assert_ne!(find(&film.last, "S-1"), [(23, 4)]);
    film.assert_still();
}

#[test]
fn a_card_does_not_glide_when_something_else_has_changed_what_is_on_the_screen() {
    type Change = fn(&mut Film);
    let changes: [(&str, Change); 7] = [
        ("the filter", |film| film.view.filter = "s-".to_string()),
        ("the sprint", |film| film.view.sprint_view = SprintView::All),
        ("the next sprint", |film| {
            film.view.sprint = Some(burndown_sprint());
        }),
        ("a column more", |film| film.view.show_cancelled = true),
        ("an overlay", |film| film.view.help_open = true),
        ("the background", |film| film.view.forget_motion()),
        ("the size", |film| {
            film.screen.width -= 1;
            film.last = Buffer::empty(film.screen);
            film.terminal = Buffer::empty(film.screen);
        }),
    ];
    for (name, change) in changes {
        // With a card on its way, one that has landed, and one that would set out now.
        let mut film = Film::new(four_and_one(), SCREEN);
        film.frame_after(&[(1, Status::Done)], 0);
        film.frame_after(&[(4, Status::Review)], 500);
        film.frame(600);
        assert_eq!(
            (film.landed(), corners(&film.last).len()),
            (vec![1], 1),
            "{name}"
        );
        move_items(&mut film.view, &[(2, Status::Review)]);
        change(&mut film);
        film.frame(625);
        assert_eq!(
            (film.landed(), corners(&film.last)),
            (vec![], vec![]),
            "{name}"
        );
        film.assert_still();

        // The next one does again.
        film.view.help_open = false;
        film.frame(700);
        film.assert_still();
        film.frame_after(&[(3, Status::Review)], 800);
        assert_eq!(corners(&film.last).len(), 1, "{name}");
    }
}

/// What the human moves with an overlay moves when that is closed; what others move while it is
/// open has moved by then.
#[test]
fn a_move_that_closes_an_overlay_is_shown() {
    let mut film = Film::new(four_and_one(), SCREEN);
    film.view.move_picker = Some(MovePicker {
        item_key: "S-4".to_string(),
        from: Status::Ready,
        options: vec![Status::Review],
        selected: 0,
    });
    film.frame(0);
    film.frame_after(&[(1, Status::Done)], 50);
    film.view.move_picker = None;
    film.frame_after(&[(4, Status::Review)], 100);
    assert_eq!(corners(&film.last), [(20, 7)]);
    film.frame(100 + ARRIVED);
    assert_eq!(film.landed(), [4]);

    // The planner covers all of the board, which is not drawn meanwhile.
    film.view.planner_open = true;
    film.frame_after(&[(2, Status::Done)], 3000);
    film.view.planner_open = false;
    film.frame(3100);
    film.assert_still();
}

#[test]
fn without_animations_the_board_is_as_it_was_before() {
    let mut film = Film::new(four_and_one(), SCREEN);
    film.view.animations = false;
    film.frame(-50);
    film.frame_after(&[(4, Status::Review)], 0);
    for ms in [0, 200, ARRIVED, 800] {
        film.frame(ms);
        assert_eq!(corners(&film.last), [], "{ms} ms");
        assert_eq!(find(&film.last, "S-4"), [(83, 4)], "{ms} ms");
        film.assert_still();
    }

    // Switched off with a card on its way and one that is highlighted.
    film.view.animations = true;
    film.frame(1000);
    film.assert_still();
    film.frame_after(&[(1, Status::Done)], 1100);
    film.frame_after(&[(2, Status::Review)], 1600);
    assert_eq!((film.landed(), corners(&film.last).len()), (vec![1], 1));
    film.view.animations = false;
    film.frame(1700);
    film.assert_still();
}

/// The titles begin at even and at odd columns, and the cards glide over each other's.
#[test]
fn no_frame_has_half_a_character_or_anything_left_from_the_one_before() {
    let titles = [
        "弹窗盖住中文标题时边框保持完整，不会错位",
        "a弹窗盖住中文标题时边框，保持 b 完整",
        "Move to another column, slowly",
        "🚀 发布：第 3 版 ✅ 完成",
    ];
    let statuses = Status::BOARD.into_iter();
    let items = statuses.flat_map(|status| titles.map(|title| (status, title)));
    let items: Vec<_> = items.collect();
    // From left to right and back, with other cards in between.
    let moves = [
        (1, Status::Done),
        (6, Status::Review),
        (23, Status::Backlog),
        (11, Status::Ready),
        (18, Status::InProgress),
    ];
    let check = |screen: Rect, view: BoardView| {
        let mut film = Film::new(view, screen);
        move_items(&mut film.view, &moves);
        for ms in (0..=ARRIVED).step_by(25) {
            film.frame(ms);
            if ms == 200 {
                move_items(&mut film.view, &[(1, Status::Blocked)]);
            }
            assert_whole_cards(&film.last, ms);
        }
        // One of them has set out again in the frame after 200.
        film.frame(225 + ARRIVED);
        film.frame(225 + OVER);
        film.assert_still();
    };
    in_every_theme(|_| {
        for chinese in [false, true] {
            for expand in [None, Some(IN_PROGRESS)] {
                let all = || {
                    let mut view = board(&items);
                    view.show_details = chinese;
                    if let Some(column) = expand {
                        tell_more(&mut view);
                        view.expand_column(column);
                    }
                    check(Rect::new(0, 0, 131, 40), view);
                };
                if chinese { in_chinese(all) } else { all() }
            }
        }
    });
    // Narrow columns, down to those without room for a card, and low ones.
    for width in (1..160).step_by(7) {
        check(Rect::new(0, 0, width, 30), board(&items));
    }
    for height in [1, 5, 9, 12, 15] {
        check(Rect::new(0, 0, 97, height), board(&items));
    }
}

/// Every card on its way has all of its border, unless another one is over it.
fn assert_whole_cards(buffer: &Buffer, ms: i64) {
    let symbol = |x: u16, y: u16| buffer.cell((x, y)).map(Cell::symbol);
    let tops = corners(buffer);
    let Some((x, y)) = tops.last().copied().filter(|_| tops.len() == 1) else {
        return;
    };
    let place = format!("{ms} ms, {x}, {y}");
    let right = (x..buffer.area.right()).find(|x| symbol(*x, y) == Some("┓"));
    let Some(right) = right else {
        return;
    };
    let bottom = (y..buffer.area.bottom()).find(|y| symbol(x, *y) == Some("┗"));
    let bottom = bottom.unwrap_or_else(|| panic!("{place}: no lower border"));
    for x in x + 1..right {
        assert_eq!(
            (symbol(x, y), symbol(x, bottom)),
            (Some("━"), Some("━")),
            "{place}"
        );
    }
    for y in y + 1..bottom {
        assert_eq!(
            (symbol(x, y), symbol(right, y)),
            (Some("┃"), Some("┃")),
            "{place}"
        );
    }
}
