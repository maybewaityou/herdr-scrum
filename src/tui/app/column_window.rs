//! Which columns are on the screen: all of them, an expanded one with its neighbours, or in a
//! narrow window only as many as have room for the keys and the numbers in them.

use std::ops::Range;

use super::view::{BoardColumn, BoardView};

/// The cells that the arrow on each side of the columns takes, over their whole height. One would
/// not be enough for a finger.
const ARROW: u16 = 2;

/// The cells that a column needs, with its frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ColumnNeeds {
    /// For whole keys and the whole number in its title. A window where all columns have this
    /// shows all of them.
    pub least: u16,
    /// For the beginning of its status in the title as well, never less than that. Each column has
    /// this in a window that does not show all.
    pub named: u16,
}

/// The columns that a window shows which is too narrow for all of them. Only drawing knows how
/// wide it is and what a column needs, so it says so with each frame, and the keys and the mouse
/// go by that until the next one. Before the first frame, all columns have room.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ColumnWindow {
    /// The cells for all columns together.
    width: u16,
    needs: ColumnNeeds,
    /// The first column on the screen while none is expanded.
    first: usize,
    /// The same while one is expanded. It is another one, so that the columns are back at their
    /// places afterwards.
    first_with_expanded: usize,
}

/// The columns on the screen, by their places in [`BoardView::columns`].
struct Shown {
    columns: Range<usize>,
    expanded: Option<usize>,
}

impl ColumnWindow {
    /// Whether `total` columns of the same width all have what they need.
    fn has_room_for(self, total: usize) -> bool {
        usize::from(self.width) >= total * usize::from(self.needs.least)
    }

    /// The cells for the arrow on each side. In a window that has hardly room for one column,
    /// its key matters more.
    fn arrow(self, total: usize) -> u16 {
        if self.has_room_for(total) {
            return 0;
        }
        (self.width.saturating_sub(self.needs.named) / 2).min(ARROW)
    }

    /// Which of `total` columns are on the screen. The one at `at` is always among them, which is
    /// the expanded one or, while none is expanded, the selected one.
    ///
    /// They only move if it has no place there otherwise, and then as little as possible.
    fn around(self, at: usize, total: usize, is_expanded: bool) -> Range<usize> {
        let room = usize::from(self.width - 2 * self.arrow(total));
        let named = usize::from(self.needs.named);
        let has_room = self.has_room_for(total);
        let count = match (is_expanded, has_room) {
            (false, true) => total,
            (false, false) => (room / named).max(1),
            (true, true) => 3,
            // The expanded one has the room of two at least, so that it is always wider than it
            // was before.
            (true, false) => 1 + (room.saturating_sub(2 * named) / named).min(2),
        };
        let count = count.min(total);
        let first = match is_expanded {
            // The two next to it; at an end of the board, the two nearest.
            true if count == 3 => at.saturating_sub(1),
            true => self.first_with_expanded,
            false => self.first,
        };
        let first = first.clamp((at + 1).saturating_sub(count), at);
        let first = first.min(total - count);
        first..first + count
    }
}

impl BoardView {
    /// Say how many cells the frame has for all columns together, and how many of them each needs.
    /// Call this before anything asks for the columns of that frame.
    pub fn fit_columns(&self, width: u16, needs: ColumnNeeds) {
        let mut window = self.column_window.get();
        (window.width, window.needs) = (width, needs);
        self.column_window.set(window);
        // A window that is wide for a moment does not move the columns of the narrow one.
        if window.has_room_for(self.columns().len()) {
            return;
        }
        let shown = self.shown();
        window.first_with_expanded = shown.columns.start;
        if shown.expanded.is_none() {
            window.first = shown.columns.start;
        }
        self.column_window.set(window);
    }

    fn shown(&self) -> Shown {
        let columns = self.columns();
        let total = columns.len();
        let window = self.column_window.get();
        let selected = self.selected_col.min(total.saturating_sub(1));
        let place = |expanded| columns.iter().position(|column| *column == expanded);
        let Some(expanded) = self.expanded.and_then(place) else {
            return Shown {
                columns: window.around(selected, total, false),
                expanded: None,
            };
        };
        // The selection is never in a hidden column: if it has got there, or a narrower window
        // has no room for it beside the expanded one, that column counts as the expanded one.
        let around = window.around(expanded, total, true);
        let expanded = if around.contains(&selected) {
            expanded
        } else {
            selected
        };
        Shown {
            columns: window.around(expanded, total, true),
            expanded: Some(expanded),
        }
    }

    /// The columns on the screen, with their places in [`Self::columns`]. While a column
    /// is expanded and the board has more than three, only it and its two neighbours stay. In a
    /// window that is too narrow, only those stay that have room, and the selected one is always
    /// among them.
    pub fn visible_columns(&self) -> Vec<(usize, BoardColumn)> {
        let columns = self.columns();
        let shown = self.shown().columns;
        shown.map(|index| (index, columns[index])).collect()
    }

    /// The columns that are not on the screen, with their places in [`Self::columns`].
    pub fn hidden_columns(&self) -> Vec<(usize, BoardColumn)> {
        let shown = self.shown().columns;
        let columns = self.columns().into_iter().enumerate();
        columns
            .filter(|(index, _)| !shown.contains(index))
            .collect()
    }

    /// The expanded column, if any; see [`Self::expanded`].
    pub fn expanded_column(&self) -> Option<BoardColumn> {
        let expanded = self.shown().expanded?;
        self.columns().get(expanded).copied()
    }

    /// Whether the column at `index` in [`Self::columns`] is the expanded one. Its cards
    /// have more room and show more than those of the others.
    pub fn is_expanded(&self, index: usize) -> bool {
        self.shown().expanded == Some(index)
    }

    /// Whether the column at `index` would be on the screen with the one at `expanded` expanded.
    pub(super) fn is_shown_beside(&self, index: usize, expanded: usize) -> bool {
        let window = self.column_window.get();
        let around = window.around(expanded, self.columns().len(), true);
        around.contains(&index)
    }

    /// The cells on each side of the columns for the arrow that leads to the hidden ones. 0 if the
    /// window is wide enough for all columns, also while an expanded one hides some.
    pub fn arrow_width(&self) -> u16 {
        self.column_window.get().arrow(self.columns().len())
    }

    /// The cells for each neighbour of an expanded column: as many as it has while none is expanded,
    /// or in a window without room for all columns what it needs.
    pub fn width_beside_expanded(&self) -> u16 {
        let window = self.column_window.get();
        let total = self.columns().len();
        if !window.has_room_for(total) {
            return window.needs.named;
        }
        window.width / u16::try_from(total).unwrap_or(u16::MAX)
    }

    /// The place of the nearest hidden column on the left of those on the screen, for a `step` of
    /// -1, or on the right, for 1.
    pub fn hidden_beside(&self, step: isize) -> Option<usize> {
        let shown = self.shown().columns;
        if step < 0 {
            return shown.start.checked_sub(1);
        }
        (shown.end < self.columns().len()).then_some(shown.end)
    }
}
