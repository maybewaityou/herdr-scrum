//! The keys on the board of another machine that lets this computer change it: from the key that is
//! pressed here to the board of the main machine, and back with its answer and the next copy. Each
//! computer has a state directory of its own, and there is a stand-in for the hub between them.

use serde_json::Value;

use crate::common::*;
use crate::dispatches::database;
use crate::joined_boards::{Machines, json_of, open_board};
use crate::screen::Screen;
use crate::test_hub::TestHub;
use crate::watch::Home;

const ALLOWED: &str = "[machines.mini]\nmay_change = true\n";

/// An item as the main machine has it.
fn item(mac: &Home, key: &str) -> Value {
    json_of(mac, &["item", "show", key, "--json"])
}

fn status(mac: &Home, key: &str) -> Value {
    item(mac, key)["item"]["status"].clone()
}

/// Every change that somebody has asked for.
fn requests(hub: &TestHub) -> usize {
    let messages = hub.messages().into_iter();
    messages.filter(|it| it.kind == "change").count()
}

/// Items in every status on `mac`, some of them in the sprint `s1`.
fn has_work(mac: &Home) {
    mac.configure(ALLOWED);
    for title in ["third", "fourth", "fifth"] {
        mac.ok(&["item", "new", title]);
    }
    for (key, way) in [
        ("S-3", &["ready", "in-progress"][..]),
        ("S-4", &["ready", "in-progress"]),
        ("S-5", &["ready", "in-progress"]),
    ] {
        for to in way {
            mac.ok(&["item", "move", key, to]);
        }
    }
    mac.ok(&["item", "block", "S-4", "--reason", "a key"]);
    mac.ok(&["item", "move", "S-5", "review", "--summary", "it works"]);
}

/// Show only this item and press the keys. What the board says then ends in `says`.
fn press(board: &mut Screen, key: &str, keys: &str, says: &str) {
    board.send(&format!("c/{key}\r"));
    board.wait_until(key, |shown| shown.contains(&format!("▸ {key}")));
    board.send(keys);
    board.wait_to_see(says);
}

/// The board of `mac` on the screen of `mini`, which may change it.
fn open_for_changes(machines: &Machines) -> Screen {
    has_work(&machines.mac);
    let board = open_board(&machines.mini);
    board.wait_to_see("editable · main machine mac · ");
    board.wait_to_see("S-5");
    board
}

/// The card stays where it is until the next copy comes, and the board goes on.
#[test]
fn what_is_done_with_the_work_gets_from_the_key_to_the_main_machine() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mac, .. } = &machines;
    let mut board = open_for_changes(&machines);

    hub.hold_back("change");
    press(&mut board, "S-1", "m\r", "sent to mac…");
    press(
        &mut board,
        "S-3",
        "bno key\r",
        "block S-3: sent to mac…, move S-1 to Ready: sent to mac…",
    );
    assert_eq!(status(mac, "S-1"), "backlog");
    hub.deliver("change");
    wait_until("both are changed", || {
        status(mac, "S-1") == "ready" && status(mac, "S-3") == "blocked"
    });
    let shown = mac.ok(&["item", "show", "S-3"]);
    assert!(shown.contains("no key"), "{shown}");
    board.send("c");
    board.wait_until("the next copy", |shown| {
        shown.contains("Ready (1)") && shown.contains("Blocked (2)")
    });

    press(&mut board, "S-4", "u\r", "S-4 unblocked");
    assert_eq!(status(mac, "S-4"), "in_progress");
    press(&mut board, "S-5", "dy", "S-5 accepted as Done");
    assert_eq!(status(mac, "S-5"), "done");
    assert_eq!(requests(hub), 4);
}

#[test]
fn what_is_done_with_the_plan_gets_from_the_key_to_the_main_machine() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mac, .. } = &machines;
    let mut board = open_for_changes(&machines);

    let sprint = || item(mac, "S-1")["item"]["sprint_id"].clone();
    board.wait_to_see("0/5 items");
    press(&mut board, "S-1", "P", "S-1 returned to backlog");
    assert!(sprint().is_null());
    // The key goes by what the copy says.
    board.wait_to_see("0/4 items");
    press(&mut board, "S-1", "P", "S-1 planned into s1");
    assert!(sprint().is_i64());
    assert_eq!(requests(hub), 2);
}

/// The same key archives and restores. An archived item is in a column that the human opens.
#[test]
fn what_is_archived_and_restored_gets_from_the_key_to_the_main_machine() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mac, .. } = &machines;
    let mut board = open_for_changes(&machines);

    let archived = || item(mac, "S-1")["item"]["archived_at"].clone();
    press(&mut board, "S-1", " A", "archived 1 item(s)");
    assert!(archived().is_string());
    board.send("cH");
    board.wait_to_see("Archived (1)");
    press(&mut board, "S-1", " A", "restored 1 item(s)");
    assert!(archived().is_null());
    assert_eq!(requests(hub), 2);
}

#[test]
fn the_order_of_the_work_gets_from_the_key_to_the_main_machine() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mac, .. } = &machines;
    let mut board = open_for_changes(&machines);
    // Items that nobody has moved yet share a rank, and go by their age.
    let place = |key: &str| {
        let item = item(mac, key)["item"].clone();
        (item["rank"].as_i64(), item["id"].as_i64())
    };
    let is_first = |key: &str, other: &str| place(key) < place(other);
    assert!(is_first("S-1", "S-2"));

    // Both have to be on the screen: a key goes by the neighbour that the human sees.
    board.send("c/on mac\r");
    board.wait_to_see("▸ S-1");
    board.send("]");
    board.wait_to_see("S-1 moved");
    assert!(is_first("S-2", "S-1"));
    board.wait_until("the next copy", |shown| {
        shown.find("second on") < shown.find("first on")
    });
    // The selection stays on the item.
    board.send("[");
    wait_until("it is back in its place", || is_first("S-1", "S-2"));
    board.wait_until("the copy after that", |shown| {
        shown.find("first on") < shown.find("second on")
    });
    assert_eq!(requests(hub), 2);
}

/// The list stays open between the two keys, and its title counts what the last copy has.
#[test]
fn what_an_item_waits_for_gets_from_the_key_to_the_main_machine() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mac, .. } = &machines;
    let mut board = open_for_changes(&machines);
    let blockers = || item(mac, "S-2")["dependencies"]["blocked_by"].to_string();

    press(&mut board, "S-2", "a ", "S-2 now depends on S-1");
    assert!(blockers().contains("S-1"), "{}", blockers());
    board.wait_to_see("Dependencies of S-2 · 1 ");
    board.send(" ");
    board.wait_to_see("S-2 no longer depends on S-1");
    assert_eq!(blockers(), "[]");
    assert_eq!(requests(hub), 2);
}

/// Somebody at the main machine is faster, and the request comes after that.
#[test]
fn what_has_changed_meanwhile_is_not_changed_from_here() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mac, .. } = &machines;
    let mut board = open_for_changes(&machines);
    hub.hold_back("change");
    press(&mut board, "S-3", "b\r", "block S-3: sent to mac…");
    mac.ok(&["item", "move", "S-3", "review"]);
    hub.deliver("change");
    board.wait_to_see("nothing was changed: S-3 is Review now");
    assert_eq!(status(mac, "S-3"), "review");
    assert_eq!(requests(hub), 1, "it is not asked again");
}

/// The main machine does it if it is in time. Nobody waits for that any more.
#[test]
fn a_board_that_is_closed_leaves_nothing_behind_that_comes_too_late() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mac, mini } = &machines;
    has_work(mac);
    let mut command = mini.command(&["board"]);
    command.env("TERM", "xterm-256color");
    command.env("HERDR_SCRUM_TEST_ASK_MS", "1000");
    let mut board = Screen::show(command, mini.temp.path());
    board.wait_to_see("editable · ");
    board.wait_to_see("S-5");

    // This one is late.
    hub.hold_back("change");
    press(&mut board, "S-3", "b\r", "block S-3: sent to mac…");
    wait_until("sent", || requests(hub) == 1);
    board.send("cq");
    board.wait_for_the_end();
    wait_until("withdrawn", || {
        let messages = hub.messages();
        let request = messages.iter().find(|it| it.kind == "change");
        request.expect("a request").is_withdrawn
    });
    hub.deliver("change");
    assert_eq!(status(mac, "S-3"), "in_progress");
    let open = "SELECT count(*) FROM asked_change WHERE state IN ('open', 'late')";
    let open = database(mini).query_row(open, [], |row| row.get::<_, i64>(0));
    assert_eq!(open.expect("the table"), 0);
}
