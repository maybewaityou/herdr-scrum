//! A text that is being written, in the rows that the screen has for it, and where in them each
//! character is.
//!
//! It breaks where a text that is only read does, see [`wrap`](super::wrap). But that one drops the
//! blanks at which it breaks, and here every character has its place.

use ratatui::buffer::CellWidth;
use ratatui::style::Style;
use unicode_segmentation::UnicodeSegmentation;

use super::wrap::{MIN_ROOM, Symbol, columns, words};

/// A terminal cell cannot hold a tab.
const TAB: &str = "    ";

/// A place between two characters of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextCursor {
    /// How many bytes of the text are before it.
    pub at: usize,
    /// Where a row is full, one place in the text is two on the screen: behind the last character
    /// of that row, which this is for, and before the first one of the next row.
    pub ends_row: bool,
}

impl TextCursor {
    pub fn at(at: usize) -> Self {
        let ends_row = false;
        Self { at, ends_row }
    }
}

#[derive(Debug, PartialEq)]
struct TextRow {
    start: usize,
    /// Without the line break.
    end: usize,
    /// Whether the same line goes on in the next row.
    goes_on: bool,
}

/// The rows of a text. There is always one, and the last column is only for the cursor.
pub struct TextRows<'a> {
    text: &'a str,
    /// The columns for the text.
    room: usize,
    rows: Vec<TextRow>,
}

impl<'a> TextRows<'a> {
    /// `width` is that of the screen, or 0 as long as nobody knows it.
    pub fn new(text: &'a str, width: u16) -> Self {
        let room = match usize::from(width) {
            0 => usize::MAX,
            width => (width - 1).max(MIN_ROOM),
        };
        let mut rows = Vec::new();
        let mut start = 0;
        for line in text.split('\n') {
            break_line(line, start, room, &mut rows);
            start += line.len() + 1;
        }
        Self { text, room, rows }
    }

    pub fn count(&self) -> usize {
        self.rows.len()
    }

    /// What the screen shows in this row.
    pub fn shown(&self, row: usize) -> String {
        let row = &self.rows[row];
        let text = self.text[row.start..row.end].replace('\t', TAB);
        text.replace(char::is_control, "")
    }

    /// The row and the column of a place in the text.
    pub fn place_of(&self, cursor: TextCursor) -> (usize, usize) {
        let begun = self.rows.partition_point(|row| row.start <= cursor.at);
        let mut row = begun.saturating_sub(1);
        if cursor.ends_row && row > 0 && self.rows[row].start == cursor.at {
            row -= 1;
        }
        let before = &self.text[self.rows[row].start..cursor.at];
        let column: usize = before.graphemes(true).map(width_of).sum();
        // Blanks at the end of a full row have no column of their own.
        (row, column.min(self.room))
    }

    /// The place in the text that is in this column: before the character there, or behind the
    /// last one of the row.
    pub fn at(&self, row: usize, column: usize) -> TextCursor {
        let row = &self.rows[row];
        let mut right = 0;
        for (at, symbol) in self.text[row.start..row.end].grapheme_indices(true) {
            let left = right;
            right += width_of(symbol);
            if column < right || left >= self.room {
                return TextCursor::at(row.start + at);
            }
        }
        TextCursor {
            at: row.end,
            ends_row: row.goes_on,
        }
    }
}

/// Add the rows of a line that begins at `start` of the text.
fn break_line(line: &str, start: usize, room: usize, rows: &mut Vec<TextRow>) {
    let symbols = line.graphemes(true).map(|text| Symbol {
        text,
        style: Style::default(),
        width: width_of(text),
    });
    let symbols: Vec<Symbol<'_>> = symbols.collect();
    let (mut row, mut at, mut used) = (start, start, 0);
    for word in words(&symbols) {
        // The blanks stay behind the word before them, also where there is no room for them.
        at += word.gap.iter().map(|blank| blank.text.len()).sum::<usize>();
        used += columns(word.gap);
        let width = columns(word.symbols);
        // One that is too long for any row does not need a new one.
        let fits = used + width <= room || width > room && used < room;
        let mut breaks = !fits;
        for symbol in word.symbols {
            if breaks || used + symbol.width > room && used > 0 {
                rows.push(TextRow {
                    start: row,
                    end: at,
                    goes_on: true,
                });
                (row, used, breaks) = (at, 0, false);
            }
            at += symbol.text.len();
            used += symbol.width;
        }
    }
    rows.push(TextRow {
        start: row,
        end: start + line.len(),
        goes_on: false,
    });
}

/// The columns of what the terminal shows as one character.
fn width_of(symbol: &str) -> usize {
    match symbol {
        "\t" => TAB.len(),
        _ if symbol.contains(char::is_control) => 0,
        _ => usize::from(symbol.cell_width()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is in each row, where `·` is a blank.
    fn rows(text: &str, width: u16) -> Vec<String> {
        let rows = TextRows::new(text, width);
        let shown = (0..rows.count()).map(|row| rows.shown(row).replace(' ', "·"));
        shown.collect()
    }

    #[test]
    fn a_text_breaks_between_words_and_keeps_its_blanks() {
        assert_eq!(rows("", 6), [""]);
        assert_eq!(rows("one\n\ntwo\n", 6), ["one", "", "two", ""]);
        assert_eq!(rows("hello world", 6), ["hello·", "world"]);
        assert_eq!(rows("hello   world", 6), ["hello···", "world"]);
        assert_eq!(rows("a longer one  ", 6), ["a·lon", "ger·", "one··"]);
        assert_eq!(rows("  indented", 20), ["··indented"]);
        assert_eq!(rows("\tx", 20), ["····x"]);
        // As long as no frame has been drawn.
        assert_eq!(rows("hello world", 0), ["hello·world"]);
    }

    #[test]
    fn chinese_breaks_as_in_a_text_that_is_read() {
        assert_eq!(
            rows("重试全部失败时，用户能看到", 11),
            ["重试全部失", "败时，用户", "能看到"]
        );
        // The comma takes the character before it along.
        assert_eq!(rows("重试全部失，用户", 11), ["重试全部", "失，用户"]);
        assert_eq!(rows("重试全部", 6), ["重试", "全部"]);
    }

    /// What the human sees and what the cursor does must not differ, whatever the width is.
    #[test]
    fn every_character_is_where_it_is_shown() {
        let text = "- 边框 在行尾a的汉字，不会（盖住）它\n3 个👍🏽 表情 👨\u{200d}👩\u{200d}👧 e\u{301}nd  \n\n\tThe 🇨🇦 quick";
        for width in 3..50 {
            let rows = TextRows::new(text, width);
            let mut place = (0, 0);
            for (at, symbol) in text.grapheme_indices(true) {
                let (row, column) = rows.place_of(TextCursor::at(at));
                let case = format!("{width} columns, {at} {symbol:?}");
                assert!((row, column) >= place, "{case}");
                assert!(column < usize::from(width), "{case}");
                place = (row, column);
                let is_blank = symbol.trim().is_empty();
                if is_blank {
                    continue;
                }
                let shown = rows.shown(row);
                let mut left = 0;
                let here = shown.graphemes(true).find(|it| {
                    let found = left == column && !it.trim().is_empty();
                    left += if found { 0 } else { width_of(it) };
                    found
                });
                assert_eq!(here, Some(symbol), "{case}: {shown:?}");
                // Each of its cells leads to it.
                for cell in column..column + width_of(symbol) {
                    assert_eq!(rows.at(row, cell), TextCursor::at(at), "{case}");
                }
            }
            let end = TextCursor::at(text.len());
            assert_eq!(rows.at(rows.count() - 1, 99), end);
        }
    }

    #[test]
    fn a_full_row_ends_behind_its_last_character() {
        let text = "重试全部";
        let rows = TextRows::new(text, 5);
        let middle = "重试".len();
        // Behind the first row, and not before the second one.
        let end = rows.at(0, 4);
        assert_eq!((end.at, end.ends_row), (middle, true));
        assert_eq!(rows.place_of(end), (0, 4));
        assert_eq!(rows.place_of(TextCursor::at(middle)), (1, 0));
        // The line ends there, so there is no next row.
        let end = rows.at(1, 4);
        assert_eq!(end, TextCursor::at(text.len()));
        assert_eq!(rows.place_of(end), (1, 4));
    }

    #[test]
    fn what_is_typed_at_the_end_of_a_row_goes_there_and_not_behind_its_blanks() {
        let rows = TextRows::new("hello   world", 6);
        let end = rows.at(0, 5);
        assert_eq!(end, TextCursor::at("hello".len()));
        // The blanks that have no room.
        for at in 5..8 {
            assert_eq!(rows.place_of(TextCursor::at(at)), (0, 5));
        }
        assert_eq!(rows.place_of(TextCursor::at(8)), (1, 0));
        let rows = TextRows::new("hell world", 6);
        let end = rows.at(0, 5);
        assert_eq!((end.at, end.ends_row), ("hell ".len(), true));
        assert_eq!(rows.place_of(end), (0, 5));
    }
}
