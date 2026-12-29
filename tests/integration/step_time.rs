//! For how long the current step of an item has gone on, on a board that nobody touches.

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};

use crate::common::wait_until;
use crate::screen::{FRAME, Screen};

#[test]
fn the_time_on_a_card_goes_on_by_itself_and_nothing_else_is_drawn() {
    // Only the time itself can bring it onto the screen, not a refresh.
    let mut screen = Screen::open("[ui]\nrefresh_secs = 300\n");
    screen.wait_to_see("S-1");
    for status in ["ready", "in-progress"] {
        screen.scrum(&["item", "move", "S-1", status, "--json"]);
    }
    screen.wait_to_see("P3 · 0m");
    // Until the board has shown all that the moves changed, and is quiet.
    let count = || screen.output().matches(FRAME).count();
    let mut frames = count();
    wait_until("nothing is drawn any more", || {
        let before = std::mem::replace(&mut frames, count());
        std::thread::sleep(Duration::from_millis(600));
        before == frames && frames == count()
    });

    let entered = Timestamp::now() - SignedDuration::from_secs(57);
    screen.sql(&format!(
        "UPDATE item_event SET at = '{}' WHERE to_status = 'in_progress'",
        entered.strftime("%Y-%m-%dT%H:%M:%SZ")
    ));
    screen.wait_to_see("P3 · 1m");
    // One or two for the write, and one for the time. That took about three seconds,
    // in which a board that is always drawn has a dozen.
    let frames = count() - frames;
    assert!((1..=4).contains(&frames), "{frames} frames");
    screen.send("\x03");
    screen.wait_for_the_end();
}
