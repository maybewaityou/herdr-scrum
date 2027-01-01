//! One setting of a Machine in the text of `config.toml`: writing or removing it, while all the
//! rest of the text stays as it is, byte for byte.
//!
//! The human has arranged the file and written comments into it. So this does not write the
//! settings anew, but finds the place of the one that changes and puts the new value there. TOML
//! has several ways to write the same, and each stays as the human has chosen it.

use std::ops::Range;

use toml::de::DeTable;

/// The section with what the human wants of each Machine.
const MACHINES: &str = "machines";

/// `raw` with `key` of `[machines.machine]` set to `value`, or without it. `raw` is a valid file,
/// and `machine` the name of a Machine.
pub(super) fn with_machine_setting(
    raw: &str,
    machine: &str,
    key: &str,
    value: Option<&str>,
) -> Result<String, toml::de::Error> {
    let file = DeTable::parse(raw)?;
    let text = Text::new(raw);
    let machines = file.get_ref().get(MACHINES);
    let is_in_braces = machines.is_some_and(|it| text.is_inline(&it.span()));
    let sections = machines.and_then(|it| it.get_ref().as_table());
    let section = sections.and_then(|it| it.get(machine));
    let settings = section.and_then(|it| it.get_ref().as_table());
    let present = settings.and_then(|it| it.get_key_value(key));
    let is_inline = is_in_braces || section.is_some_and(|it| text.is_inline(&it.span()));

    let Some(value) = value else {
        return Ok(match present {
            Some((name, value)) => {
                let entry = text.entry_start(name.span().start)..value.span().end;
                text.without(entry, is_inline)
            }
            None => raw.to_string(),
        });
    };
    let value = toml::Value::String(value.to_string()).to_string();
    if let Some((_, present)) = present {
        return Ok(text.replaced(present.span(), &value));
    }

    let setting = format!("{key} = {value}");
    let last = settings.and_then(|it| last_entry(it));
    Ok(match (section, last) {
        // `mini = { priority = 1 }`, or `mini.priority = 1`, whose first part is written again.
        (Some(_), Some((name, end))) => {
            let start = text.entry_start(name);
            let path = &raw[start..name];
            if is_inline {
                text.inserted(end, &format!(", {path}{setting}"))
            } else {
                text.with_lines_below(end, &[&format!("{}{path}{setting}", text.indent(start))])
            }
        }
        (Some(section), None) if is_inline => text.with_first_in_braces(&section.span(), &setting),
        (Some(section), None) => text.with_lines_below(section.span().end, &[&setting]),
        (None, _) => {
            let header = format!("[{MACHINES}.{machine}]");
            let inline = format!("{machine} = {{ {setting} }}");
            match (machines, sections.and_then(last_entry_within)) {
                (Some(_), Some(end)) if is_in_braces => text.inserted(end, &format!(", {inline}")),
                (Some(machines), None) if is_in_braces => {
                    text.with_first_in_braces(&machines.span(), &inline)
                }
                (Some(machines), _) => match text.end_of_sections(machines.span(), sections) {
                    Some(end) => text.with_section_below(end, &header, &setting),
                    None => text.with_section_at_the_end(&header, &setting),
                },
                (None, _) => text.with_section_at_the_end(&header, &setting),
            }
        }
    })
}

/// The entry of `table` that comes last in the file: where its name starts, and where its value
/// ends.
fn last_entry(table: &DeTable<'_>) -> Option<(usize, usize)> {
    let places = table
        .iter()
        .map(|(name, value)| (name.span().start, value.span().end));
    places.max_by_key(|(_, end)| *end)
}

/// Where the last value in `table` ends, also in the tables that are written inside of it with
/// dots.
fn last_entry_within(table: &DeTable<'_>) -> Option<usize> {
    let ends = table.values().map(|value| {
        let within = value.get_ref().as_table().and_then(last_entry_within);
        value.span().end.max(within.unwrap_or_default())
    });
    ends.max()
}

/// The text of a file, and how lines end in it.
struct Text<'a> {
    raw: &'a str,
    newline: &'static str,
}

impl<'a> Text<'a> {
    fn new(raw: &'a str) -> Self {
        let newline = if raw.contains("\r\n") { "\r\n" } else { "\n" };
        Self { raw, newline }
    }

    /// Whether the table at `span` is written in braces. Otherwise it has a header in brackets,
    /// or it is only there because others have its name in front of them.
    fn is_inline(&self, span: &Range<usize>) -> bool {
        self.raw[span.start..].starts_with('{')
    }

    fn has_header(&self, span: &Range<usize>) -> bool {
        self.raw[span.start..].starts_with('[')
    }

    /// Where the line with `at` starts.
    fn line_start(&self, at: usize) -> usize {
        self.raw[..at].rfind('\n').map_or(0, |end| end + 1)
    }

    /// Where the line after the one with `at` starts, or where the file ends.
    fn next_line(&self, at: usize) -> usize {
        let end = self.raw[at..].find('\n');
        end.map_or(self.raw.len(), |end| at + end + 1)
    }

    /// Where an entry starts whose name starts at `name`. What comes before that in the same
    /// line, as in `mini.alias`, belongs to it.
    fn entry_start(&self, name: usize) -> usize {
        let line = self.line_start(name);
        let before = &self.raw[line..name];
        let after = before.rfind(['{', ',']).map_or(0, |at| at + 1);
        let blanks = before[after..].len() - before[after..].trim_start().len();
        line + after + blanks
    }

    /// The blanks in front of the line with `at`.
    fn indent(&self, at: usize) -> &'a str {
        let line = &self.raw[self.line_start(at)..at];
        &line[..line.len() - line.trim_start().len()]
    }

    fn replaced(&self, place: Range<usize>, by: &str) -> String {
        [&self.raw[..place.start], by, &self.raw[place.end..]].concat()
    }

    fn inserted(&self, at: usize, new: &str) -> String {
        self.replaced(at..at, new)
    }

    /// Put `lines` below the line with `at`.
    fn with_lines_below(&self, at: usize, lines: &[&str]) -> String {
        let below = self.next_line(at);
        let mut new = String::new();
        if !self.raw[..below].ends_with('\n') {
            new.push_str(self.newline);
        }
        for line in lines {
            new.push_str(line);
            new.push_str(self.newline);
        }
        self.inserted(below, &new)
    }

    /// Put the first entry into the braces at `place`.
    fn with_first_in_braces(&self, place: &Range<usize>, entry: &str) -> String {
        let inside = place.start + 1;
        let end = if self.raw[inside..].starts_with('}') {
            " "
        } else {
            ""
        };
        self.inserted(inside, &format!(" {entry}{end}"))
    }

    /// Where the last section of a Machine ends, or else `[machines]` itself. `None` if none has a
    /// header.
    fn end_of_sections(
        &self,
        machines: Range<usize>,
        sections: Option<&DeTable<'_>>,
    ) -> Option<usize> {
        let within = |table: &DeTable<'_>| last_entry_within(table).unwrap_or_default();
        let own = self.has_header(&machines).then(|| {
            // Those with a header of their own come after it, or before it.
            let entries = sections.into_iter().flat_map(|it| it.values());
            let entries = entries.filter(|it| !self.has_header(&it.span()));
            let ends = entries.map(|it| {
                let inside = it.get_ref().as_table().map(within);
                it.span().end.max(inside.unwrap_or_default())
            });
            (machines.start, ends.max().unwrap_or(machines.end))
        });
        let others = sections.into_iter().flat_map(|it| it.values());
        let others = others.filter(|it| self.has_header(&it.span()));
        let others = others.map(|it| {
            let inside = it.get_ref().as_table().map(within);
            let end = it.span().end.max(inside.unwrap_or_default());
            (it.span().start, end)
        });
        let last = own.into_iter().chain(others).max();
        last.map(|(_, end)| self.end_of_comments(end))
    }

    /// The end of the section whose last setting, or whose header, has its end at `at`. Comments
    /// right below belong to it, such as a setting that the human has turned off, unless the next
    /// header comes right after them: then they are about that one.
    fn end_of_comments(&self, at: usize) -> usize {
        let end = self.next_line(at);
        let mut below = end;
        while below < self.raw.len() {
            let next = self.next_line(below);
            let line = self.raw[below..next].trim();
            if line.is_empty() {
                break;
            }
            if line.starts_with('[') {
                return end;
            }
            below = next;
        }
        below
    }

    /// Put a section after the one that ends at `at`, which is the start of a line or the end
    /// of the file.
    fn with_section_below(&self, at: usize, header: &str, setting: &str) -> String {
        let (before, after) = self.raw.split_at(at);
        let newline = self.newline;
        let first = if before.ends_with('\n') { "" } else { newline };
        let is_apart = after.is_empty() || after.starts_with(['\n', '\r']);
        let last = if is_apart { "" } else { newline };
        let section = [first, newline, header, newline, setting, newline, last];
        self.inserted(at, &section.concat())
    }

    fn with_section_at_the_end(&self, header: &str, setting: &str) -> String {
        let newline = self.newline;
        let section = [header, newline, setting, newline].concat();
        let has_text = !self.raw.trim_start_matches('\u{feff}').is_empty();
        let is_apart = self.raw.ends_with("\n\n") || self.raw.ends_with("\r\n\r\n");
        let before = match (has_text, self.raw.ends_with('\n')) {
            (false, _) => "",
            (true, true) if is_apart => "",
            (true, true) => newline,
            (true, false) => &newline.repeat(2),
        };
        self.inserted(self.raw.len(), &[before, &section].concat())
    }

    /// Without the entry at `entry`. In its line, a comment after it stays.
    fn without(&self, entry: Range<usize>, is_inline: bool) -> String {
        if is_inline {
            return self.without_in_braces(entry);
        }
        let next = self.next_line(entry.end);
        let rest = &self.raw[entry.end..next];
        match rest.find('#') {
            Some(comment) => self.replaced(entry.start..entry.end + comment, ""),
            None => self.replaced(self.line_start(entry.start)..next, ""),
        }
    }

    /// The same where entries stand between commas: one of those goes as well.
    fn without_in_braces(&self, entry: Range<usize>) -> String {
        let after = &self.raw[entry.end..];
        let gap = after.len() - after.trim_start().len();
        if let Some(rest) = after[gap..].strip_prefix(',') {
            let blanks = rest.len() - rest.trim_start_matches([' ', '\t']).len();
            return self.replaced(entry.start..entry.end + gap + 1 + blanks, "");
        }
        let before = self.raw[..entry.start].trim_end();
        if before.ends_with(',') {
            return self.replaced(before.len() - 1..entry.end, "");
        }
        self.replaced(entry, "")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(raw: &str, key: &str, value: &str) -> String {
        with_machine_setting(raw, "mini", key, Some(value)).expect("valid")
    }

    fn clear(raw: &str, key: &str) -> String {
        with_machine_setting(raw, "mini", key, None).expect("valid")
    }

    /// `raw` with an alias, which goes again without a trace.
    fn round_trip(raw: &str, with: &str) {
        assert_eq!(set(raw, "alias", "M6"), with);
        let named = |text: &str| {
            let mut all: toml::Table = toml::from_str(text).expect("valid");
            let machines = all["machines"].as_table_mut().expect("a table");
            let mini = machines["mini"].as_table_mut().expect("a table");
            mini.remove("alias")
        };
        assert_eq!(named(with), Some(toml::Value::from("M6")), "{with}");
        assert_eq!(named(&clear(with, "alias")), None, "{with}");
    }

    #[test]
    fn only_the_value_changes_and_what_is_around_it_stays() {
        let raw = "# mine\n\n[machines . mini]   # the one in the cellar\n  \
                   alias='old'\t# what I call it\n\n  priority =  1\n\n\n[ui]\nlocale=\"zh\"";
        let new = set(raw, "alias", "Mac \"M6\" 主机");
        let written = toml::Value::from("Mac \"M6\" 主机").to_string();
        assert_eq!(new, raw.replace("'old'", &written));
        // The comment is the human's, also if the setting goes.
        let gone = raw.replace("alias='old'\t# what I call it", "# what I call it");
        assert_eq!(clear(raw, "alias"), gone);
        assert_eq!(clear(raw, "color"), raw);
    }

    #[test]
    fn a_setting_goes_with_its_line() {
        let raw = "[machines.mini]\n# above\nalias = \"M6\"\n\ncolor = \"pink\"";
        assert_eq!(
            clear(raw, "alias"),
            "[machines.mini]\n# above\n\ncolor = \"pink\""
        );
        assert_eq!(
            clear(raw, "color"),
            "[machines.mini]\n# above\nalias = \"M6\"\n\n"
        );
        let long = "[machines.mini]\nalias = \"\"\"\nM6\"\"\"\ncolor = \"pink\"\n";
        assert_eq!(clear(long, "alias"), "[machines.mini]\ncolor = \"pink\"\n");
    }

    #[test]
    fn a_new_setting_comes_after_the_others_of_the_machine() {
        for (raw, with) in [
            ("[machines.mini]", "[machines.mini]\nalias = \"M6\"\n"),
            (
                "[machines.mini] # here\n# priority = 2\n",
                "[machines.mini] # here\nalias = \"M6\"\n# priority = 2\n",
            ),
            (
                "[machines.mini]\n\tpriority = 1 # first\n\n# ui\n[ui]\n",
                "[machines.mini]\n\tpriority = 1 # first\n\talias = \"M6\"\n\n# ui\n[ui]\n",
            ),
            (
                "[machines.mini]\r\npriority = 1\r\n\r\n[ui]\r\n",
                "[machines.mini]\r\npriority = 1\r\nalias = \"M6\"\r\n\r\n[ui]\r\n",
            ),
            (
                "[machines]\nmini.priority = 1\nair.priority = 2\n",
                "[machines]\nmini.priority = 1\nmini.alias = \"M6\"\nair.priority = 2\n",
            ),
            (
                "machines.mini.priority = 1\ndefault_sprint_days = 7\n",
                "machines.mini.priority = 1\nmachines.mini.alias = \"M6\"\n\
                 default_sprint_days = 7\n",
            ),
            (
                "[machines]\nmini = { priority = 1 }\n",
                "[machines]\nmini = { priority = 1, alias = \"M6\" }\n",
            ),
            (
                "[machines]\nmini = {}\n",
                "[machines]\nmini = { alias = \"M6\" }\n",
            ),
            (
                "machines = { mini.priority = 1, air.priority = 2 }\n",
                "machines = { mini.priority = 1, mini.alias = \"M6\", air.priority = 2 }\n",
            ),
        ] {
            round_trip(raw, with);
            // Only blanks may be left of it: a last line that ends now, or those in braces.
            let without = clear(with, "alias").replace("{  }", "{}");
            assert_eq!(without.trim_end(), raw.trim_end());
        }
    }

    #[test]
    fn a_new_machine_gets_a_section_after_those_of_the_others() {
        const NEW: &str = "[machines.mini]\nalias = \"M6\"\n";
        for (raw, with) in [
            ("", NEW.to_string()),
            ("\u{feff}", format!("\u{feff}{NEW}")),
            ("# mine", format!("# mine\n\n{NEW}")),
            ("# mine\n\n", format!("# mine\n\n{NEW}")),
            ("[ui]\n", format!("[ui]\n\n{NEW}")),
            (
                "[machines.air]\npriority = 1\n# assign = false\n\n# the board\n[ui]\n",
                format!(
                    "[machines.air]\npriority = 1\n# assign = false\n\n{NEW}\n# the board\n[ui]\n"
                ),
            ),
            (
                "[machines.air]\npriority = 1\n# the board\n[ui]\n",
                format!("[machines.air]\npriority = 1\n\n{NEW}\n# the board\n[ui]\n"),
            ),
            (
                "[machines.vps]\n[ui]\n[machines.air]",
                format!("[machines.vps]\n[ui]\n[machines.air]\n\n{NEW}"),
            ),
            (
                "[machines]\nair.priority = 1\nvps = { priority = 2 }\n\n[ui]\n",
                format!("[machines]\nair.priority = 1\nvps = {{ priority = 2 }}\n\n{NEW}\n[ui]\n"),
            ),
            (
                "machines.air.priority = 1\ndefault_sprint_days = 7\n",
                format!("machines.air.priority = 1\ndefault_sprint_days = 7\n\n{NEW}"),
            ),
            (
                "machines = { air = { priority = 1 } }\n[ui]\n",
                "machines = { air = { priority = 1 }, mini = { alias = \"M6\" } }\n[ui]\n"
                    .to_string(),
            ),
            (
                "machines = {}\n",
                "machines = { mini = { alias = \"M6\" } }\n".to_string(),
            ),
        ] {
            round_trip(raw, &with);
        }
        let windows = "[machines.air]\r\n\r\n[ui]\r\n";
        let with = "[machines.air]\r\n\r\n[machines.mini]\r\nalias = \"M6\"\r\n\r\n[ui]\r\n";
        round_trip(windows, with);
    }

    #[test]
    fn between_commas_one_of_them_goes_as_well() {
        for (raw, without) in [
            ("{ alias = \"M6\", priority = 1 }", "{ priority = 1 }"),
            ("{ priority = 1, alias = \"M6\" }", "{ priority = 1 }"),
            (
                "{ priority = 1 , alias = \"M6\" , assign = true }",
                "{ priority = 1 , assign = true }",
            ),
            ("{alias = \"M6\"}", "{}"),
            (
                "{\n  priority = 1, # a, b\n  alias = \"M6\", # mine\n}",
                "{\n  priority = 1, # a, b\n  # mine\n}",
            ),
        ] {
            let file = |mini: &str| format!("[machines]\nmini = {mini} # here\n");
            assert_eq!(clear(&file(raw), "alias"), file(without));
        }
    }
}
