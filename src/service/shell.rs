//! Running the shell commands a user configured: Definition of Done checks and
//! the setup of a worktree.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::command_path::{CommandPath, PLUGIN_VARIABLE, command_path};
use crate::process::Running;

/// How much of the output is kept.
const OUTPUT_TAIL_CHARS: usize = 2000;
/// How often what a running command has written is passed on.
const LIVE_INTERVAL: Duration = Duration::from_millis(50);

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
    run_with(command_path(), command, cwd, timeout, live)
}

fn run_with(
    path: &CommandPath,
    command: &str,
    cwd: &Path,
    timeout: Duration,
    live: &mut dyn Write,
) -> io::Result<ShellRun> {
    let mut sh = supervised(command);
    sh.current_dir(cwd)
        .process_group(0)
        // The command gets the right `PATH` here. If it runs herdr-scrum, that has
        // no reason to ask the user's shell again.
        .env_remove(PLUGIN_VARIABLE);
    if let CommandPath::OfShell(path) = path {
        sh.env("PATH", path);
    }
    let mut run = run_supervised(sh, timeout, live)?;
    let succeeded = run.status.is_some_and(|status| status.success());
    if let CommandPath::Unknown(why) = path
        && !succeeded
    {
        if !run.output.is_empty() {
            run.output.push('\n');
        }
        run.output.push_str(&format!(
            "(this ran with the PATH of Herdr instead of that of your shell: {why})"
        ));
    }
    Ok(run)
}

/// `sh` with `command`, for [`run_supervised`]. The caller has to give it a process
/// group of its own, because that is what the supervisor kills.
pub(super) fn supervised(command: &str) -> Command {
    let mut sh = Command::new("sh");
    sh.args(["-c", SUPERVISOR, "sh", command]);
    sh
}

/// Run a command from [`supervised`] to its end, or until `timeout`.
pub(super) fn run_supervised(
    mut command: Command,
    timeout: Duration,
    live: &mut dyn Write,
) -> io::Result<ShellRun> {
    let (log, mut output) = output_file()?;
    let mut running = Running::spawn(
        command
            .stdin(Stdio::piped())
            .stdout(log.try_clone()?)
            .stderr(log),
    )?;

    let started = Instant::now();
    let mut status = None;
    let mut shown = 0;
    while status.is_none()
        && let Some(left) = timeout.checked_sub(started.elapsed())
    {
        status = running.wait_for(left.min(LIVE_INTERVAL))?;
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
        if let Some(mut stdin) = running.take_stdin() {
            let _ = stdin.write_all(b"\n");
        }
        running.wait()?;
    }
    Ok(ShellRun { status, output })
}

/// A file without a name, opened once for writing and once for reading.
///
/// With a pipe, reading would only end once every process that inherited it has
/// exited, and a setup may leave a server running.
fn output_file() -> io::Result<(File, File)> {
    let (path, write) = temp_file()?;
    let read = File::open(&path);
    std::fs::remove_file(&path)?;
    Ok((write, read?))
}

/// A new file, opened for writing. Whoever asks for it has to remove it.
///
/// A process that is killed cannot do that, and a later one may get its process id.
/// So a name that is taken is passed over, and the file there stays as it is.
pub(super) fn temp_file() -> io::Result<(PathBuf, File)> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    loop {
        let path = std::env::temp_dir().join(format!(
            "herdr-scrum-output-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        match File::options().append(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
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

/// What `attempt` returns once its time limit is long enough. It gives `None` if the
/// command was stopped before it got as far as the test needs. On a busy machine, only
/// starting a shell can take seconds.
#[cfg(test)]
pub(super) fn with_enough_time<T>(attempt: impl Fn(Duration) -> Option<T>) -> T {
    [1, 2, 4, 8, 16]
        .into_iter()
        .find_map(|secs| attempt(Duration::from_secs(secs)))
        .expect("it got far enough within 16 s")
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_script::write_script;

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
        let (dir, started, late) = with_enough_time(|limit| {
            let dir = tempfile::tempdir().expect("tempdir");
            let late = limit + Duration::from_secs(2);
            let command = format!(
                "echo begun; (sleep {}; touch late) & sleep 60; true",
                late.as_secs()
            );
            let started = Instant::now();
            let run = run(&command, dir.path(), limit, &mut io::sink()).expect("run");

            assert!(run.status.is_none());
            assert!(started.elapsed() < limit + LONG, "it waited");
            if run.output.is_empty() {
                return None;
            }
            assert_eq!(run.output, "begun");
            Some((dir, started, late))
        });

        let late = late + Duration::from_millis(500);
        std::thread::sleep(late.saturating_sub(started.elapsed()));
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

    #[test]
    fn a_command_is_looked_up_in_the_path_of_the_shell() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_script(dir.path().join("only-there"), "#!/bin/sh\necho found\n");
        let own = std::env::var("PATH").expect("PATH");
        let path = CommandPath::OfShell(format!("{}:{own}", dir.path().display()).into());

        let command = "only-there && echo \"$PATH\"";
        let run = run_with(&path, command, dir.path(), LONG, &mut io::sink()).expect("run");

        let expected = format!("found\n{}:{own}", dir.path().display());
        assert!(expected.ends_with(run.output.trim_start_matches('…')));
        assert!(run.status.is_some_and(|status| status.success()));
    }

    #[test]
    fn a_failure_says_that_the_path_is_not_that_of_the_shell() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = CommandPath::Unknown("zsh was busy".to_string());
        let run = |command: &str, timeout: Duration| {
            run_with(&path, command, dir.path(), timeout, &mut io::sink()).expect("run")
        };
        let note = "(this ran with the PATH of Herdr instead of that of your shell: zsh was busy)";

        assert_eq!(run("echo fine", LONG).output, "fine");
        assert_eq!(run("exit 1", LONG).output, note);
        assert_eq!(run("echo no; exit 1", LONG).output, format!("no\n{note}"));
        assert_eq!(run("sleep 60", Duration::from_millis(100)).output, note);
        let missing = run("no-such-command", LONG);
        assert_eq!(missing.status.and_then(|status| status.code()), Some(127));
        assert!(
            missing.output.contains("not found\n(this ran"),
            "{}",
            missing.output
        );
    }
}
