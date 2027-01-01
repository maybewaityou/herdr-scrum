//! Acceptance criteria: what one item must meet, and the Reviewer's verdict on
//! each of them.
//!
//! They are written as free text. Every Markdown list item in it is one
//! criterion; without a list, the whole text is one.

use serde::Serialize;

use super::verdict::{EntryVerdict, parse_verdicts, same_text};

/// One acceptance criterion with the Reviewer's verdict on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Criterion {
    /// Without the list marker; it can have several lines.
    pub text: String,
    /// `None` while no Reviewer has judged it.
    pub met: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// How far the list item is indented in the text.
    #[serde(skip)]
    pub indent: usize,
}

impl Criterion {
    fn new(text: &str, indent: usize) -> Self {
        Self {
            text: text.to_string(),
            met: None,
            note: None,
            indent,
        }
    }

    pub fn mark(&self) -> &'static str {
        match self.met {
            Some(true) => "[x]",
            Some(false) => "[!]",
            None => "[ ]",
        }
    }
}

/// A piece of the text, in the order written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcceptancePart {
    Criterion(Criterion),
    /// What is written around a list, such as a heading. Nobody judges it.
    Context(String),
}

/// The acceptance criteria of one item.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Acceptance {
    pub parts: Vec<AcceptancePart>,
}

impl Acceptance {
    /// Take the text apart and add the verdicts. A verdict on a text that is no
    /// longer among the criteria is left out: nobody judged what is there now.
    pub fn read(text: Option<&str>, verdicts: &[EntryVerdict]) -> Self {
        let mut parts = split(text.unwrap_or_default());
        for part in &mut parts {
            if let AcceptancePart::Criterion(criterion) = part
                && let Some(verdict) = verdicts
                    .iter()
                    .find(|verdict| same_text(&verdict.text, &criterion.text))
            {
                criterion.met = Some(verdict.met);
                criterion.note = verdict.note.clone();
            }
        }
        Self { parts }
    }

    pub fn criteria(&self) -> impl Iterator<Item = &Criterion> {
        self.parts.iter().filter_map(|part| match part {
            AcceptancePart::Criterion(criterion) => Some(criterion),
            AcceptancePart::Context(_) => None,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Whether a Reviewer has judged any of the criteria.
    pub fn is_judged(&self) -> bool {
        self.criteria().any(|criterion| criterion.met.is_some())
    }

    /// How many criteria are met, such as `2/3`.
    pub fn summary(&self) -> String {
        let met = self.criteria().filter(|it| it.met == Some(true)).count();
        format!("{met}/{}", self.criteria().count())
    }

    /// The text with the criteria numbered, as `--criteria-json` refers to them.
    pub fn numbered(&self) -> String {
        let mut number = 0;
        let lines = self.parts.iter().map(|part| match part {
            AcceptancePart::Context(text) => text.clone(),
            AcceptancePart::Criterion(criterion) => {
                number += 1;
                let marker = format!("{:indent$}{number}. ", "", indent = criterion.indent);
                format!("{marker}{}", hanging(&criterion.text, marker.len()))
            }
        });
        lines.collect::<Vec<_>>().join("\n")
    }

    /// Parse a Reviewer's `--criteria-json`; see [`parse_verdicts`].
    pub fn parse_verdicts(&self, raw: &str) -> Result<Vec<EntryVerdict>, String> {
        let texts: Vec<&str> = self.criteria().map(|it| it.text.as_str()).collect();
        parse_verdicts("--criteria-json", "acceptance criteria", &texts, raw)
    }

    /// Why the item cannot be approved, if it cannot: an approval says that
    /// every single criterion is met.
    pub fn approval_problem(&self) -> Option<String> {
        let with = |met: Option<bool>| {
            let numbered = self.criteria().zip(1..);
            let found = numbered.filter(|(criterion, _)| criterion.met == met);
            let found: Vec<_> = found
                .map(|(criterion, number)| format!("{number}. {}", one_line(&criterion.text)))
                .collect();
            (!found.is_empty()).then(|| found.join("; "))
        };
        if let Some(unmet) = with(Some(false)) {
            return Some(format!(
                "an item with an unmet acceptance criterion cannot be approved; unmet: {unmet}"
            ));
        }
        let missing = with(None)?;
        Some(format!(
            "an approval must report every acceptance criterion with --criteria-json; \
             missing: {missing}"
        ))
    }
}

/// `text` with all lines but the first indented, to stand behind a marker.
pub fn hanging(text: &str, indent: usize) -> String {
    let mut lines = text.lines();
    let mut out = lines.next().unwrap_or_default().to_string();
    for line in lines {
        out.push('\n');
        if !line.is_empty() {
            out.push_str(&" ".repeat(indent));
            out.push_str(line);
        }
    }
    out
}

/// `text` with a `> ` before each line, so that whatever is in there can be told from the text
/// around it.
pub fn quoted(text: &str) -> String {
    // What a program has printed can have a carriage return in the middle of a line.
    let lines = text.lines().flat_map(|line| line.split('\r'));
    let quote = |line: &str| format!("> {line}").trim_end().to_string();
    lines.map(quote).collect::<Vec<_>>().join("\n")
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn split(text: &str) -> Vec<AcceptancePart> {
    let mut parts: Vec<AcceptancePart> = Vec::new();
    let mut fence: Option<&str> = None;
    let mut after_blank = false;
    // Where the text of the current list item starts in its line.
    let mut item_at = 0;
    for line in text.trim().lines() {
        let line = line.trim_end();
        let bare = line.trim_start();
        let indent = line.len() - bare.len();
        if bare.is_empty() {
            after_blank = true;
            continue;
        }

        let in_fence = fence.is_some();
        let marker = ["```", "~~~"].into_iter().find(|it| bare.starts_with(it));
        fence = match (fence, marker) {
            (None, marker) => marker,
            (Some(open), Some(marker)) if open == marker => None,
            (open, _) => open,
        };

        if !in_fence && let Some(item) = list_item(bare) {
            item_at = line.len() - item.len();
            parts.push(AcceptancePart::Criterion(Criterion::new(item, indent)));
            after_blank = false;
            continue;
        }
        let continues = match parts.last() {
            None => false,
            Some(AcceptancePart::Context(_)) => true,
            // Markdown lets the text of a list item go on without indentation.
            Some(AcceptancePart::Criterion(criterion)) => {
                indent > criterion.indent
                    || in_fence
                    || !after_blank && marker.is_none() && !bare.starts_with('#')
            }
        };
        let blank = if after_blank { "\n" } else { "" };
        after_blank = false;
        match parts.last_mut() {
            Some(AcceptancePart::Context(text)) if continues => {
                text.push_str(&format!("{blank}\n{line}"));
            }
            Some(AcceptancePart::Criterion(criterion)) if continues => {
                let further = line.get(indent.min(item_at)..).unwrap_or(bare);
                criterion.text.push_str(&format!("{blank}\n{further}"));
            }
            _ => parts.push(AcceptancePart::Context(line.to_string())),
        }
    }

    let has_list = |part: &AcceptancePart| matches!(part, AcceptancePart::Criterion(_));
    if !parts.is_empty() && !parts.iter().any(has_list) {
        return vec![AcceptancePart::Criterion(Criterion::new(text.trim(), 0))];
    }
    parts
}

/// The text of a Markdown list item, bulleted or numbered, if `line` starts one.
fn list_item(line: &str) -> Option<&str> {
    let after_marker = match line.strip_prefix(['-', '*', '+']) {
        Some(rest) => rest,
        None => {
            let digits = line.bytes().take_while(u8::is_ascii_digit).count();
            // Markdown allows no more; it is not a number in a list then.
            if !(1..=9).contains(&digits) {
                return None;
            }
            line[digits..].strip_prefix(['.', ')'])?
        }
    };
    let text = after_marker.strip_prefix([' ', '\t'])?.trim_start();
    // The board has marks of its own.
    let text = ["[ ] ", "[x] ", "[X] "]
        .iter()
        .find_map(|checkbox| text.strip_prefix(checkbox))
        .unwrap_or(text)
        .trim_start();
    // Without a word it is a rule such as `- - -`.
    text.contains(char::is_alphanumeric).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn criteria(text: &str) -> Vec<String> {
        let acceptance = Acceptance::read(Some(text), &[]);
        acceptance.criteria().map(|it| it.text.clone()).collect()
    }

    fn verdict(text: &str, met: bool, note: Option<&str>) -> EntryVerdict {
        EntryVerdict {
            text: text.to_string(),
            met,
            note: note.map(str::to_string),
            checked_commit: None,
        }
    }

    #[test]
    fn every_list_item_is_one_criterion() {
        assert_eq!(criteria("- one\n* two\n+ three"), ["one", "two", "three"]);
        assert_eq!(criteria("1. one\n2) two\n10. ten"), ["one", "two", "ten"]);
        assert_eq!(criteria("- [ ] open\n- [x] ticked"), ["open", "ticked"]);
        assert_eq!(
            criteria("- sign in:\n  - by mail\n  - by phone\n- sign out"),
            ["sign in:", "by mail", "by phone", "sign out"]
        );
        assert_eq!(criteria("- 登录成功\n- 退出成功"), ["登录成功", "退出成功"]);
    }

    #[test]
    fn a_text_without_a_list_is_one_criterion() {
        for text in [
            "Users stay signed in for 24h.",
            "It works.\n\nAnd it is fast.",
            "-5 degrees are fine\n3.5 as well\n2026 too",
            "```\n- not a list\n```",
            "above\n- - -\nbelow",
        ] {
            assert_eq!(criteria(text), [text]);
        }
        assert!(criteria("").is_empty());
        assert!(criteria(" \n ").is_empty());
        assert!(Acceptance::read(None, &[]).is_empty());
    }

    #[test]
    fn a_criterion_keeps_its_further_lines_and_the_rest_is_context() {
        let text = "Given a user:\n\n\
                    - signs in\n  within a second\n\n  even offline\n\
                    - sees this:\n  ```\n    - a dash\n  ```\n\
                    - goes\non\n\n\
                    On macOS as well.\n\
                    # Later\n\
                    - signs out";
        let acceptance = Acceptance::read(Some(text), &[]);
        assert_eq!(
            criteria(text),
            [
                "signs in\nwithin a second\n\neven offline",
                "sees this:\n```\n  - a dash\n```",
                "goes\non",
                "signs out"
            ]
        );
        assert_eq!(
            acceptance.numbered(),
            "Given a user:\n\
             1. signs in\n   within a second\n\n   even offline\n\
             2. sees this:\n   ```\n     - a dash\n   ```\n\
             3. goes\n   on\n\
             On macOS as well.\n# Later\n\
             4. signs out"
        );
        assert_eq!(
            Acceptance::read(Some("- a\n  - b"), &[]).numbered(),
            "1. a\n  2. b"
        );
    }

    #[test]
    fn a_verdict_belongs_to_the_text_that_was_judged() {
        let verdicts = [
            verdict("fast", true, Some("0.2s")),
            verdict("safe", false, None),
        ];
        let acceptance = Acceptance::read(Some("- Fast\n- safe now\n- new"), &verdicts);
        let met: Vec<_> = acceptance.criteria().map(|it| it.met).collect();
        assert_eq!(met, [Some(true), None, None]);
        assert_eq!(acceptance.summary(), "1/3");
        assert!(acceptance.is_judged());
        assert!(!Acceptance::read(Some("- new"), &verdicts).is_judged());
    }

    #[test]
    fn an_approval_needs_every_criterion_met() {
        let text = Some("- fast\n- safe\n  and sound");
        let problem = |raw: &str| {
            let verdicts = Acceptance::read(text, &[]).parse_verdicts(raw).unwrap();
            Acceptance::read(text, &verdicts).approval_problem()
        };
        let missing = problem(r#"[{"index":1,"met":true}]"#).expect("missing");
        assert!(missing.ends_with("missing: 2. safe and sound"), "{missing}");
        let unmet = problem(r#"[{"text":"safe and sound","met":false}]"#).expect("unmet");
        assert!(unmet.ends_with("unmet: 2. safe and sound"), "{unmet}");
        assert_eq!(
            problem(r#"[{"index":1,"met":true},{"index":2,"met":true}]"#),
            None
        );
        // An entry cannot be talked out of being unmet.
        let both =
            problem(r#"[{"index":2,"met":false},{"index":2,"met":true},{"index":1,"met":true}]"#);
        assert!(both.is_some_and(|both| both.contains("unmet: 2.")));

        assert_eq!(Acceptance::default().approval_problem(), None);
    }

    #[test]
    fn unknown_criteria_are_refused() {
        let acceptance = Acceptance::read(Some("- fast"), &[]);
        for (raw, problem) in [
            (
                r#"[{"text":"slow","met":true}]"#,
                "\"slow\" is not in the acceptance criteria",
            ),
            (
                r#"[{"index":0,"met":true}]"#,
                "index 0 is out of range 1..=1",
            ),
            (r#"[{"index":1}]"#, "needs a boolean"),
        ] {
            let error = acceptance.parse_verdicts(raw).unwrap_err();
            assert!(error.starts_with("--criteria-json"), "{error}");
            assert!(error.contains(problem), "{error}");
        }
    }
}
