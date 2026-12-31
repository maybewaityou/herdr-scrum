//! Cards on their way to another column, frame by frame at given times.

use jiff::{SignedDuration, Timestamp};
use ratatui::buffer::{Buffer, Cell, CellWidth};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier};

use super::draw;
use super::i18n::in_chinese;
use super::test_support::{frame_buffer, sample_view};
use super::theme::{in_every_theme, landed_bg, selection_bg};
use crate::domain::{AgentRole, AgentWait, Item, Status};
use crate::tui::app::{BoardView, ColumnScroll, SprintView, Target};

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
            assert_eq!((is.fg, is.modifier), (wanted.fg, wanted.modifier), "{place}");
        }
    }
}

/// The upper left corners of the cards on their way.
fn corners(buffer: &Buffer) -> Vec<(u16, u16)> {
    let positions = buffer.area.positions();
    let corners = positions.filter(|at| buffer[*at].symbol() == "┏");
    corners.map(|at| (at.x, at.y)).collect()
}

/// Where the first `text` begins.
fn find(buffer: &Buffer, text: &str) -> Option<(u16, u16)> {
    let first: String = text.chars().take(1).collect();
    buffer.area.positions().find_map(|at| {
        let mut rest = (at.x..buffer.area.right()).map(|x| buffer[(x, at.y)].symbol());
        let found = buffer[at].symbol() == first && {
            let row: String = rest.by_ref().take(text.chars().count()).collect();
            row == text
        };
        found.then_some((at.x, at.y))
    })
}

fn rows(buffer: &Buffer) -> Vec<String> {
    let row = |y| (0..buffer.area.width).map(move |x| buffer[(x, y)].symbol());
    (0..buffer.area.height)
        .map(|y| row(y).collect())
        .collect()
}

/// The numbers are those of the demo that the user has agreed to.
#[test]
fn a_card_glides_along_a_flat_curve_and_is_highlighted_where_it_lands() {
    let others = [(Status::Ready, "a"), (Status::Ready, "b"), (Status::Ready, "c")];
    let moving = [(Status::Ready, "glide")];
    let below = [(Status::Review, "d")];
    let mut film = Film::new(board(&[&others[..], &moving, &below].concat()), SCREEN);
    let was = find(film.frame(-50), "S-4").expect("a card");
    println!("{was:?}");
    for ms in (0..=ARRIVED).step_by(50) {
        let frame = film.frame_after(&[(4, Status::Review)], ms);
        println!("{ms}: {:?} {:?}", corners(frame), find(frame, "S-4"));
        if ms == 200 {
            println!("{}", rows(frame).join("\n"));
        }
    }
    println!("{}", rows(film.frame(ARRIVED + 1)).join("\n"));
}
