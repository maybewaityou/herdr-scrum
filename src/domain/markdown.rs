//! Reading Markdown that people and agents write about an item as plain text for a card.

/// The first block of `text` that has something in it once its Markdown marks are gone, as
/// one line. `None` if there is no such text.
pub fn excerpt(text: &str) -> Option<String> {
    blocks(text)
        .into_iter()
        .find_map(|lines| one_line(&clean_lines(&lines)))
}

/// All of `text` without its Markdown marks, as one line. `None` if nothing is left.
pub fn plain(text: &str) -> Option<String> {
    let blocks = blocks(text);
    let lines = blocks
        .iter()
        .filter_map(|lines| one_line(&clean_lines(lines)));
    let lines: Vec<String> = lines.collect();
    (!lines.is_empty()).then(|| lines.join(" "))
}

fn one_line(lines: &[String]) -> Option<String> {
    let line = lines.join(" ");
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then_some(line)
}

/// The blocks of `text`, each a run of lines. A blank line ends a block, and so does a fence
/// of code; blank lines inside one do not. The lines of a fence are part of its block, but the
/// lines that open and close it are not.
fn blocks(text: &str) -> Vec<Vec<&str>> {
    let mut blocks = Vec::new();
    let mut current = Vec::new();
    let mut fence: Option<&str> = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(open) = fence {
            if trimmed.starts_with(open) {
                fence = None;
                flush(&mut blocks, &mut current);
            } else {
                current.push(line);
            }
            continue;
        }
        if let Some(marker) = ["```", "~~~"]
            .into_iter()
            .find(|marker| trimmed.starts_with(marker))
        {
            flush(&mut blocks, &mut current);
            fence = Some(marker);
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut blocks, &mut current);
        } else {
            current.push(line);
        }
    }
    flush(&mut blocks, &mut current);
    blocks
}

fn flush<'a>(blocks: &mut Vec<Vec<&'a str>>, current: &mut Vec<&'a str>) {
    if !current.is_empty() {
        blocks.push(std::mem::take(current));
    }
}

fn clean_lines(lines: &[&str]) -> Vec<String> {
    let mut cleaned = Vec::new();
    for line in lines {
        let Some(line) = clean_line(line) else {
            continue;
        };
        if !line.is_empty() {
            cleaned.push(line);
        }
    }
    cleaned
}

fn clean_line(line: &str) -> Option<String> {
    let mut line = line.trim();
    while let Some(rest) = line.strip_prefix('>') {
        line = rest.trim_start();
    }
    if is_rule(line) {
        return None;
    }
    if let Some(text) = heading(line) {
        line = text;
    }
    if let Some(text) = list_item(line) {
        line = text;
    }
    let text = strip_inline(line);
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// A line of only three or more of `-`, `*` or `_`, with blanks between.
fn is_rule(line: &str) -> bool {
    let marks: Vec<char> = line.chars().filter(|ch| !ch.is_whitespace()).collect();
    marks.len() >= 3
        && matches!(marks[0], '-' | '*' | '_')
        && marks.iter().all(|ch| *ch == marks[0])
}

/// The text of a heading, without its opening and closing `#`.
fn heading(line: &str) -> Option<&str> {
    let hashes = line.len() - line.trim_start_matches('#').len();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &line[hashes..];
    let rest = if rest.is_empty() {
        ""
    } else {
        rest.strip_prefix(' ').or_else(|| rest.strip_prefix('\t'))?
    };
    let rest = rest.trim();
    let without = rest.trim_end_matches('#');
    let has_closing = without.len() < rest.len()
        && (without.is_empty() || without.ends_with(' ') || without.ends_with('\t'));
    let text = if has_closing {
        without.trim_end()
    } else {
        rest
    };
    Some(text)
}

/// The text of a list item, without its marker and checkbox.
fn list_item(line: &str) -> Option<&str> {
    let rest = match ["- ", "* ", "+ "]
        .into_iter()
        .find_map(|marker| line.strip_prefix(marker))
    {
        Some(rest) => rest,
        None => {
            let digits = line.len()
                - line
                    .trim_start_matches(|ch: char| ch.is_ascii_digit())
                    .len();
            if digits == 0 {
                return None;
            }
            let rest = &line[digits..];
            let rest = rest.strip_prefix('.').or_else(|| rest.strip_prefix(')'))?;
            rest.strip_prefix(' ').or_else(|| rest.strip_prefix('\t'))?
        }
    };
    let rest = rest.trim_start();
    Some(checkbox(rest).unwrap_or(rest))
}

/// What stands after a checkbox such as `[ ]` or `[x]`.
fn checkbox(rest: &str) -> Option<&str> {
    let rest = rest.strip_prefix('[')?;
    let mark = rest.chars().next()?;
    if !matches!(mark, ' ' | 'x' | 'X') {
        return None;
    }
    let rest = rest[mark.len_utf8()..].strip_prefix(']')?;
    if rest.is_empty() || rest.starts_with(char::is_whitespace) {
        Some(rest.trim_start())
    } else {
        None
    }
}

/// `text` without inline Markdown marks: code, links, emphasis and strikethrough.
fn strip_inline(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        // A backslash keeps the next character as it is.
        if let Some(after) = rest.strip_prefix('\\')
            && let Some(ch) = after.chars().next()
            && ch.is_ascii_punctuation()
        {
            out.push(ch);
            rest = &after[ch.len_utf8()..];
            continue;
        }

        // Code: the text stays, the backticks go.
        if rest.starts_with('`') {
            let ticks = rest.len() - rest.trim_start_matches('`').len();
            let (open, content) = rest.split_at(ticks);
            if let Some(at) = content.find(open) {
                out.push_str(&content[..at]);
                rest = &content[at + ticks..];
            } else {
                rest = content;
            }
            continue;
        }

        // An image or a link keeps the text that it shows.
        if rest.starts_with("![")
            && let Some((shown, after)) = link(&rest[1..])
        {
            out.push_str(&strip_inline(shown));
            rest = after;
            continue;
        }
        if rest.starts_with('[')
            && let Some((shown, after)) = link(rest)
        {
            out.push_str(&strip_inline(shown));
            rest = after;
            continue;
        }

        // Emphasis and strikethrough.
        let delimiters: &[(&str, bool)] = &[
            ("**", false),
            ("__", true),
            ("~~", false),
            ("*", false),
            ("_", true),
        ];
        let mut emphasized = false;
        for &(delimiter, needs_boundary) in delimiters {
            if let Some((inner, after)) = emphasis(rest, delimiter, needs_boundary, &out) {
                out.push_str(&strip_inline(inner));
                rest = after;
                emphasized = true;
                break;
            }
        }
        if emphasized {
            continue;
        }

        let ch = rest.chars().next().expect("not empty");
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    out
}

/// `shown` and what follows `s`, where `s` starts with `[shown](url)`, `[shown][ref]` or
/// `[shown](url)` after an image's `!`.
fn link(s: &str) -> Option<(&str, &str)> {
    let rest = s.strip_prefix('[')?;
    let close = rest.find(']')?;
    let shown = &rest[..close];
    let after = &rest[close + 1..];
    let end = if let Some(inner) = after.strip_prefix('(') {
        inner.find(')').map(|at| at + 2)
    } else {
        let inner = after.strip_prefix('[')?;
        inner.find(']').map(|at| at + 2)
    }?;
    Some((shown, &after[end..]))
}

/// The text between `delimiter` and the next one, and what follows it, unless the opening or
/// closing one is beside a blank or inside a word where `needs_boundary` says so.
fn emphasis<'a>(
    rest: &'a str,
    delimiter: &str,
    needs_boundary: bool,
    out: &str,
) -> Option<(&'a str, &'a str)> {
    let after = rest.strip_prefix(delimiter)?;
    let first = after.chars().next()?;
    if first.is_whitespace() {
        return None;
    }
    if needs_boundary && out.chars().next_back().is_some_and(char::is_alphanumeric) {
        return None;
    }
    let close = after.find(delimiter)?;
    let inner = &after[..close];
    let last = inner.chars().last()?;
    if last.is_whitespace() {
        return None;
    }
    let after = &after[close + delimiter.len()..];
    if needs_boundary && after.chars().next().is_some_and(char::is_alphanumeric) {
        return None;
    }
    Some((inner, after))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_block_that_has_text_is_taken() {
        let text = "\n\n---\n\n## Summary\n\nThe body starts here.\n\nAnother paragraph.";
        assert_eq!(excerpt(text).as_deref(), Some("Summary"));
        assert_eq!(
            plain(text).as_deref(),
            Some("Summary The body starts here. Another paragraph.")
        );
        assert_eq!(excerpt("  \n\t\n"), None);
        assert_eq!(plain("---\n***\n"), None);
    }

    #[test]
    fn lines_of_a_paragraph_make_one_line() {
        let text = "first line\nsecond line\n\nnext paragraph";
        assert_eq!(excerpt(text).as_deref(), Some("first line second line"));
        assert_eq!(
            plain(text).as_deref(),
            Some("first line second line next paragraph")
        );
    }

    #[test]
    fn headings_lists_quotes_and_rules_lose_their_marks() {
        let cases = [
            ("# One", "One"),
            ("###### Six", "Six"),
            ("## Two ##", "Two"),
            ("- item", "item"),
            ("* item", "item"),
            ("+ item", "item"),
            ("  - nested", "nested"),
            ("1. first", "first"),
            ("12) twelfth", "twelfth"),
            ("- [ ] open", "open"),
            ("- [x] done", "done"),
            ("> quoted", "quoted"),
            ("> - listed", "listed"),
            ("#not a heading", "#not a heading"),
            ("#5", "#5"),
            ("word-in-one", "word-in-one"),
        ];
        for (input, expected) in cases {
            assert_eq!(excerpt(input).as_deref(), Some(expected), "{input}");
        }
        assert_eq!(excerpt("---\n\n# Real"), Some("Real".to_string()));
    }

    #[test]
    fn code_loses_its_fences_and_backticks_but_keeps_the_text() {
        let fenced = "```rust\nlet retry = 3;\n```";
        assert_eq!(excerpt(fenced).as_deref(), Some("let retry = 3;"));
        let tilde = "~~~\n\nfn main() {}\nline two\n\n~~~";
        assert_eq!(excerpt(tilde).as_deref(), Some("fn main() {} line two"));
        let inline = "run `cargo test --locked` first";
        assert_eq!(
            excerpt(inline).as_deref(),
            Some("run cargo test --locked first")
        );
        let unmatched = "a ` b";
        assert_eq!(excerpt(unmatched).as_deref(), Some("a b"));
    }

    #[test]
    fn emphasis_links_and_images_lose_their_marks() {
        let cases = [
            ("**bold** and _italic_", "bold and italic"),
            ("*one* word and __two__ words", "one word and two words"),
            ("~~gone~~ now", "gone now"),
            ("see [the docs](https://example.com/a_b)", "see the docs"),
            ("an ![image](retry.png) here", "an image here"),
            ("[text][ref] goes on", "text goes on"),
            ("snake_case_name stays", "snake_case_name stays"),
            ("2 * 3 * 4 is math", "2 * 3 * 4 is math"),
            ("escaped \\*star\\* stays", "escaped *star* stays"),
        ];
        for (input, expected) in cases {
            assert_eq!(excerpt(input).as_deref(), Some(expected), "{input}");
        }
    }

    #[test]
    fn chinese_text_is_kept_as_it_is() {
        let text = "## 背景\n\n断网后重试，最多 `3` 次。\n第二行";
        assert_eq!(excerpt(text).as_deref(), Some("背景"));
        assert_eq!(
            plain("## 背景\n\n断网后重试，最多 `3` 次。\n第二行").as_deref(),
            Some("背景 断网后重试，最多 3 次。 第二行")
        );
    }
}
