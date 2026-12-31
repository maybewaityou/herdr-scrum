//! The quota of Codex, as `codex app-server` tells it. That uses none of it.
//!
//! The answer also has the number of the account, its plan and its balance. Only the fields of
//! [`Limits`] are read, and nothing else of it gets out of this module.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::{Value, json};

use super::Unknown;
use crate::domain::{Quota, QuotaWindow};
use crate::process::Running;

pub(super) const KIND: &str = "codex";

/// How long it may take to end once nobody has any more questions.
const END_GRACE: Duration = Duration::from_secs(1);

#[derive(Deserialize)]
struct Answer {
    id: Option<Value>,
    result: Option<Value>,
    error: Option<Refusal>,
}

#[derive(Deserialize)]
struct Refusal {
    #[serde(default)]
    code: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Limits {
    /// Older versions do not say it.
    ordinary_usage_allowed: Option<bool>,
    rate_limits: Option<Windows>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Windows {
    primary: Option<Window>,
    secondary: Option<Window>,
    /// Which limit is reached, if one is.
    rate_limit_reached_type: Option<IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    used_percent: f64,
    window_duration_mins: Option<u32>,
    resets_at: Option<i64>,
}

impl Limits {
    fn quota(self) -> Option<Quota> {
        let reached = self
            .rate_limits
            .as_ref()
            .map(|limits| limits.rate_limit_reached_type.is_some());
        let is_usable = self
            .ordinary_usage_allowed
            .or(reached.map(|reached| !reached))?;
        let windows = self.rate_limits.map(|it| [it.primary, it.secondary]);
        let windows = windows.into_iter().flatten().flatten();
        Some(Quota {
            is_usable,
            windows: windows
                .map(|window| QuotaWindow {
                    used_percent: window.used_percent,
                    minutes: window.window_duration_mins,
                    resets_at: window
                        .resets_at
                        .and_then(|at| Timestamp::from_second(at).ok()),
                })
                .collect(),
        })
    }
}

/// Ask `program`, and wait no longer than `limit` for all of it.
pub(super) fn read(program: &str, limit: Duration) -> Result<Quota, Unknown> {
    let deadline = Instant::now() + limit;
    let mut command = Command::new(program);
    command
        .arg("app-server")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let mut server = Running::spawn(&mut command).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Unknown::NotInstalled(KIND),
        _ => Unknown::NoAnswer(KIND),
    })?;
    let limits = ask(&mut server, deadline);
    // It ends by itself now that its input is closed. What `program` has started may not.
    if !matches!(server.wait_for(END_GRACE), Ok(Some(_))) {
        server.kill_group();
    }
    let limits: Limits =
        serde_json::from_value(limits?).map_err(|_| Unknown::NotUnderstood(KIND))?;
    limits.quota().ok_or(Unknown::NotUnderstood(KIND))
}

fn ask(server: &mut Running, deadline: Instant) -> Result<Value, Unknown> {
    let no_answer = Unknown::NoAnswer(KIND);
    let mut questions = server.take_stdin().ok_or(no_answer)?;
    let output = server.take_stdout().ok_or(no_answer)?;
    let (tell, lines) = channel();
    // It ends with the output, or once nobody listens any more.
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if tell.send(line).is_err() {
                break;
            }
        }
    });
    let client = json!({ "name": "herdr-scrum", "version": env!("CARGO_PKG_VERSION") });
    let hello = json!({ "id": 1, "method": "initialize", "params": { "clientInfo": client }});
    send(&mut questions, &hello)?;
    answer(&lines, 1, deadline)?;
    send(&mut questions, &json!({ "method": "initialized" }))?;
    let question = json!({ "id": 2, "method": "account/rateLimits/read" });
    send(&mut questions, &question)?;
    answer(&lines, 2, deadline)
}

fn send(questions: &mut ChildStdin, message: &Value) -> Result<(), Unknown> {
    writeln!(questions, "{message}").map_err(|_| Unknown::NoAnswer(KIND))
}

/// The answer to the question `id`. In between, it can tell other things.
fn answer(lines: &Receiver<String>, id: i64, deadline: Instant) -> Result<Value, Unknown> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let line = lines.recv_timeout(left).map_err(|error| match error {
            RecvTimeoutError::Timeout => Unknown::TimedOut(KIND),
            RecvTimeoutError::Disconnected => Unknown::NoAnswer(KIND),
        })?;
        let Ok(answer) = serde_json::from_str::<Answer>(&line) else {
            continue;
        };
        if answer.id != Some(id.into()) {
            continue;
        }
        if let Some(refusal) = answer.error {
            return Err(Unknown::Refused(KIND, refusal.code));
        }
        return answer.result.ok_or(Unknown::NotUnderstood(KIND));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::process::{assert_gone, pid_in, with_enough_time};
    use crate::test_script::{while_test_runs, write_script};

    /// More than any machine needs to run a small script.
    const LONG: Duration = Duration::from_secs(60);

    /// Ask a stand-in that says hello and then does `rest`, whose `$question` is what it was
    /// asked.
    fn ask_one_that(rest: &str) -> Result<Quota, Unknown> {
        let dir = tempfile::tempdir().expect("tempdir");
        let program = dir.path().join("codex");
        let hello = r#"#!/bin/sh
[ "$*" = app-server ] || exit 1
read -r hello
case "$hello" in *'"method":"initialize"'*) ;; *) exit 1 ;; esac
echo 'not json'
echo '{"method":"remoteControl/status/changed","params":{}}'
echo '{"id":1,"result":{"userAgent":"codex"}}'
read -r initialized
read -r question
"#;
        write_script(&program, format!("{hello}{rest}\n"));
        read(program.to_str().expect("UTF-8"), LONG)
    }

    fn answered(result: &str) -> Result<Quota, Unknown> {
        ask_one_that(&format!(
            r#"case "$question" in
  *'"method":"account/rateLimits/read"'*) echo '{{"id":2,"result":{result}}}' ;;
esac"#
        ))
    }

    #[test]
    fn it_reads_what_codex_answers() {
        let quota = answered(
            r#"{"ordinaryUsageAllowed":false,"accountId":"acct-1","rateLimits":{
                "limitId":"codex","planType":"pro","rateLimitReachedType":"rate_limit_reached",
                "primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":1798725170},
                "secondary":{"usedPercent":16,"windowDurationMins":10080,"resetsAt":1799311970}}}"#
                .replace('\n', "")
                .as_str(),
        );
        let window = |used_percent, minutes, resets_at| QuotaWindow {
            used_percent,
            minutes: Some(minutes),
            resets_at: Timestamp::from_second(resets_at).ok(),
        };
        let expected = Quota {
            is_usable: false,
            windows: vec![
                window(100.0, 300, 1_798_725_170),
                window(16.0, 10_080, 1_799_311_970),
            ],
        };
        assert_eq!(quota, Ok(expected));
    }

    #[test]
    fn it_can_do_without_what_an_answer_leaves_out() {
        for (result, is_usable) in [
            (r#"{"ordinaryUsageAllowed":true}"#, true),
            (r#"{"ordinaryUsageAllowed":false,"rateLimits":null}"#, false),
            (r#"{"rateLimits":{"primary":null}}"#, true),
            (
                r#"{"rateLimits":{"rateLimitReachedType":"rate_limit_reached"}}"#,
                false,
            ),
        ] {
            let windows = Vec::new();
            assert_eq!(
                answered(result),
                Ok(Quota { is_usable, windows }),
                "{result}"
            );
        }
    }

    #[test]
    fn it_says_why_it_does_not_know() {
        let refused = r#"echo '{"id":2,"error":{"code":-32600,"message":"me@example.com"}}'"#;
        for (rest, expected) in [
            ("exit 0", Unknown::NoAnswer(KIND)),
            (refused, Unknown::Refused(KIND, -32600)),
            (r#"echo '{"id":2}'"#, Unknown::NotUnderstood(KIND)),
            (
                r#"echo '{"id":2,"result":{}}'"#,
                Unknown::NotUnderstood(KIND),
            ),
            (
                r#"echo '{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":"9"}}}}'"#,
                Unknown::NotUnderstood(KIND),
            ),
        ] {
            assert_eq!(ask_one_that(rest), Err(expected), "{rest}");
            assert!(!expected.to_string().contains("example.com"));
        }
        assert_eq!(
            read("/nonexistent/codex", LONG),
            Err(Unknown::NotInstalled(KIND))
        );
    }

    #[test]
    fn one_that_does_not_answer_is_stopped_with_all_that_it_has_started() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (program, pid) = (dir.path().join("codex"), dir.path().join("pid"));
        let script = format!(
            "#!/bin/sh\nwhile {test_runs}; do sleep 0.05; done &\necho $! > '{}'\nwait\n",
            pid.display(),
            test_runs = while_test_runs(dir.path()),
        );
        write_script(&program, script);
        let sleeping = with_enough_time(|limit| {
            let _ = std::fs::remove_file(&pid);
            let quota = read(program.to_str().expect("UTF-8"), limit);
            assert_eq!(quota, Err(Unknown::TimedOut(KIND)));
            pid_in(&pid)
        });
        assert_gone(sleeping);
    }
}
