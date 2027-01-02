//! The mouse on the board, in a real terminal.

use std::fs;
use std::thread::sleep;
use std::time::Duration;

use crate::screen::{FRAME, Screen, Switch, complete_frames};

/// What the terminal sends for an event over the first column.
fn mouse(button: u8, end: char) -> String {
    format!("\x1b[<{button};10;20{end}")
}

fn wheel_down() -> String {
    mouse(65, 'M')
}

/// A click on the line that shows `text`, where that begins.
pub fn click(board: &Screen, text: &str) -> String {
    let shown = board.shown();
    let mut lines = (1..).zip(shown.lines());
    let place = lines.find_map(|(row, line)| Some((row, line.split_once(text)?.0)));
    let (row, before) = place.unwrap_or_else(|| panic!("no {text:?}:\n{shown}"));
    let column = before.chars().count() + 1;
    format!("\x1b[<0;{column};{row}M\x1b[<0;{column};{row}m")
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

/// The board does not get all of them from the terminal at once.
#[test]
fn a_key_after_many_events_of_the_mouse_does_not_wait_for_another_key() {
    let mut board = quiet_board();
    board.send(&format!("{}?", mouse(35, 'M').repeat(300)));
    board.wait_to_see("Overlays");
}

/// The other board is there only after a while, and what came meanwhile is still the end
/// of the scroll in the list.
#[test]
fn the_rest_of_a_scroll_does_not_go_to_the_next_board() {
    let mut board = quiet_board();
    for title in ["new page", "page two"] {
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
    board.wait_to_see("page two");
    let shown = board.shown();
    assert!(shown.contains("▸ S-1"), "{shown}");
}

/// How the board looks for the cursor once the editor has given the terminal back.
fn questions(board: &Screen) -> usize {
    board.output().matches("\x1b[6n").count()
}

/// Let the board go on after the editor.
fn answer(board: &mut Screen, before: usize) {
    board.wait_until("asked", |_| questions(board) > before);
    board.send("\x1b[1;1R");
}

/// The board leaves the terminal to the editor, as it does for Enter, but it asks first.
#[test]
fn a_click_in_the_text_box_opens_the_editor_and_the_form_goes_on() {
    let mut board = quiet_board();
    board.send("nlogin");
    board.wait_to_see("login_");
    let (before, field) = (questions(&board), click(&board, "Description"));
    board.send(&field);
    board.wait_to_see("[ Open in editor ]");
    let in_editor = click(&board, "[ Open in editor ]");
    board.send(&in_editor);
    board.wait_to_see("This opens");
    assert!(!board.edited.exists(), "nothing is open yet");
    // A click right after the one that has asked is no answer.
    sleep(Duration::from_millis(450));
    let yes = click(&board, "[ Edit ]");
    board.send(&yes);
    answer(&mut board, before);
    // Drawn again from top to bottom, and not what was there before the editor.
    board.wait_until("the form", |_| {
        let output = board.output();
        let since = output.rsplit("\x1b[6n").next();
        since.is_some_and(|since| complete_frames(since).contains("Create item"))
    });
    assert!(board.edited.exists(), "the editor was opened");
    assert!(board.shown().contains("login"), "{}", board.shown());

    // The mouse still works there.
    let title = click(&board, "Title");
    board.send(&title);
    board.wait_to_see("login_");
    board.send(" page");
    board.wait_to_see("login page_");
}

#[test]
fn two_clicks_on_another_board_go_there() {
    let mut board = quiet_board();
    board.scrum_in("web", &["item", "new", "new page", "--json"]);
    board.send("o");
    board.wait_to_see("▸ project");
    let (web, project) = (click(&board, "  web"), click(&board, "▸ project"));
    // One click only selects, however soon the next one comes on another board.
    for (once, selected) in [(&web, "▸ web"), (&project, "▸ project")] {
        board.send(once);
        board.wait_to_see(selected);
        assert!(!board.shown().contains("new page"), "{selected}");
    }
    board.send(&web.repeat(2));
    board.wait_to_see("new page");

    // The process has gone along, as it does with Enter.
    board.wait_to_see("S-1");
    let before = questions(&board);
    board.send("e");
    answer(&mut board, before);
    board.wait_to_see("S-1 updated");
    let place = fs::read_to_string(&board.edited).expect("its directory");
    assert!(place.trim().ends_with("/web"), "{place}");
}

/// Then the terminal selects text with it, and the help says nothing about it.
#[test]
fn the_mouse_can_be_left_to_the_terminal() {
    for (config, is_on) in [("", true), ("[ui]\nmouse = false\n", false)] {
        let mut board = Screen::open(config);
        board.wait_to_see("▸ S-1");
        board.send("?");
        board.wait_to_see("Overlays");
        assert_eq!(board.shown().contains("Double-click"), is_on);
        assert_eq!(board.output().contains("\x1b[?1000h"), is_on);
    }
}
