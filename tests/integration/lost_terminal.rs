//! What becomes of the board when its terminal is gone: the window is closed, the connection
//! is lost, or the pane disappears.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ExitStatus};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::OFlags;
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process, setsid, waitid};
use rustix::pty::ptsname;
use rustix::termios::{LocalModes, OptionalActions, Winsize, tcgetattr, tcsetattr, tcsetwinsize};

use crate::common::*;
use crate::screen::shown;

/// A board with the item S-1, in a terminal that a test can take away.
/// [`Screen`](crate::screen::Screen) keeps its terminal to the end.
struct Board {
    root: Arc<tempfile::TempDir>,
    process: Child,
    /// The end of the user. Without it the terminal is gone.
    user: Option<File>,
    output: Vec<u8>,
}

/// How the board, `$BOARD`, is started in its terminal.
#[derive(Clone, Copy, Debug)]
enum Start {
    /// It is the first process there, as in a pane of Herdr. The system tells it with a SIGHUP
    /// that the terminal is gone.
    First,
    /// It is not in the session of the terminal, so nobody tells it.
    Untold,
    /// Somebody types this in a shell.
    InShell,
}

impl Board {
    /// `editor` and `planner` are what these do, in the language of `sh`.
    fn open(start: Start, editor: &str, planner: &str) -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let path = |name: &str| root.path().join(name);
        fake_herdr(root.path());
        for name in ["project", "tmp"] {
            fs::create_dir_all(path(name)).expect("a directory");
        }
        write_script(path("editor"), format!("#!/bin/sh\n{editor}\n"));
        write_script(path("planner"), format!("#!/bin/sh\n{planner}\n"));
        let planner = path("planner");
        let planner = planner.display();
        write_config(
            &path("config"),
            &format!("[sprint_planner]\ncommand = \"{planner}\"\nargs = []\n"),
        );
        let new = ["item", "new", "first", "--json"];
        scrum_json(&path("state"), &path("config"), &path("project"), &new);
        Self::launch(Arc::new(root), start)
    }

    /// Start the board again on what the same directory holds, as after it ended.
    fn reopen(&self, start: Start) -> Self {
        Self::launch(Arc::clone(&self.root), start)
    }

    fn launch(root: Arc<tempfile::TempDir>, start: Start) -> Self {
        let path = |name: &str| root.path().join(name);
        let herdr = path("herdr");
        let log = path("herdr.log");
        let mut command = match start {
            Start::First | Start::Untold => herdr_scrum(),
            Start::InShell => with_git("sh"),
        };
        match start {
            Start::First | Start::Untold => command.arg("board"),
            Start::InShell => command.arg("-i").env("PS1", "$ ").env_remove("ENV"),
        };
        command
            .current_dir(path("project"))
            .env("BOARD", env!("CARGO_BIN_EXE_herdr-scrum"))
            .env("HERDR_PLUGIN_STATE_DIR", path("state"))
            .env("HERDR_PLUGIN_CONFIG_DIR", path("config"))
            .env("HERDR_BIN_PATH", &herdr)
            .env("FAKE_HERDR_LOG", &log)
            .env("EDITOR", path("editor"))
            .env("TMPDIR", path("tmp"))
            .env("DIR", root.path())
            .env_remove("VISUAL")
            .env_remove("HERDR_PANE_ID")
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON");

        let (user, terminal) = open_terminal();
        let mut command = if matches!(start, Start::Untold) {
            let end = || terminal.try_clone().expect("clone the terminal");
            command.stdin(end()).stdout(end()).stderr(end());
            // SAFETY: `setsid` may be called between fork and exec.
            unsafe { command.pre_exec(|| Ok(setsid().map(|_| ())?)) };
            command
        } else {
            in_terminal(command, &terminal)
        };
        let process = command.spawn().expect("open the board");
        // Both keep the terminal open.
        drop((command, terminal));
        let mut board = Self {
            root,
            process,
            user: Some(user),
            output: Vec::new(),
        };
        if matches!(start, Start::InShell) {
            board.press("sh -c 'echo $$ > \"$DIR/pid\"; exec \"$BOARD\" board'\n");
        }
        board.wait_to_see("▸ S-1");
        board
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn user(&mut self) -> &mut File {
        self.user.as_mut().expect("the terminal is still there")
    }

    fn press(&mut self, keys: &str) {
        self.user().write_all(keys.as_bytes()).expect("press keys");
    }

    /// Read what the board writes, or wait a moment if there is nothing. It cannot go on when
    /// nobody reads.
    fn read(&mut self) {
        let mut bytes = [0; 4096];
        let user = self.user.as_mut().expect("the terminal is still there");
        let mut fds = [PollFd::new(user, PollFlags::IN)];
        let moment = Timespec::try_from(Duration::from_millis(10)).expect("a moment");
        if poll(&mut fds, Some(&moment)).is_ok_and(|ready| ready > 0) {
            // On Linux it is an error when no program is left in the terminal.
            let count = user.read(&mut bytes).unwrap_or(0);
            self.output.extend_from_slice(&bytes[..count]);
            // Nothing is drawn after an editor without this answer.
            if bytes[..count].windows(4).any(|it| it == b"\x1b[6n") {
                self.press("\x1b[1;1R");
            }
        }
    }

    #[track_caller]
    fn read_until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let begun = Instant::now();
        while !done(self) {
            let output = String::from_utf8_lossy(&self.output);
            // PATIENCE only keeps a board that never shows this from hanging the test.
            assert!(begun.elapsed() < PATIENCE, "not {what}: {output:?}");
            self.read();
        }
    }

    #[track_caller]
    fn wait_to_see(&mut self, text: &str) {
        self.read_until(text, |board| {
            shown(&String::from_utf8_lossy(&board.output)).contains(text)
        });
    }

    /// Wait until the editor or the planner has written its id to the file `pid`.
    #[track_caller]
    fn wait_for_pid(&mut self) -> PathBuf {
        let pid = self.path("pid");
        self.read_until("started", |_| {
            fs::read_to_string(&pid).is_ok_and(|pid| pid.ends_with('\n'))
        });
        pid
    }

    fn signal(&self, signal: Signal) {
        kill_process(Pid::from_child(&self.process), signal).expect("send the signal");
    }

    /// Type a line that has the shell of the board write `answer`.
    #[track_caller]
    fn type_in_shell(&mut self, line: &str, answer: &str) {
        self.output.clear();
        self.press(line);
        self.read_until(answer, |board| {
            String::from_utf8_lossy(&board.output).contains(answer)
        });
    }

    /// Have the board give its terminal back.
    #[track_caller]
    fn suspend(&mut self) {
        self.output.clear();
        self.signal(Signal::TSTP);
        self.read_until("back on the first screen", |board| {
            String::from_utf8_lossy(&board.output).contains("\x1b[?1049l")
        });
    }

    /// Wait until the help is on the screen. Only a complete frame counts: the text may be
    /// written at the start of a frame, before the rest has arrived.
    #[track_caller]
    fn wait_for_help(&mut self) {
        self.read_until("in the help", |board| {
            shown(&String::from_utf8_lossy(&board.output)).contains("Navigate")
        });
    }

    /// Wait until the help is gone again, and the board is back on a complete frame.
    #[track_caller]
    fn wait_out_of_help(&mut self) {
        self.read_until("out of the help", |board| {
            let frame = shown(&String::from_utf8_lossy(&board.output));
            frame.contains("▸ S-1") && !frame.contains("Navigate")
        });
    }

    /// It is on its screen and does what a key asks for.
    #[track_caller]
    fn assert_in_use(&mut self) {
        self.output.clear();
        self.press("?");
        self.wait_for_help();
        self.press("q");
        self.wait_out_of_help();
    }

    /// Wait for the end of the board while its terminal is there.
    #[track_caller]
    fn read_to_the_end(&mut self) -> ExitStatus {
        let begun = Instant::now();
        let status = loop {
            if let Some(status) = self.process.try_wait().expect("ask") {
                break status;
            }
            // PATIENCE only keeps a board that never ends from hanging the test.
            assert!(
                begun.elapsed() < PATIENCE,
                "the board did not end within {PATIENCE:?}"
            );
            self.read();
        };
        // What it wrote before it ended may still be on its way to the reader.
        loop {
            let before = self.output.len();
            self.read();
            if self.output.len() == before {
                return status;
            }
        }
    }

    /// Close the terminal, and wait for the end of the board.
    #[track_caller]
    fn lose_terminal(&mut self) -> ExitStatus {
        self.user = None;
        let mut status = None;
        wait_until("the board ends without a terminal", || {
            status = self.process.try_wait().expect("ask");
            status.is_some()
        });
        status.expect("it has ended")
    }

    /// The title of S-1 in the database.
    fn title(&self) -> String {
        self.item()["title"].as_str().expect("a title").to_string()
    }

    /// The status of S-1 in the database.
    fn status(&self) -> String {
        self.item()["status"]
            .as_str()
            .expect("a status")
            .to_string()
    }

    fn item(&self) -> serde_json::Value {
        let [state, config, project] = ["state", "config", "project"].map(|name| self.path(name));
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "show", "S-1", "--json"],
        )["item"]
            .clone()
    }

    /// Leave no room in the terminal, so that the board cannot write before somebody reads.
    fn fill_terminal(&mut self) {
        let name = ptsname(self.user(), Vec::new()).expect("its name");
        let flags = OFlags::NOCTTY | OFlags::NONBLOCK;
        let mut terminal = File::options()
            .write(true)
            .custom_flags(flags.bits().cast_signed())
            .open(name.to_str().expect("utf-8"))
            .expect("open the terminal");
        // Linux makes some room again a moment later.
        let mut is_full = false;
        while !is_full {
            is_full = true;
            while terminal.write(&[b'\r'; 64]).is_ok() {
                is_full = false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The size of the terminal, which changes what the board draws.
    fn resize(&mut self, rows: u16, cols: u16) {
        let size = Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        tcsetwinsize(self.user(), size).expect("change the size");
    }

    /// The modes that the terminal has while the board does not hold it in raw mode.
    fn modes(&mut self) -> LocalModes {
        tcgetattr(self.user()).expect("its modes").local_modes
    }
}

impl Drop for Board {
    /// A test that failed leaves it open. On macOS, a killed process waits until somebody has read
    /// what it wrote to its terminal, or until that is gone.
    fn drop(&mut self) {
        self.user = None;
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
fn the_board_ends_when_its_terminal_is_gone() {
    for start in [Start::Untold, Start::First] {
        let mut board = Board::open(start, "", "");
        let status = board.lose_terminal();
        assert!(status.success(), "{start:?}: {status}");
        assert_eq!(board.title(), "first");
    }
}

/// crossterm waits for the rest of it, and used to go on with that forever.
#[test]
fn the_board_ends_in_the_middle_of_a_paste() {
    let mut board = Board::open(Start::Untold, "", "");
    board.press("\x1b[200~half of the te");
    // It has to be on its way before the terminal goes.
    std::thread::sleep(Duration::from_millis(300));
    let status = board.lose_terminal();
    assert!(status.success(), "{status}");
}

#[test]
fn a_hangup_ends_the_board_and_leaves_the_terminal_in_order() {
    let mut board = Board::open(Start::First, "", "");
    board.signal(Signal::HUP);
    let status = board.read_to_the_end();
    assert!(status.success(), "{status}");
    board.read_until("back on the first screen", |board| {
        String::from_utf8_lossy(&board.output).contains("\x1b[?1049l")
    });
    if cfg!(target_os = "macos") {
        // There, the terminal has no modes any more without a program in it.
        return;
    }
    let modes = tcgetattr(board.user()).expect("its modes").local_modes;
    assert!(modes.contains(LocalModes::ICANON | LocalModes::ECHO));
}

#[test]
fn a_termination_signal_ends_the_board_and_leaves_the_terminal_in_order() {
    for start in [Start::First, Start::Untold] {
        let mut board = Board::open(start, "", "");
        board.signal(Signal::TERM);
        let status = board.read_to_the_end();
        assert!(status.success(), "{start:?}: {status}");
        assert_eq!(board.title(), "first", "{start:?}");
        board.read_until("back on the first screen", |board| {
            String::from_utf8_lossy(&board.output).contains("\x1b[?1049l")
        });
        if cfg!(target_os = "macos") {
            // There, the terminal has no modes any more without a program in it.
            continue;
        }
        let modes = board.modes();
        assert!(
            modes.contains(LocalModes::ICANON | LocalModes::ECHO),
            "{start:?}"
        );
    }
}

#[test]
fn the_planner_ends_with_the_board() {
    // Its own child has to end as well.
    let tests = std::process::id();
    let planner = format!(
        "while [ -d \"$DIR\" ] && kill -0 {tests} 2>/dev/null; do sleep 0.05; done & \
         echo $! > \"$DIR/pid\"; wait"
    );
    for way in [
        "a hangup",
        "a lost terminal",
        "Ctrl-C",
        "a termination signal",
    ] {
        let mut board = Board::open(Start::Untold, "", &planner);
        board.press("G");
        board.wait_to_see("describe requirements");
        board.press("a walrus\r");
        let pid = board.wait_for_pid();
        assert!(is_running(&pid), "{way}");

        let status = match way {
            "a lost terminal" => board.lose_terminal(),
            "a hangup" => {
                board.signal(Signal::HUP);
                board.read_to_the_end()
            }
            "a termination signal" => {
                board.signal(Signal::TERM);
                board.read_to_the_end()
            }
            _ => {
                board.press("\x03");
                board.read_to_the_end()
            }
        };
        assert!(status.success(), "{way}: {status}");
        wait_until("the planner ends", || !is_running(&pid));
    }
}

#[test]
fn an_editor_ends_with_the_terminal_and_nothing_that_it_wrote_is_lost() {
    let editor = |begin: &str| {
        format!(
            r#"file=$1
            write() {{
                sed 's/^title: .*/title: second/' "$file" > "$DIR/new"
                cat "$DIR/new" > "$file"
            }}
            {begin}
            echo $$ > "$DIR/pid"
            while [ -d "$DIR" ] && kill -0 {tests} 2>/dev/null; do sleep 0.1; done"#,
            tests = std::process::id(),
        )
    };
    for (begin, saved, ends) in [
        ("trap 'write; exit 0' HUP", true, true),
        ("write", false, true),
        // As one that has a window of its own.
        ("trap '' HUP; write", false, false),
    ] {
        // The two starts do not wait for one another: each board is its own.
        std::thread::scope(|scope| {
            let runs: Vec<_> = [Start::Untold, Start::First]
                .into_iter()
                .map(|start| {
                    let editor = editor(begin);
                    scope.spawn(move || {
                        let mut board = Board::open(start, &editor, "");
                        board.press("e");
                        let pid = board.wait_for_pid();

                        let status = board.lose_terminal();
                        assert!(status.success(), "{start:?}, {begin}: {status}");
                        assert_eq!(is_running(&pid), !ends, "{start:?}, {begin}");
                        let title = if saved { "second" } else { "first" };
                        assert_eq!(board.title(), title, "{start:?}, {begin}");
                        let kept = files_in(&board.path("state/unsaved")).into_iter();
                        let mut kept = kept.filter_map(|file| fs::read_to_string(file).ok());
                        let is_kept = kept.any(|text| text.contains("title: second"));
                        assert_eq!(is_kept, !saved, "{start:?}, {begin}");
                    })
                })
                .collect();
            for run in runs {
                run.join().expect("a board");
            }
        });
    }
}

fn files_in(dir: &std::path::Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let files = entries.map(|entry| entry.path());
    let files = files.map(|path| {
        if path.is_dir() {
            files_in(&path)
        } else {
            vec![path]
        }
    });
    files.flatten().collect()
}

/// What the editor writes when the board has to end while it is open.
fn editor_writing_the_title() -> String {
    format!(
        r#"file=$1
    write() {{
        sed 's/^title: .*/title: second/' "$file" > "$DIR/new"
        cat "$DIR/new" > "$file"
    }}
    trap 'write; exit 0' HUP
    echo $$ > "$DIR/pid"
    while [ -d "$DIR" ] && kill -0 {tests} 2>/dev/null; do sleep 0.1; done"#,
        tests = std::process::id(),
    )
}

#[test]
fn a_termination_signal_lets_the_editor_save_what_it_wrote() {
    for start in [Start::Untold, Start::First] {
        let mut board = Board::open(start, &editor_writing_the_title(), "");
        board.press("e");
        let pid = board.wait_for_pid();
        board.signal(Signal::TERM);
        let status = board.read_to_the_end();
        assert!(status.success(), "{start:?}: {status}");
        assert_eq!(board.title(), "second", "{start:?}");
        wait_until("the editor ends", || !is_running(&pid));
    }
}

#[test]
fn a_board_that_is_still_in_use_goes_on() {
    let mut board = Board::open(Start::First, "echo $$ > \"$DIR/pid\"", "");
    let size = |ws_row, ws_col| Winsize {
        ws_row,
        ws_col,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    for size in [size(10, 40), size(1, 1), size(40, 120)] {
        board.output.clear();
        tcsetwinsize(board.user(), size).expect("change the size");
        board.read_until("drawn again", |board| !board.output.is_empty());
    }
    board.wait_to_see("▸ S-1");

    board.press("e");
    board.wait_for_pid();
    board.output.clear();
    board.wait_to_see("▸ S-1");

    board.press("q");
    let status = board.read_to_the_end();
    assert!(status.success(), "{status}");
}

#[test]
fn ctrl_z_undoes_the_move_and_does_not_stop_the_board() {
    let mut board = Board::open(Start::First, "", "");
    board.press("m");
    board.wait_to_see("Move S-1");
    board.press("\r");
    board.wait_to_see("S-1 -> Ready");
    assert_eq!(board.status(), "ready");

    board.output.clear();
    board.press("\x1a");
    board.read_until("the move undone", |board| board.status() == "backlog");
    board.wait_to_see("undid S-1 -> Backlog");
    assert!(
        board.process.try_wait().expect("ask").is_none(),
        "the board did not stop"
    );
    assert!(
        !String::from_utf8_lossy(&board.output).contains("\x1b[?1049l"),
        "the board kept its screen"
    );
    board.output.clear();
    board.press("?");
    board.wait_for_help();
    board.press("q");
    board.wait_out_of_help();
    board.press("q");
    let status = board.read_to_the_end();
    assert!(status.success(), "{status}");
}

/// Whether a signal has stopped the process, and no SIGCONT has come since.
fn is_stopped(id: Pid) -> bool {
    let mut ps = with_git("ps");
    ps.args(["-o", "stat=", "-p", &id.to_string()]);
    let state = ps.output().expect("run ps").stdout;
    state.trim_ascii_start().starts_with(b"T")
}

#[test]
fn a_board_comes_back_from_the_background_and_ends_with_its_shell() {
    let mut board = Board::open(Start::InShell, "", "");
    let pid = board.wait_for_pid();
    let number = fs::read_to_string(&pid).expect("its id");
    let id = Pid::from_raw(number.trim().parse().expect("a number")).expect("an id");
    // A move that undo would take back, so that suspending must not undo it.
    board.press("m");
    board.wait_to_see("Move S-1");
    board.press("\r");
    board.wait_to_see("S-1 -> Ready");
    assert_eq!(board.status(), "ready");

    // Ctrl-Z is a key of the board, so a test sends SIGTSTP like kill -TSTP.
    board.output.clear();
    kill_process(id, Signal::TSTP).expect("stop it");
    board.read_until("back on the first screen", |board| {
        String::from_utf8_lossy(&board.output).contains("\x1b[?1049l")
    });

    // The shell only answers once it has the terminal. It changes the size itself: at each prompt
    // it reads the size and sets the same again, which would undo a change that comes in between.
    board.type_in_shell(
        "stty rows 24 columns 70; echo in program $((1 + 1))\n",
        "in program 2",
    );
    // There, the board stops again as soon as it wants the terminal.
    board.type_in_shell("bg; echo behind it $((2 + 2))\n", "behind it 4");
    // Before that, `fg` would not have it go on.
    board.read_until("stopped again", |_| is_stopped(id));
    board.type_in_shell("echo still in program $((3 + 2))\n", "still in program 5");
    // From then on, the shell reads nothing before the board ends.
    board.type_in_shell("echo on to $((2 + 1)); fg\n", "on to 3");
    board.wait_to_see("▸ S-1");
    assert_eq!(board.status(), "ready", "suspending did not undo the move");
    let frame = shown(&String::from_utf8_lossy(&board.output));
    for (row, line) in frame.lines().enumerate() {
        if row >= 24 {
            assert!(line.trim().is_empty(), "row {row}: {line:?}");
            continue;
        }
        assert!(
            line.chars().skip(70).all(|it| it == ' '),
            "row {row}: {line:?}"
        );
    }
    board.output.clear();
    // The board has the terminal again in raw mode, so a key needs no Enter.
    board.press("?");
    board.wait_for_help();
    assert!(is_running(&pid));

    board.lose_terminal();
    wait_until("the board ends with its shell", || !is_running(&pid));
}

#[test]
fn a_suspended_board_gives_the_terminal_back_and_draws_again() {
    for start in [Start::First, Start::Untold] {
        let mut board = Board::open(start, "", "");
        board.suspend();
        let modes = board.modes();
        assert!(
            modes.contains(LocalModes::ICANON | LocalModes::ECHO),
            "{start:?}: {modes:?}"
        );

        board.output.clear();
        board.resize(24, 70);
        // For longer than a board in use would need to draw again.
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_millis(600) {
            board.read();
        }
        let output = String::from_utf8_lossy(&board.output);
        assert_eq!(output, "", "{start:?}: it waits for the SIGCONT");

        board.signal(Signal::CONT);
        board.wait_to_see("▸ S-1");
        let modes = board.modes();
        assert!(!modes.contains(LocalModes::ICANON), "{start:?}: {modes:?}");

        let frame = shown(&String::from_utf8_lossy(&board.output));
        let rows: Vec<&str> = frame.lines().collect();
        for (row, line) in rows.iter().enumerate() {
            if row >= 24 {
                assert!(line.trim().is_empty(), "{start:?}, row {row}: {line:?}");
                continue;
            }
            assert!(
                line.chars().skip(70).all(|it| it == ' '),
                "{start:?}, row {row}: {line:?}"
            );
        }

        board.assert_in_use();
        board.press("q");
        let status = board.read_to_the_end();
        assert!(status.success(), "{start:?}: {status}");
    }
}

/// SIGSTOP cannot be caught, so the board cannot give the terminal back before it stops. Its
/// shell may take the terminal meanwhile. On SIGCONT the board takes it back in raw mode and
/// draws again.
#[test]
fn a_board_that_was_stopped_with_sigstop_takes_its_terminal_back() {
    for start in [Start::First, Start::Untold] {
        let mut board = Board::open(start, "", "");
        let pid = Pid::from_child(&board.process);
        kill_process(pid, Signal::STOP).expect("stop it");
        waitid(
            WaitId::Pid(pid),
            WaitIdOptions::STOPPED | WaitIdOptions::NOWAIT,
        )
        .expect("wait until it has stopped");

        // The shell has the terminal meanwhile, in its own modes.
        let mut modes = tcgetattr(board.user()).expect("its modes");
        modes
            .local_modes
            .insert(LocalModes::ICANON | LocalModes::ECHO);
        let name = ptsname(board.user(), Vec::new()).expect("its name");
        let terminal = File::options()
            .read(true)
            .write(true)
            .custom_flags(OFlags::NOCTTY.bits().cast_signed())
            .open(name.to_str().expect("utf-8"))
            .expect("open the terminal");
        tcsetattr(&terminal, OptionalActions::Now, &modes).expect("take it back");
        assert!(board.modes().contains(LocalModes::ICANON), "{start:?}");

        board.output.clear();
        board.signal(Signal::CONT);
        board.wait_to_see("▸ S-1");
        let modes = board.modes();
        assert!(!modes.contains(LocalModes::ICANON), "{start:?}: {modes:?}");
        board.press("q");
        let status = board.read_to_the_end();
        assert!(status.success(), "{start:?}: {status}");
        let output = String::from_utf8_lossy(&board.output);
        assert!(
            output.contains("\x1b[?1049l"),
            "{start:?}: it left the screen"
        );
    }
}

/// A script does not wait for anything between the two signals. In some rounds the second one
/// comes later, so that it finds the board at any point on its way.
#[test]
fn a_board_goes_on_after_both_signals_from_a_script() {
    // The two starts do not wait for one another: each board is its own.
    std::thread::scope(|scope| {
        let runs: Vec<_> = [Start::First, Start::Untold]
            .into_iter()
            .map(|start| {
                scope.spawn(move || {
                    let mut board = Board::open(start, "", "");
                    let pid = board.process.id().to_string();
                    for round in 0..60 {
                        if round % 2 == 0 {
                            let mut script = with_git("sh");
                            script.args(["-c", "kill -TSTP \"$1\"; kill -CONT \"$1\"", "sh", &pid]);
                            assert!(script.status().expect("run it").success());
                        } else {
                            board.signal(Signal::TSTP);
                            std::thread::sleep(Duration::from_millis(round * 5));
                            board.signal(Signal::CONT);
                        }
                        board.assert_in_use();
                        let modes = board.modes();
                        assert!(!modes.contains(LocalModes::ICANON), "{start:?}, {round}");
                    }
                })
            })
            .collect();
        for run in runs {
            run.join().expect("a board");
        }
    });
}

/// It takes as long to give the terminal back as nobody reads what the board writes.
#[test]
fn a_board_goes_on_after_a_sigcont_that_comes_before_it_has_stopped() {
    for start in [Start::First, Start::Untold] {
        let mut board = Board::open(start, "", "");
        // In the middle of drawing it would wait for room, and not look for any signal. On a busy
        // machine, S-1 is often there long before the rest. Each frame ends with hiding the cursor.
        board.read_until("through with drawing", |board| {
            let output = String::from_utf8_lossy(&board.output);
            output.rfind("\x1b[?25l") > output.rfind("S-1")
        });
        board.fill_terminal();
        board.output.clear();
        board.signal(Signal::TSTP);
        // It writes after that, for which there is no room. If it has just begun to draw once more,
        // it only gets there when somebody reads that.
        let begun = Instant::now();
        wait_until("the modes from before", || {
            let has_them = board.modes().contains(LocalModes::ICANON);
            if !has_them && begun.elapsed() > Duration::from_secs(2) {
                board.read();
            }
            has_them
        });
        board.signal(Signal::CONT);

        board.read_until("back on the first screen", |board| {
            String::from_utf8_lossy(&board.output).contains("\x1b[?1049l")
        });
        board.wait_to_see("▸ S-1");
        assert!(!board.modes().contains(LocalModes::ICANON), "{start:?}");
        board.press("q");
        let status = board.read_to_the_end();
        assert!(status.success(), "{start:?}: {status}");
    }
}

#[test]
fn a_suspended_board_without_a_shell_ends_with_its_terminal() {
    for start in [Start::First, Start::Untold] {
        let mut board = Board::open(start, "", "");
        board.suspend();
        let status = board.lose_terminal();
        assert!(status.success(), "{start:?}: {status}");

        let mut board = board.reopen(start);
        board.suspend();
        board.signal(Signal::TERM);
        let status = board.read_to_the_end();
        assert!(status.success(), "{start:?}: {status}");
    }
}

/// Many editors send SIGTSTP to all that runs in their terminal, for the shell from which the
/// board was started. In a pane of its own there is none, and nothing stops.
#[test]
fn an_editor_that_wants_to_stop_does_not_leave_a_stopped_board_behind() {
    for start in [Start::First, Start::Untold] {
        let editor = "kill -TSTP 0; echo $$ > \"$DIR/pid\"";
        let mut board = Board::open(start, editor, "");
        board.press("e");
        board.wait_for_pid();
        board.output.clear();
        board.wait_to_see("▸ S-1");
        board.assert_in_use();

        // From then on, it has the time to give the terminal back again.
        board.suspend();
        assert!(board.modes().contains(LocalModes::ICANON), "{start:?}");
        board.signal(Signal::CONT);
        board.wait_to_see("▸ S-1");
        board.assert_in_use();
    }
}

/// With a shell, both stop and leave the terminal to it, until it has them go on.
#[test]
fn an_editor_stops_together_with_a_board_from_a_shell() {
    let editor = "echo $$ > \"$DIR/editing\"; kill -TSTP 0; echo $$ > \"$DIR/edited\"";
    let mut board = Board::open(Start::InShell, editor, "");
    let [editing, edited] = ["editing", "edited"].map(|name| board.path(name));
    board.press("e");
    board.read_until("in the editor", |_| editing.exists());
    board.type_in_shell("echo in program $((1 + 1))\n", "in program 2");
    assert!(!edited.exists(), "the editor has stopped");
    board.type_in_shell("echo on to $((2 + 1)); fg\n", "on to 3");
    board.wait_to_see("▸ S-1");
    assert!(edited.exists());
    board.assert_in_use();
}

#[test]
fn a_termination_signal_keeps_what_was_written_in_a_form() {
    for start in [Start::First, Start::Untold] {
        let mut board = Board::open(start, "", "");
        board.press("n");
        board.press("half written");
        board.wait_to_see("half written");
        board.signal(Signal::TERM);
        let status = board.read_to_the_end();
        assert!(status.success(), "{start:?}: {status}");
        board.read_until("back on the first screen", |board| {
            String::from_utf8_lossy(&board.output).contains("\x1b[?1049l")
        });
        let drafts = |board: &Board| -> Vec<String> {
            files_in(&board.path("state/unsaved"))
                .into_iter()
                .filter_map(|path| fs::read_to_string(path).ok())
                .collect()
        };
        let kept = drafts(&board);
        assert!(
            kept.iter().any(|text| text.contains("half written")),
            "{start:?}: {kept:?}"
        );

        let mut again = board.reopen(start);
        again.press("n");
        again.wait_to_see("half written");
        again.press("\x1b");
        again.wait_to_see("Press again to discard what you entered");
        again.press("\x1b");
        again.read_until("closed", |board| {
            !shown(&String::from_utf8_lossy(&board.output)).contains("half written")
        });
        let kept = drafts(&again);
        assert!(
            !kept.iter().any(|text| text.contains("half written")),
            "{start:?}: {kept:?}"
        );

        again.press("n");
        again.press("kept on quit");
        again.wait_to_see("kept on quit");
        again.press("\x03");
        let status = again.read_to_the_end();
        assert!(status.success(), "{start:?}: {status}");
        let mut third = again.reopen(start);
        third.press("n");
        third.wait_to_see("kept on quit");
        third.press("\x03");
        let status = third.read_to_the_end();
        assert!(status.success(), "{start:?}: {status}");
    }
}
