//! `boards delete`: what goes, what stays, and when it is refused.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

use crate::common::*;

/// The boards `demo-2` and `demo`, each with a repository of that name and a sprint.
struct Desk {
    root: tempfile::TempDir,
}

impl Desk {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let desk = Self { root };
        for project in ["demo-2", "demo"] {
            fs::create_dir(desk.path(project)).expect("project dir");
            desk.json_in(project, &["sprint", "start", "--name", "s1", "--json"]);
            desk.json_in(project, &["item", "new", "first", "--json"]);
            desk.json_in(project, &["boards", "goal", "set", "win", "--json"]);
        }
        desk
    }

    fn with_backup_dir() -> Self {
        let desk = Self::new();
        let dir = desk.path("backups");
        desk.configure(&format!("[backup]\ndir = \"{}\"\n", dir.display()));
        desk
    }

    fn configure(&self, body: &str) {
        write_config(&self.path("config"), body);
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// Run a command outside of any repository.
    fn run(&self, args: &[&str]) -> Output {
        scrum(
            &self.path("state"),
            &self.path("config"),
            self.root.path(),
            args,
        )
    }

    fn json_in(&self, project: &str, args: &[&str]) -> Value {
        let (state, config) = (self.path("state"), self.path("config"));
        scrum_json(&state, &config, &self.path(project), args)
    }

    /// Run a command that has to fail, and return what it says.
    #[track_caller]
    fn refused(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success(), "{args:?} went through");
        String::from_utf8(output.stderr).expect("utf-8")
    }

    #[track_caller]
    fn done(&self, args: &[&str]) -> (String, String) {
        let output = self.run(args);
        let stderr = String::from_utf8(output.stderr).expect("utf-8");
        assert!(output.status.success(), "{args:?}: {stderr}");
        (String::from_utf8(output.stdout).expect("utf-8"), stderr)
    }

    fn slugs(&self, args: &[&str]) -> Vec<String> {
        let (boards, _) = self.done(args);
        let boards: Vec<Value> = serde_json::from_str(&boards).expect("json");
        let slug = |board: &Value| board["slug"].as_str().expect("slug").to_string();
        boards.iter().map(slug).collect()
    }

    /// All boards, those that are not archived first.
    fn boards(&self) -> Vec<String> {
        let mut slugs = self.slugs(&["boards", "--json"]);
        slugs.extend(self.slugs(&["boards", "--archived", "--json"]));
        slugs
    }

    /// All there is to know about a board.
    fn contents(&self, board: &str) -> Value {
        let (backup, _) = self.done(&["--board", board, "backup", "--json"]);
        let mut backup: Value = serde_json::from_str(&backup).expect("json");
        let time = backup
            .as_object_mut()
            .expect("object")
            .remove("exported_at");
        assert!(time.is_some());
        backup
    }

    fn backups(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.path("backups")) else {
            return Vec::new();
        };
        let name = |entry: fs::DirEntry| entry.file_name().into_string().expect("utf-8");
        let mut names: Vec<String> = entries.map(|entry| name(entry.expect("entry"))).collect();
        names.sort();
        names
    }

    /// Run `boards delete` in a terminal and type `answer`.
    fn answer(&self, args: &[&str], answer: &str) -> (bool, String) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_herdr-scrum"));
        command
            .args(["boards", "delete"])
            .args(args)
            .current_dir(self.root.path())
            .env("HERDR_PLUGIN_STATE_DIR", self.path("state"))
            .env("HERDR_PLUGIN_CONFIG_DIR", self.path("config"))
            .env("HERDR_BIN_PATH", "/nonexistent/herdr")
            .env_remove("HERDR_PANE_ID")
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON");
        let (status, output) = try_in_terminal(command, answer);
        (status.success(), output)
    }
}

#[test]
fn a_deleted_board_is_gone_and_the_others_stay() {
    let desk = Desk::new();
    let other = desk.contents("demo-2");

    let (stdout, stderr) = desk.done(&["boards", "delete", "demo", "--yes"]);

    assert_eq!(stdout, "deleted board demo (1 item, 1 sprint)\n");
    let repo = desk.path("demo").canonicalize().expect("the repository");
    for shown in [
        "demo (demo)",
        repo.to_str().expect("utf-8"),
        "1 item, 1 sprint",
        "CANNOT be restored",
    ] {
        assert!(stderr.contains(shown), "no `{shown}`: {stderr}");
    }
    assert_eq!(desk.boards(), ["demo-2"]);
    assert_eq!(desk.contents("demo-2"), other);
}

#[test]
fn an_archived_board_and_one_without_its_repository_can_be_deleted() {
    let desk = Desk::new();
    desk.done(&["boards", "archive", "demo"]);
    fs::remove_dir(desk.path("demo-2")).expect("remove the repository");

    desk.done(&["boards", "delete", "demo", "--yes"]);
    let id = desk.done(&["boards", "--json"]).0;
    let id = serde_json::from_str::<Value>(&id).expect("json")[0]["id"].to_string();
    let (stdout, stderr) = desk.done(&["boards", "delete", &id, "--yes", "--json"]);

    assert!(stderr.contains("(missing)"), "{stderr}");
    let deleted: Value = serde_json::from_str(&stdout).expect("json");
    assert_eq!(deleted["board"]["slug"], "demo-2");
    assert_eq!(
        (&deleted["items"], &deleted["sprints"]),
        (&1.into(), &1.into())
    );
    assert_eq!(deleted["backup"], Value::Null);
    assert_eq!(desk.boards(), [""; 0]);
}

#[test]
fn nothing_is_deleted_without_a_board_and_a_confirmation() {
    let desk = Desk::with_backup_dir();
    let before = desk.contents("demo");

    // Neither the board of the repository nor `--board` takes the place of the name.
    for args in [
        ["boards", "delete", "--yes"].as_slice(),
        &["--board", "demo", "boards", "delete", "--yes"],
    ] {
        let output = scrum(
            &desk.path("state"),
            &desk.path("config"),
            &desk.path("demo"),
            args,
        );
        assert!(!output.status.success(), "{args:?} went through");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("<SLUG|ID>"), "{stderr}");
    }
    let unknown = desk.refused(&["boards", "delete", "dem", "--yes"]);
    assert!(unknown.contains("board not found: dem"), "{unknown}");
    let no_terminal = desk.refused(&["boards", "delete", "demo"]);
    assert!(no_terminal.contains("1 item, 1 sprint"), "{no_terminal}");
    assert!(no_terminal.contains("pass --yes"), "{no_terminal}");
    for answer in ["\n", "y\n", "demo-2\n", "\x04"] {
        let (went_through, output) = desk.answer(&["demo"], answer);
        assert!(!went_through, "{answer:?}: {output}");
        assert!(output.contains("nothing was deleted"), "{output}");
    }

    assert_eq!(desk.boards(), ["demo-2", "demo"]);
    assert_eq!(desk.contents("demo"), before);
    assert_eq!(desk.backups(), [""; 0]);
}

#[test]
fn typing_the_slug_in_a_terminal_deletes_the_board() {
    let desk = Desk::new();
    let (deleted, output) = desk.answer(&["demo"], "demo\n");
    assert!(deleted, "{output}");
    // The terminal may show what is typed in the middle of the question.
    assert!(output.contains(" to delete the board: "), "{output}");
    assert_eq!(desk.boards(), ["demo-2"]);
}

#[test]
fn an_id_that_is_also_the_slug_of_another_board_is_refused() {
    let desk = Desk::new();
    // `demo-2` has the id 1.
    fs::create_dir(desk.path("1")).expect("project dir");
    desk.json_in("1", &["item", "new", "first", "--json"]);

    let error = desk.refused(&["boards", "delete", "1", "--yes"]);

    assert!(error.contains("id of board demo-2"), "{error}");
    assert!(error.contains("slug of board 3"), "{error}");
    desk.done(&["boards", "delete", "3", "--yes"]);
    assert_eq!(desk.boards(), ["demo-2", "demo"]);
}

#[test]
fn a_deleted_board_can_be_restored_from_its_last_backup() {
    let desk = Desk::with_backup_dir();
    desk.json_in(
        "demo",
        &["item", "new", "second", "--parent", "S-1", "--json"],
    );
    desk.json_in("demo", &["item", "depend", "S-2", "--on", "S-1", "--json"]);
    // One from before does not do, however recent it is.
    let (herdr, log) = fake_herdr(desk.root.path());
    let (state, config, project) = (desk.path("state"), desk.path("config"), desk.path("demo"));
    let sync = scrum_with_fake(&state, &config, &project, &herdr, &log, None, &["sync"]);
    assert!(sync.status.success(), "{sync:?}");
    let early = desk.backups();
    assert_eq!(early.len(), 1);
    fs::rename(
        desk.path("backups").join(&early[0]),
        desk.path("backups/board-demo-20260101-000000.json"),
    )
    .expect("make it older");
    desk.json_in("demo", &["item", "archive", "S-2", "--json"]);
    let before = desk.contents("demo");

    let (stdout, stderr) = desk.done(&["boards", "delete", "demo", "--yes"]);

    assert!(!stderr.contains("CANNOT"), "{stderr}");
    let backups = desk.backups();
    assert_eq!(backups.len(), 2, "{backups:?}");
    let path = desk.path("backups").join(&backups[1]);
    let path = path.to_str().expect("utf-8");
    assert!(stdout.contains(&format!("backup: {path}\n")), "{stdout}");
    let restore = format!("herdr-scrum restore --from '{path}' --as-slug demo\n");
    assert!(stdout.contains(&restore), "{stdout}");
    assert_eq!(desk.boards(), ["demo-2"]);

    desk.done(&["restore", "--from", path, "--as-slug", "demo"]);
    // It was the last board, so even the ids are the same as before.
    assert_eq!(desk.contents("demo"), before);
}

#[test]
fn a_board_without_items_can_be_restored_as_well() {
    let desk = Desk::with_backup_dir();
    fs::create_dir(desk.path("empty")).expect("project dir");
    desk.json_in("empty", &["sprint", "start", "--name", "s1", "--json"]);
    desk.json_in("empty", &["boards", "goal", "set", "win", "--json"]);
    let before = desk.contents("empty");

    let (stdout, _) = desk.done(&["boards", "delete", "empty", "--yes", "--json"]);

    let deleted: Value = serde_json::from_str(&stdout).expect("json");
    let backup = deleted["backup"].as_str().expect("a backup");
    desk.done(&["restore", "--from", backup, "--as-slug", "empty"]);
    assert_eq!(desk.contents("empty"), before);
}

#[test]
fn the_automatic_backups_go_too_if_asked_but_not_those_of_other_boards() {
    let desk = Desk::with_backup_dir();
    fs::create_dir(desk.path("backups")).expect("backup dir");
    let others = [
        "board-demo-2-20260101-000000.json",
        "board-demo-notes.json",
        "notes.txt",
    ];
    let own = ["20260101-000000", "20260102-000000"].map(|at| format!("board-demo-{at}.json"));
    for name in others.into_iter().chain(own.iter().map(String::as_str)) {
        fs::write(desk.path("backups").join(name), "{}").expect("write");
    }
    let args = ["boards", "delete", "demo", "--with-backups"];

    // Nothing happens to them before the confirmation.
    let refused = desk.refused(&args);
    assert!(refused.contains("2 automatic backups"), "{refused}");
    assert!(refused.contains("CANNOT be restored"), "{refused}");
    assert_eq!(desk.backups().len(), 5);

    let (stdout, _) = desk.done(&[args.as_slice(), &["--yes"]].concat());
    assert!(stdout.contains("deleted 2 automatic backups"), "{stdout}");
    assert_eq!(desk.backups(), others);
    assert_eq!(desk.boards(), ["demo-2"]);
}

#[test]
fn with_backups_does_not_need_a_directory_for_them() {
    // Set but never used, and not set at all.
    for desk in [Desk::with_backup_dir(), Desk::new()] {
        let args = ["boards", "delete", "demo", "--with-backups", "--yes"];
        desk.done(&args);
        assert_eq!(desk.boards(), ["demo-2"]);
        assert!(!desk.path("backups").exists());
    }
}

#[test]
fn a_board_stays_if_its_backup_cannot_be_written() {
    let desk = Desk::with_backup_dir();
    fs::write(desk.path("backups"), "not a directory").expect("obstacle");
    let error = desk.refused(&["boards", "delete", "demo", "--yes"]);
    assert!(error.contains("create backup dir"), "{error}");
    assert_eq!(desk.boards(), ["demo-2", "demo"]);

    // The other commands go on with the defaults, which have no directory.
    desk.configure("[backup]\ndirectory = \"/backups\"\n");
    let error = desk.refused(&["boards", "delete", "demo", "--yes"]);
    assert!(error.contains("nothing was deleted"), "{error}");
    assert_eq!(desk.boards(), ["demo-2", "demo"]);
}

#[test]
fn a_board_stays_while_somebody_works_on_its_items() {
    let desk = Desk::with_backup_dir();
    let (herdr, log) = fake_herdr(desk.root.path());
    let project = desk.path("demo");
    let link = ["item", "link", "S-1", "--agent", "claude", "--json"];
    desk.json_in("demo", &link);
    desk.json_in("demo", &["item", "new", "second", "--json"]);
    walk_to_review(&desk.path("state"), &desk.path("config"), &project, "S-2");
    let review = [
        "item", "review", "start", "S-2", "--agent", "claude", "--json",
    ];
    scrum_json_with_fake(
        &desk.path("state"),
        &desk.path("config"),
        &project,
        &herdr,
        &log,
        None,
        &review,
    );

    for more in [[].as_slice(), &["--yes"], &["--yes", "--with-backups"]] {
        let error = desk.refused(&[&["boards", "delete", "demo"], more].concat());
        assert!(error.contains("S-1: linked to claude"), "{error}");
        assert!(error.contains("S-2: being reviewed by "), "{error}");
        assert!(error.contains("`item review cancel`"), "{error}");
    }
    assert_eq!(desk.boards(), ["demo-2", "demo"]);
    assert_eq!(desk.backups(), [""; 0]);

    desk.done(&["--board", "demo", "item", "unlink", "S-1"]);
    desk.done(&["--board", "demo", "item", "review", "cancel", "S-2"]);
    desk.done(&["boards", "delete", "demo", "--yes"]);
    assert_eq!(desk.boards(), ["demo-2"]);
}
