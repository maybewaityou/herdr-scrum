//! Which theme the board takes, in a terminal that says what its background is, that
//! says so late, or that never does.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use rustix::termios::{OptionalActions, tcgetattr, tcsetattr};

use crate::common::*;

const QUESTION: &str = "\x1b]11;?\x1b\\";
/// Taken for keys, it would open the editor with `e` and a form with `b`.
const DAY: &str = "\x1b]11;rgb:e1e1/e2e2/e7e7\x1b\\";
const NIGHT: &str = "\x1b]11;rgb:1a1a/1b1b/2626\x07";
/// Pasted, because the board draws what is typed one character at a time.
const WALRUS: &str = "\x1b[200~Walrus\x1b[201~";
const LEFT: &str = "\x1b[?1049l";

/// The accents of the themes, as the terminal gets them.
const LIGHT_ACCENT: &str = "38;2;29;74;158";
const DARK_ACCENT: &str = "38;2;122;162;247";

/// A board with one item, open in a terminal.
struct Screen {
    _root: tempfile::TempDir,
    edited: PathBuf,
    user: File,
    terminal: File,
    board: Child,
    output: Arc<Mutex<String>>,
}

impl Screen {
    fn open(config: &str) -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let path = |name: &str| root.path().join(name);
        let (herdr, log) = fake_herdr(root.path());
        fs::create_dir_all(path("project")).expect("project dir");
        fs::create_dir_all(path("config")).expect("config dir");
        fs::write(path("config").join("config.toml"), config).expect("config");
        let edited = path("edited");
        write_script(
            path("editor"),
            format!("#!/bin/sh\ntouch '{}'\n", edited.display()),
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
        let board = Command::new(env!("CARGO_BIN_EXE_herdr-scrum"))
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
            .stderr(end())
            .spawn()
            .expect("open the board");

        let output = Arc::new(Mutex::new(String::new()));
        let (mut screen, written) = (user.try_clone().expect("clone"), output.clone());
        // Ends with the test: `terminal` stays open until then.
        thread::spawn(move || {
            let mut bytes = [0; 4096];
            while let Ok(count @ 1..) = screen.read(&mut bytes) {
                let text = String::from_utf8_lossy(&bytes[..count]);
                written.lock().expect("output").push_str(&text);
            }
        });
        Self {
            _root: root,
            edited,
            user,
            terminal,
            board,
            output,
        }
    }

    fn output(&self) -> String {
        self.output.lock().expect("output").clone()
    }

    fn wait_for(&self, text: &str) {
        let start = Instant::now();
        while !self.output().contains(text) {
            let output = self.output();
            assert!(start.elapsed().as_secs() < 10, "no {text:?}: {output:?}");
            sleep(Duration::from_millis(5));
        }
    }

    fn send(&mut self, text: &str) {
        self.user.write_all(text.as_bytes()).expect("send");
    }

    /// Returns all that the board wrote.
    fn wait_for_the_end(&mut self) -> String {
        let status = self.board.wait().expect("wait for the board");
        self.wait_for(LEFT);
        let output = self.output();
        assert!(status.success(), "{status}: {output:?}");
        output
    }

    /// What the next program in this terminal would read.
    fn left_to_read(&self) -> u64 {
        // Without raw mode only whole lines count.
        let mut mode = tcgetattr(&self.terminal).expect("mode");
        mode.make_raw();
        tcsetattr(&self.terminal, OptionalActions::Now, &mode).expect("raw mode");
        rustix::io::ioctl_fionread(&self.terminal).expect("count")
    }
}

#[test]
fn the_default_theme_suits_the_background_of_the_terminal() {
    for (answer, accent, other) in [
        (DAY, LIGHT_ACCENT, DARK_ACCENT),
        (NIGHT, DARK_ACCENT, LIGHT_ACCENT),
    ] {
        let mut screen = Screen::open("");
        screen.wait_for(QUESTION);
        // The user types while the terminal answers.
        screen.send(&format!("n{answer}{WALRUS}"));
        screen.wait_for("Walrus");
        screen.send("\x03");
        let output = screen.wait_for_the_end();
        assert!(output.contains(accent), "{output:?}");
        assert!(!output.contains(other), "{output:?}");
    }
}

#[test]
fn a_late_answer_is_neither_a_colour_nor_a_key() {
    let mut screen = Screen::open("");
    // The board has given up waiting, and shows itself.
    screen.wait_for("S-1");
    screen.send(DAY);
    screen.send(&format!("n{WALRUS}"));
    screen.wait_for("Walrus");
    screen.send("\x03");
    let output = screen.wait_for_the_end();
    assert!(output.contains(DARK_ACCENT), "{output:?}");
    assert!(!output.contains(LIGHT_ACCENT), "{output:?}");
    assert!(!output.contains("rgb"), "{output:?}");
    assert!(!screen.edited.exists(), "the editor was opened");
}

#[test]
fn an_answer_after_quitting_is_not_left_to_the_shell() {
    let mut screen = Screen::open("");
    screen.wait_for("S-1");
    screen.send("\x03");
    sleep(Duration::from_millis(100));
    screen.send(DAY);
    screen.wait_for_the_end();
    assert_eq!(screen.left_to_read(), 0);
}

#[test]
fn a_fixed_theme_does_not_ask_the_terminal() {
    for (name, accent) in [
        ("dark", Some(DARK_ACCENT)),
        ("light", Some(LIGHT_ACCENT)),
        ("mono", None),
    ] {
        let mut screen = Screen::open(&format!("[ui]\ntheme = \"{name}\"\n"));
        screen.wait_for("S-1");
        screen.send("\x03");
        let output = screen.wait_for_the_end();
        assert!(!output.contains(QUESTION), "{name}: {output:?}");
        for other in [LIGHT_ACCENT, DARK_ACCENT] {
            let expected = accent == Some(other);
            assert_eq!(output.contains(other), expected, "{name}: {output:?}");
        }
    }
}
