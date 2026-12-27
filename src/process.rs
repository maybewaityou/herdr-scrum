//! Waiting for a child process, but not longer than a limit.

use std::io::{self, Read};
use std::process::{Child, ChildStdin, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};

/// A child process that can be waited for with a limit, which [`Child`] cannot do.
///
/// The system wakes a thread when the process ends. Asking again and again would either
/// notice it late or keep the processor busy. The end of its output does not tell it
/// either: a process that it has started may hold the pipes for longer.
#[derive(Debug)]
pub struct Running {
    child: Child,
    /// Gets one message, once the process has ended. `None` after that.
    ended: Option<Receiver<io::Result<()>>>,
}

impl Running {
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        let child = command.spawn()?;
        let pid = Pid::from_child(&child);
        let (tell, ended) = channel();
        std::thread::spawn(move || {
            // `NOWAIT` leaves the exit status to `child`. Until that has asked for it, no
            // other process can get this id and be killed by mistake.
            let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
            let end = rustix::io::retry_on_intr(|| waitid(WaitId::Pid(pid), options));
            // Nobody listens any more if the caller has given up on the process.
            let _ = tell.send(end.map(|_| ()).map_err(io::Error::from));
        });
        Ok(Self {
            child,
            ended: Some(ended),
        })
    }

    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.stdin.take()
    }

    /// `None` if it is still running after `limit`.
    pub fn wait_for(&mut self, limit: Duration) -> io::Result<Option<ExitStatus>> {
        if let Some(ended) = &self.ended {
            let end = ended.recv_timeout(limit);
            if matches!(end, Err(RecvTimeoutError::Timeout)) {
                return Ok(None);
            }
            self.ended = None;
            // Without a message the thread is gone, and there is nothing to wait for.
            end.unwrap_or(Ok(()))?;
        }
        self.child.wait().map(Some)
    }

    /// Wait without a limit.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        // Like `Child::wait`: it may be waiting for the end of its input.
        drop(self.take_stdin());
        // The thread has to be done with the process id before that is given up.
        if let Some(ended) = self.ended.take() {
            let _ = ended.recv();
        }
        self.child.wait()
    }

    /// Kill it, but not what it has started.
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.wait();
    }
}

/// Run `command` without any input. `None` if it did not end within `limit`; it is killed
/// then.
///
/// If it leaves a process behind that still has its output open, the output is only
/// complete when that one closes it. This waits for that, and the limit does not count.
pub fn output_within(command: &mut Command, limit: Duration) -> io::Result<Option<Output>> {
    let mut running = Running::spawn(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )?;
    // Both at once and while it runs: a process that fills a pipe stops until somebody
    // reads it.
    let stdout = read_in_background(running.child.stdout.take());
    let stderr = read_in_background(running.child.stderr.take());

    let status = match running.wait_for(limit) {
        Ok(Some(status)) => status,
        given_up => {
            running.kill();
            // The threads are left alone, because what it has started can keep the pipes
            // open. They end when the pipes close.
            return given_up.map(|_| None);
        }
    };
    Ok(Some(Output {
        status,
        stdout: finish(stdout)?,
        stderr: finish(stderr)?,
    }))
}

type Reader = JoinHandle<io::Result<Vec<u8>>>;

fn read_in_background(pipe: Option<impl Read + Send + 'static>) -> Reader {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            pipe.read_to_end(&mut bytes)?;
        }
        Ok(bytes)
    })
}

fn finish(reader: Reader) -> io::Result<Vec<u8>> {
    reader.join().unwrap_or_else(|_| {
        Err(io::Error::other(
            "the thread that reads the output panicked",
        ))
    })
}

/// What `attempt` returns once its time limit is long enough. It gives `None` if the
/// command was stopped before it got as far as the test needs. On a busy machine, only
/// starting a shell can take seconds.
#[cfg(test)]
pub fn with_enough_time<T>(attempt: impl Fn(Duration) -> Option<T>) -> T {
    [1, 2, 4, 8, 16]
        .into_iter()
        .find_map(|secs| attempt(Duration::from_secs(secs)))
        .expect("it got far enough within 16 s")
}

/// The process whose id a script has written to `file`. `None` if it did not get to that.
#[cfg(test)]
pub fn pid_in(file: &std::path::Path) -> Option<Pid> {
    let pid = std::fs::read_to_string(file).ok()?;
    Pid::from_raw(pid.strip_suffix('\n')?.parse().expect("a pid"))
}

#[cfg(test)]
pub fn is_running(pid: Pid) -> bool {
    rustix::process::test_kill_process(pid).is_ok()
}

/// Wait until somebody has asked for the exit status of a killed process: it exists for
/// that long.
#[cfg(test)]
pub fn assert_gone(pid: Pid) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while is_running(pid) {
        assert!(std::time::Instant::now() < deadline, "it is still running");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::os::unix::process::ExitStatusExt;
    use std::time::Instant;

    /// More than any machine needs.
    const LONG: Duration = Duration::from_secs(60);

    fn sh(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    fn output_of(script: &str) -> Output {
        output_within(&mut sh(script), LONG)
            .expect("run")
            .expect("ends in time")
    }

    #[test]
    fn the_end_is_noticed_at_once() {
        // Next to a wait without a limit, because a busy machine slows down both. That
        // only ever adds time, so the fastest of many runs shows what the wait itself
        // takes.
        let time = |run: fn(&mut Command) -> Output| {
            let started = Instant::now();
            assert!(run(&mut Command::new("true")).status.success());
            started.elapsed()
        };
        let (limited, unlimited): (Vec<_>, Vec<_>) = (0..41)
            .map(|_| {
                let limited = time(|command| {
                    let output = output_within(command, LONG).expect("run");
                    output.expect("ends in time")
                });
                (limited, time(|command| command.output().expect("run")))
            })
            .unzip();
        let fastest = |times: Vec<Duration>| times.into_iter().min().expect("41 of them");
        let (limited, unlimited) = (fastest(limited), fastest(unlimited));
        assert!(
            limited < unlimited + Duration::from_millis(10),
            "{limited:?} instead of {unlimited:?}"
        );
    }

    #[test]
    fn a_failure_comes_with_its_status_and_both_outputs() {
        let output = output_of("echo out; echo err >&2; exit 3");
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(output.stdout, b"out\n");
        assert_eq!(output.stderr, b"err\n");

        let output = output_of("echo out; kill -KILL $$");
        assert_eq!(output.status.signal(), Some(9));
        assert_eq!(output.stdout, b"out\n");
    }

    #[test]
    fn a_command_that_does_not_exist_is_an_error() {
        let error = output_within(&mut Command::new("/no/such/program"), LONG);
        assert_eq!(error.expect_err("none").kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn at_the_limit_it_is_killed_even_if_a_child_keeps_the_pipes() {
        let script = "sleep 30 & echo $! >child; echo $$ >pid; exec sleep 30";
        with_enough_time(|limit| {
            let dir = tempfile::tempdir().expect("tempdir");
            let started = Instant::now();

            let output = output_within(sh(script).current_dir(dir.path()), limit).expect("run");

            assert!(output.is_none());
            assert!(started.elapsed() >= limit);
            let child = pid_in(&dir.path().join("child"))?;
            assert!(is_running(child), "it waited");
            // On macOS it can have inherited the pipe of a test that runs next to this
            // one, which would wait for it.
            rustix::process::kill_process(child, rustix::process::Signal::KILL).expect("kill");
            let pid = pid_in(&dir.path().join("pid"))?;
            assert!(!is_running(pid), "it was not killed");
            Some(())
        });
    }

    #[test]
    fn the_output_of_a_process_left_behind_is_waited_for() {
        let output = output_of("(sleep 1; echo late) & echo early; exit 3");
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(output.stdout, b"early\nlate\n");
    }

    #[test]
    fn the_end_is_noticed_while_a_child_keeps_the_pipes() {
        // `cat` runs until `stdin` is closed below.
        let mut command = sh("exec 3<&0; cat <&3 & echo early; exit 3");
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut running = Running::spawn(&mut command).expect("spawn");
        let stdin = running.take_stdin();
        let stdout = read_in_background(running.child.stdout.take());

        let status = running.wait_for(LONG).expect("wait").expect("has ended");

        assert_eq!(status.code(), Some(3));
        assert!(!stdout.is_finished(), "nobody had the pipe any more");
        drop(stdin);
        assert_eq!(finish(stdout).expect("read"), b"early\n");
    }

    #[test]
    fn it_can_be_waited_for_again() {
        let mut command = sh("read -r _; exit 3");
        let mut running = Running::spawn(command.stdin(Stdio::piped())).expect("spawn");
        let short = Duration::from_millis(10);
        assert_eq!(running.wait_for(short).expect("wait"), None);
        assert_eq!(running.wait_for(short).expect("wait"), None);

        // This closes its input.
        assert_eq!(running.wait().expect("wait").code(), Some(3));

        let status = running.wait_for(Duration::ZERO).expect("wait");
        assert_eq!(status.and_then(|status| status.code()), Some(3));
        assert_eq!(running.wait().expect("wait").code(), Some(3));
    }
}
