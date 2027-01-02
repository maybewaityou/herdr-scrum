//! Texts of several lines that are written on the board itself, in a real terminal.

use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use crate::common::write_script;
use crate::mouse::click;
use crate::prompt_on_the_board;
use crate::screen::Screen;

/// A new item, with the Text Box for its description.
fn open_description(board: &mut Screen) {
    board.send("n");
    board.wait_to_see("New item");
    let field = click(board, "Description");
    board.send(&field);
    board.wait_to_see("[ Done ]");
}

/// Whether a file in `dir` or in a directory there has this `text`. The board writes each of them
/// under another name first, and a crash before it gets its own leaves the one from before: a test
/// that ends the board must not take the new one for saved.
fn is_kept(dir: &Path, text: &str) -> bool {
    let mut files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    files.any(|file| {
        let path = file.path();
        let has_text = || std::fs::read_to_string(&path).is_ok_and(|it| it.contains(text));
        is_kept(&path, text) || path.extension().is_none_or(|it| it != "new") && has_text()
    })
}

/// What a finger and the keyboard on the screen send, and nothing else.
#[test]
fn a_reason_that_was_written_with_taps_alone_reaches_the_agent() {
    let mut board = prompt_on_the_board::board();
    for status in ["ready", "in-progress", "review"] {
        board.scrum(&["item", "move", "S-1", status, "--json"]);
    }
    // On the way through Ready it has lost its agent.
    prompt_on_the_board::link_agent(&board);
    board.wait_to_see("Review (1)");
    // The selection has stayed in the column that the item was in. The card may still be on its way
    // to this one, where no click hits it.
    let column = click(&board, "Review (1)");
    board.send(&column);
    board.wait_to_see("▸ S-1");
    board.send("w");
    board.wait_to_see("Rework S-1");
    let reason = click(&board, "(empty");
    board.send(&reason);
    board.wait_to_see("[ Done ]");
    board.send("没有有测试\r看日志");
    board.wait_to_see("看 日 志");
    // One character too many in the line above.
    let test = click(&board, "测");
    board.send(&format!("{test}\x7f"));
    board.wait_to_see("没 有 测 试");
    let done = click(&board, "[ Done ]");
    board.send(&done);
    board.wait_until("closed", |shown| !shown.contains("[ Done ]"));
    let send = click(&board, "[ Return for rework ]");
    board.send(&send.repeat(2));
    board.wait_until("sent", |shown| !shown.contains("[ Return for rework ]"));
    board.wait_to_see("In Progress (1)");

    let shown = board.scrum(&["item", "show", "S-1", "--json"]);
    let events = shown["events"].as_array().expect("events");
    let reason = |event: &serde_json::Value| {
        let note = event["note"].as_str().unwrap_or_default();
        note.contains("没有测试\n看日志")
    };
    assert!(events.iter().any(reason), "{shown}");
    let log = std::fs::read_to_string(board.herdr_log()).expect("log");
    assert!(log.contains("agent prompt dev "), "{log}");
}

#[test]
fn a_message_that_was_written_with_taps_alone_reaches_the_agent() {
    let mut board = prompt_on_the_board::board();
    board.send("p");
    board.wait_to_see("Message:");
    let input = click(&board, "Message:");
    board.send(&input);
    board.wait_to_see("[ Done ]");
    board.send("heello\ragain");
    board.wait_to_see("again");
    // One letter too many in the line above.
    let letter = click(&board, "ello");
    board.send(&format!("{letter}\x7f"));
    board.wait_to_see("hello");
    let done = click(&board, "[ Done ]");
    board.send(&done);
    board.wait_to_see("again_");
    // The hint for Done was where this one is now, and right after that a click still belongs to it.
    sleep(Duration::from_millis(450));
    let send = click(&board, "⏎ Send");
    board.send(&send);
    board.wait_to_see("Send this message to the agent of S-1?");
    sleep(Duration::from_millis(450));
    let yes = click(&board, "[ Send ]");
    board.send(&yes);
    board.wait_to_see("sent 11 chars to dev (S-1)");
    let log = std::fs::read_to_string(board.herdr_log()).expect("log");
    assert!(log.contains("agent prompt dev hello\nagain"), "{log}");
}

#[test]
fn a_text_that_was_being_written_is_still_there_after_a_crash() {
    let mut board = Screen::open("[ui]\nrefresh_secs = 300\n");
    board.wait_to_see("▸ S-1");
    open_description(&mut board);
    board.send("first line\r");
    board.send("\x1b[200~and a\rpaste\x1b[201~");
    board.wait_to_see("paste");
    // The first characters are saved at once, and the rest a second later.
    let unsaved = board.root().join("state/unsaved");
    board.wait_until("saved", |_| is_kept(&unsaved, "first line\\nand a\\npaste"));

    let mut board = board.crash_and_open_again();
    board.wait_to_see("▸ S-1");
    open_description(&mut board);
    board.wait_to_see("first line");
    let shown = board.shown();
    assert!(
        shown.contains("and a") && shown.contains("paste"),
        "{shown}"
    );
}

/// Open the form for S-1 as a finger does, which answers a question only once it can be read.
fn edit_on_the_board(board: &mut Screen) {
    board.wait_to_see("▸ S-1");
    let edit = click(board, "e Edit");
    board.send(&edit);
    board.wait_to_see("[ Edit on the board ]");
    sleep(Duration::from_millis(450));
    let on_board = click(board, "[ Edit on the board ]");
    board.send(&on_board);
    board.wait_to_see("[ Save ]");
}

#[test]
fn an_item_that_was_being_edited_on_the_board_is_finished_after_a_crash() {
    let mut board = Screen::open("[ui]\nrefresh_secs = 300\n");
    let before = board.scrum(&["item", "show", "S-1", "--json"]);
    edit_on_the_board(&mut board);
    let field = click(&board, "Description");
    board.send(&field);
    board.wait_to_see("[ Done ]");
    board.send("第一行\rsecond line");
    let unsaved = board.root().join("state/unsaved");
    let written = "第一行\nsecond line";
    board.wait_until("saved", |_| is_kept(&unsaved, written));

    let mut board = board.crash_and_open_again();
    edit_on_the_board(&mut board);
    board.wait_to_see("(2 lines)");
    let title = click(&board, "Title");
    board.send(&format!("{title}!"));
    board.wait_to_see("!");
    let save = click(&board, "[ Save ]");
    board.send(&save.repeat(2));
    board.wait_until("closed", |shown| !shown.contains("[ Save ]"));

    let after = board.scrum(&["item", "show", "S-1", "--json"]);
    let (before, after) = (&before["item"], &after["item"]);
    let title = before["title"].as_str().expect("a title");
    assert_eq!(after["title"], format!("{title}!"));
    assert_eq!(after["description"], "第一行\nsecond line");
    for same in ["priority", "points", "labels", "acceptance", "status"] {
        assert_eq!(after[same], before[same], "{same}");
    }
    assert!(!is_kept(&unsaved, written), "nothing is left to save");
}

/// The planner does not wait for the human to be done, and the board may end before they are.
#[test]
fn a_draft_that_arrives_while_the_notes_are_written_survives_a_crash() {
    // It is done once the test says so, or after 10 seconds.
    let planner = r#"n=0; until [ -e go ] || [ $n = 200 ]; do n=$((n + 1)); sleep 0.05; done
        echo '{"went_well":["S-1 shipped"],"to_improve":[],"actions":[]}'"#;
    let mut board = Screen::open(&format!(
        "[ui]\nrefresh_secs = 300\n\
         [sprint_planner]\ncommand = \"sh\"\nargs = [\"-c\", '''{planner}''', \"planner\"]\n"
    ));
    board.scrum(&["sprint", "start", "--name", "s1", "--days", "7", "--json"]);
    board.wait_to_see("▸ S-1");
    board.send("T");
    board.wait_to_see("Retrospective · s1");
    board.send("d");
    board.wait_to_see("the planner is drafting");
    let edit = click(&board, "Edit");
    board.send(&edit);
    board.wait_to_see("[ Done ]");
    board.send("mine");
    board.wait_to_see("- mine");
    std::fs::write(board.root().join("project/go"), "").expect("let the planner finish");
    let unsaved = board.root().join("state/unsaved");
    let both = "- mine\\n- S-1 shipped\\n";
    board.wait_until("saved", |_| is_kept(&unsaved, both));

    let mut board = board.crash_and_open_again();
    board.wait_to_see("▸ S-1");
    board.send("T");
    board.wait_to_see("- S-1 shipped");
    let shown = board.shown();
    assert_eq!(shown.matches("- S-1 shipped").count(), 1, "{shown}");
    assert!(shown.contains("- mine"), "{shown}");

    // Without a document there is nothing to go back to.
    board.send("x");
    board.wait_to_see("Discard these notes?");
    board.send("y");
    board.wait_to_see("your notes are discarded");
    board.wait_until("gone", |_| !is_kept(&unsaved, "mine"));
}

/// The board waits for the editor, but not the planner for the board.
#[test]
fn a_draft_that_arrives_while_the_editor_is_open_survives_a_crash() {
    let wait = "n=0; until [ -e go ] || [ $n = 200 ]; do n=$((n + 1)); sleep 0.05; done";
    let answer = r#"{"went_well":["S-1 shipped"],"to_improve":[],"actions":[]}"#;
    let mut board = Screen::open(&format!(
        "[ui]\nrefresh_secs = 300\n\
         [sprint_planner]\ncommand = \"sh\"\n\
         args = [\"-c\", '''{wait}; echo '{answer}' ''', \"planner\"]\n"
    ));
    // It goes on until the board ends, or for 30 seconds.
    let (opened, closed) = (board.edited.clone(), board.root().join("closed"));
    let editor = format!(
        "#!/bin/sh\ntouch '{}'\nsleep 30\ntouch '{}'\n",
        opened.display(),
        closed.display()
    );
    write_script(board.root().join("editor"), editor);
    board.scrum(&["sprint", "start", "--name", "s1", "--days", "7", "--json"]);
    board.wait_to_see("▸ S-1");
    board.send("T");
    board.wait_to_see("Retrospective · s1");
    board.send("d");
    board.wait_to_see("the planner is drafting");
    board.send("e");
    board.wait_until("the editor opens", |_| opened.exists());
    std::fs::write(board.root().join("project/go"), "").expect("let the planner finish");
    let unsaved = board.root().join("state/unsaved");
    board.wait_until("saved", |_| is_kept(&unsaved, "- S-1 shipped\\n"));
    assert!(!closed.exists(), "the editor is still open");

    let mut board = board.crash_and_open_again();
    board.wait_to_see("▸ S-1");
    board.send("T");
    board.wait_to_see("- S-1 shipped");
    let shown = board.shown();
    assert_eq!(shown.matches("- S-1 shipped").count(), 1, "{shown}");
}

/// The notes of a Retrospective are in no form, and they stay until they are in the document.
#[test]
fn notes_that_were_written_with_taps_survive_a_crash_and_reach_the_document() {
    let mut board = Screen::open("[ui]\nrefresh_secs = 300\n");
    board.scrum(&["sprint", "start", "--name", "s1", "--days", "7", "--json"]);
    board.wait_to_see("▸ S-1");
    let open = |board: &mut Screen| {
        board.send("T");
        board.wait_to_see("Retrospective · s1");
    };
    let edit = |board: &mut Screen| {
        let hint = click(board, "Edit");
        board.send(&hint);
        board.wait_to_see("[ Done ]");
    };
    open(&mut board);
    edit(&mut board);
    board.send("shipped\r- tested\r- x\x7f");
    board.wait_to_see("- tested");
    let unsaved = board.root().join("state/unsaved");
    board.wait_until("saved", |_| is_kept(&unsaved, "- shipped\\n- tested"));

    let mut board = board.crash_and_open_again();
    board.wait_to_see("▸ S-1");
    open(&mut board);
    edit(&mut board);
    board.wait_to_see("- tested");
    board.send(" early");
    board.wait_to_see("- shipped early");
    let done = click(&board, "[ Done ]");
    board.send(&done);
    board.wait_to_see("notes updated, not written yet");
    assert!(!board.edited.exists(), "nothing has opened the editor");
    // The hint for Done was where this one is now, and right after that a click still belongs to it.
    sleep(Duration::from_millis(450));
    let write = click(&board, "Write");
    board.send(&write);
    board.wait_to_see("Write the document of the Retrospective?");
    board.send("y");
    board.wait_to_see("wrote ");
    let document = board.root().join("project/docs/retro/s1.md");
    let document = std::fs::read_to_string(document).expect("the document");
    let notes = "## What went well\n\n- shipped early\n- tested\n";
    assert!(document.contains(notes), "{document}");
}
