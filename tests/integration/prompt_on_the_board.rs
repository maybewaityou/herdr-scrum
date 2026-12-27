//! `p` on the board while Herdr takes its time with the message.

use std::fs;
use std::path::PathBuf;

use crate::common::list_agent;
use crate::screen::Screen;

/// Something that the fake herdr does for as long as its file exists.
struct Switch(PathBuf);

impl Switch {
    fn on(board: &Screen, name: &str) -> Self {
        let state = PathBuf::from(format!("{}.state", board.herdr_log().display()));
        let file = state.join(name);
        fs::write(&file, "").expect("switch it on");
        Self(file)
    }

    fn off(self) {
        fs::remove_file(self.0).expect("switch it off");
    }
}

/// S-1 has an agent.
pub fn board() -> Screen {
    let board = Screen::open("");
    list_agent(&board.herdr_log(), "dev", "w1:p1", "working");
    let link = ["item", "link", "S-1", "--pane", "w1:p1", "--agent", "dev"];
    board.scrum(&[&link[..], &["--json"]].concat());
    board.wait_to_see("● working");
    board
}

/// How often Herdr was asked to send something.
fn sent(board: &Screen) -> usize {
    let log = fs::read_to_string(board.herdr_log()).expect("log");
    log.matches("agent prompt dev").count()
}

/// The history of S-1 has the message.
fn is_recorded(board: &Screen) -> bool {
    let shown = board.scrum(&["item", "show", "S-1", "--json"]);
    let events = shown["events"].as_array().expect("events");
    events.iter().any(|event| event["kind"] == "prompted")
}

/// Herdr answers only when the test lets it, so all that happens on the screen before
/// that, happens while the message is being sent.
#[test]
fn the_board_goes_on_while_a_message_is_being_sent() {
    let mut board = board();
    let slow = Switch::on(&board, "prompt_slow");
    board.send("p");
    board.wait_to_see("Prompt S-1");
    board.send("hello\r");
    board.wait_to_see("sending the message for S-1…");
    board.wait_to_see("messaging…");
    board.wait_until("closed", |shown| !shown.contains("Prompt S-1"));

    // It takes keys.
    board.send("n");
    board.wait_to_see("New item");
    board.send("\x1b[200~Walrus\x1b[201~");
    board.wait_to_see("Walrus");
    board.send("\x1b");
    board.wait_to_see("Press again to discard what you entered");
    assert!(board.shown().contains("Walrus"), "{}", board.shown());
    board.send("\x1b");
    board.wait_until("closed", |shown| !shown.contains("Walrus"));
    // It shows what others do.
    board.scrum(&["item", "new", "Pelican", "--json"]);
    board.wait_to_see("Pelican");
    // It does not send a second message to the same agent.
    board.send("p");
    board.wait_to_see("S-1: messaging…");
    assert!(!board.shown().contains("Prompt S-1"), "{}", board.shown());
    assert!(!is_recorded(&board));

    slow.off();
    board.wait_to_see("sent 5 chars to dev (S-1)");
    board.wait_until("done", |shown| !shown.contains("messaging"));
    assert_eq!(sent(&board), 1);
    assert!(is_recorded(&board));
    board.send("p");
    board.wait_to_see("Prompt S-1");
    assert!(!board.shown().contains("hello"), "{}", board.shown());
}

#[test]
fn a_message_that_did_not_arrive_can_be_changed_and_sent_again() {
    let mut board = board();
    let broken = Switch::on(&board, "prompt_broken");
    board.send("phello\r");
    board.wait_to_see("prompt S-1: cannot send the prompt to dev: agent_prompt_failed: the pane");
    assert!(!is_recorded(&board));

    broken.off();
    board.send("p");
    board.wait_to_see("hello_");
    board.send("!\r");
    board.wait_to_see("sent 6 chars to dev (S-1)");
    let log = fs::read_to_string(board.herdr_log()).expect("log");
    assert!(log.contains("agent prompt dev hello!"), "{log}");
}

#[test]
fn quitting_does_not_wait_for_the_message() {
    let mut board = board();
    let slow = Switch::on(&board, "prompt_slow");
    board.send("phello\r");
    board.wait_to_see("messaging…");
    board.send("q");
    board.wait_for_the_end();
    slow.off();
}
