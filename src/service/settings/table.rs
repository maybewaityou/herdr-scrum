//! What the documentation says about each setting: its table is the only place that describes
//! them, and `config list` prints it.

/// `docs/configuration.md` and its translation.
const ENGLISH: &str = include_str!("../../../docs/configuration.md");
const CHINESE: &str = include_str!("../../../docs/configuration.zh-CN.md");

/// A row of the table. Where the human chooses a name, it has one in angle brackets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The sections that the setting is in, and its own name: `review`, `auto_done`.
    pub path: Vec<&'static str>,
    /// The cells as Markdown, for [`plain`].
    pub values: &'static str,
    pub default: &'static str,
    pub purpose: &'static str,
}

/// All rows, in the language `locale` of `[ui]`.
pub fn rows(locale: &str) -> Vec<Row> {
    let page = match locale {
        "zh" => CHINESE,
        _ => ENGLISH,
    };
    // It is the first table of the page. Its first two lines are the heading.
    let lines = page.lines().skip_while(|line| !line.starts_with('|'));
    let lines = lines.take_while(|line| line.starts_with('|')).skip(2);
    lines.filter_map(row).collect()
}

fn row(line: &'static str) -> Option<Row> {
    let mut cells = line.trim_matches('|').split(" | ").map(str::trim);
    let path = path(cells.next()?);
    Some(Row {
        path,
        values: cells.next()?,
        default: cells.next()?,
        purpose: cells.next()?,
    })
}

/// `cell` without the backticks around what is a value in TOML: that has quotes or brackets of
/// its own, or is a number. Around a name, such as that of a command, they stay.
pub fn plain(cell: &str) -> String {
    let parts = cell.split('`').enumerate().map(|(index, part)| {
        let is_code = index % 2 == 1;
        let is_name = part.starts_with(|it: char| it.is_ascii_alphabetic())
            && !matches!(part, "true" | "false");
        match is_code && is_name {
            true => format!("`{part}`"),
            false => part.to_string(),
        }
    });
    parts.collect()
}

/// The path of `` `[section]` `name` ``, where either of the two can be missing.
fn path(cell: &'static str) -> Vec<&'static str> {
    let names = cell.split('`').map(str::trim);
    let names = names.filter(|name| !name.is_empty());
    names
        .flat_map(|name| name.trim_matches(['[', ']']).split('.'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_languages_describe_the_same_settings() {
        let paths = |locale| {
            let rows = rows(locale);
            rows.into_iter().map(|row| row.path).collect::<Vec<_>>()
        };
        assert_eq!(paths("en"), paths("zh"));
        assert!(paths("en").contains(&vec!["machines", "<name>", "alias"]));
    }

    /// `config list` prints the cells as they are, so Markdown in there would be seen.
    #[test]
    fn a_description_is_one_plain_sentence() {
        for locale in ["en", "zh"] {
            for row in rows(locale) {
                for text in [row.values, row.default, row.purpose] {
                    assert!(!text.is_empty(), "{row:?}");
                    assert!(!text.contains("](") && !text.contains("**"), "{row:?}");
                    assert!(!text.ends_with(['.', '。']), "{row:?}");
                }
            }
        }
    }
}
