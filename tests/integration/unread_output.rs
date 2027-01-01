//! Commands whose output nobody reads, as with `herdr-scrum ... | head -1`, or whose output
//! cannot be written: they do their work to the end all the same.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write, pipe};
use std::process::{Output, Stdio};

use crate::auto_review::{Board, CHECKS};
use crate::common::{fake_planner, in_terminal, list_agent, open_terminal, start, wait_until};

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
    // What the setup asked Herdr is no poll of a watcher.
    fs::write(&board.log, "").expect("forget the calls of the setup");
    board
}

#[test]
fn commands_succeed_without_a_reader() {
    let board = board();
    for args in [
        &["doctor"][..],
        &["config", "list"],
        &["config", "list", "--json"],
        &["config", "template"],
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
        ("config template", "# The settings of herdr-scrum "),
        ("item list --json", "["),
        ("item list --json 2>&1", "["),
    ] {
        // Not every `sh` can tell how the first command of a pipe has ended.
        let script = format!("{{ \"$0\" {args}; echo $? > ../code; }} | head -1");
        let scrum = board.command(&[]);
        let mut shell = start("sh");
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
    assert_eq!(polls(&board), 1);
}

/// How often watchers have read the agents.
fn polls(board: &Board) -> usize {
    let log = fs::read_to_string(&board.log).unwrap_or_default();
    log.lines().filter(|line| *line == "agent list").count()
}

/// Nothing happens on the board, so that nothing is printed either.
#[test]
fn a_watcher_ends_when_its_reader_leaves() {
    for json in [&[][..], &["--json"]] {
        let board = board();
        // Longer than this test waits, but a watcher that stays does not do so forever.
        let watch = ["sync", "--watch", "--interval", "2m", "--polls", "2"];
        let mut watch = board.command(&[&watch, json].concat());
        let mut watch = watch.stdout(Stdio::piped()).spawn().expect("run");
        let mut reader = BufReader::new(watch.stdout.take().expect("stdout"));
        if json.is_empty() {
            let mut first = String::new();
            reader.read_line(&mut first).expect("the first line");
            assert!(first.starts_with("watching demo every "), "{first}");
        }
        wait_until("the first poll", || polls(&board) == 1);
        drop(reader);
        wait_until("the watcher ends", || {
            watch.try_wait().expect("ask for its end").is_some()
        });
        let status = watch.wait().expect("its end");
        assert!(status.success(), "{status}");
        assert_eq!(polls(&board), 1, "{json:?}");
    }
}

#[test]
fn a_watcher_goes_on_in_a_terminal_a_file_and_dev_null() {
    let board = board();
    let (_user, terminal) = open_terminal();
    let file = File::create(board.temp.path().join("watched")).expect("a file");
    let watch = ["sync", "--watch", "--interval", "1s", "--polls", "2"];
    let outputs = [Stdio::from(terminal), Stdio::from(file), Stdio::null()];
    let watchers = outputs.map(|output| {
        let mut watch = board.command(&watch);
        watch.stdout(output).spawn().expect("run")
    });
    for mut watcher in watchers {
        let status = watcher.wait().expect("its end");
        assert!(status.success(), "{status}");
    }
    assert_eq!(polls(&board), 6);
}

/// A board whose planner proposes 5 points for S-1.
fn board_to_refine() -> Board {
    let board = Board::new("");
    board.configure(&fake_planner(board.temp.path(), r#"{"points": 5}"#));
    board
}

const QUESTION: &str = "apply this refinement? [y/N] ";

/// The human sees the question, whatever becomes of the proposal.
#[test]
fn a_refinement_is_confirmed_with_its_output_in_a_pipe() {
    for (answer, points) in [("y\n", Some(5)), ("n\n", None)] {
        for is_read in [true, false] {
            let board = board_to_refine();
            let (mut user, terminal) = open_terminal();
            let (mut reader, writer) = pipe().expect("a pipe");
            let mut refine = in_terminal(board.command(&["item", "refine", "S-1"]), &terminal);
            refine.stdout(if is_read { writer.into() } else { nobody() });
            let mut running = refine.spawn().expect("run");
            // Both keep the terminal and the pipe open.
            drop((refine, terminal));

            user.write_all(answer.as_bytes()).expect("answer");
            // On Linux the end of a terminal is an error.
            let mut shown = Vec::new();
            let _ = user.read_to_end(&mut shown);
            let shown = String::from_utf8_lossy(&shown);
            assert!(running.wait().expect("its end").success(), "{shown}");
            assert!(shown.contains(QUESTION), "{shown}");
            assert_eq!(board.show()["item"]["points"].as_u64(), points, "{shown}");

            if is_read {
                let mut printed = String::new();
                reader.read_to_string(&mut printed).expect("the output");
                assert!(printed.contains("- → 5\n"), "{printed}");
                assert!(!printed.contains(QUESTION), "{printed}");
            }
        }
    }
}

/// The human could not see the question, or not answer it.
#[test]
fn nothing_is_asked_without_a_terminal() {
    let board = board_to_refine();
    let (mut user, mut terminal) = open_terminal();
    // If it asks all the same, this test fails, but does not wait forever.
    user.write_all(b"y\n").expect("answer");
    let handle = || Stdio::from(terminal.try_clone().expect("clone the terminal"));
    for (stdin, stderr) in [(handle(), Stdio::piped()), (Stdio::null(), handle())] {
        let mut refine = board.command(&["item", "refine", "S-1"]);
        let output = refine.stdin(stdin).stderr(stderr).output().expect("run");
        assert!(output.status.success(), "{output:?}");
        let printed = String::from_utf8_lossy(&output.stdout);
        assert!(printed.contains("not applied; "), "{output:?}");
        assert!(!self::stderr(&output).contains(QUESTION), "{output:?}");
        assert!(board.show()["item"]["points"].is_null());
    }
    // Once the terminal is closed, macOS drops what nobody has read yet.
    terminal.write_all(b"\nthe end\n").expect("mark the end");
    let shown = BufReader::new(user)
        .lines()
        .map(|line| line.expect("a line"));
    let shown: Vec<_> = shown.take_while(|line| !line.contains("the end")).collect();
    let shown = shown.join("\n");
    assert!(shown.contains("asking the planner"), "{shown}");
    assert!(!shown.contains(QUESTION), "{shown}");
}
