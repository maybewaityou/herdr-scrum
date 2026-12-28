//! Commands whose output nobody reads, as with `herdr-scrum ... | head -1`, or whose output
//! cannot be written: they do their work to the end all the same.

use std::fs;
use std::io::{Write, pipe};
use std::process::{Command, Output, Stdio};

use crate::auto_review::{Board, CHECKS};
use crate::common::{fake_planner, in_terminal, list_agent, open_terminal, wait_until};

/// The end of a pipe whose reader is gone.
pub fn nobody() -> Stdio {
    let (reader, writer) = pipe().expect("a pipe");
    drop(reader);
    Stdio::from(writer)
}

/// A terminal that is gone. Writing to it fails for another reason than a missing reader.
fn broken() -> Stdio {
    let (user, mut program) = open_terminal();
    drop(user);
    // A program that another test is just starting has the end of the user for a moment.
    wait_until("the terminal is gone", || program.write(b"x").is_err());
    Stdio::from(program)
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn board() -> Board {
    let board = Board::new("");
    board.ok(&["item", "new", "another one"]);
    board
}

#[test]
fn commands_succeed_without_a_reader() {
    let board = board();
    for args in [
        &["doctor"][..],
        &["boards"],
        &["boards", "--json"],
        &["item", "list"],
        &["item", "list", "--json"],
        &["item", "show", "S-1"],
        &["item", "show", "S-1", "--json"],
        &["standup"],
        &["export"],
        &["export", "--format", "json"],
        &["backup"],
        &["sync"],
        &["sync", "--json"],
    ] {
        let mut command = board.command(args);
        let output = command.stdout(nobody()).output().expect("run");
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert_eq!(stderr(&output), "", "{args:?}");

        command.stdout(nobody()).stderr(nobody());
        let status = command.status().expect("run");
        assert!(status.success(), "{args:?}: {status}");
    }
}

#[test]
fn head_gets_the_first_line_and_nothing_else() {
    let board = board();
    for (args, first) in [
        ("doctor", "herdr-scrum "),
        ("doctor 2>&1", "herdr-scrum "),
        ("item list --json", "["),
        ("item list --json 2>&1", "["),
    ] {
        // Not every `sh` can tell how the first command of a pipe has ended.
        let script = format!("{{ \"$0\" {args}; echo $? > ../code; }} | head -1");
        let scrum = board.command(&[]);
        let mut shell = Command::new("sh");
        shell.args(["-c", &script]).arg(scrum.get_program());
        shell.current_dir(&board.project);
        for (name, value) in scrum.get_envs() {
            match value {
                Some(value) => shell.env(name, value),
                None => shell.env_remove(name),
            };
        }
        let output = shell.output().expect("run");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(stdout.lines().count(), 1, "{args}: {stdout}");
        assert!(stdout.starts_with(first), "{args}: {stdout}");
        assert_eq!(stderr(&output), "", "{args}");
        let code = fs::read_to_string(board.temp.path().join("code")).expect("the exit code");
        assert_eq!(code, "0\n", "{args}");
    }
}

#[test]
fn a_command_that_fails_says_so_without_a_reader() {
    let board = Board::new(CHECKS);
    for args in [
        &["item", "show", "S-9"][..],
        &["item", "move", "S-1", "done"],
        // It prints a lot before it fails.
        &["item", "check", "S-1"],
    ] {
        if args[1] == "check" {
            board.report();
        }
        let mut command = board.command(args);
        command.stdout(nobody()).stderr(nobody());
        let status = command.status().expect("run");
        assert_eq!(status.code(), Some(1), "{args:?}");
    }
    let ran = fs::read_to_string(board.temp.path().join("ran")).expect("the checks ran");
    assert_eq!(ran, "lint\ntest\n");
}

#[test]
fn output_that_cannot_be_written_is_an_error_after_the_work() {
    let board = board();
    let mut export = board.command(&["export"]);
    let output = export.stdout(broken()).output().expect("run");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let error = stderr(&output);
    let expected = "Error: the command did its work, but its output is incomplete";
    assert!(error.starts_with(expected), "{error}");
    assert!(error.contains("could not write to stdout"), "{error}");

    let mut show = board.command(&["item", "show", "S-9"]);
    let output = show.stdout(broken()).output().expect("run");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let error = stderr(&output);
    assert!(error.contains("Error: item not found: S-9"), "{error}");
    assert!(!error.contains("did its work"), "{error}");

    for json in [&[][..], &["--json"]] {
        let new = [&["item", "new", "made all the same"], json].concat();
        let mut new = board.command(&new);
        new.stdout(broken()).stderr(broken());
        assert_eq!(new.status().expect("run").code(), Some(1));
    }
    let list = board.ok(&["item", "list"]);
    assert_eq!(list.matches("made all the same").count(), 2, "{list}");
}

/// It has no end of its own, and `sync --watch | head` would never return.
#[test]
fn a_watcher_without_a_reader_ends_after_its_round() {
    let board = board();
    list_agent(&board.log, "dev", crate::auto_review::PANE, "blocked");
    let watch = ["sync", "--watch", "--interval", "1s", "--polls", "20"];
    let mut watch = board.command(&watch);
    let status = watch.stdout(nobody()).status().expect("run");
    assert!(status.success(), "{status}");
    assert_eq!(board.show()["item"]["status"], "blocked");
    let log = fs::read_to_string(&board.log).expect("log");
    let polls = log.lines().filter(|line| *line == "agent list").count();
    assert_eq!(polls, 1, "{log}");
}

/// The human could not see the question, and the command would wait for the answer.
#[test]
fn nothing_is_asked_without_a_reader() {
    let board = Board::new("");
    board.configure(&fake_planner(board.temp.path(), r#"{"points": 5}"#));
    let (_user, terminal) = open_terminal();
    let mut refine = in_terminal(board.command(&["item", "refine", "S-1"]), &terminal);
    refine.stdout(nobody()).stderr(Stdio::piped());
    let output = refine.output().expect("run");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stderr(&output), "asking the planner to refine S-1…\n");
    assert!(board.show()["item"]["points"].is_null());
}
