//! The keys on the board of another machine that lets this computer change it: from the key that is
//! pressed here to the board of the main machine, and back with its answer and the next copy. Each
//! computer has a state directory of its own, and there is a stand-in for the hub between them.

use std::fs;
use std::path::PathBuf;

use jiff::SignedDuration;
use serde_json::{Value, json};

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
    // The first copy may be older than the last of these items.
    board.wait_to_see("Review (1)");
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
    // `mini` records it only after the hub has withdrawn it.
    let open = "SELECT count(*) FROM asked_change WHERE state IN ('open', 'late')";
    wait_until("nothing is left open", || {
        let open = database(mini).query_row(open, [], |row| row.get::<_, i64>(0));
        open.expect("the table") == 0
    });
}

/// What the human has in front of them in the editor is this, whatever it was before.
struct Editor(PathBuf);

impl Editor {
    fn writes(&self, text: &str) {
        fs::write(&self.0, text).expect("write");
    }
}

/// Press the keys, of which the last one opens the editor, and answer as a terminal does: once the
/// editor is gone, the board asks where the cursor is.
fn edit(board: &mut Screen, keys: &str) {
    let questions = |board: &Screen| board.output().matches("\x1b[6n").count();
    let before = questions(board);
    board.send(keys);
    board.wait_until("the board is back", |_| questions(board) > before);
    board.send("\x1b[1;1R");
}

/// [`press`], for `e`.
fn press_edit(board: &mut Screen, key: &str, says: &str) {
    press(board, key, "", key);
    edit(board, "e");
    board.wait_to_see(says);
}

/// [`open_for_changes`], with an editor that the test decides about. Requests are valid for
/// `ask_ms`.
fn open_with_editor(machines: &Machines, ask_ms: u32) -> (Screen, Editor) {
    has_work(&machines.mac);
    let mini = &machines.mini;
    let editor = Editor(mini.path("next.md"));
    let mut command = mini.command(&["board"]);
    command
        .env("TERM", "xterm-256color")
        .env("VISUAL", format!("cp '{}'", editor.0.display()))
        .env("HERDR_SCRUM_TEST_ASK_MS", ask_ms.to_string());
    let board = Screen::show(command, mini.temp.path());
    board.wait_to_see("editable · main machine mac · ");
    board.wait_to_see("Review (1)");
    (board, editor)
}

/// As the protocol has it.
const ASK_MS: u32 = 30_000;

/// `n`, and the way through the form to its button. The description comes from the editor.
fn fill_new_item(board: &mut Screen, editor: &Editor, title: &str) {
    editor.writes("why we need it\nand how");
    board.send("cn");
    board.wait_to_see("New item");
    // Title, Kind, Priority, Sprint, Points, Difficulty, Labels, Description.
    edit(board, &format!("{title}\t\t\t\t5\t\tweb, api\t\r"));
    board.wait_to_see("long text updated");
    board.send("\t\t");
    board.wait_to_see("⏎ Create item");
}

/// The items of `mac` with this title.
fn called(mac: &Home, title: &str) -> Vec<Value> {
    let items = json_of(mac, &["item", "list", "--json"]);
    let items = items
        .as_array()
        .cloned()
        .or(items["items"].as_array().cloned());
    let items = items.expect("a list").into_iter();
    items.filter(|item| item["title"] == title).collect()
}

#[test]
fn a_new_item_gets_from_the_form_to_the_main_machine() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mac, .. } = &machines;
    let (mut board, editor) = open_with_editor(&machines, ASK_MS);
    fill_new_item(&mut board, &editor, "a login");
    board.send("\r");
    board.wait_to_see("created S-6");
    board.wait_until("the new item is selected", |shown| shown.contains("▸ S-6"));

    let new = item(mac, "S-6")["item"].clone();
    assert_eq!(new["title"], "a login");
    assert_eq!(new["description"], "why we need it\nand how");
    assert_eq!(new["points"], 5);
    assert_eq!(new["labels"], json!(["web", "api"]));
    assert!(new["sprint_id"].is_i64(), "the active one, as on mac");
    assert_eq!(requests(hub), 1);
}

/// The editor of this computer has all of them.
#[test]
fn every_field_gets_from_the_editor_to_the_main_machine() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mac, .. } = &machines;
    let (mut board, editor) = open_with_editor(&machines, ASK_MS);
    editor.writes(
        "title: better\nkind: bug\npriority: 1\npoints: 8\ndifficulty: hard\n\
         labels: web, api\nexternal_ref: GH-7\ndue_on: 2027-02-01\nestimate_minutes: 90\n\
         spent_minutes: 30\nmachine: mac\n\n# Description\nwhat\nand why\n\n\
         # Acceptance\n- [ ] it works\n",
    );
    press_edit(&mut board, "S-1", "S-1 updated");
    let fields = |expected: Value| {
        let item = item(mac, "S-1")["item"].clone();
        for (field, expected) in expected.as_object().expect("fields") {
            assert_eq!(&item[field], expected, "{field}");
        }
    };
    fields(json!({
        "title": "better", "kind": "bug", "priority": 1, "points": 8,
        "difficulty": "hard", "labels": ["web", "api"], "external_ref": "GH-7",
        "due_on": "2027-02-01", "estimate_minutes": 90, "spent_minutes": 30, "machine": "mac",
        "description": "what\nand why", "acceptance": "- [ ] it works",
    }));

    // Without a line for the Machine, the item keeps it.
    board.wait_to_see("better");
    editor.writes(
        "title: better\nkind: bug\npriority: 1\npoints:\ndifficulty:\nlabels:\n\
         external_ref:\ndue_on:\nestimate_minutes:\nspent_minutes:\nmachine:\n\n\
         # Description\n\n# Acceptance\n",
    );
    edit(&mut board, "e");
    wait_until("everything else is empty", || {
        item(mac, "S-1")["item"]["acceptance"].is_null()
    });
    fields(json!({
        "title": "better", "points": null, "difficulty": null, "labels": [],
        "external_ref": null, "due_on": null, "estimate_minutes": null, "spent_minutes": null,
        "machine": null, "description": null, "acceptance": null,
    }));
    assert_eq!(requests(hub), 2);

    // The rules for a field are those of the main machine, and so are its words.
    editor.writes("title: better\nmachine: studio\n");
    // The answer is enough: the next copy may come later.
    board.wait_until("the answer", |shown| !shown.contains("sent to mac"));
    press_edit(&mut board, "S-1", "e goes on with what you wrote");
    assert!(item(mac, "S-1")["item"]["machine"].is_null());
    assert_eq!(requests(hub), 3);
}

/// The agent over there gets the reason, or a new one starts with it.
#[test]
fn a_reason_gets_from_the_form_to_the_main_machine() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mac, .. } = &machines;
    let mut board = open_for_changes(&machines);
    press(&mut board, "S-5", "w", "To: a new agent");
    board.send("the tests are missing\t\r");
    board.wait_to_see("S-5 returned for a Rework");
    wait_until("returned", || status(mac, "S-5") == "in_progress");
    let shown = mac.ok(&["item", "show", "S-5"]);
    assert!(shown.contains("the tests are missing"), "{shown}");
    assert_eq!(requests(hub), 1);
}

/// Both texts are on the screen, and only then one of them takes the place of the other.
#[test]
fn a_text_that_others_have_changed_too_is_saved_once_the_human_has_seen_both() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mac, .. } = &machines;
    let (mut board, editor) = open_with_editor(&machines, ASK_MS);
    hub.hold_back("change");
    editor.writes("title: from mini\npoints: 3\n");
    press_edit(&mut board, "S-1", "edit S-1: sent to mac…");
    mac.ok(&["item", "edit", "S-1", "--title", "from mac"]);
    hub.deliver("change");
    board.wait_to_see("S-1: changed by others too");
    let shown = board.shown();
    for text in ["from mac", "from mini", "Only you have changed: points"] {
        assert!(shown.contains(text), "{text}:\n{shown}");
    }
    assert_eq!(item(mac, "S-1")["item"]["title"], "from mac");
    assert!(item(mac, "S-1")["item"]["points"].is_null());

    board.send("y");
    board.wait_to_see("S-1 updated");
    let saved = item(mac, "S-1")["item"].clone();
    assert_eq!(
        (&saved["title"], &saved["points"]),
        (&json!("from mini"), &json!(3))
    );
    assert_eq!(requests(hub), 2);
}

/// The answer gets lost, so only the next copy tells. Until then the form sends nothing.
#[test]
fn without_an_answer_there_are_not_two_new_items() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mac, .. } = &machines;
    let (mut board, editor) = open_with_editor(&machines, ASK_MS);
    hub.hold_back("changed");
    fill_new_item(&mut board, &editor, "a login");
    board.send("\r");
    wait_until("created", || called(mac, "a login").len() == 1);
    // Nobody waits out the forty seconds.
    hub.set_clock_ahead(SignedDuration::from_secs(60));
    board.send("\r\r");
    board.wait_to_see("created S-6");
    board.wait_until("the new item is selected", |shown| shown.contains("▸ S-6"));
    assert_eq!(called(mac, "a login").len(), 1);
    assert_eq!(requests(hub), 1);
}

/// What did not get there can be sent again as it is, also from the next window. It takes longer than
/// most of these tests, because there are two windows, and nobody reacts to what the first one asks.
#[test]
fn what_was_written_is_still_there_if_nobody_has_looked_at_it() {
    let (machines, _live) = Machines::joined();
    let Machines { hub, mac, mini } = &machines;
    let (mut board, editor) = open_with_editor(&machines, 300);
    hub.hold_back("change");
    editor.writes("title: from mini\n");
    press_edit(
        &mut board,
        "S-1",
        "S-1 was not changed: mac did not react in time",
    );
    press(&mut board, "S-5", "w", "To: a new agent");
    board.send("no tests\t\r");
    board.wait_to_see("S-5 was not changed: mac did not react in time");
    board.send("\x03");
    board.wait_for_the_end();
    hub.deliver("change");
    assert_eq!(
        item(mac, "S-1")["item"]["title"],
        "first on mac",
        "it is too late"
    );
    assert_eq!(status(mac, "S-5"), "review");

    let mut board = mini.command(&["board"]);
    board.env("TERM", "xterm-256color").env("VISUAL", "true");
    let mut board = Screen::show(board, mini.temp.path());
    board.wait_to_see("editable · ");
    board.wait_to_see("S-5");
    press_edit(&mut board, "S-1", "S-1 updated");
    assert_eq!(item(mac, "S-1")["item"]["title"], "from mini");
    press(&mut board, "S-5", "w", "no tests");
}
