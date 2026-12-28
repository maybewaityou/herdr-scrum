//! The mouse on the board, in a real terminal.

use crate::screen::{Screen, Switch};

/// ratatui writes this once for each frame.
const FRAME: &str = "\x1b[?25l";

/// What the terminal sends for an event over the first column.
fn mouse(button: u8, end: char) -> String {
    format!("\x1b[<{button};10;20{end}")
}

fn wheel_down() -> String {
    mouse(65, 'M')
}

/// Drawn only for what the test does.
fn quiet_board() -> Screen {
    let screen = Screen::open("[ui]\nrefresh_secs = 300\n");
    screen.wait_to_see("▸ S-1");
    screen
}

#[test]
fn events_of_the_mouse_that_change_nothing_are_not_drawn() {
    let mut board = quiet_board();
    // The pointer moves, a button is released, and fingers slide sideways.
    let ignored = [
        mouse(35, 'M'),
        mouse(0, 'm'),
        mouse(66, 'M'),
        mouse(67, 'M'),
    ];
    let before = board.output().matches(FRAME).count();
    for _ in 0..10 {
        board.send(&ignored.concat().repeat(4));
    }
    // It comes after all of them.
    board.send("?");
    board.wait_to_see("Overlays");
    let frames = board.output().matches(FRAME).count() - before;
    // One for the help, and a few if something else on the board has changed.
    assert!(frames < 10, "{frames} frames for 160 events");
}

/// The other board is there only after a while, and what came meanwhile is still the end
/// of the scroll in the list.
#[test]
fn the_rest_of_a_scroll_does_not_go_to_the_next_board() {
    let mut board = quiet_board();
    for title in ["a new page", "another page"] {
        board.scrum_in("web", &["item", "new", title, "--json"]);
    }
    board.send("o");
    board.wait_to_see("▸ project");
    let shown = board.shown();
    let row = |name: &str| shown.lines().position(|line| line.contains(name));
    let to_web = match row("▸ project") < row("  web") {
        true => wheel_down(),
        false => mouse(64, 'M'),
    };

    let slow = Switch::on(&board, "list_slow");
    let rest = wheel_down().repeat(3);
    board.send(&format!("{to_web}\r{rest}?"));
    board.wait_to_see("Overlays");
    slow.off();
    board.send("\x1b");
    board.wait_to_see("another page");
    let shown = board.shown();
    assert!(shown.contains("▸ S-1"), "{shown}");
}
