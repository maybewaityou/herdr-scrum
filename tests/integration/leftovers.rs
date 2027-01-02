//! The programs that agents leave running in the background: which ones end with an agent, and
//! that nothing else does. The processes are real, only Herdr is not.

use std::cell::RefCell;
use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use rustix::process::{Pid, Signal, kill_process, setsid, test_kill_process};

use crate::auto_review::Board;
use crate::common::{add_pane, in_terminal, open_terminal, run_in_pane, start, wait_until};
use crate::joined_boards::{LiveConnection, herdr_log};
use crate::take_back::{self, Three};
use crate::test_dispatch::PANE;
use crate::workspaces::Desk;

/// Tells [`stay`] that a test has started it, and until when it is needed.
const NEEDED_WHILE: &str = "HERDR_SCRUM_TEST_DIRECTORY";
/// The test process that has started [`stay`], from the tests' environment.
const TEST_PID: &str = "HERDR_SCRUM_TEST_PID";
/// The pane of the user in the worktree of an item.
const OWN_PANE: &str = "w70:p1";
/// The program that `$@` is in the scripts of the tests: the test binary under this name.
const DEV_SERVER: &str = "dev-server";
/// The program of the system that the scripts leave behind.
const SLEEP: &str = "sleep";
/// The board's own program.
const HERDR_SCRUM: &str = "herdr-scrum";

/// Not a test, but a program that does nothing, for the others. It ends with the test that has
/// started it, however that ends.
///
/// Those of the system would not do: macOS does not show their environment.
#[test]
#[ignore = "other tests run it as a program"]
fn stay() {
    let Some(dir) = std::env::var_os(NEEDED_WHILE) else {
        return;
    };
    let test = std::env::var(TEST_PID)
        .ok()
        .and_then(|pid| pid.parse().ok());
    let began = Instant::now();
    while Path::new(&dir).exists()
        && began.elapsed() < Duration::from_secs(90)
        && test.is_none_or(is_running)
    {
        sleep(Duration::from_millis(200));
    }
}

/// The processes of a test.
struct Programs {
    dir: tempfile::TempDir,
    socket: PathBuf,
    log: PathBuf,
    /// Those that have no parent any more.
    apart: RefCell<Vec<u32>>,
    /// The shells in the panes, with both ends of their terminals.
    shells: RefCell<Vec<(Child, File, File)>>,
}

impl Drop for Programs {
    fn drop(&mut self) {
        for pid in self.apart.borrow().iter().copied() {
            send(pid, Signal::KILL);
        }
        for (mut shell, user, terminal) in self.shells.take() {
            let _ = shell.kill();
            // On macOS, a process only ends once somebody has read what it has written to its
            // terminal, or once that is gone.
            drop((user, terminal));
            let _ = shell.wait();
        }
    }
}

fn pid(pid: u32) -> Pid {
    Pid::from_raw(pid.cast_signed()).expect("a process id")
}

fn send(to: u32, signal: Signal) {
    let _ = kill_process(pid(to), signal);
}

fn is_running(process: u32) -> bool {
    test_kill_process(pid(process)).is_ok()
}

/// Wait until the `programs` have ended. A program that has ended stays a zombie until its
/// parent has taken it in, and `is_running` still sees it then; waiting here keeps a test from
/// failing on a program that has just been asked to end. One that really goes on keeps the
/// wait from ending.
#[track_caller]
fn wait_until_gone(programs: &[u32]) {
    wait_until("the programs of the agent have ended", || {
        !programs.iter().any(|it| is_running(*it))
    });
}

impl Programs {
    fn new(socket: PathBuf, log: PathBuf) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let own = std::env::current_exe().expect("the tests");
        symlink(own, dir.path().join(DEV_SERVER)).expect("link");
        Self {
            dir,
            socket,
            log,
            apart: RefCell::default(),
            shells: RefCell::default(),
        }
    }

    fn of(board: &Board) -> Self {
        Self::new(board.temp.path().join("herdr.sock"), board.log.clone())
    }

    /// `script` runs a program as `"$@"`, and what it writes to `$pid` is the id that counts.
    fn command(&self, script: &str, pane: &str, at: &Path) -> (Command, PathBuf) {
        let number = self.apart.borrow().len() + self.shells.borrow().len();
        let file = self.dir.path().join(format!("pid-{number}"));
        let mut command = start("/bin/sh");
        command.args(["-c", script, "sh"]);
        command.arg(self.dir.path().join(DEV_SERVER));
        command.args(["--ignored", "--exact", "leftovers::stay"]);
        command.env("pid", &file).current_dir(at);
        command.env(NEEDED_WHILE, self.dir.path());
        command.env("HERDR_PANE_ID", pane);
        command.env("HERDR_SOCKET_PATH", &self.socket);
        (command, file)
    }

    /// The program that `script` leaves behind once it has ended, without a terminal. That is how
    /// agents run their commands.
    fn leave(&self, script: &str, program: &str, pane: &str, at: &Path) -> u32 {
        let (command, file) = self.command(script, pane, at);
        self.run_apart(command, &file, program)
    }

    fn run_apart(&self, mut command: Command, file: &Path, program: &str) -> u32 {
        // SAFETY: this function may be called between fork and exec.
        unsafe { command.pre_exec(|| Ok(setsid().map(|_| ())?)) };
        let status = command.stdin(Stdio::null()).status().expect("run it");
        assert!(status.success(), "{status}");
        let left = read_pid(file, program);
        self.apart.borrow_mut().push(left);
        left
    }

    fn server(&self, pane: &str, at: &Path) -> u32 {
        self.leave(SERVER, DEV_SERVER, pane, at)
    }

    /// A program of the system that is alone in its session, and does not know of any pane.
    fn lone_sleep(&self, at: &Path) -> u32 {
        let (mut command, file) = self.command(r#"sleep 60 & echo $! > "$pid""#, "", at);
        command.env_remove("HERDR_PANE_ID");
        self.run_apart(command, &file, SLEEP)
    }

    /// Herdr opens a terminal in which `script` runs. Returns its first process and the program.
    fn open(&self, script: &str, program: &str, pane: &str, at: &Path) -> (u32, u32) {
        let (command, file) = self.command(script, pane, at);
        let (user, terminal) = open_terminal();
        let shell = in_terminal(command, &terminal).spawn().expect("a shell");
        let first = shell.id();
        self.shells.borrow_mut().push((shell, user, terminal));
        let program = read_pid(&file, program);
        self.apart.borrow_mut().push(program);
        (first, program)
    }

    /// The same, for the pane of an agent. Its program has left the terminal.
    fn open_agent(&self, pane: &str, at: &Path) -> (u32, u32) {
        let leave = r#"exec 2> /dev/null; perl -e 'use POSIX; setsid; exec @ARGV' "$@" > /dev/null 2>&1 & echo $! > "$pid"; wait"#;
        let (shell, program) = self.open(leave, DEV_SERVER, pane, at);
        run_in_pane(&self.log, pane, shell);
        (shell, program)
    }
}

const SERVER: &str = r#""$@" > /dev/null 2>&1 & echo $! > "$pid""#;
/// Nobody reads what the terminal shows.
const IN_TERMINAL: &str = r#"exec 2> /dev/null; "$@" > /dev/null 2>&1 & echo $! > "$pid"; wait"#;
/// It does not end when it is asked to.
const STUBBORN: &str = r#"trap '' TERM; "$@" > /dev/null 2>&1 & echo $! > "$pid""#;
/// The input ends after a while. It does not come from the pane, or it would end with that.
const BOARD: &str = r#"(cd / && exec env -u HERDR_PANE_ID sleep 60) |
    "$herdr_scrum" item move S-2 review --summary-file - > /dev/null 2>&1 & echo $! > "$pid""#;
/// With a program of the system, in the same session. That is the one that counts.
const WITH_SLEEP: &str = r#""$@" > /dev/null 2>&1 & sleep 60 & echo $! > "$pid""#;

fn read_pid(file: &Path, program: &str) -> u32 {
    let mut read = None;
    wait_until("the program runs", || {
        let text = fs::read_to_string(file).unwrap_or_default();
        read = text.strip_suffix('\n').and_then(|text| text.parse().ok());
        read.is_some()
    });
    let process = read.expect("a process id");
    // The pid is the child that the shell has just forked. It may still be the `/bin/sh`
    // that forked it, or the `perl` that only makes a session for it. On macOS the
    // environment of such a system program is not shown, so the board would not know that
    // an agent has started the process and would not end it.
    wait_until("the program has begun", || {
        program_of(process).is_some_and(|running| running == program)
    });
    process
}

/// The name of the program that the process is running, from its command line.
#[cfg(target_os = "linux")]
fn program_of(process: u32) -> Option<String> {
    let cmdline = fs::read(format!("/proc/{process}/cmdline")).ok()?;
    let first = cmdline.split(|byte| *byte == 0).next()?;
    program_name(&String::from_utf8_lossy(first))
}

/// The same on macOS.
#[cfg(target_os = "macos")]
fn program_of(process: u32) -> Option<String> {
    let shown = start("ps")
        .args(["-ww", "-o", "args=", "-p", &process.to_string()])
        .output()
        .ok()?;
    let shown = String::from_utf8_lossy(&shown.stdout);
    let first = shown.split_whitespace().next()?;
    program_name(first)
}

/// The file name of what a command line starts with.
fn program_name(command: &str) -> Option<String> {
    let name = Path::new(command).file_name()?.to_str()?;
    Some(name.to_string())
}

/// The notes of the events of this kind in the history of S-1.
fn notes(events: &serde_json::Value, kind: &str) -> Vec<String> {
    let events = events.as_array().expect("events").iter();
    let events = events.filter(|event| event["kind"] == kind);
    let notes = events.map(|event| event["note"].as_str().expect("a note"));
    notes.map(str::to_string).collect()
}

/// What runs next to the agent of an item, and has to go on.
struct Others {
    /// The human hears of these: they could be the agent's.
    doubtful: [u32; 2],
    silent: Vec<u32>,
}

impl Others {
    /// `place` is the worktree of the item.
    fn begin(programs: &Programs, desk: &Desk, place: &Path, pane: &str) -> Self {
        // The user has a server in a terminal, and another one from a terminal that is closed.
        let (shell, in_terminal) = programs.open(IN_TERMINAL, DEV_SERVER, OWN_PANE, place);
        let mut silent = vec![shell, in_terminal];
        let doubtful = [programs.server(OWN_PANE, place), programs.lone_sleep(place)];

        // The agent of S-2 is at work, with a server as well.
        let theirs = pane_of(desk, 2);
        let (agent, its_own) = programs.open_agent(&theirs, &desk.worktree(2));
        silent.extend([agent, its_own, programs.server(&theirs, &desk.worktree(2))]);

        // The agent runs a command of the board, which waits for its input.
        let (mut own, file) = programs.command(BOARD, pane, place);
        own.env("herdr_scrum", env!("CARGO_BIN_EXE_herdr-scrum"));
        let state = ["state", "config"].map(|name| desk.0.temp.path().join(name));
        own.env("HERDR_PLUGIN_STATE_DIR", &state[0]);
        own.env("HERDR_PLUGIN_CONFIG_DIR", &state[1]);
        silent.push(programs.run_apart(own, &file, HERDR_SCRUM));
        Self { doubtful, silent }
    }

    fn go_on(&self) {
        for process in self.silent.iter().chain(&self.doubtful) {
            assert!(is_running(*process), "{process} of {:?}", self.silent);
        }
    }

    /// What the history says about them.
    fn note(&self) -> String {
        let [server, sleep] = self.doubtful;
        format!(
            "still running, because it is not certain that an agent of the item has started \
             them: dev-server (PID {server}), sleep (PID {sleep})"
        )
    }
}

/// S-1 and S-2 are worked on, each in a worktree.
fn desk_with_agents() -> (Desk, Programs) {
    let desk = Desk::new("worktree", 2);
    let programs = Programs::of(&desk.0);
    for at in [1, 2] {
        desk.start(at);
    }
    (desk, programs)
}

fn state_of(desk: &Desk) -> PathBuf {
    desk.0.temp.path().join("state")
}

fn pane_of(desk: &Desk, at: usize) -> String {
    let item = desk.item(at);
    item["pane_id"].as_str().expect("a pane").to_string()
}

/// The agent of S-1 begins now. The fake Herdr has not started one, so that comes later here.
fn begins_now(database: &Connection) {
    let begin = "UPDATE item_event SET at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
                 WHERE kind = 'started'";
    assert_ne!(database.execute(begin, []).expect("begin"), 0);
}

fn history(desk: &Desk) -> serde_json::Value {
    desk.0.show()["events"].clone()
}

/// The agent of S-1 has these: one that is its child, one that has lost its parent, and one of
/// the system.
fn leave_three(programs: &Programs, state: &Path, pane: &str, place: &Path) -> Vec<u32> {
    let (shell, child) = programs.open_agent(pane, place);
    begins_now(&Connection::open(state.join("scrum.db")).expect("open"));
    let orphan = programs.server(pane, place);
    let sleep = programs.leave(WITH_SLEEP, SLEEP, pane, place);
    vec![shell, child, orphan, sleep]
}

const THREE_ENDED: &str = "ended what an agent had left running: dev-server (3), sleep (1)";

#[test]
fn a_cancelled_item_takes_along_what_its_agent_has_left_and_nothing_else() {
    let (desk, programs) = desk_with_agents();
    let (pane, place) = (pane_of(&desk, 1), desk.worktree(1));
    let mut left = leave_three(&programs, &state_of(&desk), &pane, &place);
    left.push(programs.leave(STUBBORN, DEV_SERVER, &pane, &place));
    let others = Others::begin(&programs, &desk, &place, &pane);

    let began = Instant::now();
    desk.0.ok(&["item", "move", "S-1", "cancelled"]);
    // Nobody waits for the one that takes long.
    assert!(is_running(left[4]), "after {:?}", began.elapsed());

    wait_until("the leftovers are kept", || {
        desk.0.events("leftovers_kept") == 1
    });
    wait_until_gone(&left[1..]);
    assert_eq!(notes(&history(&desk), "leftovers_kept"), [others.note()]);
    let ended = THREE_ENDED.replace("(3)", "(4)");
    assert_eq!(notes(&history(&desk), "leftovers_ended"), [ended]);
    let running: Vec<&u32> = left.iter().filter(|it| is_running(**it)).collect();
    // The test has not asked yet how its shell has ended.
    assert_eq!(running, [&left[0]]);
    others.go_on();
    wait_until("the human hears of the others", || {
        desk.0.notifications().contains(&others.note())
    });
    let told = desk.0.notifications();
    assert_eq!(told.lines().count(), 1, "{told}");
    assert!(told.contains(&others.note()), "{told}");
}

#[test]
fn a_merged_item_takes_along_what_its_agent_has_left_and_nothing_else() {
    let (desk, programs) = desk_with_agents();
    let (pane, place) = (pane_of(&desk, 1), desk.worktree(1));
    let left = leave_three(&programs, &state_of(&desk), &pane, &place);
    // One that was stopped has to go on before it can end.
    send(left[2], Signal::STOP);
    let others = Others::begin(&programs, &desk, &place, &pane);

    desk.commit_and_report(1, "change.txt");
    desk.tidy_up();
    assert!(left.iter().all(|it| is_running(*it)), "it is in Review");
    desk.accept(1);

    wait_until("the human hears of the others", || {
        desk.0.events("leftovers_kept") == 1
    });
    assert!(!place.exists());
    wait_until_gone(&left[1..]);
    others.go_on();
    assert_eq!(notes(&history(&desk), "leftovers_ended"), [THREE_ENDED]);
    assert_eq!(notes(&history(&desk), "leftovers_kept"), [others.note()]);

    // The tab of the Finalizer closes later on. It has left nothing.
    desk.tidy_up();
    others.go_on();
    assert_eq!(desk.0.events("leftovers_ended"), 1);
}

/// The other Machine does it as soon as it hears that the item was taken back.
#[test]
fn an_item_that_is_taken_back_leaves_nothing_running_on_the_other_machine() {
    let three = Three::new();
    let mini = three.mini();
    let programs = Programs::new(mini.path("herdr.sock"), herdr_log(mini));
    let place = mini.path(take_back::WORKTREE);
    let left = leave_three(&programs, &mini.path("state"), PANE, &place);
    let (shell, in_terminal) = programs.open(IN_TERMINAL, DEV_SERVER, OWN_PANE, &place);
    let own = programs.server(OWN_PANE, &place);
    // Another agent works there, in the pane next to it.
    add_pane(&herdr_log(mini), "w1:p2", "w1:t2", "");
    let other = programs.server("w1:p2", &mini.path("demo"));

    let _live = LiveConnection::in_session(mini, &programs.socket);
    three.mac().ok(&["item", "take-back", "S-1"]);

    let note = |kind: &str| -> Option<String> {
        let select = "SELECT note FROM item_event WHERE kind = ?1";
        let database = take_back::database(mini);
        database.query_row(select, [kind], |row| row.get(0)).ok()
    };
    wait_until("mini says what still runs", || {
        note("leftovers_kept").is_some()
    });
    wait_until_gone(&left[1..]);
    for process in [shell, in_terminal, own, other] {
        assert!(is_running(process));
    }
    assert_eq!(note("leftovers_ended").as_deref(), Some(THREE_ENDED));
    let kept = note("leftovers_kept").expect("a note");
    assert!(
        kept.ends_with(&format!(": dev-server (PID {own})")),
        "{kept}"
    );
}

/// The human may want to try the server that the agent has started.
#[test]
fn in_review_everything_goes_on_but_a_reviewer_takes_along_its_own() {
    let (desk, programs) = desk_with_agents();
    let (pane, place) = (pane_of(&desk, 1), desk.worktree(1));
    let left = leave_three(&programs, &state_of(&desk), &pane, &place);

    desk.commit_and_report(1, "change.txt");
    desk.0.ok(&["item", "review", "start", "S-1"]);
    let reviewer = desk.0.review()["reviewer_pane"]
        .as_str()
        .expect("a pane")
        .to_string();
    let (_, child) = programs.open_agent(&reviewer, &place);
    let its_own = programs.server(&reviewer, &place);
    let verdict = desk.0.verdict("approved", "fine").output().expect("finish");
    assert!(verdict.status.success(), "{verdict:?}");

    // Its tab closes a moment later.
    wait_until("the programs of the Reviewer have ended", || {
        desk.0.ok(&["sync"]);
        desk.0.events("leftovers_ended") == 1
    });
    wait_until_gone(&[child, its_own]);
    assert!(left.iter().all(|it| is_running(*it)));
    assert_eq!(desk.item(1)["status"], "review");
    assert_eq!(
        notes(&history(&desk), "leftovers_ended"),
        ["ended what an agent had left running: dev-server (2)"]
    );
    assert_eq!(desk.0.events("leftovers_kept"), 0);
}

/// The agent works where the human does, so the place says nothing.
#[test]
fn in_the_checkout_of_the_human_only_what_comes_from_the_agent_ends() {
    let desk = Desk::new("shared", 1);
    let programs = Programs::of(&desk.0);
    desk.start(1);
    let (pane, place) = (pane_of(&desk, 1), desk.0.project.clone());
    let left = leave_three(&programs, &state_of(&desk), &pane, &place);
    let own = [
        programs.server(OWN_PANE, &place),
        programs.lone_sleep(&place),
    ];

    desk.0.ok(&["item", "move", "S-1", "cancelled"]);

    wait_until("the programs of the agent have ended", || {
        desk.0.events("leftovers_ended") == 1
    });
    wait_until_gone(&left[1..]);
    assert!(own.iter().all(|it| is_running(*it)));
    assert_eq!(notes(&history(&desk), "leftovers_ended"), [THREE_ENDED]);
    assert_eq!(desk.0.events("leftovers_kept"), 0);
}
