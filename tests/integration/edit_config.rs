//! `,` on the board opens the config file of this computer.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use crate::common::{herdr_scrum, path_with_git, scrum_json, write_config, write_script};
use crate::screen::Screen;

/// A computer with a board that has one item, and an editor that is a script.
struct Desk {
    root: tempfile::TempDir,
}

impl Desk {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let desk = Self { root };
        fs::create_dir(desk.path("project")).expect("project dir");
        fs::create_dir(desk.path("bin")).expect("bin dir");
        let (state, config) = (desk.path("state"), desk.path("config"));
        let new = ["item", "new", "first", "--json"];
        scrum_json(&state, &config, &desk.path("project"), &new);
        desk
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn config(&self) -> PathBuf {
        self.path("config/config.toml")
    }

    /// An editor called `name`. It leaves a copy of what it was given, with its own name, and
    /// what is in `next` in place of it, if there is anything.
    fn install(&self, name: &str) {
        let path = |name: &str| self.path(name).display().to_string();
        let script = format!(
            "#!/bin/sh\ncp \"$1\" '{}'\necho \"${{0##*/}} $1\" >> '{}'\n\
             if [ -e '{next}' ]; then cat '{next}' > \"$1\"; fi\n",
            path("seen"),
            path("opened"),
            next = path("next"),
        );
        write_script(self.path("bin").join(name), script);
    }

    /// What the editor makes of the file the next time.
    fn next(&self, text: &str) {
        fs::write(self.path("next"), text).expect("what comes next");
    }

    /// Which editors were opened, and with which file.
    fn opened(&self) -> Vec<String> {
        let opened = fs::read_to_string(self.path("opened")).unwrap_or_default();
        opened.lines().map(str::to_string).collect()
    }

    /// The board, without an editor in the environment.
    fn board(&self) -> Command {
        let mut board = herdr_scrum();
        board
            .arg("board")
            .current_dir(self.path("project"))
            .env("HERDR_PLUGIN_STATE_DIR", self.path("state"))
            .env("HERDR_PLUGIN_CONFIG_DIR", self.path("config"))
            .env("HERDR_BIN_PATH", "/nonexistent/herdr")
            .env("HOME", self.root.path())
            .env_remove("VISUAL")
            .env_remove("EDITOR")
            .env_remove("HERDR_PLUGIN_ID")
            .env_remove("HERDR_PANE_ID")
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON");
        board
    }

    /// The same with the editor `edit` in the environment.
    fn board_with_editor(&self) -> Screen {
        self.install("edit");
        let mut board = self.board();
        board.env("EDITOR", self.path("bin/edit"));
        self.show(board)
    }

    fn show(&self, board: Command) -> Screen {
        let screen = Screen::show(board, self.root.path());
        screen.wait_to_see("S-1");
        screen
    }
}

/// Press `key`, and answer the board once it is back from the editor and looks for the cursor.
fn edit(board: &mut Screen, key: &str) {
    let questions = |board: &Screen| board.output().matches("\x1b[6n").count();
    let before = questions(board);
    board.send(key);
    board.wait_until("back from the editor", |_| questions(board) > before);
    board.send("\x1b[1;1R");
}

#[test]
fn a_change_counts_as_soon_as_the_editor_is_closed() {
    let desk = Desk::new();
    write_config(&desk.path("config"), "# mine\n");
    let mut board = desk.board_with_editor();
    desk.next("[ui]\nlocale = \"zh\"\n[keys]\nhelp = \"K\"\nedit_config = \"Z\"\n");
    edit(&mut board, ",");
    board.wait_to_see("config read again · reopen the board to apply: locale");
    let opened = format!("edit {}", desk.config().display());
    assert_eq!(desk.opened(), [opened.as_str()]);
    let seen = fs::read_to_string(desk.path("seen")).expect("seen");
    assert_eq!(seen, "# mine\n");

    board.send("K");
    board.wait_to_see("Overlays");
    board.send("K");
    board.wait_until("the help is closed", |shown| !shown.contains("Overlays"));
    fs::remove_file(desk.path("next")).expect("no more changes");
    edit(&mut board, "Z");
    board.wait_to_see("config unchanged");
    assert_eq!(desk.opened().len(), 2);
}

#[test]
fn a_mistake_is_named_in_the_language_of_the_board_and_can_be_corrected() {
    let desk = Desk::new();
    write_config(&desk.path("config"), "[ui]\nlocale = \"zh\"\n");
    let mut board = desk.board_with_editor();
    let wrong = "[ui]\nlocale = \"zh\"\ntheem = \"dark\"\n";
    desk.next(wrong);
    edit(&mut board, ",");
    // A Chinese character takes two columns, and the second one is a blank here.
    let says = |board: &Screen, text: &str| {
        board.wait_until(text, |shown| shown.replace(' ', "").contains(text));
    };
    says(
        &board,
        "第3行：`[ui]`里没有`theem`这个设置；沿用之前的配置；派发已暂停·按,修改",
    );

    desk.next("[ui]\nlocale = \"zh\"\ntheme = \"dark\"\n");
    edit(&mut board, ",");
    says(&board, "已重新读取配置·重新打开看板后才生效：theme");
    let seen = fs::read_to_string(desk.path("seen")).expect("seen");
    assert_eq!(seen, wrong, "the editor goes on from the mistake");
}

#[test]
fn a_computer_without_a_config_file_gets_a_template() {
    let desk = Desk::new();
    assert!(!desk.config().exists());
    let mut board = desk.board_with_editor();
    edit(&mut board, ",");
    board.wait_to_see("config unchanged");
    let seen = fs::read_to_string(desk.path("seen")).expect("seen");
    assert!(seen.contains("docs/configuration.md"), "{seen}");
    assert!(seen.contains("\n#workspace_mode = "), "{seen}");
    assert!(!desk.config().exists(), "nothing has changed");

    desk.next("[keys]\nhelp = \"K\"\n");
    edit(&mut board, ",");
    board.wait_to_see("config read again");
    assert!(desk.config().exists());
}

/// Herdr starts the board without the variables, and without the `PATH` that the user has in
/// a terminal.
#[test]
fn without_a_variable_an_installed_editor_opens() {
    let desk = Desk::new();
    for name in ["vi", "vim", "nvim"] {
        desk.install(name);
    }
    let bin = desk.path("bin").display().to_string();
    let system = path_with_git("/usr/bin:/bin");
    let opened = format!("nvim {}", desk.config().display());

    let mut board = desk.board();
    board.env("PATH", format!("{bin}:{system}"));
    edit(&mut desk.show(board), ",");
    assert_eq!(desk.opened(), [opened.as_str()]);

    let startup = format!("export PATH=\"{bin}:$PATH\"\n");
    fs::write(desk.path(".bash_profile"), startup).expect("startup file");
    let mut board = desk.board();
    board
        .env("PATH", system)
        .env("SHELL", "/bin/bash")
        .env("HERDR_PLUGIN_ID", "maybewaityou.scrum");
    edit(&mut desk.show(board), ",");
    assert_eq!(desk.opened(), [opened.as_str(), opened.as_str()]);
}
