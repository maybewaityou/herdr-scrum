//! The board in a terminal, with a user who presses keys and reads the screen.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use rustix::process::setsid;
use rustix::termios::{OptionalActions, tcgetattr, tcsetattr};
use serde_json::Value;

use crate::common::*;

const LEFT: &str = "\x1b[?1049l";

/// A board with one item, open in a terminal.
pub struct Screen {
    root: tempfile::TempDir,
    /// Exists once the board has opened the editor, and names the directory it ran in.
    pub edited: PathBuf,
    user: File,
    terminal: File,
    board: Child,
    output: Arc<Mutex<Vec<u8>>>,
}

impl Screen {
    pub fn open(config: &str) -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let path = |name: &str| root.path().join(name);
        let (herdr, log) = fake_herdr(root.path());
        fs::create_dir_all(path("project")).expect("project dir");
        fs::create_dir_all(path("config")).expect("config dir");
        fs::write(path("config").join("config.toml"), config).expect("config");
        let edited = path("edited");
        write_script(
            path("editor"),
            format!("#!/bin/sh\npwd -P > '{}'\n", edited.display()),
        );
        scrum_json_with_fake(
            &path("state"),
            &path("config"),
            &path("project"),
            &herdr,
            &log,
            None,
            &["item", "new", "first", "--json"],
        );

        let (user, terminal) = open_terminal();
        let end = || terminal.try_clone().expect("clone the terminal");
        let mut board = Command::new(env!("CARGO_BIN_EXE_herdr-scrum"));
        board
            .arg("board")
            .current_dir(path("project"))
            .env("HERDR_PLUGIN_STATE_DIR", path("state"))
            .env("HERDR_PLUGIN_CONFIG_DIR", path("config"))
            .env("HERDR_BIN_PATH", &herdr)
            .env("FAKE_HERDR_LOG", &log)
            .env("EDITOR", path("editor"))
            .env_remove("VISUAL")
            .env_remove("NO_COLOR")
            .env_remove("HERDR_PANE_ID")
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
            .stdin(end())
            .stdout(end())
            .stderr(end());
        // The board takes its size from the terminal of its session, and from stdout only
        // if there is none. In the session of the tests, that would be the terminal they
        // run in. This one cannot take its place: it would end together with the board,
        // and tests look at what is left in it.
        // SAFETY: `setsid` may be called between fork and exec.
        unsafe {
            board.pre_exec(|| Ok(setsid().map(|_| ())?));
        }
        let board = board.spawn().expect("open the board");

        let output = Arc::new(Mutex::new(Vec::new()));
        let (mut screen, written) = (user.try_clone().expect("clone"), output.clone());
        // Ends with the test: `terminal` stays open until then.
        thread::spawn(move || {
            let mut bytes = [0; 4096];
            while let Ok(count @ 1..) = screen.read(&mut bytes) {
                let mut written = written.lock().expect("output");
                written.extend_from_slice(&bytes[..count]);
            }
        });
        Self {
            root,
            edited,
            user,
            terminal,
            board,
            output,
        }
    }

    /// Run the CLI on the same board, as an agent would.
    pub fn scrum(&self, args: &[&str]) -> Value {
        self.scrum_in("project", args)
    }

    /// Run the CLI in another directory. It has a board of its own.
    pub fn scrum_in(&self, project: &str, args: &[&str]) -> Value {
        let path = |name: &str| self.root.path().join(name);
        fs::create_dir_all(path(project)).expect("project dir");
        scrum_json_with_fake(
            &path("state"),
            &path("config"),
            &path(project),
            &path("herdr"),
            &self.herdr_log(),
            None,
            args,
        )
    }

    /// Change the database behind the back of the board.
    pub fn sql(&self, statement: &str) {
        let path = self.root.path().join("state/scrum.db");
        let changed = rusqlite::Connection::open(path).and_then(|db| db.execute(statement, []));
        assert!(changed.expect("change the database") > 0, "{statement}");
    }

    pub fn herdr_log(&self) -> PathBuf {
        self.root.path().join("herdr.log")
    }

    /// All that the board wrote so far, with the control sequences.
    pub fn output(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().expect("output")).into_owned()
    }

    /// What the user sees now, line by line.
    pub fn shown(&self) -> String {
        shown(&self.output())
    }

    /// Wait until the user sees something that `is_shown` accepts.
    #[track_caller]
    pub fn wait_until(&self, what: &str, is_shown: impl Fn(&str) -> bool) {
        let start = Instant::now();
        while !is_shown(&self.shown()) {
            let shown = self.shown();
            assert!(start.elapsed() < PATIENCE, "not {what}:\n{shown}");
            sleep(Duration::from_millis(5));
        }
    }

    #[track_caller]
    pub fn wait_to_see(&self, text: &str) {
        self.wait_until(text, |shown| shown.contains(text));
    }

    #[track_caller]
    pub fn wait_for(&self, text: &str) {
        let start = Instant::now();
        while !self.output().contains(text) {
            let output = self.output();
            assert!(start.elapsed() < PATIENCE, "no {text:?}: {output:?}");
            sleep(Duration::from_millis(5));
        }
    }

    pub fn send(&mut self, text: &str) {
        self.user.write_all(text.as_bytes()).expect("send");
    }

    /// Returns all that the board wrote.
    pub fn wait_for_the_end(&mut self) -> String {
        let status = self.board.wait().expect("wait for the board");
        self.wait_for(LEFT);
        let output = self.output();
        assert!(status.success(), "{status}: {output:?}");
        output
    }

    /// What the next program in this terminal would read.
    pub fn left_to_read(&self) -> u64 {
        // Without raw mode only whole lines count.
        let mut mode = tcgetattr(&self.terminal).expect("mode");
        mode.make_raw();
        tcsetattr(&self.terminal, OptionalActions::Now, &mode).expect("raw mode");
        rustix::io::ioctl_fionread(&self.terminal).expect("count")
    }
}

/// Something that the fake herdr does for as long as its file exists.
pub struct Switch(PathBuf);

impl Switch {
    pub fn on(board: &Screen, name: &str) -> Self {
        let state = PathBuf::from(format!("{}.state", board.herdr_log().display()));
        let file = state.join(name);
        fs::write(&file, "").expect("switch it on");
        Self(file)
    }

    pub fn off(self) {
        fs::remove_file(self.0).expect("switch it off");
    }
}

impl Drop for Screen {
    /// A test that failed leaves the board open.
    fn drop(&mut self) {
        let _ = self.board.kill();
        let _ = self.board.wait();
    }
}

/// What a terminal shows after `output`. It knows the sequences that place text and
/// clear the screen, and skips the others, such as colours.
fn shown(output: &str) -> String {
    let mut rows = vec![vec![' '; 120]; 40];
    let (mut row, mut column) = (0, 0);
    let mut output = output.chars();
    while let Some(character) = output.next() {
        if character != '\x1b' {
            if let Some(cell) = rows.get_mut(row).and_then(|row| row.get_mut(column)) {
                *cell = character;
            }
            column += 1;
            continue;
        }
        match output.next() {
            Some('[') => {
                let mut numbers = String::new();
                let end = loop {
                    match output.next() {
                        Some(end @ '\x40'..='\x7e') => break end,
                        Some(character) => numbers.push(character),
                        None => break ' ',
                    }
                };
                if end == 'H' {
                    let mut numbers = numbers.split(';').map(|it| it.parse().unwrap_or(1));
                    let mut next = || numbers.next().unwrap_or(1_usize).saturating_sub(1);
                    (row, column) = (next(), next());
                } else if end == 'J' {
                    rows.iter_mut().for_each(|row| row.fill(' '));
                }
            }
            // The question for the background.
            Some(']') => while !matches!(output.next(), Some('\\' | '\x07') | None) {},
            _ => {}
        }
    }
    let rows: Vec<String> = rows.into_iter().map(String::from_iter).collect();
    rows.join("\n")
}
