//! What the human wrote in their editor is not lost before it is saved.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::common::*;

/// Coming back from the editor, the board asks where the cursor is.
const CURSOR: &str = "\x1b[1;1R";

/// A board with S-1, and an editor that is a script.
struct Desk {
    root: tempfile::TempDir,
}

impl Desk {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let desk = Self { root };
        fs::create_dir_all(desk.path("project")).expect("project dir");
        desk.json(&["item", "new", "first", "--priority", "2", "--json"]);
        desk
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn json(&self, args: &[&str]) -> serde_json::Value {
        let (state, config) = (self.path("state"), self.path("config"));
        scrum_json(&state, &config, &self.path("project"), args)
    }

    fn item(&self) -> serde_json::Value {
        self.json(&["item", "show", "S-1", "--json"])["item"].clone()
    }

    /// The command with `editor` as the body of the editor, which finds the file in `$1`.
    /// A copy of what it was given goes to `seen`.
    fn command(&self, args: &[&str], editor: &str) -> Command {
        let seen = self.path("seen");
        write_script(
            self.path("editor"),
            format!("#!/bin/sh\ncp \"$1\" '{}'\n{editor}\n", seen.display()),
        );
        let mut command = herdr_scrum();
        command
            .args(args)
            .current_dir(self.path("project"))
            .env("HERDR_PLUGIN_STATE_DIR", self.path("state"))
            .env("HERDR_PLUGIN_CONFIG_DIR", self.path("config"))
            .env("HERDR_BIN_PATH", "/nonexistent/herdr")
            // Set but empty, which is the same as not set.
            .env("VISUAL", "")
            .env("EDITOR", self.path("editor"))
            .env_remove("HERDR_PANE_ID")
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON");
        command
    }

    fn edit(&self, editor: &str) -> Output {
        self.command(&["item", "edit", "S-1", "--json"], editor)
            .output()
            .expect("run edit")
    }

    fn seen(&self) -> String {
        fs::read_to_string(self.path("seen")).expect("the editor was opened")
    }

    /// The directories of the texts that are not saved.
    fn unsaved(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(self.path("state/unsaved")) else {
            return Vec::new();
        };
        entries.map(|entry| entry.expect("entry").path()).collect()
    }

    fn kept_item(&self) -> PathBuf {
        self.path("state/unsaved/project-S-1/S-1.md")
    }
}

/// Shell code that changes the file with `sed`.
fn sed(script: &str) -> String {
    format!("sed '{script}' \"$1\" > \"$1.x\" && mv \"$1.x\" \"$1\"")
}

/// Shell code that writes a description, and changes the file with `sed` as well.
fn describe(script: &str) -> String {
    sed(&format!(
        "{script}\ns/^# Description$/&\\\nWritten with care./"
    ))
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

#[test]
fn an_item_that_cannot_be_saved_is_edited_further() {
    for (mistake, reason) in [
        (
            "s/^priority: .*/priority: high/",
            "priority must be a number from 1 to 5, not \"high\"",
        ),
        ("s/^title: .*/title:/", "title must not be empty"),
        (
            "s/^due_on:.*/due_on: soon/",
            "due_on must be a date like 2026-12-31, not \"soon\"",
        ),
    ] {
        let desk = Desk::new();
        let output = desk.edit(&describe(mistake));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{stderr}");
        assert!(stderr.contains(reason), "{stderr}");
        let path = desk.kept_item();
        assert!(stderr.contains(&path.display().to_string()), "{stderr}");
        assert!(stderr.contains("`item edit S-1` goes on"), "{stderr}");
        assert!(read(&path).contains("Written with care."));
        assert_eq!(desk.item()["title"], "first");

        // Correct only what is wrong.
        let correct =
            "s/^priority: .*/priority: 1/;s/^title:.*/title: better/;s/^due_on:.*/due_on:/";
        let output = desk.edit(&sed(correct));
        assert!(output.status.success(), "{output:?}");
        let seen = desk.seen();
        assert!(
            seen.starts_with(&format!(
                "<!-- herdr-scrum: S-1 was not saved: {reason} -->\n"
            )),
            "{seen}"
        );
        let item = desk.item();
        assert_eq!(item["title"], "better");
        assert_eq!(item["priority"], 1);
        assert_eq!(item["description"], "Written with care.");
        assert_eq!(desk.unsaved(), [] as [PathBuf; 0]);
    }
}

/// Shell code that changes the item from another process while the editor is open.
fn meanwhile(args: &str) -> String {
    let program = env!("CARGO_BIN_EXE_herdr-scrum");
    format!("'{program}' item edit S-1 {args} > /dev/null || exit 9")
}

#[test]
fn what_others_change_while_an_item_is_edited_stays() {
    let desk = Desk::new();
    let others = meanwhile("--points 5 --accept Agreed.");
    let output = desk.edit(&format!("{others}\n{}", sed("s/^title: .*/title: better/")));
    assert!(output.status.success(), "{output:?}");
    let item = desk.item();
    assert_eq!(item["title"], "better");
    assert_eq!(item["points"], 5);
    assert_eq!(item["acceptance"], "Agreed.");
    assert_eq!(desk.unsaved(), [] as [PathBuf; 0]);
}

#[test]
fn a_field_that_others_have_changed_as_well_is_not_replaced_unasked() {
    let desk = Desk::new();
    let others = meanwhile("--points 5 --accept Agreed.");
    let mine = describe("s/^points:.*/points: 8/");
    let output = desk.edit(&format!("{others}\n{mine}"));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    let problem = "S-1 was not saved: changed on the board in the meantime: points";
    assert!(stderr.contains(&format!("{problem}\n")), "{stderr}");
    let item = desk.item();
    assert_eq!(
        (&item["points"], &item["acceptance"]),
        (&5.into(), &"Agreed.".into())
    );
    assert!(item["description"].is_null(), "nothing is saved: {item}");
    let kept = read(&desk.kept_item());
    assert!(kept.contains("\npoints: 8\n"), "{kept}");
    assert!(kept.contains("Written with care."), "{kept}");

    // What the human has not been told yet is not replaced either.
    let output = desk.edit(&meanwhile("--points 3"));
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(desk.item()["points"], 3);

    // They have been told now, and decide by saving the text as it is.
    let output = desk.edit("");
    assert!(output.status.success(), "{output:?}");
    let seen = desk.seen();
    assert!(seen.contains(problem), "{seen}");
    let notice = "S-1 has changed on the board since you started: points, acceptance. Saving \
                  replaces that if you have changed the same field, and keeps it otherwise.";
    assert!(seen.contains(notice), "{seen}");
    let item = desk.item();
    assert_eq!(item["points"], 8);
    assert_eq!(item["description"], "Written with care.");
    assert_eq!(item["acceptance"], "Agreed.");
    assert_eq!(desk.unsaved(), [] as [PathBuf; 0]);
}

#[test]
fn an_item_survives_an_editor_that_fails() {
    let desk = Desk::new();
    let output = desk.edit(&format!("{}\nexit 3", describe("")));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("exit status: 3"), "{stderr}");
    assert!(stderr.contains("S-1.md"), "{stderr}");
    assert!(desk.item()["description"].is_null(), "not saved");

    let output = desk.edit("");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(desk.item()["description"], "Written with care.");
    assert_eq!(desk.unsaved(), [] as [PathBuf; 0]);

    // Nothing was written this time, so the next edit starts from the item.
    let output = desk.edit("exit 3");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("exit status: 3"), "{stderr}");
    assert!(!stderr.contains("kept"), "{stderr}");
    assert_eq!(desk.unsaved(), [] as [PathBuf; 0]);
}

#[test]
fn the_board_goes_on_from_an_item_that_was_not_saved() {
    let desk = Desk::new();
    // Enter opens the full details, which have room for all of it.
    let board = |editor: &str| {
        let keys = format!("e{CURSOR}\r\x03");
        run_in_terminal(desk.command(&["board"], editor), &keys)
    };
    let output = board(&describe("s/^priority: .*/priority: high/"));
    for part in [
        "S-1 not saved (e continues",
        "priority must be a number from 1 to 5, not \"high\"",
        "Unsaved Text",
    ] {
        assert!(output.contains(part), "{part}: {output}");
    }
    assert!(read(&desk.kept_item()).contains("Written with care."));

    board(&sed("s/^priority: .*/priority: 1/"));
    assert!(desk.seen().contains("priority must be a number"));
    assert_eq!(desk.item()["description"], "Written with care.");
    assert_eq!(desk.unsaved(), [] as [PathBuf; 0]);
}

#[test]
fn a_form_keeps_what_an_editor_that_failed_left() {
    let desk = Desk::new();
    // Enter on the description, the seventh field after the title, opens the editor. The
    // second time it opens with what the first one left.
    let editor = "echo again >> \"$1\"\nexit 3";
    let keys = format!("nWalrus\t\t\t\t\t\t\t\r{CURSOR}\r{CURSOR}\x03");
    let output = run_in_terminal(desk.command(&["board"], editor), &keys);
    assert!(output.contains("your text is in the form"), "{output}");
    assert_eq!(desk.seen(), "again");
}

#[test]
fn a_retrospective_is_edited_further_without_another_draft() {
    let desk = Desk::new();
    let reply = r#"{"went_well":["S-1 shipped"],"to_improve":[],"actions":[]}"#;
    let planner = fake_planner(desk.root.path(), reply);
    write_config(&desk.path("config"), &planner);
    desk.json(&["sprint", "start", "--name", "s1", "--days", "7", "--json"]);
    let document = desk.path("retro.md");
    let args = [
        "retro",
        "write",
        "--draft",
        "--out",
        document.to_str().unwrap(),
    ];
    let write = |editor: &str, keys: &str| try_in_terminal(desk.command(&args, editor), keys);

    let (status, output) = write(&format!("{}\nexit 3", sed("s/shipped/shipped early/")), "");
    assert!(!status.success(), "{output}");
    assert!(output.contains("exit status: 3"), "{output}");
    assert!(output.contains("retro write --draft` goes on"), "{output}");
    let [kept] = &desk.unsaved()[..] else {
        panic!("{:?}", desk.unsaved());
    };
    assert!(output.contains(&kept.display().to_string()), "{output}");

    // The planner is not needed any more. A no keeps the notes as well.
    fs::remove_file(desk.path("fake-planner")).expect("remove the planner");
    let (status, output) = write(&sed("s/early/on time/"), "n\n");
    assert!(status.success(), "{output}");
    assert!(desk.seen().contains("- S-1 shipped early\n"));
    assert!(!document.exists());

    // So does a document that cannot be written.
    let (status, output) = write("mkdir ../retro.md", "y\n");
    assert!(!status.success(), "{output}");
    fs::remove_dir(&document).expect("remove the obstacle");

    let (status, output) = write("", "y\n");
    assert!(status.success(), "{output}");
    assert!(read(&document).contains("- S-1 shipped on time\n"));
    assert_eq!(desk.unsaved(), [] as [PathBuf; 0]);
}
