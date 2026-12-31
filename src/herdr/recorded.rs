//! Prompts whose outcome is on record outside of this process. Whoever goes on after it was
//! killed then knows whether the agent has the text, and does not hand it over again.

use std::fs::{self, File};
use std::io;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use super::client::{Herdr, HerdrError, WRITE_TIMEOUT, error_message};
use crate::process::Running;

/// What the shell does that calls Herdr: it takes down that it is about to, everything that
/// Herdr says, and that it has ended. It goes on if this process is killed.
const SCRIPT: &str = r#"
printf 'called %s\n' "$1" && {
  shift
  "$@" </dev/null
  printf '\nended %s\n' "$?"
}"#;

/// What has become of a prompt.
#[derive(Debug)]
pub enum Handover {
    /// Herdr was never called.
    NotBegun,
    /// Herdr was called, and nobody knows what came of it.
    Unclear,
    /// The agent has it, or this is why not.
    Answered(Result<(), HerdrError>),
}

/// The file with what has become of the last prompt.
#[derive(Debug)]
pub struct PromptRecord(PathBuf);

impl PromptRecord {
    pub fn new(path: PathBuf) -> Self {
        Self(path)
    }

    /// What has become of the prompt `id`. That can only be told once nobody is handing it over
    /// any more.
    pub fn read(&self, id: &str) -> io::Result<Handover> {
        let text = match fs::read(&self.0) {
            Ok(text) => String::from_utf8_lossy(&text).into_owned(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Handover::NotBegun),
            Err(error) => return Err(error),
        };
        // It may still be about an earlier one.
        let Some(said) = text.strip_prefix(&format!("called {id}\n")) else {
            return Ok(Handover::NotBegun);
        };
        let ended = said.rsplit_once("\nended ").and_then(|(said, status)| {
            let status: i32 = status.strip_suffix('\n')?.parse().ok()?;
            Some((said, status))
        });
        Ok(match ended {
            None => Handover::Unclear,
            Some((_, 0)) => Handover::Answered(Ok(())),
            Some((said, status)) => Handover::Answered(Err(HerdrError::Command {
                command: "herdr agent prompt".to_string(),
                status: format!("exit status: {status}"),
                message: error_message(b"", said.as_bytes()),
            })),
        })
    }

    pub fn forget(&self) {
        // At worst it stays there until the next prompt.
        let _ = fs::remove_file(&self.0);
    }
}

impl Herdr {
    /// Like [`Herdr::agent_prompt`], but `record` says from now on what has become of the prompt
    /// `id`. `lock` is a file on which this process has a lock. That stays locked until Herdr has
    /// ended, even if this process is killed meanwhile.
    pub fn agent_prompt_on_record(
        &self,
        target: &str,
        text: &str,
        id: &str,
        record: &PromptRecord,
        lock: Option<File>,
    ) -> io::Result<Handover> {
        self.prompt_within(target, text, id, record, lock, WRITE_TIMEOUT)
    }

    fn prompt_within(
        &self,
        target: &str,
        text: &str,
        id: &str,
        record: &PromptRecord,
        lock: Option<File>,
        limit: Duration,
    ) -> io::Result<Handover> {
        let answer = File::create(&record.0)?;
        let mut shell = Command::new("sh");
        shell
            .args(["-c", SCRIPT, "sh", id, self.bin()])
            .args(["agent", "prompt", target, text])
            .stdin(lock.map_or_else(Stdio::null, Stdio::from))
            .stdout(answer.try_clone()?)
            .stderr(answer)
            .process_group(0);
        self.choose_session(&mut shell);
        let mut running = match Running::spawn(&mut shell) {
            Ok(running) => running,
            // For example because the text is too long for a command.
            Err(error) => return Ok(Handover::Answered(Err(HerdrError::Spawn(error)))),
        };
        if running.wait_for(limit)?.is_none() {
            running.kill_group();
            return Ok(Handover::Answered(Err(HerdrError::Timeout {
                command: "herdr agent prompt".to_string(),
                secs: limit.as_secs(),
            })));
        }
        match record.read(id)? {
            Handover::NotBegun => Err(io::Error::other("the record cannot be written")),
            handover => Ok(handover),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::Path;

    use crate::config::TEST_HERDR_BIN;
    use crate::process::{assert_gone, pid_in, with_enough_time};
    use crate::test_script::{while_test_runs, write_script};

    const LONG: Duration = Duration::from_secs(60);

    fn herdr(dir: &Path, body: &str) -> Herdr {
        let path = dir.join("herdr");
        write_script(&path, body);
        Herdr::at(&path.to_string_lossy())
    }

    fn record(dir: &Path) -> PromptRecord {
        PromptRecord::new(dir.join("answer"))
    }

    /// `delivered`, the reason why not, or what else is known.
    fn outcome(handover: io::Result<Handover>) -> String {
        match handover.expect("the record") {
            Handover::NotBegun => "not begun".to_string(),
            Handover::Unclear => "unclear".to_string(),
            Handover::Answered(Ok(())) => "delivered".to_string(),
            Handover::Answered(Err(error)) => error.reason(),
        }
    }

    #[test]
    fn the_record_says_what_has_become_of_it_and_nothing_about_another_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let record = record(dir.path());
        assert_eq!(outcome(record.read("1")), "not begun");
        let blocked = r#"{"error":{"code":"agent_blocked","message":"it asks: a or b?"}}"#;
        for (id, script, expected) in [
            // The text comes as it is, and Herdr cannot wait for more on its input.
            (
                "1",
                r#"[ "$*" = "agent prompt dev it's \"\$HOME\"" ] && cat && echo '{}'"#.to_string(),
                "delivered",
            ),
            (
                "2",
                format!("printf '%s' '{blocked}' >&2; exit 1"),
                "agent_blocked: it asks: a or b?",
            ),
            ("3", "exit 3".to_string(), "no error output"),
        ] {
            let herdr = herdr(dir.path(), &format!("#!/bin/sh\n{script}\n"));
            let text = r#"it's "$HOME""#;
            let done = herdr.prompt_within("dev", text, id, &record, None, LONG);
            assert_eq!(outcome(done), expected);
            assert_eq!(outcome(record.read(id)), expected, "for the next process");
            assert_eq!(outcome(record.read("9")), "not begun");
        }
        record.forget();
        assert_eq!(outcome(record.read("3")), "not begun");

        let session = "#!/bin/sh\n[ $HERDR_SOCKET_PATH = /other.sock ]\n";
        write_script(dir.path().join("herdr"), session);
        TEST_HERDR_BIN.set(dir.path().join("herdr").to_string_lossy().into_owned());
        let other = Herdr::in_session("/other.sock");
        let done = other.prompt_within("dev", "go on", "4", &record, None, LONG);
        assert_eq!(outcome(done), "delivered");

        let nowhere = PromptRecord::new(dir.path().join("missing/answer"));
        let herdr = herdr(dir.path(), "#!/bin/sh\ntouch \"$0.called\"\n");
        let refused = herdr.prompt_within("dev", "hi", "1", &nowhere, None, LONG);
        assert!(refused.is_err());
        assert!(!dir.path().join("herdr.called").exists());
    }

    #[test]
    fn a_call_that_was_cut_off_is_unclear() {
        let dir = tempfile::tempdir().expect("tempdir");
        let record = record(dir.path());
        for (text, expected) in [
            ("", "not begun"),
            ("called 1", "not begun"),
            ("called 1\n", "unclear"),
            ("called 1\n{\"result\":{}}\n", "unclear"),
            ("called 1\n{}\n\nended", "unclear"),
            ("called 1\n{}\n\nended 0", "unclear"),
            ("called 1\n{}\n\nended 0\n", "delivered"),
        ] {
            fs::write(&record.0, text).expect("write");
            assert_eq!(outcome(record.read("1")), expected, "{text:?}");
        }
    }

    #[test]
    fn a_text_that_is_too_long_for_a_command_does_not_arrive() {
        let dir = tempfile::tempdir().expect("tempdir");
        let herdr = herdr(dir.path(), "#!/bin/sh\necho '{}'\n");
        let text = "x".repeat(8 << 20);
        let refused = herdr.prompt_within("dev", &text, "1", &record(dir.path()), None, LONG);
        assert!(outcome(refused).starts_with("failed to run herdr: "));
    }

    #[test]
    fn at_the_limit_herdr_is_killed_as_well() {
        with_enough_time(|limit| {
            let dir = tempfile::tempdir().expect("tempdir");
            let test_runs = while_test_runs(dir.path());
            let script =
                format!("#!/bin/sh\necho $$ >\"$0.pid\"; while {test_runs}; do sleep 0.05; done\n");
            let herdr = herdr(dir.path(), &script);
            let record = record(dir.path());
            let done = herdr.prompt_within("dev", "hi", "1", &record, None, limit);
            let secs = limit.as_secs();
            assert_eq!(
                outcome(done),
                format!("herdr did not answer within {secs}s")
            );
            assert_gone(pid_in(&dir.path().join("herdr.pid"))?);
            assert_eq!(outcome(record.read("1")), "unclear");
            Some(())
        });
    }
}
