//! `board --overlay`, the command behind the plugin's "open board" action.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::common::*;

/// A user in Herdr, who starts in pane `w1:p1`. Panes that the plugin opens
/// count up from `w1:p2`.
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
        desk.add_pane("w1:p1", "w1:t1");
        desk.go_to("w1:t1");
        desk
    }

    fn add_pane(&self, pane: &str, tab: &str) {
        add_pane(&self.log, pane, tab, "");
    }

    fn go_to(&self, tab: &str) {
        self.herdr(&["tab", "focus", tab]);
    }

    fn herdr(&self, args: &[&str]) -> Value {
        let output = Command::new(&self.herdr)
            .args(args)
            .env("FAKE_HERDR_LOG", &self.log)
            .output()
            .expect("run fake herdr");
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).expect("valid json")
    }

    /// Press the shortcut in the pane with the focus, which is in `project`.
    fn press(&self, project: &str) -> String {
        let pane = self.state("focus");
        self.press_with(project, &json!({ "focused_pane_id": pane.trim() }))
    }

    fn press_with(&self, project: &str, context: &Value) -> String {
        let cwd = self.root.path().join(project);
        fs::create_dir_all(&cwd).expect("project dir");
        let output = Command::new(env!("CARGO_BIN_EXE_herdr-scrum"))
            .args(["board", "--overlay"])
            .current_dir(&cwd)
            .env("HERDR_PLUGIN_STATE_DIR", self.root.path().join("state"))
            .env("HERDR_PLUGIN_CONFIG_DIR", self.root.path().join("config"))
            .env("HERDR_BIN_PATH", &self.herdr)
            .env("FAKE_HERDR_LOG", &self.log)
            .env("HERDR_PLUGIN_CONTEXT_JSON", context.to_string())
            .env_remove("HERDR_PANE_ID")
            .stdin(Stdio::null())
            .output()
            .expect("run herdr-scrum");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("utf-8")
    }

    fn state(&self, name: &str) -> String {
        let state = PathBuf::from(format!("{}.state", self.log.display()));
        fs::read_to_string(state.join(name)).unwrap_or_default()
    }

    /// Have Herdr refuse to move panes.
    fn refuse_moves(&self) {
        let state = PathBuf::from(format!("{}.state", self.log.display()));
        fs::write(state.join("moves_refused"), "").expect("refuse moves");
    }

    fn calls(&self, command: &str) -> usize {
        let log = fs::read_to_string(&self.log).expect("read fake herdr log");
        log.lines().filter(|line| line.starts_with(command)).count()
    }

    /// The panes that show a board.
    fn boards(&self) -> Vec<Value> {
        let list = self.herdr(&["pane", "list"]);
        let panes = list["result"]["panes"].as_array().expect("panes");
        let is_board = |pane: &&Value| pane["tokens"]["scrum_board"].is_string();
        panes.iter().filter(is_board).cloned().collect()
    }

    /// The only board: its pane and tab, and the pane it covers.
    fn board(&self) -> [String; 3] {
        let boards = self.boards();
        assert_eq!(boards.len(), 1, "{boards:?}");
        let text = |value: &Value| value.as_str().unwrap_or("none").to_string();
        [
            text(&boards[0]["pane_id"]),
            text(&boards[0]["tab_id"]),
            text(&boards[0]["tokens"]["scrum_board_over"]),
        ]
    }

    /// The pane with the focus in the tab of `pane`, and whether it is zoomed.
    fn on_top(&self, pane: &str) -> (String, bool) {
        let info = self.herdr(&["pane", "layout", "--pane", pane]);
        let tab = &info["result"]["layout"];
        let focused = tab["focused_pane_id"].as_str().expect("a focused pane");
        (focused.to_string(), tab["zoomed"] == true)
    }

    /// The user sees the board, and nothing but the board.
    fn assert_board_is_seen(&self) {
        let [pane, tab, _] = self.board();
        assert_eq!(self.state("screen").trim(), tab);
        assert_eq!(self.state("focus").trim(), pane);
        assert_eq!(self.on_top(&pane), (pane, true));
    }
}

#[test]
fn the_shortcut_returns_to_the_open_board() {
    let desk = Desk::new();

    desk.press("alpha");
    desk.press("alpha");
    desk.herdr(&["pane", "zoom", "w1:p2", "--off"]);
    desk.press("alpha");

    assert_eq!(desk.calls("plugin pane open"), 1);
    assert_eq!(desk.calls("pane move"), 0);
    assert_eq!(desk.board(), ["w1:p2", "w1:t1", "w1:p1"]);
    desk.assert_board_is_seen();
}

#[test]
fn the_board_comes_to_another_tab() {
    let desk = Desk::new();
    desk.add_pane("w1:p11", "w1:t1");
    desk.herdr(&["pane", "zoom", "w1:p1", "--on"]);
    desk.add_pane("w1:p21", "w1:t2");
    desk.add_pane("w1:p22", "w1:t2");
    desk.press("alpha");
    assert_eq!(desk.board(), ["w1:p2", "w1:t1", "w1:p1:zoomed"]);

    desk.go_to("w1:t2");
    let said = desk.press("alpha");

    assert!(said.contains("moved alpha here"), "{said}");
    assert_eq!(desk.calls("plugin pane open"), 1);
    assert_eq!(desk.board(), ["w1:p2", "w1:t2", "w1:p22"]);
    desk.assert_board_is_seen();
    assert_eq!(desk.on_top("w1:p1"), ("w1:p1".to_string(), true));

    // And back, over a pane that was not zoomed the first time.
    desk.go_to("w1:t1");
    desk.herdr(&["pane", "zoom", "w1:p11", "--on"]);
    desk.press("alpha");

    assert_eq!(desk.board(), ["w1:p2", "w1:t1", "w1:p11:zoomed"]);
    desk.assert_board_is_seen();
    assert_eq!(desk.on_top("w1:p22"), ("w1:p22".to_string(), false));
}

/// A pane gets a new id in another workspace.
#[test]
fn the_board_comes_to_another_workspace() {
    let desk = Desk::new();
    desk.add_pane("w4:p1", "w4:t1");
    desk.press("alpha");

    desk.go_to("w4:t1");
    desk.press("alpha");

    let [pane, tab, covered] = desk.board();
    assert!(pane.starts_with("w4:"), "{pane}");
    assert_eq!([tab, covered], ["w4:t1", "w4:p1"]);
    desk.assert_board_is_seen();
    assert_eq!(desk.on_top("w1:p1"), ("w1:p1".to_string(), false));

    desk.press("alpha");
    assert_eq!(desk.calls("pane move"), 1, "it already was there");
    desk.go_to("w1:t1");
    desk.press("alpha");
    assert_eq!(desk.board()[1..], ["w1:t1", "w1:p1"]);
    assert_eq!(desk.calls("plugin pane open"), 1);
}

/// Quitting the board leads back to where the shortcut was pressed last.
#[test]
fn the_board_remembers_another_pane_of_its_tab() {
    let desk = Desk::new();
    desk.add_pane("w1:p11", "w1:t1");
    desk.herdr(&["pane", "zoom", "w1:p1", "--off"]);
    desk.press("alpha");

    desk.herdr(&["pane", "zoom", "w1:p11", "--off"]);
    desk.press("alpha");

    assert_eq!(desk.calls("pane move"), 0);
    assert_eq!(desk.board(), ["w1:p2", "w1:t1", "w1:p11"]);
    desk.assert_board_is_seen();
}

/// In Herdr a tab is zoomed, not a pane: whichever pane gets the focus then
/// fills it. That must not outlast the board.
#[test]
fn a_zoom_that_came_with_the_board_leaves_with_it() {
    let desk = Desk::new();
    desk.add_pane("w1:p11", "w1:t1");
    desk.herdr(&["pane", "zoom", "w1:p1", "--off"]);
    desk.add_pane("w1:p21", "w1:t2");
    desk.press("alpha");
    desk.herdr(&["pane", "zoom", "w1:p11", "--on"]);

    desk.go_to("w1:t2");
    desk.press("alpha");

    assert_eq!(desk.on_top("w1:p1"), ("w1:p11".to_string(), false));
    desk.assert_board_is_seen();
}

#[test]
fn a_board_that_cannot_move_is_shown_where_it_is() {
    let desk = Desk::new();
    for pane in ["w4:p1", "w4:p2"] {
        desk.add_pane(pane, "w4:t1");
    }
    desk.press("alpha");
    desk.go_to("w4:t1");
    desk.herdr(&["pane", "zoom", "w4:p2", "--on"]);
    desk.refuse_moves();

    let said = desk.press("alpha");

    assert!(said.contains("alpha stays in w1:p2"), "{said}");
    assert_eq!(desk.board(), ["w1:p2", "w1:t1", "w1:p1"]);
    desk.assert_board_is_seen();
    assert_eq!(desk.on_top("w4:p1"), ("w4:p2".to_string(), true));
    assert_eq!(desk.calls("plugin pane open"), 1);
}

#[test]
fn a_press_from_an_unknown_place_shows_the_board() {
    let desk = Desk::new();
    desk.add_pane("w4:p1", "w4:t1");
    desk.press("alpha");

    for context in [json!({}), json!({ "focused_pane_id": "w9:p9" })] {
        desk.go_to("w4:t1");
        desk.press_with("alpha", &context);
        desk.assert_board_is_seen();
    }

    assert_eq!(desk.board()[1], "w1:t1");
}

#[test]
fn a_closed_board_opens_again() {
    let desk = Desk::new();
    desk.add_pane("w1:p21", "w1:t2");
    desk.press("alpha");
    desk.herdr(&["tab", "close", "w1:t1"]);

    desk.go_to("w1:t2");
    desk.press("alpha");

    assert_eq!(desk.calls("plugin pane open"), 2);
    assert_eq!(desk.board()[1], "w1:t2");
}

#[test]
fn every_board_has_its_own_pane() {
    let desk = Desk::new();
    desk.add_pane("w4:p1", "w4:t1");
    desk.add_pane("w5:p1", "w5:t1");

    desk.press("alpha");
    desk.go_to("w4:t1");
    desk.press("beta");
    desk.go_to("w5:t1");
    desk.press("alpha");

    assert_eq!(desk.calls("plugin pane open"), 2);
    let mut places: Vec<_> = desk
        .boards()
        .iter()
        .map(|pane| {
            (
                pane["tokens"]["scrum_board"].clone(),
                pane["tab_id"].clone(),
            )
        })
        .collect();
    places.sort_by_key(|place| place.0.to_string());
    let expected = [("alpha", "w5:t1"), ("beta", "w4:t1")];
    assert_eq!(
        places,
        expected.map(|(board, tab)| (json!(board), json!(tab)))
    );
}

/// The worktree of an item is one more place to work on the same repository.
#[test]
fn a_worktree_shows_the_board_of_its_repository() {
    let desk = Desk::new();
    let project = desk.root.path().join("alpha");
    fs::create_dir(&project).expect("project dir");
    git_init(&project);
    for worktree in ["alpha-s-1", "alpha-s-2"] {
        let path = desk.root.path().join(worktree);
        let path = path.to_str().expect("utf-8");
        git_run(&project, &["worktree", "add", "--quiet", path]);
    }
    desk.add_pane("w4:p1", "w4:t1");

    // Without a board of the repository, the worktree gets its own.
    desk.press("alpha-s-2");
    desk.press("alpha");
    assert_eq!(desk.calls("plugin pane open"), 2);

    desk.go_to("w4:t1");
    let said = desk.press("alpha-s-1");
    assert!(said.contains("moved alpha here"), "{said}");
    // One that a worktree already has stays in use.
    let said = desk.press("alpha-s-2");
    assert!(said.contains("moved alpha-s-2 here"), "{said}");
}

#[test]
fn quick_presses_open_one_board() {
    let desk = Desk::new();
    desk.add_pane("w4:p1", "w4:t1");

    std::thread::scope(|scope| {
        for pane in ["w1:p1", "w4:p1", "w1:p1", "w4:p1", "w1:p1", "w4:p1"] {
            let desk = &desk;
            scope.spawn(move || desk.press_with("alpha", &json!({ "focused_pane_id": pane })));
        }
    });

    assert_eq!(desk.calls("plugin pane open"), 1);
    desk.assert_board_is_seen();
}
