//! `board --overlay`, the command behind the plugin's "open board" action.

use std::fs;
use std::path::{Path, PathBuf};

use crate::common::*;

struct Desk {
    root: tempfile::TempDir,
    herdr: PathBuf,
    log: PathBuf,
}

impl Desk {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let (herdr, log) = fake_herdr(root.path());
        Self { root, herdr, log }
    }

    /// Press the shortcut while a pane in `project` has the focus.
    fn press(&self, project: &str) {
        let cwd = self.root.path().join(project);
        fs::create_dir_all(&cwd).expect("project dir");
        let output = scrum_with_fake(
            &self.root.path().join("state"),
            &self.root.path().join("config"),
            &cwd,
            &self.herdr,
            &self.log,
            None,
            &["board", "--overlay"],
        );
        assert!(output.status.success(), "{output:?}");
    }

    fn calls(&self, command: &str) -> usize {
        let log = fs::read_to_string(&self.log).expect("read fake herdr log");
        log.lines().filter(|line| line.starts_with(command)).count()
    }

    fn panes(&self) -> PathBuf {
        PathBuf::from(format!("{}.state", self.log.display())).join("panes")
    }
}

fn only_file(dir: &Path) -> PathBuf {
    let mut files = fs::read_dir(dir).expect("panes");
    let file = files.next().expect("a pane").expect("entry").path();
    assert!(files.next().is_none(), "more than one pane");
    file
}

#[test]
fn the_shortcut_returns_to_the_open_board() {
    let desk = Desk::new();

    desk.press("alpha");
    desk.press("alpha");
    desk.press("alpha");

    assert_eq!(desk.calls("plugin pane open"), 1);
    assert_eq!(desk.calls("plugin pane focus w1:p2"), 2);
    assert_eq!(desk.calls("pane zoom w1:p2 --on"), 2);
}

#[test]
fn a_closed_board_opens_again() {
    let desk = Desk::new();
    desk.press("alpha");
    fs::remove_file(only_file(&desk.panes())).expect("close the pane");

    desk.press("alpha");

    assert_eq!(desk.calls("plugin pane open"), 2);
}

#[test]
fn every_board_has_its_own_pane() {
    let desk = Desk::new();

    desk.press("alpha");
    desk.press("beta");
    desk.press("alpha");

    assert_eq!(desk.calls("plugin pane open"), 2);
    assert_eq!(desk.calls("plugin pane focus w1:p2"), 1);
}

#[test]
fn quick_presses_open_one_board() {
    let desk = Desk::new();
    // Create the database first: processes that create it together collide.
    desk.press("beta");

    std::thread::scope(|scope| {
        for _ in 0..5 {
            scope.spawn(|| desk.press("alpha"));
        }
    });

    assert_eq!(desk.calls("plugin pane open"), 2, "one for each board");
}
