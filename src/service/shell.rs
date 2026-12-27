//! Running the shell commands a user configured: Definition of Done checks and
//! the setup of a worktree.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How much of the output is kept.
const OUTPUT_TAIL_CHARS: usize = 2000;

/// Runs the command `$1`, and kills it with everything it started as soon as
/// there is a line on stdin, or stdin ends because herdr-scrum is gone.
///
/// Killing only the shell would leave its children running, and the next try
/// would then work in the same directory as they do.
///
/// At the end it closes its own output first: bash, which is `sh` on macOS, may
/// report there that the process it kills was terminated.
const SUPERVISOR: &str = r#"
exec 3<&0 </dev/null
(read -r _ <&3; kill -KILL 0) &
exec 3<&-
sh -c "$1"
code=$?
exec >/dev/null 2>&1
kill $!
exit $code
"#;

#[derive(Debug)]
pub(super) struct ShellRun {
    /// `None` when the command was killed at the timeout.
    pub status: Option<ExitStatus>,
    /// The end of what it wrote to stdout and stderr.
    pub output: String,
}

/// Run `command` with `sh` in `cwd`. Its stdin is empty, and what it writes also
/// goes to `live` while it runs.
pub(super) fn run(
    command: &str,
    cwd: &Path,
    timeout: Duration,
    live: &mut dyn Write,
) -> io::Result<ShellRun> {
    let (log, mut output) = output_file()?;
    let mut child = Command::new("sh")
        .args(["-c", SUPERVISOR, "sh", command])
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(log.try_clone()?)
        .stderr(log)
        // `kill 0` in the supervisor reaches this group, not herdr-scrum's own.
        .process_group(0)
        .spawn()?;

    let started = Instant::now();
    let mut status = None;
    let mut shown = 0;
    while status.is_none() && started.elapsed() < timeout {
        std::thread::sleep(Duration::from_millis(50));
        status = child.try_wait()?;
        // Only what is there now: a command can write faster than this copies.
        let size = output.metadata()?.len();
        let mut new = Read::by_ref(&mut output).take(size - shown);
        shown = size;
        // Nobody may be there to see it, which is no reason to stop.
        let _ = io::copy(&mut new, live).and_then(|_| live.flush());
    }
    // Shells may report there which of their children were killed, so this comes
    // before the kill.
    let output = read_tail(&mut output)?;
    if status.is_none() {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(b"\n");
        }
        child.wait()?;
    }
    Ok(ShellRun { status, output })
}

/// A file without a name, opened once for writing and once for reading.
///
/// With a pipe, reading would only end once every process that inherited it has
/// exited, and a setup may leave a server running.
fn output_file() -> io::Result<(File, File)> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "herdr-scrum-output-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    let write = File::options().append(true).create_new(true).open(&path)?;
    let read = File::open(&path);
    std::fs::remove_file(&path)?;
    Ok((write, read?))
}

fn read_tail(file: &mut File) -> io::Result<String> {
    // A character takes up to four bytes.
    let keep = OUTPUT_TAIL_CHARS as u64 * 4;
    let start = file.metadata()?.len().saturating_sub(keep);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(keep).read_to_end(&mut bytes)?;
    Ok(tail(&String::from_utf8_lossy(&bytes), OUTPUT_TAIL_CHARS))
}

fn tail(text: &str, max_chars: usize) -> String {
    let text = text.trim_end();
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let end: String = text.chars().skip(count - max_chars).collect();
    format!("…{end}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn a_command_gives_its_exit_code_and_both_streams_in_order() {
        let dir = tempfile::tempdir().expect("tempdir");
        let command = "echo one; echo two >&2; cat; exit 3";
        let mut live = Vec::new();
        let run = run(command, dir.path(), LONG, &mut live).expect("run");
        assert_eq!(run.status.and_then(|status| status.code()), Some(3));
        assert_eq!(run.output, "one\ntwo");
        assert_eq!(live, b"one\ntwo\n");
    }

    #[test]
    fn a_timeout_ends_everything_the_command_started() {
        let dir = tempfile::tempdir().expect("tempdir");
        let started = Instant::now();
        let command = "echo begun; (sleep 3; touch late) & sleep 60; true";
        let limit = Duration::from_secs(1);
        let run = run(command, dir.path(), limit, &mut io::sink()).expect("run");

        assert!(run.status.is_none());
        assert_eq!(run.output, "begun");
        assert!(started.elapsed() < Duration::from_secs(30), "it waited");
        std::thread::sleep(Duration::from_millis(3500).saturating_sub(started.elapsed()));
        assert!(!dir.path().join("late").exists(), "a child went on");
    }

    #[test]
    fn a_command_may_leave_a_process_behind() {
        let dir = tempfile::tempdir().expect("tempdir");
        let command = "(sleep 1; touch late) & echo started";
        let run = run(command, dir.path(), LONG, &mut io::sink()).expect("run");
        assert!(run.status.is_some_and(|status| status.success()));
        assert_eq!(run.output, "started");

        let deadline = Instant::now() + LONG;
        while !dir.path().join("late").exists() {
            assert!(Instant::now() < deadline, "it was killed");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn only_the_end_of_the_output_is_kept() {
        assert_eq!(tail("abcdef\n", 3), "…def");
        assert_eq!(tail("abc\n\n", 3), "abc");

        let dir = tempfile::tempdir().expect("tempdir");
        let command = "yes 0123456789 | head -n 100000; echo the cause";
        let run = run(command, dir.path(), LONG, &mut io::sink()).expect("run");
        assert!(run.output.starts_with('…'), "{}", run.output);
        assert!(run.output.ends_with("0123456789\nthe cause"));
        assert_eq!(run.output.chars().count(), OUTPUT_TAIL_CHARS + 1);
    }
}
