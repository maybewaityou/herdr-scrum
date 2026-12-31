//! `board --overlay`, the command behind the plugin's "open board" action.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::all_boards::switch;
use crate::common::*;
use crate::screen::Screen;

/// A user in Herdr, who starts in pane `w1:p1`. Panes that the plugin opens
/// count up from `w1:p2`.
struct Desk {
    root: PathBuf,
    herdr: PathBuf,
    log: PathBuf,
    /// Removes the directory, if that is not up to somebody else.
    _temp: Option<tempfile::TempDir>,
}

impl Desk {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        fake_herdr(temp.path());
        let root = temp.path().to_path_buf();
        Self {
            _temp: Some(temp),
            ..Self::around(&root)
        }
    }

    /// With the fake herdr that is in `root` already.
    fn around(root: &Path) -> Self {
        let desk = Self {
            root: root.to_path_buf(),
            herdr: root.join("herdr"),
            log: root.join("herdr.log"),
            _temp: None,
        };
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
        let mut command = Command::new(&self.herdr);
        restore_default_handlers(&mut command);
        let output = command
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
        let cwd = self.root.join(project);
        fs::create_dir_all(&cwd).expect("project dir");
        let output = herdr_scrum()
            .args(["board", "--overlay"])
            .current_dir(&cwd)
            .env("HERDR_PLUGIN_STATE_DIR", self.root.join("state"))
            .env("HERDR_PLUGIN_CONFIG_DIR", self.root.join("config"))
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

    /// Run the board in its pane, press `q` there, and close the pane as Herdr
    /// does when the board has exited. `opened_in` is the id the pane had first.
    fn quit(&self, project: &str, opened_in: &str) {
        self.run_board(project, opened_in, "q");
        let [pane, ..] = self.board();
        self.herdr(&["pane", "close", &pane]);
    }

    /// Run the board in its pane and press `keys`, of which the last one quits.
    /// Returns what it wrote to the terminal.
    fn run_board(&self, project: &str, opened_in: &str, keys: &str) -> String {
        let mut board = herdr_scrum();
        board
            .arg("board")
            .current_dir(self.root.join(project))
            .env("HERDR_PLUGIN_STATE_DIR", self.root.join("state"))
            .env("HERDR_PLUGIN_CONFIG_DIR", self.root.join("config"))
            .env("HERDR_BIN_PATH", &self.herdr)
            .env("FAKE_HERDR_LOG", &self.log)
            .env("HERDR_PANE_ID", opened_in)
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON");
        run_in_terminal(board, keys)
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

    /// The tabs that are open.
    fn tabs(&self) -> Vec<String> {
        let list = self.herdr(&["pane", "list"]);
        let panes = list["result"]["panes"].as_array().expect("panes");
        let tab = |pane: &Value| pane["tab_id"].as_str().expect("a tab").to_string();
        let mut tabs: Vec<_> = panes.iter().map(tab).collect();
        tabs.sort();
        tabs.dedup();
        tabs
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

/// Press the shortcut in `w1:t1`, then in a pane of `tab`, and quit the board.
fn quit_after_moving_to(tab: &str, zoomed: bool) {
    let desk = Desk::new();
    let workspace = &tab[..2];
    let [beside, pressed_in] = ["p21", "p22"].map(|pane| format!("{workspace}:{pane}"));
    desk.add_pane(&beside, tab);
    desk.add_pane(&pressed_in, tab);
    let zoom = if zoomed { "--on" } else { "--off" };
    desk.herdr(&["pane", "zoom", &pressed_in, zoom]);
    desk.go_to("w1:t1");
    desk.press("alpha");
    desk.go_to(tab);
    desk.press("alpha");

    desk.quit("alpha", "w1:p2");

    assert_eq!(desk.on_top(&beside), (pressed_in.clone(), zoomed));
    assert_eq!(desk.state("focus").trim(), pressed_in);
    assert_eq!(desk.state("screen").trim(), tab);
    assert_eq!(desk.tabs(), ["w1:t1", tab]);
}

/// Herdr takes the zoom from a tab when a pane in it closes.
#[test]
fn a_zoomed_pane_in_another_tab_is_zoomed_again_after_the_board() {
    quit_after_moving_to("w1:t2", true);
}

#[test]
fn a_zoomed_pane_in_another_workspace_is_zoomed_again_after_the_board() {
    quit_after_moving_to("w4:t1", true);
}

#[test]
fn a_pane_that_was_not_zoomed_is_not_after_the_board_either() {
    quit_after_moving_to("w1:t2", false);
    quit_after_moving_to("w4:t1", false);
}

/// Herdr itself looks after a board that is where it was opened.
#[test]
fn a_board_at_home_does_not_move_to_quit() {
    let desk = Desk::new();
    desk.add_pane("w1:p11", "w1:t1");
    desk.press("alpha");
    desk.herdr(&["pane", "zoom", "w1:p11", "--on"]);
    desk.press("alpha");

    desk.quit("alpha", "w1:p2");

    assert_eq!(desk.calls("pane move"), 0);
    assert_eq!(desk.on_top("w1:p1"), ("w1:p11".to_string(), true));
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
fn the_config_decides_whether_the_board_opens_with_the_details() {
    let desk = Desk::new();
    desk.press("alpha");
    for (config, keys, shown) in [
        ("", "q", false),
        ("", "iq", true),
        ("[ui]\ndetails = true\n", "q", true),
    ] {
        write_config(&desk.root.join("config"), config);
        let output = desk.run_board("alpha", "w1:p2", keys);
        // Without an item only the panel has this word; the footer does not.
        assert_eq!(output.contains("Details"), shown, "{config:?} {keys}");
    }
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
    let project = desk.root.join("alpha");
    fs::create_dir(&project).expect("project dir");
    git_init(&project);
    for worktree in ["alpha-s-1", "alpha-s-2"] {
        let path = desk.root.join(worktree);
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

/// The boards of the panes, by the pane.
fn shown_in(desk: &Desk) -> Vec<(String, String)> {
    let text = |value: &Value| value.as_str().expect("text").to_string();
    let boards = desk.boards();
    let board = |pane: &Value| (text(&pane["pane_id"]), text(&pane["tokens"]["scrum_board"]));
    boards.iter().map(board).collect()
}

fn pairs(panes: &[(&str, &str)]) -> Vec<(String, String)> {
    let own = |(pane, board): &(&str, &str)| (pane.to_string(), board.to_string());
    panes.iter().map(own).collect()
}

/// After a change of boards in a pane, the shortcut finds the pane from the repository of
/// the new board, and opens another pane from that of the old one.
#[test]
fn the_shortcut_finds_the_board_that_the_human_changed_to() {
    let desk = Desk::new();
    for (pane, tab) in [("w4:p1", "w4:t1"), ("w5:p1", "w5:t1")] {
        desk.add_pane(pane, tab);
    }
    // Both boards exist, and only that of beta is open.
    desk.press("alpha");
    desk.herdr(&["pane", "close", "w1:p2"]);
    desk.press("beta");
    let [opened_in, ..] = desk.board();

    desk.run_board("beta", &opened_in, "oj\rq");
    assert_eq!(shown_in(&desk), pairs(&[(&opened_in, "alpha")]));
    // It is still the one that the human called here from another workspace.
    desk.go_to("w4:t1");
    let said = desk.press("alpha");
    assert!(said.contains("moved alpha here"), "{said}");
    let [moved_to, tab, _] = desk.board();
    assert_eq!(tab, "w4:t1");
    desk.go_to("w5:t1");
    let said = desk.press("beta");
    assert!(said.contains("opened beta"), "{said}");
    let panes = shown_in(&desk);
    assert_eq!(panes.len(), 2, "{panes:?}");
    assert!(
        panes.contains(&(moved_to.clone(), "alpha".to_string())),
        "{panes:?}"
    );

    // There, and back: the pane is known by an older id by now.
    desk.run_board("alpha", &opened_in, "oj\roj\rq");
    assert!(shown_in(&desk).contains(&(moved_to, "alpha".to_string())));
}

/// Then two panes show the same board, and the shortcut stays with the one in the tab.
#[test]
fn the_shortcut_prefers_the_board_in_the_tab() {
    let desk = Desk::new();
    desk.add_pane("w1:p11", "w1:t2");
    desk.press("alpha");
    desk.go_to("w1:t2");
    desk.press("beta");
    assert_eq!(
        shown_in(&desk),
        pairs(&[("w1:p2", "alpha"), ("w1:p3", "beta")])
    );

    desk.run_board("beta", "w1:p3", "ok\rq");
    assert_eq!(
        shown_in(&desk),
        pairs(&[("w1:p2", "alpha"), ("w1:p3", "alpha")])
    );
    let said = desk.press("alpha");
    assert!(said.contains("alpha is already open in w1:p3"), "{said}");
    assert_eq!(desk.calls("pane move"), 0);
    // Without one in the tab, any will do.
    desk.press("beta");
    assert_eq!(desk.calls("plugin pane open"), 3);
}

/// The next board of a repository has the slug of the deleted one. The window of that one
/// is still a board, in which the human can go on with another.
#[test]
fn the_shortcut_does_not_bring_the_window_of_a_deleted_board() {
    let mut window = Screen::open_in(Some("w1:p2"), "");
    let desk = Desk::around(window.root());
    desk.add_pane("w4:p1", "w4:t1");
    let said = desk.press("project");
    assert!(said.contains("opened project in w1:p2"), "{said}");
    window.wait_to_see("first");
    window.scrum_in("web", &["item", "new", "a new page", "--json"]);

    window.scrum(&["boards", "delete", "project", "--yes", "--json"]);
    window.wait_to_see("project has been deleted");
    let said = desk.press("project");
    assert!(said.contains("opened project in w1:p3"), "{said}");
    let marks = [("w1:p2", "board:deleted"), ("w1:p3", "project")];
    assert_eq!(shown_in(&desk), pairs(&marks));

    switch(&mut window, "web");
    desk.go_to("w4:t1");
    let said = desk.press("web");
    assert!(said.contains("moved web here"), "{said}");
    assert_eq!(desk.calls("plugin pane open"), 2);
    let shown: Vec<String> = shown_in(&desk)
        .into_iter()
        .map(|(_, board)| board)
        .collect();
    assert_eq!(shown, ["project", "web"]);
}

/// `herdr-scrum board` also runs in a pane of the user's own. The shortcut never takes
/// that one away, also not once its board is deleted.
#[test]
fn a_pane_that_the_shortcut_did_not_open_stays_unmarked() {
    let desk = Desk::new();
    desk.press("alpha");
    desk.press("beta");
    let before = shown_in(&desk);

    desk.run_board("alpha", "w1:p1", "oj\rq");

    assert_eq!(shown_in(&desk), before);

    let window = Screen::open_in(Some("w1:p1"), "");
    let desk = Desk::around(window.root());
    window.wait_to_see("first");
    window.scrum(&["boards", "delete", "project", "--yes", "--json"]);
    window.wait_to_see("project has been deleted");
    assert_eq!(shown_in(&desk), []);
    assert_eq!(desk.calls("pane get"), 1, "it has looked");
}
