//! Pasting into the board, in a real terminal.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use crate::common::*;
use crate::prompt_on_the_board;

const PASTE_ON: &str = "\x1b[?2004h";
const PASTE_OFF: &str = "\x1b[?2004l";

/// A board with an active sprint, on which the agent `dev` works on S-1.
struct Desk {
    root: tempfile::TempDir,
    herdr: PathBuf,
    log: PathBuf,
}

impl Desk {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let (herdr, log) = fake_herdr(root.path());
        let desk = Self { root, herdr, log };
        fs::create_dir_all(desk.path("project")).expect("project dir");
        desk.scrum(&["sprint", "start", "--name", "s1", "--days", "7", "--json"]);
        desk.scrum(&["item", "new", "first", "--json"]);
        desk.scrum(&["item", "link", "S-1", "--agent", "dev", "--json"]);
        desk
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn scrum(&self, args: &[&str]) -> serde_json::Value {
        scrum_json_with_fake(
            &self.path("state"),
            &self.path("config"),
            &self.path("project"),
            &self.herdr,
            &self.log,
            None,
            args,
        )
    }

    /// Press `keys` on the board, of which the last one quits.
    fn run_board(&self, keys: &str) -> String {
        let mut board = Command::new(env!("CARGO_BIN_EXE_herdr-scrum"));
        board
            .arg("board")
            .current_dir(self.path("project"))
            .env("HERDR_PLUGIN_STATE_DIR", self.path("state"))
            .env("HERDR_PLUGIN_CONFIG_DIR", self.path("config"))
            .env("HERDR_BIN_PATH", &self.herdr)
            .env("FAKE_HERDR_LOG", &self.log)
            .env("EDITOR", self.path("editor"))
            .env_remove("VISUAL")
            .env_remove("HERDR_PANE_ID")
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON");
        run_in_terminal(board, keys)
    }

    fn active_sprint(&self) -> serde_json::Value {
        self.scrum(&["sprint", "current", "--json"])["sprint"]["name"].clone()
    }
}

/// What a terminal sends for a paste while the program asks for the marks.
fn paste(text: &str) -> String {
    format!("\x1b[200~{}\x1b[201~", text.replace('\n', "\r"))
}

#[test]
fn a_pasted_message_is_sent_whole_and_only_after_enter() {
    let mut board = prompt_on_the_board::board();
    board.scrum(&["sprint", "start", "--name", "s1", "--days", "7", "--json"]);
    board.wait_to_see("s1");
    // The first message to an agent, and all that Herdr was asked after it.
    let log = board.herdr_log();
    let sent = || {
        let log = fs::read_to_string(&log).expect("read fake herdr log");
        let sent = log.split_once("agent prompt ");
        sent.map(|(_, sent)| sent.to_string()).unwrap_or_default()
    };
    // `X` and `y` would close the sprint.
    let text = "first line\nXy second line";

    board.send(&format!("p{}", paste(text)));
    board.wait_to_see("Xy second line");
    assert_eq!(sent(), "", "nobody pressed Enter");

    board.send("\r");
    board.wait_to_see("sent 25 chars to dev (S-1)");
    let sent = sent();
    assert!(sent.starts_with(&format!("dev {text}\n")), "{sent}");
    assert_eq!(sent.matches("agent prompt").count(), 0, "sent once: {sent}");
    let sprint = board.scrum(&["sprint", "current", "--json"]);
    assert_eq!(sprint["sprint"]["name"], "s1");
}

#[test]
fn a_paste_on_the_board_is_no_shortcut() {
    let desk = Desk::new();

    // `n` opens the form for a new item, unless `q` has quit before.
    let output = desk.run_board(&format!("{}n{}\x03", paste("Xy\nq\n"), paste("Walrus")));

    assert!(output.contains("Walrus"), "the board went on: {output}");
    assert_eq!(desk.active_sprint(), "s1");
}

#[test]
fn the_terminal_marks_pastes_only_while_the_board_is_on_the_screen() {
    let desk = Desk::new();
    write_script(
        desk.path("editor"),
        "#!/bin/sh\necho EDITING\necho 'from the editor' > \"$1\"\n",
    );

    // Enter on the description, the sixth field after the title, opens the editor.
    // Coming back, the board asks where the cursor is, which a terminal answers.
    let output = desk.run_board("n\t\t\t\t\t\t\r\x1b[1;1R\x03");

    let events: Vec<&str> = [PASTE_ON, PASTE_OFF, "EDITING"]
        .into_iter()
        .flat_map(|event| output.match_indices(event))
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_values()
        .collect();
    assert_eq!(
        events,
        [PASTE_ON, PASTE_OFF, "EDITING", PASTE_ON, PASTE_OFF],
        "{output}"
    );
}
