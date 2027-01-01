//! Definition of Done: the quality commitment every Done item must meet.
//!
//! The configured entries are plain data. A reviewer agent reports a verdict
//! per entry (`item review finish --dod-json`), and entries with a `check`
//! command are run by the Review -> Done gate. [`DodStatus`] merges both
//! sources for display.

use serde::{Deserialize, Serialize};

use super::Message;
use super::verdict::{EntryVerdict, parse_verdicts, same_text};

/// One Definition of Done entry from `[dod] items`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DodItem {
    pub text: String,
    /// Shell command run by the Done gate; exit status 0 means the entry holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
}

impl DodItem {
    pub fn check(&self) -> Option<&str> {
        self.check
            .as_deref()
            .map(str::trim)
            .filter(|check| !check.is_empty())
    }
}

/// How the Done gate treats unmet entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Enforce {
    /// Never run checks; DoD only appears in briefs.
    Off,
    /// Run checks and report failures, but let the move happen.
    #[default]
    Warn,
    /// Reject the move while an entry fails (`--force` bypasses and is logged).
    Block,
}

impl Enforce {
    pub fn as_str(self) -> &'static str {
        match self {
            Enforce::Off => "off",
            Enforce::Warn => "warn",
            Enforce::Block => "block",
        }
    }
}

/// The outcome of running one entry's `check` command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DodCheckResult {
    pub text: String,
    pub command: String,
    pub passed: bool,
    #[serde(default)]
    pub exit_code: Option<i32>,
    /// Tail of combined stdout/stderr, for diagnosing a failure.
    #[serde(default)]
    pub output: String,
    /// The commit that was checked. `None` without Git, and when the checkout
    /// had uncommitted changes or got another commit during the check: the
    /// result then says nothing certain about any commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The Machine that ran it, if that was another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

/// How a check failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckFailure {
    pub command: String,
    /// `None` when the command did not finish, and when another Machine ran it.
    pub exit_code: Option<i32>,
    /// The end of what it printed.
    pub output: String,
    /// See [`DodCheckResult::machine`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

impl CheckFailure {
    fn of(result: &DodCheckResult) -> Option<Self> {
        (!result.passed).then(|| Self {
            command: result.command.clone(),
            exit_code: result.exit_code,
            output: result.output.clone(),
            machine: result.machine.clone(),
        })
    }

    /// The command and how it ended.
    pub fn summary(&self) -> Message {
        let command = self.command.clone();
        match (self.exit_code, &self.machine) {
            (Some(code), _) => Message::new("`{}` exit {}", [command, code.to_string()]),
            // A Completion Report from there does not say how the command ended.
            (None, Some(machine)) => Message::new("`{}` failed on {}", [command, machine.clone()]),
            (None, None) => Message::new("`{}` did not finish", [command]),
        }
    }

    /// The last `count` lines of the output; the cause is usually there.
    pub fn last_lines(&self, count: usize) -> Vec<&str> {
        let lines: Vec<&str> = self.output.lines().collect();
        lines[lines.len().saturating_sub(count)..].to_vec()
    }
}

/// Display state of one entry, merged from the reviewer and the check run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DodEntryStatus {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    /// Reviewer verdict for this Review visit, if any.
    pub review: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_note: Option<String>,
    /// Result of the last check run in this Review visit, or else the one that the
    /// Reviewer went by, if any.
    pub check_passed: Option<bool>,
    /// See [`DodCheckResult::machine`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_machine: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_failure: Option<CheckFailure>,
}

impl DodEntryStatus {
    /// `Some(false)` when any source says the entry fails, `Some(true)` when
    /// at least one source confirms it and none rejects it.
    pub fn met(&self) -> Option<bool> {
        match (self.review, self.check_passed) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (None, None) => None,
            _ => Some(true),
        }
    }

    pub fn mark(&self) -> &'static str {
        match self.met() {
            Some(true) => "[x]",
            Some(false) => "[!]",
            None => "[ ]",
        }
    }
}

/// Definition of Done state for one item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct DodStatus {
    pub enforce: Option<Enforce>,
    pub entries: Vec<DodEntryStatus>,
    /// When the checks shown in `entries` last ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
    /// The commit they ran on; see [`DodCheckResult::commit`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked_commit: Option<String>,
}

impl DodStatus {
    pub fn build(
        items: &[DodItem],
        enforce: Enforce,
        verdicts: &[EntryVerdict],
        checks: Option<(&str, &[DodCheckResult])>,
    ) -> Self {
        let entries = items
            .iter()
            .map(|item| {
                let verdict = verdicts
                    .iter()
                    .find(|verdict| same_text(&verdict.text, &item.text));
                let check = checks.and_then(|(_, results)| {
                    results
                        .iter()
                        .find(|result| same_text(&result.text, &item.text))
                });
                // One that the program filled in is the result of a check.
                let (settled, verdict) = match verdict {
                    Some(verdict) if verdict.checked_commit.is_some() => (Some(verdict.met), None),
                    verdict => (None, verdict),
                };
                DodEntryStatus {
                    text: item.text.clone(),
                    check: item.check().map(str::to_string),
                    review: verdict.map(|verdict| verdict.met),
                    review_note: verdict.and_then(|verdict| verdict.note.clone()),
                    check_passed: check.map(|result| result.passed).or(settled),
                    check_machine: check.and_then(|result| result.machine.clone()),
                    check_failure: check.and_then(CheckFailure::of),
                }
            })
            .collect();
        DodStatus {
            enforce: Some(enforce),
            entries,
            checked_at: checks.map(|(at, _)| at.to_string()),
            checked_commit: checks
                .and_then(|(_, results)| results.iter().find_map(|result| result.commit.clone())),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn met_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.met() == Some(true))
            .count()
    }

    /// `"2/3"`-style summary used on cards and dialogs.
    pub fn summary(&self) -> String {
        format!("{}/{}", self.met_count(), self.entries.len())
    }
}

/// Parse a reviewer's `--dod-json` payload against the configured entries; see
/// [`parse_verdicts`].
pub fn parse_dod_verdicts(raw: &str, items: &[DodItem]) -> Result<Vec<EntryVerdict>, String> {
    let texts: Vec<&str> = items.iter().map(|item| item.text.as_str()).collect();
    parse_verdicts("--dod-json", "Definition of Done", &texts, raw)
}

/// Render the DoD as a checklist for agent briefs, with the commands for an agent that runs them.
pub fn checklist(items: &[DodItem], chinese: bool) -> String {
    render(items, |check| match chinese {
        true => format!("（校验命令：`{check}`）"),
        false => format!(" (verified by `{check}`)"),
    })
}

/// The same for an agent that has `item check` run them all.
pub fn checklist_for_item_check(items: &[DodItem], chinese: bool) -> String {
    render(items, |_| {
        match chinese {
            true => "（由 `item check` 校验）",
            false => " (checked by `item check`)",
        }
        .to_string()
    })
}

fn render(items: &[DodItem], how: impl Fn(&str) -> String) -> String {
    let mut out = String::new();
    for item in items {
        out.push_str("- [ ] ");
        out.push_str(item.text.trim());
        if let Some(check) = item.check() {
            out.push_str(&how(check));
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<DodItem> {
        vec![
            DodItem {
                text: "Tests pass".to_string(),
                check: Some("cargo test".to_string()),
            },
            DodItem {
                text: "CHANGELOG updated".to_string(),
                check: None,
            },
        ]
    }

    #[test]
    fn parses_verdicts_by_text_and_index() {
        let verdicts = parse_dod_verdicts(
            r#"[{"text":" tests PASS ","met":true},{"index":2,"ok":false,"note":"missing"}]"#,
            &items(),
        )
        .expect("parse");
        assert_eq!(verdicts.len(), 2);
        assert_eq!(verdicts[0].text, "Tests pass");
        assert!(verdicts[0].met);
        assert_eq!(verdicts[1].text, "CHANGELOG updated");
        assert!(!verdicts[1].met);
        assert_eq!(verdicts[1].note.as_deref(), Some("missing"));
    }

    #[test]
    fn rejects_unknown_entries_and_missing_verdicts() {
        let error = parse_dod_verdicts(r#"[{"text":"docs","met":true}]"#, &items()).unwrap_err();
        assert!(error.contains("not in the Definition of Done"), "{error}");
        let error = parse_dod_verdicts(r#"[{"text":"Tests pass"}]"#, &items()).unwrap_err();
        assert!(error.contains("boolean"), "{error}");
        let error = parse_dod_verdicts(r#"{"text":"Tests pass"}"#, &items()).unwrap_err();
        assert!(error.contains("array"), "{error}");
        let error = parse_dod_verdicts(r#"[{"index":9,"met":true}]"#, &items()).unwrap_err();
        assert!(error.contains("out of range"), "{error}");
    }

    #[test]
    fn status_merges_review_and_checks() {
        let verdicts = vec![EntryVerdict {
            text: "CHANGELOG updated".to_string(),
            met: true,
            note: None,
            checked_commit: None,
        }];
        let checks = vec![DodCheckResult {
            text: "Tests pass".to_string(),
            command: "cargo test".to_string(),
            passed: false,
            exit_code: Some(101),
            output: "test a\n1 failed".to_string(),
            commit: Some("abc".to_string()),
            machine: None,
        }];
        let status = DodStatus::build(
            &items(),
            Enforce::Block,
            &verdicts,
            Some(("2026-12-11T00:00:00Z", &checks)),
        );
        assert_eq!(status.summary(), "1/2");
        assert_eq!(status.entries[0].mark(), "[!]");
        assert_eq!(status.entries[1].mark(), "[x]");
        assert_eq!(status.checked_commit.as_deref(), Some("abc"));
        let failure = status.entries[0].check_failure.as_ref().expect("failure");
        assert_eq!(failure.summary().to_string(), "`cargo test` exit 101");
        assert_eq!(failure.last_lines(1), ["1 failed"]);
        assert_eq!(failure.last_lines(9), ["test a", "1 failed"]);
        assert!(status.entries[1].check_failure.is_none());
    }

    #[test]
    fn a_check_tells_which_other_machine_ran_it() {
        let result = |passed: bool| DodCheckResult {
            text: "Tests pass".to_string(),
            command: "cargo test".to_string(),
            passed,
            exit_code: None,
            output: "1 failed".to_string(),
            commit: Some("abc".to_string()),
            machine: Some("mini".to_string()),
        };
        let status = |passed: bool| {
            let run = ("2026-12-28T00:00:00Z", &[result(passed)][..]);
            DodStatus::build(&items(), Enforce::Block, &[], Some(run))
        };
        let passed = status(true).entries.remove(0);
        assert_eq!(passed.check_machine.as_deref(), Some("mini"));
        let failed = status(false).entries.remove(0);
        let failure = failed.check_failure.expect("failure");
        assert_eq!(failure.summary().to_string(), "`cargo test` failed on mini");

        // What an earlier release wrote says nothing about a Machine.
        let old = r#"{"text": "a", "command": "b", "passed": true, "commit": "abc"}"#;
        let old: DodCheckResult = serde_json::from_str(old).expect("read");
        assert_eq!(old.machine, None);
    }

    #[test]
    fn what_the_program_filled_in_is_not_shown_as_the_reviewers() {
        let filled_in = EntryVerdict {
            text: "Tests pass".to_string(),
            met: true,
            note: None,
            checked_commit: Some("abc".to_string()),
        };
        let status = DodStatus::build(&items(), Enforce::Warn, &[filled_in], None);
        assert_eq!(status.entries[0].review, None);
        assert_eq!(status.entries[0].check_passed, Some(true));
        assert_eq!(status.entries[1].met(), None);
    }

    #[test]
    fn checklist_mentions_checks() {
        let list = checklist(&items(), false);
        assert!(list.contains("- [ ] Tests pass (verified by `cargo test`)"));
        assert!(list.contains("- [ ] CHANGELOG updated\n"));

        let marked = checklist_for_item_check(&items(), false);
        let expected = "- [ ] Tests pass (checked by `item check`)\n- [ ] CHANGELOG updated\n";
        assert_eq!(marked, expected);
        let marked = checklist_for_item_check(&items(), true);
        let expected = "- [ ] Tests pass（由 `item check` 校验）\n- [ ] CHANGELOG updated\n";
        assert_eq!(marked, expected);
    }
}
