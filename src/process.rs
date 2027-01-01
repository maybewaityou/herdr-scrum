//! Starting child processes, and waiting for them, but not longer than a limit.
//!
//! The rest of the code starts every process through this module; [`spawn`] says why.

use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{
    Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Output, Stdio,
};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, getpgrp, getpid, kill_process_group, waitid,
};

use crate::terminal;

/// Like [`Command::spawn`], but only one process is started at a time.
///
/// macOS cannot create a pipe that other processes do not inherit: the standard library
/// has to mark it afterwards. A process that another thread starts in between keeps the
/// pipe for as long as it runs, and whoever reads the pipe to its end waits for that
/// process. Like this, the board stood still until an agent had started.
///
/// Others wait until the process has been started, not until it ends.
pub fn spawn(command: &mut Command) -> io::Result<Child> {
    let _alone = nothing_starts();
    #[cfg(test)]
    {
        leave_out_own_git_settings(command);
        find_git_itself(command);
        STARTED.set(STARTED.get() + 1);
    }
    // A program keeps an ignored signal when it runs another one. A board that a background
    // shell or `nohup` has started with INT, HUP, TERM or QUIT ignored would start what it
    // cannot end by telling it to end.
    crate::signals::restore_default_handlers(command);
    if terminal::holds_sigtstp() {
        free_of_our_mask(command);
    }
    command.spawn()
}

/// A process inherits the signals that the thread blocks which starts it. The board holds
/// SIGTSTP back for itself only: what it starts, and what that starts, has to stop as usual.
fn free_of_our_mask(command: &mut Command) -> &mut Command {
    // SAFETY: this function may be called between fork and exec.
    unsafe { command.pre_exec(terminal::release_sigtstp) }
}

#[cfg(test)]
thread_local! {
    /// How many processes this thread has started, or tried to.
    pub static STARTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A pipe that no process gets by mistake, see [`spawn`].
pub fn pipe() -> io::Result<(PipeReader, PipeWriter)> {
    let _alone = nothing_starts();
    io::pipe()
}

/// Until this is dropped, no other thread starts a process.
///
/// A test of the lock files of `auto_review::tab` takes it too: a process that another test
/// starts has the descriptors of this one until it runs its program, and with them the lock of
/// a file that the test has just let go.
pub(crate) fn nothing_starts() -> MutexGuard<'static, ()> {
    static STARTING: Mutex<()> = Mutex::new(());
    STARTING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Have Git work the same on every computer, for all that a test runs and whatever that
/// starts. What the test itself sets stays.
///
/// With the settings of whoever runs the tests, they fail for somebody who signs their
/// commits, for example. `with_git` does the same in the integration tests.
#[cfg(test)]
fn leave_out_own_git_settings(command: &mut Command) {
    for (name, value) in [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_SYSTEM", "/dev/null"),
        ("GIT_AUTHOR_NAME", "Test"),
        ("GIT_AUTHOR_EMAIL", "t@example.com"),
        ("GIT_COMMITTER_NAME", "Test"),
        ("GIT_COMMITTER_EMAIL", "t@example.com"),
    ] {
        if command.get_envs().all(|(known, _)| known != name) {
            command.env(name, value);
        }
    }
}

/// On macOS, `/usr/bin/git` is a program that looks for Git every time, which takes longer than
/// most of what the tests have Git do. Let them find Git itself, unless a test sets where to
/// look for it. Every other program gets the `PATH` of the tests as it is.
#[cfg(test)]
fn find_git_itself(command: &mut Command) {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::sync::LazyLock;

    static WITH_GIT: LazyLock<Option<OsString>> = LazyLock::new(|| {
        let own = std::env::var_os("PATH").filter(|_| cfg!(target_os = "macos"))?;
        let mut all = std::env::split_paths(&own);
        let first = all.find(|dir| dir.join("git").exists())?;
        if first != Path::new("/usr/bin") {
            return None;
        }
        let asked = Command::new("git").arg("--exec-path").output().ok()?;
        let place = PathBuf::from(String::from_utf8(asked.stdout).ok()?.trim_end());
        if !place.join("git").exists() {
            return None;
        }
        let all = std::iter::once(place).chain(std::env::split_paths(&own));
        std::env::join_paths(all).ok()
    });

    let has_own = || command.get_envs().any(|(known, _)| known == "PATH");
    if command.get_program() != "git" || has_own() {
        return;
    }
    if let Some(path) = &*WITH_GIT {
        command.env("PATH", path);
    }
}

/// Run `command` without any input to its end, like [`Command::output`].
pub fn output(command: &mut Command) -> io::Result<Output> {
    spawn(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )?
    .wait_with_output()
}

/// Like [`output`], but `command` gets this `input`.
pub fn output_for(command: &mut Command, input: &[u8]) -> io::Result<Output> {
    let mut child = spawn(
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )?;
    let stdin = child.stdin.take();
    std::thread::scope(|scope| {
        // While its output is read: a process that fills a pipe stops until somebody reads it,
        // and then does not read its input either.
        scope.spawn(move || {
            // It may end before it has read all of it. Its output says what came of it.
            let _ = stdin.map(|mut stdin| stdin.write_all(input));
        });
        child.wait_with_output()
    })
}

/// Run `command` to its end, like [`Command::status`].
pub fn status(command: &mut Command) -> io::Result<ExitStatus> {
    spawn(command)?.wait()
}

/// Have this program run with `args`, in a process of its own that may outlive this one, see
/// [`start_detached`]. Nobody waits for it, or sees what it prints.
pub fn begin_apart(args: &[&str]) -> io::Result<()> {
    start_detached(Command::new(std::env::current_exe()?).args(args))
}

/// Start `command` without any input or output, and leave it alone: it goes on when this
/// process ends, and also when Herdr closes the pane that this one runs in.
///
/// To close a pane, Herdr ends every process in the session of its terminal, whatever their
/// process groups are: with SIGHUP, and a moment later with SIGTERM and SIGKILL. An agent may end
/// a command together with all that has come from it. So this gets a session of its own, and is
/// not a child of this process.
pub fn start_detached(command: &mut Command) -> io::Result<()> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: this function may be called between fork and exec.
    unsafe { command.pre_exec(go_apart) };
    // This is the one in between, see there. It has ended by now.
    spawn(command)?.wait()?;
    Ok(())
}

/// Go on in a child of this process, in a session of its own. This process ends, so that the
/// system takes over the child.
fn go_apart() -> io::Result<()> {
    // SAFETY: only what may be called between fork and exec is called from here on, and in a
    // process that somebody has just forked, no other thread holds anything that it needs.
    match unsafe { libc::fork() } {
        -1 => Err(io::Error::last_os_error()),
        0 => Ok(rustix::process::setsid().map(|_| ())?),
        // SAFETY: this may be called at any time, and runs nothing of this program.
        _ => unsafe { libc::_exit(0) },
    }
}

/// The processes that only work for this one: nobody else gets what they find out.
enum Helpers {
    /// They are left alone. In a command, Ctrl-C ends them as well.
    LeftAlone,
    /// They end with this process, by [`end_helpers`]. Each has a process group of its own.
    EndWithUs(Vec<Pid>),
    /// That has happened, and no more are started.
    Ended,
}

static HELPERS: Mutex<Helpers> = Mutex::new(Helpers::LeftAlone);

fn helpers() -> MutexGuard<'static, Helpers> {
    HELPERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whoever calls this also has to call [`end_helpers`] at the end.
pub fn have_helpers_end_with_us() {
    *helpers() = Helpers::EndWithUs(Vec::new());
}

/// Tell what [`output_of_helper`] still runs to end, without waiting for that.
pub fn end_helpers() {
    let mut helpers = helpers();
    if let Helpers::EndWithUs(running) = &*helpers {
        // They are only taken off the list, not waited for, until this lets go of it. So
        // nobody else can have got their ids.
        running.iter().copied().for_each(end_group);
        *helpers = Helpers::Ended;
    }
}

/// Like [`output_within`], for a `command` that does nothing but answer, such as the planner.
/// The answer is of no use to anybody once this process has ended.
pub fn output_of_helper(command: &mut Command, limit: Duration) -> io::Result<Option<Output>> {
    outcome(limit, || {
        let mut helpers = helpers();
        match &mut *helpers {
            Helpers::LeftAlone => Running::spawn(captured(command)),
            Helpers::EndWithUs(running) => {
                let mut helper = Running::spawn(captured(command).process_group(0))?;
                helper.is_helper = true;
                running.push(Pid::from_child(&helper.child));
                Ok(helper)
            }
            Helpers::Ended => Err(io::Error::other("herdr-scrum is about to end")),
        }
    })
}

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
    /// Whether it is on the list of [`Helpers`].
    is_helper: bool,
}

impl Running {
    /// Like [`Self::spawn`], for a `command` that only works for this process, see [`Helpers`]. It
    /// gets a session of its own and so has no terminal that it could ask something in, or disturb.
    pub fn helper(command: &mut Command) -> io::Result<Self> {
        // SAFETY: this function may be called between fork and exec.
        unsafe { command.pre_exec(|| Ok(rustix::process::setsid().map(|_| ())?)) };
        let mut helpers = helpers();
        if matches!(&*helpers, Helpers::Ended) {
            return Err(io::Error::other("herdr-scrum is about to end"));
        }
        let mut helper = Self::spawn(command)?;
        // The first process of a session is that of its group as well.
        if let Helpers::EndWithUs(running) = &mut *helpers {
            helper.is_helper = true;
            running.push(Pid::from_child(&helper.child));
        }
        Ok(helper)
    }

    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        let child = spawn(command)?;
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
            is_helper: false,
        })
    }

    /// Nobody else gets it until this has been waited for.
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.stdin.take()
    }

    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.child.stderr.take()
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
        self.give_up_id().map(Some)
    }

    /// Wait without a limit.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        // Like `Child::wait`: it may be waiting for the end of its input.
        drop(self.take_stdin());
        // The thread has to be done with the process id before that is given up.
        if let Some(ended) = self.ended.take() {
            let _ = ended.recv();
        }
        self.give_up_id()
    }

    /// The exit status of the process, which has ended. Others can get its id from now on.
    fn give_up_id(&mut self) -> io::Result<ExitStatus> {
        if std::mem::take(&mut self.is_helper)
            && let Helpers::EndWithUs(running) = &mut *helpers()
        {
            let pid = Pid::from_child(&self.child);
            running.retain(|it| *it != pid);
        }
        self.child.wait()
    }

    /// Kill it, but not what it has started.
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.wait();
    }

    /// Tell it and all that it has started to end. Unlike [`Self::kill_group`], this lets them
    /// tidy up first, and does not wait. It has to have a process group of its own.
    pub fn end_group(&self) {
        end_group(Pid::from_child(&self.child));
    }

    /// Kill it with all that it has started. It has to have a process group of its own.
    pub fn kill_group(&mut self) {
        kill_group(Pid::from_child(&self.child));
        let _ = self.wait();
    }
}

/// Tell all processes of a group to end, without waiting for that. Whoever calls this knows that
/// the `group` is still there: once it is gone, others can get its number.
pub fn end_group(group: Pid) {
    // One that was stopped only hears of the first signal once it goes on.
    for signal in [Signal::TERM, Signal::CONT] {
        let _ = kill_process_group(group, signal);
    }
}

/// Tell all that this process has started that its terminal is gone, except for what has a
/// process group of its own. The system does the same when the first process of a terminal ends.
/// This process gets the signal as well, so it has to [`watch`](crate::terminal::watch).
pub fn hang_up_own_group() {
    let own = getpid();
    // Otherwise whoever has started this process is in the group.
    if getpgrp() == own {
        let _ = kill_process_group(own, Signal::HUP);
    }
}

/// The same for a group that does not want to end.
pub fn kill_group(group: Pid) {
    let _ = kill_process_group(group, Signal::KILL);
}

/// Run `command` without any input. `None` if it did not end within `limit`; it is killed
/// then.
///
/// If it leaves a process behind that still has its output open, the output is only
/// complete when that one closes it. This waits for that, and the limit does not count.
pub fn output_within(command: &mut Command, limit: Duration) -> io::Result<Option<Output>> {
    outcome(limit, || Running::spawn(captured(command)))
}

fn captured(command: &mut Command) -> &mut Command {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
}

/// See [`output_within`]. `spawn` starts a command that is [`captured`].
fn outcome(
    limit: Duration,
    spawn: impl FnOnce() -> io::Result<Running>,
) -> io::Result<Option<Output>> {
    let mut running = spawn()?;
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
/// starting a shell can take seconds; otherwise, a fraction of a second is enough.
#[cfg(test)]
pub fn with_enough_time<T>(attempt: impl Fn(Duration) -> Option<T>) -> T {
    [250, 500, 1000, 2000, 4000, 8000, 16_000]
        .into_iter()
        .find_map(|ms| attempt(Duration::from_millis(ms)))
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
/// that long. The deadline only keeps a program that never reaps it from hanging the test; a
/// busy machine can take a while.
#[cfg(test)]
pub fn assert_gone(pid: Pid) {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while is_running(pid) {
        assert!(std::time::Instant::now() < deadline, "it is still running");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::os::unix::process::ExitStatusExt;
    use std::path::Path;
    use std::time::Instant;

    use crate::test_script::for_at_most;

    /// More than any machine needs. It is only the limit of a wait for something that has to
    /// happen: a busy machine can take long, and a program that does nothing fails instead of
    /// waiting forever.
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

    /// The board blocks the signal in all of its threads, see [`terminal::watch`]. Its children
    /// would never stop.
    #[test]
    fn a_child_does_not_block_the_signal_that_the_board_holds() {
        let caught = |command: &mut Command| {
            let script = "trap 'echo caught' TSTP; kill -TSTP $$; echo end";
            let output = output(command.args(["-c", script])).expect("run it");
            String::from_utf8(output.stdout).expect("utf-8")
        };
        // The mask belongs to this thread only.
        std::thread::spawn(move || {
            terminal::hold_sigtstp().expect("block it");
            assert_eq!(caught(&mut Command::new("sh")), "end\n", "it is inherited");
            let mut freed = Command::new("sh");
            assert_eq!(caught(free_of_our_mask(&mut freed)), "caught\nend\n");
        })
        .join()
        .expect("no panic");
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
                (limited, time(|command| output(command).expect("run")))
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
        let without_a_limit = |script: &str| output(&mut sh(script)).expect("run");
        for run in [output_of, without_a_limit] {
            let output = run("echo out; echo err >&2; exit 3");
            assert_eq!(output.status.code(), Some(3));
            assert_eq!(output.stdout, b"out\n");
            assert_eq!(output.stderr, b"err\n");

            // It has no input, so `cat` ends at once.
            let output = run("cat; echo out; kill -KILL $$");
            assert_eq!(output.status.signal(), Some(9));
            assert_eq!(output.stdout, b"out\n");
        }

        let status = status(&mut sh("exit 3")).expect("run");
        assert_eq!(status.code(), Some(3));
    }

    /// Both are more than fits into a pipe.
    #[test]
    fn a_command_reads_its_input_while_it_answers() {
        let input = b"a line\n".repeat(100_000);
        let answer = output_for(&mut sh("cat"), &input).expect("run");
        assert!(answer.status.success());
        assert!(answer.stdout == input, "{} bytes", answer.stdout.len());

        let answer = output_for(&mut sh("echo done; exit 3"), &input).expect("run");
        assert_eq!(answer.status.code(), Some(3), "it needs none of it");
        assert_eq!(answer.stdout, b"done\n");
    }

    #[test]
    fn a_command_that_does_not_exist_is_an_error() {
        let mut command = Command::new("/no/such/program");
        for error in [
            output_within(&mut command, LONG).expect_err("none"),
            output(&mut command).expect_err("none"),
            status(&mut command).expect_err("none"),
        ] {
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
        }
    }

    /// A test may run in the background, where a shell or `nohup` leaves these signals
    /// ignored. What it starts has them back.
    #[test]
    fn a_child_starts_with_the_default_signal_handlers() {
        /// Set in the process that ignores the signals and runs this test again.
        const IGNORED: &str = "HERDR_SCRUM_TEST_SIGNALS_IGNORED";
        if std::env::var_os(IGNORED).is_none() {
            // This process has the default handlers, so there would be nothing to restore.
            // Run the test again in a process that ignores them, as one in the background
            // has them.
            let own = std::env::current_exe().expect("the test program");
            let (_, module) = module_path!().split_once("::").expect("a module");
            let mut command = sh(r#"trap '' INT HUP TERM QUIT; exec "$0" --exact "$1""#);
            command
                .arg(own)
                .arg(format!(
                    "{module}::a_child_starts_with_the_default_signal_handlers"
                ))
                .env(IGNORED, "1");
            let output = output(&mut command).expect("run the test again");
            let text = format!(
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
            assert!(
                output.status.success() && text.contains("1 passed"),
                "the test failed in a process that ignores the signals:\n{text}",
            );
            return;
        }

        for signal in [libc::SIGINT, libc::SIGHUP, libc::SIGTERM, libc::SIGQUIT] {
            // SAFETY: a query with a null action only writes the current one into `action`.
            let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
            let asked = unsafe { libc::sigaction(signal, std::ptr::null(), &mut action) };
            assert_eq!(asked, 0, "{signal}");
            assert_eq!(action.sa_sigaction, libc::SIG_IGN, "{signal} is ignored");

            // `exec`, because a non-interactive shell of some systems ignores SIGQUIT itself.
            let mut command = sh(&format!("exec /bin/kill -{signal} $$"));
            let output = output(&mut command).expect("run");
            assert_eq!(output.status.signal(), Some(signal), "{signal}");
        }
    }

    /// Without this, a process on macOS gets the pipes of another one now and then: too
    /// rarely for a test. Here a start takes long, and another one has to wait for it.
    #[test]
    fn one_process_is_started_at_a_time() {
        let (mut begun, begin) = io::pipe().expect("pipe");
        let (go_on, mut release) = io::pipe().expect("pipe");
        let mut slow = Command::new("true");
        // SAFETY: between fork and exec only async-signal-safe functions may be called.
        // `write` and `read` are, and turning their errors into an `io::Error` allocates
        // nothing.
        unsafe {
            slow.pre_exec(move || {
                rustix::io::write(&begin, b"!")?;
                rustix::io::read(&go_on, &mut [0])?;
                Ok(())
            });
        }
        std::thread::scope(|scope| {
            let slow = scope.spawn(|| status(&mut slow).expect("run"));
            begun.read_exact(&mut [0]).expect("it is being started");
            let (tell, ended) = channel();
            scope.spawn(move || {
                let other = output(&mut Command::new("true")).expect("run");
                tell.send(other.status).expect("tell");
            });

            let early = ended.recv_timeout(Duration::from_millis(200));

            release.write_all(b"!").expect("release");
            assert_eq!(early, Err(RecvTimeoutError::Timeout));
            assert!(slow.join().expect("slow").success());
            assert!(ended.recv().expect("the other one").success());
        });
    }

    /// Each process ends well only if the others run at the same time.
    #[test]
    fn processes_run_at_the_same_time() {
        let dir = tempfile::tempdir().expect("tempdir");
        let tests = std::process::id();
        let meet = |name: &str| {
            let script = format!(
                "touch $0; for _ in $(seq 600); do \
                 [ -e a ] && [ -e b ] && [ -e c ] && exit 0; \
                 kill -0 {tests} 2>/dev/null || exit 1; sleep 0.1; done; exit 1"
            );
            let mut command = sh(&script);
            command.arg(name).current_dir(dir.path());
            command
        };
        std::thread::scope(|scope| {
            let runs = [
                scope.spawn(|| status(&mut meet("a")).expect("run")),
                scope.spawn(|| output(&mut meet("b")).expect("run").status),
                scope.spawn(|| {
                    let output = output_within(&mut meet("c"), 2 * LONG).expect("run");
                    output.expect("ends in time").status
                }),
            ];
            for run in runs {
                assert!(run.join().expect("run").success(), "it was alone");
            }
        });
    }

    #[test]
    fn a_detached_process_is_on_its_own_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Its output would have to go somewhere, and it cannot wait for any input.
        let test_runs = crate::test_script::while_test_runs(dir.path());
        let script = format!(
            "echo out; cat; echo $PPID >parent; echo $$ >new; mv new pid; \
             until [ -e go ]; do {test_runs} || break; sleep 0.01; done"
        );
        let started = Instant::now();
        start_detached(sh(&script).current_dir(dir.path())).expect("start");
        let pid = loop {
            if let Some(pid) = pid_in(&dir.path().join("pid")) {
                break pid;
            }
            // LONG only keeps a process that never gets there from hanging the test.
            assert!(started.elapsed() < LONG, "it did not start");
            std::thread::sleep(Duration::from_millis(5));
        };
        // Herdr ends a session, a terminal sends its signals to a group, and others go from a
        // process to what it has started.
        assert_eq!(rustix::process::getsid(Some(pid)).expect("a session"), pid);
        assert_eq!(rustix::process::getpgid(Some(pid)).expect("a group"), pid);
        let parent = pid_in(&dir.path().join("parent")).expect("its parent");
        assert_ne!(parent, getpid());
        std::fs::write(dir.path().join("go"), "").expect("let it end");
        assert_gone(pid);
    }

    /// What it starts cannot ask anything in the terminal of the board either.
    #[test]
    fn a_helper_has_a_session_of_its_own() {
        let mut helper = Running::helper(&mut sh("sleep 60")).expect("start it");
        let pid = Pid::from_child(&helper.child);
        let session = rustix::process::getsid(Some(pid)).expect("it runs");
        helper.kill();
        assert_eq!(session, pid);
    }

    #[test]
    fn whoever_starts_a_detached_process_hears_that_there_is_no_such_program() {
        let error = start_detached(&mut Command::new("/no/such/program")).expect_err("none");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    /// The unit tests as well: they run next to each other in one process.
    #[test]
    fn every_process_is_started_here() {
        // What else has a `status()`. A thread always gets something to `spawn`.
        const NO_PROCESSES: [&str; 3] = ["agent", "timer", "BackgroundTimer::new()"];
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        // The integration tests use `test_script` too, and have no such module.
        let exceptions = [source.join("process.rs"), source.join("test_script.rs")];
        let mut checked = 0;
        let mut directories = vec![source];
        while let Some(directory) = directories.pop() {
            for entry in std::fs::read_dir(directory).expect("directory") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    directories.push(path);
                    continue;
                }
                if exceptions.contains(&path) {
                    continue;
                }
                let code = std::fs::read_to_string(&path).expect("source");
                for start in ["spawn", "output", "status"] {
                    let called = code.match_indices(&format!(".{start}()")).any(|(at, _)| {
                        let of = code[..at].trim_end();
                        !(start == "status" && NO_PROCESSES.iter().any(|it| of.ends_with(it)))
                    });
                    assert!(
                        !called && !code.contains(&format!("Command::{start}")),
                        "{} starts a process with `{start}`; use `crate::process`",
                        path.display()
                    );
                }
                checked += 1;
            }
        }
        assert!(checked > 100, "only {checked} files were checked");
    }

    #[test]
    fn at_the_limit_it_is_killed_even_if_a_child_keeps_the_pipes() {
        with_enough_time(|limit| {
            let dir = tempfile::tempdir().expect("tempdir");
            let started = Instant::now();
            let slow = for_at_most(30, dir.path());
            let script = format!("{slow} & echo $! >child; echo $$ >pid; {slow}");

            let output = output_within(sh(&script).current_dir(dir.path()), limit).expect("run");

            assert!(output.is_none());
            // A lower bound: a busy machine only waits longer than the limit.
            assert!(started.elapsed() >= limit);
            let child = pid_in(&dir.path().join("child"))?;
            assert!(is_running(child), "it waited");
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
