//! Breaking the text of an entry into lines that fit the terminal.
//!
//! Ratatui's own wrapping starts every further line at the left edge, and takes
//! Chinese, which is written without blanks, for one long word.

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::fit_line;

/// The least room for text, whatever stands before it: one wide character.
const MIN_ROOM: usize = 2;

/// `text` behind `first`, in lines of at most `width` columns. `further` stands
/// before every line but the first; as wide as `first`, it keeps them aligned.
pub(super) fn hanging(
    first: Span<'static>,
    further: Span<'static>,
    text: &str,
    style: Style,
    width: usize,
) -> Vec<Line<'static>> {
    let room = width.saturating_sub(first.width());
    // A terminal cell cannot hold a tab.
    let text = text.replace('\t', "    ");
    let rows = text.split('\n').flat_map(|line| wrap(line, room));
    let mut before = first;
    rows.map(|row| {
        let before = std::mem::replace(&mut before, further.clone());
        Line::from(vec![before, Span::styled(row, style)])
    })
    .collect()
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
    let room = width.saturating_sub(before.width());
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let rows = wrap_into(&text, room, max_rows).into_iter();
    rows.map(|row| {
        let line = Line::from(vec![before.clone(), Span::styled(row, style)]);
        fit_line(line, width)
    })
    .collect()
}

/// One line of text in rows of at most `width` columns, all indented like it.
fn wrap(line: &str, width: usize) -> Vec<String> {
    wrap_into(line, width, usize::MAX)
}

/// Like [`wrap`], but the last of `max_rows` rows takes all that is left, however
/// long it is.
fn wrap_into(line: &str, width: usize, max_rows: usize) -> Vec<String> {
    let text = line.trim_start();
    let indent = columns(&line[..line.len() - text.len()]).min(width / 2);
    let room = (width - indent).max(MIN_ROOM);
    let mut rows = vec![" ".repeat(indent)];
    let mut used = 0;
    // `Span` has the same idea of a character as the buffer it is drawn to.
    let span = Span::raw(text);
    let symbols = span.styled_graphemes(Style::default());
    for word in words(symbols.map(|it| (it.symbol, columns(it.symbol)))) {
        let gap = if used == 0 { 0 } else { word.gap };
        let fits = used + gap + word.width <= room || rows.len() == max_rows;
        // One that is too long for any row does not need a new one.
        if fits || word.width > room && used + gap < room {
            push(&mut rows, &" ".repeat(gap));
            used += gap;
        } else {
            rows.push(" ".repeat(indent));
            used = 0;
        }
        for (symbol, width) in word.symbols {
            if used + width > room && used > 0 && rows.len() < max_rows {
                rows.push(" ".repeat(indent));
                used = 0;
            }
            push(&mut rows, symbol);
            used += width;
        }
    }
    rows
}

fn push(rows: &mut [String], text: &str) {
    if let Some(row) = rows.last_mut() {
        row.push_str(text);
    }
}

/// What stays on one row if it can.
#[derive(Default)]
struct Word<'a> {
    /// The blank columns before it.
    gap: usize,
    symbols: Vec<(&'a str, usize)>,
    width: usize,
}

fn words<'a>(symbols: impl Iterator<Item = (&'a str, usize)>) -> Vec<Word<'a>> {
    let mut words: Vec<Word<'a>> = Vec::new();
    let mut gap = 0;
    let mut before = "";
    for (symbol, width) in symbols {
        if symbol.chars().all(char::is_whitespace) {
            gap += width;
            continue;
        }
        if words.is_empty() || gap > 0 || can_break(before, symbol) {
            words.push(Word {
                gap,
                ..Word::default()
            });
        }
        if let Some(word) = words.last_mut() {
            word.symbols.push((symbol, width));
            word.width += width;
        }
        gap = 0;
        before = symbol;
    }
    words
}

/// Whether a row may end between two characters without a blank between them:
/// next to a wide one, except that punctuation stays with what it belongs to.
fn can_break(before: &str, after: &str) -> bool {
    const OPENING: &str = "（【《〈「『“‘([{";
    const CLOSING: &str = "，。、；：！？）】》〉」』”’…—,.;:!?)]}%";
    (columns(before) > 1 || columns(after) > 1)
        && !OPENING.contains(before)
        && !CLOSING.contains(after)
}

fn columns(text: &str) -> usize {
    Span::raw(text).width()
}

#[cfg(test)]
mod tests {
    use super::*;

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
