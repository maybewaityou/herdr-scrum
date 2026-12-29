//! Whether the Developer Agent reported its work on an item as finished.

use serde::{Deserialize, Serialize};

use super::dod::DodCheckResult;

/// What the board knows about the end of an item's current work.
///
/// Only work since the item last entered In Progress counts. An earlier
/// report describes work that was sent back and stays in the history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Completion {
    /// The agent gave a Completion Report.
    Reported {
        /// The `completion_reported` event that holds the report.
        #[serde(skip)]
        event_id: i64,
        at: String,
        summary: String,
    },
    /// The item is in Review only because its agent stopped. The work may be
    /// finished, but the agent may as well be asking a question.
    Missing,
}

/// The kind of the message in which a Machine gives the Main Machine a Completion Report. The
/// Bundle with the commits comes with it, unless there are no new ones.
pub const REPORT: &str = "report";

/// What a [`REPORT`] message contains. The protocol of the Hub describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportPayload {
    /// [`super::MESSAGE_FORMAT`].
    pub format: u64,
    pub key: String,
    /// The number of the Dispatch.
    pub dispatch: String,
    pub summary: String,
    /// Where the branch of the item is.
    pub commit: String,
    /// The checks that ran on this commit.
    pub checks: Vec<ReportedCheck>,
    pub follow_ups: Vec<String>,
}

/// How one check of the Definition of Done has ended on another Machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportedCheck {
    /// The entry that it belongs to.
    pub text: String,
    /// The command.
    pub check: String,
    pub passed: bool,
    /// The end of what a check has printed that did not pass.
    pub output: Option<String>,
}

impl ReportedCheck {
    pub fn new(result: DodCheckResult) -> Self {
        Self {
            text: result.text,
            check: result.command,
            passed: result.passed,
            output: (!result.passed).then_some(result.output),
        }
    }

    /// What this says about `commit`, once it has come from `machine`.
    pub fn on(self, commit: &str, machine: &str) -> DodCheckResult {
        DodCheckResult {
            text: self.text,
            command: self.check,
            passed: self.passed,
            exit_code: None,
            output: self.output.unwrap_or_default(),
            commit: Some(commit.to_string()),
            machine: Some(machine.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    /// The example of the protocol, with a check that has failed as well.
    #[test]
    fn a_report_is_written_as_the_protocol_says() {
        let commit = "9b2d7f3e5a1c4d6e8f0a2b4c6d8e0f1a3b5c7d9e";
        let example = json!({
          "format": 1,
          "key": "S-12",
          "dispatch": "0b0e5c1a-0000-4000-8000-000000000002",
          "summary": "登录页支持短信验证码……",
          "commit": commit,
          "checks": [
            { "text": "pnpm verify 全部通过", "check": "pnpm verify", "passed": true, "output": null },
            { "text": "No warnings", "check": "pnpm lint", "passed": false, "output": "1 warning" }
          ],
          "follow_ups": ["短信服务商的错误码还没有对应的中文提示"]
        });
        let report: ReportPayload = serde_json::from_value(example.clone()).expect("the example");
        assert_eq!(serde_json::to_value(&report).expect("write"), example);

        let results: Vec<DodCheckResult> = report
            .checks
            .iter()
            .map(|check| check.clone().on(commit, "mini"))
            .collect();
        assert_eq!(results[1].output, "1 warning");
        for result in &results {
            assert_eq!(result.commit.as_deref(), Some(commit));
            assert_eq!(result.machine.as_deref(), Some("mini"));
        }
        let again: Vec<ReportedCheck> = results.into_iter().map(ReportedCheck::new).collect();
        assert_eq!(again, report.checks);
    }
}
