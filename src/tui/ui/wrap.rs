//! Breaking text into lines that fit the terminal. All text of the TUI that can be
//! longer than a line goes through here.
//!
//! Ratatui's own wrapping starts every further line at the left edge, and takes
//! Chinese, which is written without blanks, for one long word. It also lets a wide
//! character at the end of a line reach one column too far, over the border.

use std::{mem, slice};

use ratatui::buffer::CellWidth;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::fit_line;

/// The least room for text, whatever stands before it: one wide character.
pub(super) const MIN_ROOM: usize = 2;

/// `lines` in lines of at most `width` columns. Those that continue one are
/// indented like it.
pub(super) fn wrapped<'a>(
    lines: impl IntoIterator<Item = Line<'a>>,
    width: usize,
) -> Vec<Line<'static>> {
    let lines = lines.into_iter();
    lines.flat_map(|line| wrap(&line, width)).collect()
}

/// `text` behind `first`, in lines of at most `width` columns. `further` stands
/// before every line but the first; as wide as `first`, it keeps them aligned.
pub(super) fn hanging(
    first: Span<'static>,
    further: Span<'static>,
    text: &str,
    style: Style,
    width: usize,
) -> Vec<Line<'static>> {
    let lines = text.split('\n');
    let lines = lines.map(|line| Line::from(Span::styled(line, style)));
    hanging_lines(first, further, lines, width)
}

/// Like [`hanging`], for text in more than one style.
pub(super) fn hanging_lines<'a>(
    first: Span<'static>,
    further: Span<'static>,
    lines: impl IntoIterator<Item = Line<'a>>,
    width: usize,
) -> Vec<Line<'static>> {
    let mut rows = wrapped(lines, width.saturating_sub(first.width()));
    let mut before = first;
    for row in &mut rows {
        let before = mem::replace(&mut before, further.clone());
        row.spans.insert(0, before);
    }
    rows
}

/// [`hanging`] for a command, which prints text without styles.
pub fn hanging_text(first: &str, further: &str, text: &str, width: usize) -> Vec<String> {
    let [first, further] = [first, further].map(|before| Span::raw(before.to_string()));
    let rows = hanging(first, further, text, Style::default(), width);
    rows.iter().map(Line::to_string).collect()
}

/// Blanks that are as wide as `first`, for the lines after it.
pub(super) fn blanks(first: &Span<'_>) -> Span<'static> {
    Span::raw(" ".repeat(first.width()))
}

/// `text` as one paragraph in at most `max_rows` lines, with `before` in front of
/// each. If there is more of it, the last line is filled up and ends in `…`.
pub(super) fn clamped(
    before: Span<'static>,
    text: &str,
    style: Style,
    width: usize,
    max_rows: usize,
) -> Vec<Line<'static>> {
    clamped_parts(before, [Span::styled(text, style)], width, max_rows)
}

/// Like [`clamped`], for text in more than one style. A blank stands between two parts.
pub(super) fn clamped_parts<'a>(
    before: Span<'static>,
    parts: impl IntoIterator<Item = Span<'a>>,
    width: usize,
    max_rows: usize,
) -> Vec<Line<'static>> {
    let room = width.saturating_sub(before.width());
    let mut text = Line::default();
    for part in parts {
        for word in part.content.split_whitespace() {
            if !text.spans.is_empty() {
                text.push_span(Span::styled(" ", part.style));
            }
            text.push_span(Span::styled(word.to_string(), part.style));
        }
    }
    let rows = wrap_into(&text, room, max_rows).into_iter();
    rows.map(|mut row| {
        row.spans.insert(0, before.clone());
        fit_line(row, width)
    })
    .collect()
}

/// Like [`clamped_parts`], but the rows after the first start with `further`, which is as
/// wide as `first`, so that what continues it stays aligned.
pub(super) fn clamped_hanging<'a>(
    first: Span<'static>,
    further: Span<'static>,
    parts: impl IntoIterator<Item = Span<'a>>,
    width: usize,
    max_rows: usize,
) -> Vec<Line<'static>> {
    let room = width.saturating_sub(first.width());
    let mut text = Line::default();
    for part in parts {
        for word in part.content.split_whitespace() {
            if !text.spans.is_empty() {
                text.push_span(Span::styled(" ", part.style));
            }
            text.push_span(Span::styled(word.to_string(), part.style));
        }
    }
    let rows = wrap_into(&text, room, max_rows);
    let mut before = first;
    rows.into_iter()
        .map(|mut row| {
            let before = mem::replace(&mut before, further.clone());
            row.spans.insert(0, before);
            fit_line(row, width)
        })
        .collect()
}

/// One line of text in rows of at most `width` columns, all indented like it.
fn wrap(line: &Line<'_>, width: usize) -> Vec<Line<'static>> {
    wrap_into(line, width, usize::MAX)
}

/// Like [`wrap`], but the last of `max_rows` rows takes all that is left, however
/// long it is.
fn wrap_into(line: &Line<'_>, width: usize, max_rows: usize) -> Vec<Line<'static>> {
    // A terminal cell cannot hold a tab.
    let spans = line.spans.iter();
    let spans: Vec<Span<'_>> = spans
        .map(|span| Span::styled(span.content.replace('\t', "    "), span.style))
        .collect();
    let symbols: Vec<Symbol<'_>> = spans.iter().flat_map(symbols).collect();

    let mut start = Line {
        style: line.style,
        alignment: line.alignment,
        spans: Vec::new(),
    };
    if columns(&symbols) <= width {
        push(&mut start, &symbols);
        return vec![start];
    }

    let words = words(&symbols);
    let before = words.first().map_or(&[][..], |word| word.gap);
    let indent = columns(before).min(width / 2);
    if let Some(blank) = before.first() {
        start.push_span(Span::styled(" ".repeat(indent), blank.style));
    }
    let room = (width - indent).max(MIN_ROOM);
    let mut row = start.clone();
    let mut rows = Vec::new();
    let mut used = 0;
    for word in words {
        let gap = if used == 0 { &[] } else { word.gap };
        let (before, width) = (columns(gap), columns(word.symbols));
        let fits = used + before + width <= room || rows.len() + 1 == max_rows;
        // One that is too long for any row does not need a new one.
        if fits || width > room && used + before < room {
            push(&mut row, gap);
            used += before;
        } else {
            rows.push(mem::replace(&mut row, start.clone()));
            used = 0;
        }
        for symbol in word.symbols {
            if used + symbol.width > room && used > 0 && rows.len() + 1 < max_rows {
                rows.push(mem::replace(&mut row, start.clone()));
                used = 0;
            }
            push(&mut row, slice::from_ref(symbol));
            used += symbol.width;
        }
    }
    rows.push(row);
    rows
}

/// What the terminal shows as one character, and the columns it takes there.
pub(super) struct Symbol<'a> {
    pub text: &'a str,
    pub style: Style,
    pub width: usize,
}

fn symbols<'a>(span: &'a Span<'_>) -> impl Iterator<Item = Symbol<'a>> {
    // The same characters and widths as in the buffer that they are drawn to.
    let graphemes = span.styled_graphemes(Style::default());
    graphemes.map(|it| Symbol {
        text: it.symbol,
        style: it.style,
        width: usize::from(it.symbol.cell_width()),
    })
}

pub(super) fn columns(symbols: &[Symbol<'_>]) -> usize {
    symbols.iter().map(|symbol| symbol.width).sum()
}

/// Add `symbols` to the end of a row.
fn push(row: &mut Line<'static>, symbols: &[Symbol<'_>]) {
    for Symbol { text, style, .. } in symbols {
        match row.spans.last_mut() {
            Some(last) if last.style == *style => last.content.to_mut().push_str(text),
            _ => row.push_span(Span::styled(text.to_string(), *style)),
        }
    }
}

/// What stays on one row if it can.
pub(super) struct Word<'a> {
    /// The blanks before it.
    pub gap: &'a [Symbol<'a>],
    pub symbols: &'a [Symbol<'a>],
}

pub(super) fn words<'a>(symbols: &'a [Symbol<'a>]) -> Vec<Word<'a>> {
    let is_blank = |symbol: &Symbol<'_>| symbol.text.chars().all(char::is_whitespace);
    let mut words = Vec::new();
    let mut rest = symbols;
    while let Some(start) = rest.iter().position(|symbol| !is_blank(symbol)) {
        let (gap, text) = rest.split_at(start);
        let ends = |at: &usize| is_blank(&text[*at]) || can_break(&text[at - 1], &text[*at]);
        let end = (1..text.len()).find(ends).unwrap_or(text.len());
        let (symbols, after) = text.split_at(end);
        words.push(Word { gap, symbols });
        rest = after;
    }
    words
}

/// Whether a row may end between two characters without a blank between them:
/// next to a wide one, except that punctuation stays with what it belongs to.
fn can_break(before: &Symbol<'_>, after: &Symbol<'_>) -> bool {
    const OPENING: &str = "（【《〈「『“‘([{";
    const CLOSING: &str = "，。、；：！？）】》〉」』”’…—,.;:!?)]}%";
    (before.width > 1 || after.width > 1)
        && !OPENING.contains(before.text)
        && !CLOSING.contains(after.text)
}

#[cfg(test)]
mod tests {
    use ratatui::buffer::{Buffer, Cell};
    use ratatui::layout::Rect;
    use ratatui::widgets::{Paragraph, Widget, Wrap};

    use super::*;

    /// The rows of a text without styles.
    fn wrap(line: &str, width: usize) -> Vec<String> {
        let rows = wrapped([Line::raw(line)], width);
        rows.iter().map(Line::to_string).collect()
    }

    /// The same by ratatui, whose wrapping is only right for narrow characters.
    fn wrap_by_ratatui(line: &str, width: u16) -> Vec<String> {
        let text = Paragraph::new(line).wrap(Wrap { trim: false });
        let height = u16::try_from(text.line_count(width)).expect("a height");
        let mut buffer = Buffer::empty(Rect::new(0, 0, width, height));
        text.render(buffer.area, &mut buffer);
        let rows = buffer.content().chunks(usize::from(width));
        let text = |row: &[Cell]| row.iter().map(Cell::symbol).collect::<String>();
        rows.map(|row| text(row).trim_end().to_string()).collect()
    }

    #[test]
    fn english_is_wrapped_as_by_ratatui() {
        let text = "The forms for a message to an agent, a block reason and an unblock note \
                    grow with their text (and wrap it); `cargo test --locked` still passes.";
        for width in 12..=140 {
            let rows = wrap(text, width);
            assert_eq!(rows, wrap_by_ratatui(text, width as u16), "{width} columns");
        }
    }

    #[test]
    fn no_row_is_too_wide() {
        // Behind a blank, ratatui gives a wide character one column too many.
        let text = "- 边框 在行尾a的汉字 也不会 盖住它，3 个👍🏽 表情";
        for width in 2..60 {
            for row in wrapped([Line::raw(text)], width) {
                let columns: u16 = row.spans.iter().map(|it| it.content.cell_width()).sum();
                assert!(usize::from(columns) <= width, "{width} columns: {row}");
            }
        }
    }

    #[test]
    fn a_text_keeps_its_styles() {
        let (bold, plain) = (Style::new().bold(), Style::new());
        let line = Line::from(vec![
            Span::styled("one two", bold),
            Span::styled(" three", plain),
        ]);
        let rows = hanging_lines(Span::raw("- "), Span::raw("  "), [line.clone()], 9);
        let expected = [
            Line::from(vec![Span::raw("- "), Span::styled("one two", bold)]),
            Line::from(vec![Span::raw("  "), Span::styled("three", plain)]),
        ];
        assert_eq!(rows, expected);
        assert_eq!(wrapped([line.clone()], 13), [line], "nothing to do");
    }

    #[test]
    fn chinese_breaks_anywhere_but_before_punctuation() {
        assert_eq!(
            wrap("重试全部失败时，用户能看到", 10),
            ["重试全部失", "败时，用户", "能看到"]
        );
        // The comma does not fit, and takes the character before it along.
        assert_eq!(wrap("重试失败了，用户", 10), ["重试失败", "了，用户"]);
        assert_eq!(wrap("看到原因（重试）", 10), ["看到原因", "（重试）"]);
    }

    #[test]
    fn words_stay_whole_next_to_chinese() {
        assert_eq!(
            wrap("运行 cargo test 后显示 retry.rs，不报错", 16),
            ["运行 cargo test", "后显示", "retry.rs，不报错"]
        );
        assert_eq!(wrap("用`cargo fmt`检查", 11), ["用`cargo", "fmt`检查"]);
        assert_eq!(wrap("one two  three", 8), ["one two", "three"]);
        assert_eq!(wrap("one  two", 8), ["one  two"]);
    }

    #[test]
    fn a_word_longer_than_a_row_is_cut() {
        assert_eq!(
            wrap("in /very/long/path/file.rs now", 10),
            ["in /very/l", "ong/path/f", "ile.rs now"]
        );
        assert_eq!(wrap("中文", 1), ["中", "文"], "a row holds one character");
    }

    #[test]
    fn the_last_line_of_a_clamped_text_is_filled_up() {
        let lines = |text: &str, width| -> Vec<String> {
            let lines = clamped(Span::raw("  "), text, Style::default(), width, 2);
            lines.iter().map(Line::to_string).collect()
        };
        let text = "Sync as soon as an agent changes its status";
        assert_eq!(lines(text, 18), ["  Sync as soon as", "  an agent change…"]);
        assert_eq!(lines("one two three", 9), ["  one two", "  three"]);
        assert_eq!(lines("one\n\ttwo", 9), ["  one two"], "one paragraph");
        assert_eq!(
            lines("重试全部失败时，用户能看到原因", 12),
            ["  重试全部失", "  败时，用…"]
        );
        assert_eq!(lines("a/very/long/path", 9), ["  a/very/", "  long/p…"]);
    }

    #[test]
    fn the_parts_of_a_clamped_text_keep_their_styles() {
        let bold = Style::default().bold();
        let parts = [Span::styled("fix", bold), Span::raw(" the  login ")];
        let lines = clamped_parts(Span::raw("  "), parts, 9, 2);
        assert_eq!(
            lines,
            [
                Line::from(vec![
                    Span::raw("  "),
                    Span::styled("fix", bold),
                    Span::raw(" the")
                ]),
                Line::from(vec![Span::raw("  "), Span::raw("login")]),
            ]
        );
    }

    #[test]
    fn further_rows_are_indented_like_the_first() {
        assert_eq!(wrap("  - one two", 7), ["  - one", "  two"]);
        assert_eq!(wrap("", 7), [""]);
        let lines = hanging(
            Span::raw("[x] "),
            Span::raw("    "),
            "one two\n\tthree",
            Style::default(),
            12,
        );
        let text: Vec<String> = lines.iter().map(Line::to_string).collect();
        assert_eq!(text, ["[x] one two", "        thre", "        e"]);
    }
}
