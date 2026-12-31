//! The cards that glide to another column, over everything else, and the mark on those that have
//! just arrived. When and where they glide is up to [`BoardView::follow_cards`].

use std::collections::HashMap;

use ratatui::Frame;
use ratatui::buffer::{Buffer, CellWidth};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Paragraph, Widget};

use super::board::{ShownColumn, card_lines_in};
use super::theme::{landed_bg, priority_color, text};
use crate::tui::app::{BoardColumn, BoardView, CardPlace, Gliding, ShownCards};

/// A card on its way, with what it shows.
pub(super) struct GlidingCard {
    at: Gliding,
    lines: Vec<Line<'static>>,
}

/// Take the cards that glide out of the `columns`, where their places stay empty until they
/// arrive.
pub(super) fn take_gliding(
    view: &BoardView,
    columns: &mut [ShownColumn],
    screen: Rect,
) -> Vec<GlidingCard> {
    if !view.animations {
        view.forget_motion();
        return Vec::new();
    }
    let shown = ShownCards {
        screen,
        columns: columns.iter().map(|it| (it.column, it.inner)).collect(),
        places: places(view, columns),
    };
    let gliding = view.follow_cards(shown).into_iter();
    let cards = gliding.filter_map(|at| {
        let in_columns = columns.iter_mut().find_map(|shown| {
            let cards = &mut shown.cards;
            let row = cards.ids.iter().position(|id| *id == at.item_id)?;
            let empty = vec![Line::default(); cards.cards[row].len()];
            Some(std::mem::replace(&mut cards.cards[row], empty))
        });
        let lines = in_columns.or_else(|| {
            let item = view.items.iter().find(|item| item.id == at.item_id)?;
            let column = BoardColumn::of(item);
            Some(card_lines_in(view, column, false, item, at.width))
        })?;
        Some(GlidingCard { at, lines })
    });
    cards.collect()
}

/// Where all cards belong in this frame, per item id.
fn places(view: &BoardView, columns: &[ShownColumn]) -> HashMap<i64, CardPlace> {
    let mut places = HashMap::with_capacity(view.items.len());
    for item in view.items.iter().filter(|item| view.matches_filter(item)) {
        let hidden = CardPlace {
            column: BoardColumn::of(item),
            y: None,
            in_sight: false,
        };
        places.insert(item.id, hidden);
    }
    for shown in columns {
        let ShownColumn { inner, cards, .. } = shown;
        let on_screen: HashMap<usize, Rect> = cards.areas(*inner).collect();
        let first = on_screen.keys().min().copied().unwrap_or(0);
        for (row, id) in cards.ids.iter().enumerate() {
            let height = u16::try_from(cards.cards[row].len()).unwrap_or(u16::MAX);
            let y = match on_screen.get(&row) {
                Some(area) => area.y,
                None if row < first => inner.y,
                None => inner.bottom().saturating_sub(height).max(inner.y),
            };
            let place = CardPlace {
                column: shown.column,
                y: Some(y),
                in_sight: on_screen.get(&row).is_some_and(|area| !area.is_empty()),
            };
            places.insert(*id, place);
        }
    }
    places
}

/// Draw the cards that glide over the frame, each in a heavy border. They stay above the lower
/// end of the `columns`, but on their curve they can get into the header.
pub(super) fn draw_gliding(frame: &mut Frame, cards: Vec<GlidingCard>, columns: &[Rect]) {
    let bottom = columns.iter().map(|area| area.bottom()).max();
    let bottom = i32::from(bottom.unwrap_or_default());
    for GlidingCard { at, lines } in cards {
        let y = (at.y - 1).max(0);
        let height = i32::try_from(lines.len()).unwrap_or(i32::MAX);
        let height = height.saturating_add(2).min(bottom - y);
        let Ok(height @ 2..) = u16::try_from(height) else {
            continue;
        };
        let area = Rect::new(0, 0, at.width.saturating_add(2), height);
        let mut card = Buffer::empty(area);
        card.set_style(area, text());
        let block = Block::bordered()
            .border_type(BorderType::Thick)
            .border_style(text().add_modifier(Modifier::BOLD));
        Paragraph::new(lines).block(block).render(area, &mut card);
        lay_over(frame.buffer_mut(), &card, at.x - 1, y);
    }
}

/// Put `card` over `buffer` with its upper left corner at `x` and `y`, which can be beside the
/// screen. ratatui never writes the cell behind a wide character, so one of which only half is
/// left becomes a blank.
fn lay_over(buffer: &mut Buffer, card: &Buffer, x: i32, y: i32) {
    let screen = buffer.area;
    let on_screen = |x: i32, y: i32| {
        let at = (u16::try_from(x).ok()?, u16::try_from(y).ok()?);
        screen.contains(at.into()).then_some(at)
    };
    for at in card.area.positions() {
        let (to_x, to_y) = (x + i32::from(at.x), y + i32::from(at.y));
        let Some(to) = on_screen(to_x, to_y) else {
            continue;
        };
        if at.x == 0
            && let Some(left) = on_screen(to_x - 1, to_y)
            && buffer[left].cell_width() > 1
        {
            buffer[left].set_symbol(" ");
        }
        buffer[to] = card[at].clone();
        if card[at].cell_width() > 1 && on_screen(to_x + 1, to_y).is_none() {
            buffer[to].set_symbol(" ");
        }
    }
}

/// Highlight the card at `area` as one that has just come here: with a heavy bar at each side,
/// in the frame of the column, and a background that a selected card has another one instead of.
pub(super) fn mark_landed(frame: &mut Frame, view: &BoardView, item_id: i64, area: Rect) {
    let item = view.items.iter().find(|item| item.id == item_id);
    let bar = Style::default()
        .fg(item.map_or(ratatui::style::Color::Reset, |item| {
            priority_color(item.priority)
        }))
        .add_modifier(Modifier::BOLD);
    let buffer = frame.buffer_mut();
    buffer.set_style(area, Style::default().bg(landed_bg()));
    let sides = [area.x.checked_sub(1), Some(area.right())];
    for x in sides.into_iter().flatten() {
        for y in area.rows().map(|row| row.y) {
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.set_symbol("┃").set_style(bar);
            }
        }
    }
}
