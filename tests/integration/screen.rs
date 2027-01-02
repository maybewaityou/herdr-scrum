//! The board in a terminal, with a user who presses keys and reads the screen.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use rustix::process::setsid;
use rustix::termios::{OptionalActions, tcgetattr, tcsetattr};
use serde_json::Value;

use crate::common::*;

const LEFT: &str = "\x1b[?1049l";

/// ratatui writes this once for each frame, at its end.
pub const FRAME: &str = "\x1b[?25l";
/// The same for a frame with a visible cursor. The place of the cursor comes after it.
const FRAME_WITH_CURSOR: &str = "\x1b[?25h";

/// A board with one item, open in a terminal.
pub struct Screen {
    root: PathBuf,
    /// Unless `root` belongs to somebody else.
    _temp: Option<tempfile::TempDir>,
    /// Exists once the board has opened the editor, and names the directory it ran in.
    pub edited: PathBuf,
    user: File,
    terminal: File,
    board: Child,
    output: Arc<Mutex<Vec<u8>>>,
}

impl Screen {
    pub fn open(config: &str) -> Self {
        Self::open_in(None, config)
    }

    /// Open it in this pane of the fake herdr, or outside of Herdr.
    pub fn open_in(pane: Option<&str>, config: &str) -> Self {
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

        let mut board = board_in(root.path());
        if let Some(pane) = pane {
            board.env("HERDR_PANE_ID", pane);
        }
        let mut screen = Self::show(board, root.path());
        screen._temp = Some(root);
        screen
    }

    /// End the board without a word, as a crash does, and open it again in another terminal.
    pub fn crash_and_open_again(mut self) -> Self {
        self.board.kill().expect("kill the board");
        self.board.wait().expect("the end of the board");
        let mut screen = Self::show(board_in(&self.root), &self.root);
        screen._temp = self._temp.take();
        screen
    }

    /// Run `board`, a command that opens one, in a terminal. What belongs to it is in `root`.
    pub fn show(mut board: Command, root: &Path) -> Self {
        let (user, terminal) = open_terminal();
        let end = || terminal.try_clone().expect("clone the terminal");
        board.stdin(end()).stdout(end()).stderr(end());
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
            root: root.to_path_buf(),
            _temp: None,
            edited: root.join("edited"),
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
        let path = |name: &str| self.root.join(name);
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
        let path = self.root.join("state/scrum.db");
        let changed = rusqlite::Connection::open(path).and_then(|db| db.execute(statement, []));
        assert!(changed.expect("change the database") > 0, "{statement}");
    }

    /// The directory with the projects, the database and the fake herdr.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn herdr_log(&self) -> PathBuf {
        self.root.join("herdr.log")
    }

    /// All that the board wrote so far, with the control sequences.
    pub fn output(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().expect("output")).into_owned()
    }

    /// The last complete frame, line by line.
    pub fn shown(&self) -> String {
        shown(&self.output())
    }

    /// Wait until the user sees something that `is_shown` accepts.
    #[track_caller]
    pub fn wait_until(&self, what: &str, is_shown: impl Fn(&str) -> bool) {
        let start = Instant::now();
        let (mut drawn, mut shown) = (None, String::new());
        loop {
            // It is drawn from the very beginning, which takes far too long to do it again
            // for nothing.
            let written = Some(self.output.lock().expect("output").len());
            if drawn != written {
                (drawn, shown) = (written, self.shown());
            }
            if is_shown(&shown) {
                break;
            }
            // PATIENCE only keeps a board that never shows this from hanging the test.
            assert!(start.elapsed() < PATIENCE, "not {what}:\n{shown}");
            sleep(Duration::from_millis(5));
        }
    }

    /// A card has the kind before the title, so only a short title is on one line as a whole.
    #[track_caller]
    pub fn wait_to_see(&self, text: &str) {
        self.wait_until(text, |shown| shown.contains(text));
    }

    #[track_caller]
    pub fn wait_for(&self, text: &str) {
        let start = Instant::now();
        while !self.output().contains(text) {
            let output = self.output();
            // PATIENCE only keeps a board that never writes this from hanging the test.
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

/// The command that opens the board of the project in `root`, outside of Herdr.
fn board_in(root: &Path) -> Command {
    let path = |name: &str| root.join(name);
    let mut board = herdr_scrum();
    board
        .arg("board")
        .current_dir(path("project"))
        .env("HERDR_PLUGIN_STATE_DIR", path("state"))
        .env("HERDR_PLUGIN_CONFIG_DIR", path("config"))
        .env("HERDR_BIN_PATH", path("herdr"))
        .env("FAKE_HERDR_LOG", path("herdr.log"))
        .env("EDITOR", path("editor"))
        .env_remove("VISUAL")
        .env_remove("NO_COLOR")
        .env_remove("HERDR_PANE_ID")
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON");
    board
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

/// `output` up to the end of its last frame. What follows is the beginning of a frame that
/// is still on its way: on the screen, its upper rows would be new and the others old.
pub fn complete_frames(output: &str) -> &str {
    let hidden = output.rfind(FRAME).map(|start| start + FRAME.len());
    let mut visible = output.rmatch_indices(FRAME_WITH_CURSOR);
    let visible = visible.find_map(|(start, shown)| {
        let start = start + shown.len();
        let place = output[start..].strip_prefix("\x1b[")?;
        let numbers = place.find(|it: char| !it.is_ascii_digit() && it != ';')?;
        let is_place = place[numbers..].starts_with('H');
        is_place.then_some(start + "\x1b[".len() + numbers + "H".len())
    });
    &output[..hidden.max(visible).unwrap_or(0)]
}

/// What a terminal shows after the last complete frame in `output`. It knows the sequences
/// that place text and clear the screen, and skips the others, such as colours.
pub fn shown(output: &str) -> String {
    let mut rows = vec![vec![' '; 120]; 40];
    let (mut row, mut column) = (0, 0);
    let mut output = complete_frames(output).chars();
    while let Some(character) = output.next() {
        if character != '\x1b' {
            if let Some(cell) = rows.get_mut(row).and_then(|row| row.get_mut(column)) {
                *cell = character;
            }
            column += 1;
            // The board moves on by itself, but a terminal clears what was in the second cell.
            if is_wide(character)
                && let Some(cell) = rows.get_mut(row).and_then(|row| row.get_mut(column))
            {
                *cell = ' ';
            }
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

/// Whether it takes up two cells: Chinese characters and the punctuation that goes with them.
fn is_wide(character: char) -> bool {
    matches!(character, '\u{2e80}'..='\u{9fff}' | '\u{ff00}'..='\u{ff60}')
}

/// The next frame may have arrived up to any point, also in the middle of its end.
#[test]
fn only_complete_frames_are_shown() {
    let ends = [FRAME, "\x1b[?25h\x1b[2;4H"];
    let frame = |text: &str, end: &str| format!("\x1b[1;1H{text}\x1b[2;1H{text}{end}");
    let rows = |output: &str| {
        let shown = shown(output);
        let mut rows = shown.lines().map(|row| row.trim_end().to_string());
        [rows.next().expect("a row"), rows.next().expect("a row")]
    };
    for (end, next_end) in ends.iter().flat_map(|end| ends.map(|next| (end, next))) {
        let (old, new) = (frame("old", end), frame("new", next_end));
        for arrived in 0..new.len() {
            let output = format!("{old}{}", &new[..arrived]);
            assert_eq!(rows(&output), ["old", "old"], "{output:?}");
        }
        assert_eq!(rows(&format!("{old}{new}")), ["new", "new"]);
        assert_eq!(rows(&new[..new.len() - 1]), ["", ""], "no frame yet");
    }
}

#[test]
fn a_wide_character_covers_what_was_in_both_of_its_cells() {
    let shown = shown(&format!("\x1b[1;1Hboard\x1b[1;1H看\x1b[1;3H板{FRAME}"));
    assert!(shown.starts_with("看 板 d "), "{shown}");
}

/// The sprint planner has a cursor.
#[test]
fn a_board_with_a_cursor_is_shown_as_well() {
    let mut board = Screen::open("");
    board.wait_to_see("▸ S-1");
    assert!(!board.output().contains(FRAME_WITH_CURSOR));
    board.send("G");
    board.wait_to_see("describe requirements");
    board.send("\x1b[200~Walrus\x1b[201~");
    board.wait_to_see("> Walrus_");
    assert!(board.output().contains(FRAME_WITH_CURSOR));
}
