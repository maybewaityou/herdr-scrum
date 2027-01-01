//! Pushing from the board on the screen: what the header says, one question, and a push that goes on
//! by itself.

use std::fs;
use std::io::ErrorKind;
use std::net::TcpListener;

use crate::common::{fake_herdr, wait_until, while_test_runs};
use crate::push::Desk;
use crate::screen::Screen;

const NOT_PUSHED: &str = "1 item not pushed (>)";

fn open(desk: &Desk) -> Screen {
    let herdr = desk.root().join("herdr");
    if !herdr.exists() {
        fake_herdr(desk.root());
    }
    let mut board = desk.command(&["board"]);
    board.env("HERDR_BIN_PATH", herdr);
    board.env("FAKE_HERDR_LOG", desk.root().join("herdr.log"));
    Screen::show(board, desk.root())
}

/// Wait until the board has written how the push it began has ended. The remote gets the
/// commits before that, and a board that opens in between still shows the push as under way.
fn wait_until_the_push_has_ended(desk: &Desk) {
    let state = desk.root().join("state");
    wait_until("the board has recorded how the push ended", || {
        let Ok(entries) = fs::read_dir(&state) else {
            return false;
        };
        entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .any(|path| {
                let name = path.file_name().and_then(|name| name.to_str());
                if !name
                    .is_some_and(|name| name.starts_with("scrum.push-") && name.ends_with(".json"))
                {
                    return false;
                }
                let Ok(text) = fs::read_to_string(path) else {
                    return false;
                };
                let Ok(record) = serde_json::from_str::<serde_json::Value>(&text) else {
                    return false;
                };
                record
                    .get("outcome")
                    .is_some_and(|outcome| !outcome.is_null())
            })
    });
}

/// The human puts a finger on `text`, which is on the screen.
fn tap(board: &mut Screen, text: &str) {
    board.wait_to_see(text);
    let shown = board.shown();
    let mut rows = (1..).zip(shown.lines());
    let (row, before) = rows
        .find_map(|(row, line)| Some((row, line.split_once(text)?.0)))
        .expect("it is there");
    let column = before.chars().count() + 2;
    board.send(&format!("\x1b[<0;{column};{row}M\x1b[<0;{column};{row}m"));
}

/// The board is closed in the middle of it, as if its pane were closed.
#[test]
fn a_push_goes_on_without_the_board() {
    let desk = Desk::new();
    let (here, before) = (desk.here(), desk.there());
    let path = |name: &str| desk.root().join(name);
    desk.set_hook(&format!(
        "touch '{}'\nuntil [ -e '{}' ]; do {} || exit 1; sleep 0.01; done",
        path("begun").display(),
        path("go").display(),
        while_test_runs(desk.root())
    ));
    let mut board = open(&desk);
    board.wait_to_see(NOT_PUSHED);
    board.send(">");
    board.wait_to_see("Push 2 commits to origin/main?");
    board.wait_to_see("- S-1 Show the orders");
    board.send("y");
    board.wait_to_see("pushing… (>)");
    wait_until("the hook runs", || path("begun").exists());

    // The board can be used meanwhile.
    board.send("?");
    board.wait_to_see("previous / next column");
    board.send("q");
    board.wait_until("back", |shown| !shown.contains("previous / next column"));
    board.send("q");
    board.wait_for_the_end();
    assert_eq!(desk.there(), before);

    fs::write(path("go"), "").expect("let it go on");
    wait_until("the push arrives", || desk.there() == here);
    wait_until_the_push_has_ended(&desk);
    let mut board = open(&desk);
    board.send(">");
    board.wait_to_see("origin/main has all that is merged");
    for text in ["not pushed", "pushing", "push failed"] {
        assert!(!board.shown().contains(text), "{text}");
    }
}

/// The first one fails while nobody looks.
#[test]
fn a_finger_finds_out_why_and_tries_it_again() {
    let desk = Desk::new();
    let (here, before) = (desk.here(), desk.there());
    // What is wrong is far above the last line.
    desk.set_hook(
        "echo the tests of the user have failed\n\
         i=1; while [ $i -le 700 ]; do echo \"test $i has passed on this computer\"; i=$((i+1)); done\n\
         exit 1",
    );
    let mut board = open(&desk);
    tap(&mut board, NOT_PUSHED);
    tap(&mut board, "[ Cancel ]");
    board.wait_to_see("nothing was pushed");
    tap(&mut board, NOT_PUSHED);
    tap(&mut board, "[ Push ]");
    board.wait_to_see("⏎ Push ");
    assert_eq!(desk.there(), before, "it is only chosen");
    tap(&mut board, "[ Push ]");
    board.wait_to_see("the push to origin/main failed; press > to see why");
    board.send("q");
    board.wait_for_the_end();
    assert_eq!(desk.there(), before);

    let mut board = open(&desk);
    tap(&mut board, "push failed (>)");
    board.wait_to_see("The push to origin/main has failed");
    board.wait_to_see("the tests of the user have failed");
    tap(&mut board, "[ ▼ ]");
    board.wait_until("on the next page", |shown| {
        !shown.contains("the tests of the user have failed")
    });
    tap(&mut board, "[▼▼]");
    board.wait_to_see("test 700 has passed");
    board.wait_to_see("failed to push some refs");
    tap(&mut board, "[▲▲]");
    board.wait_to_see("the tests of the user have failed");
    desk.set_hook("exit 0");
    tap(&mut board, "[ Try again ]");
    board.wait_to_see("⏎ Try again");
    tap(&mut board, "[ Try again ]");
    tap(&mut board, "[ Push ]");
    board.wait_to_see("⏎ Push ");
    tap(&mut board, "[ Push ]");
    board.wait_to_see("pushed 2 commits to origin/main");
    board.wait_until("gone", |shown| !shown.contains("not pushed"));
    assert_eq!(desk.there(), here);
}

/// Only the question asks it, and nobody has asked that.
#[test]
fn the_number_is_shown_without_asking_the_remote() {
    let desk = Desk::new();
    let server = TcpListener::bind("127.0.0.1:0").expect("bind");
    server.set_nonblocking(true).expect("do not wait");
    let port = server.local_addr().expect("an address").port();
    desk.set_address(&format!("http://127.0.0.1:{port}/demo.git"));
    let mut board = open(&desk);
    board.wait_to_see(NOT_PUSHED);
    board.send("r?");
    board.wait_to_see("previous / next column");
    let asked = server.accept().map_err(|error| error.kind());
    assert_eq!(asked.expect_err("nobody asks"), ErrorKind::WouldBlock);
}
