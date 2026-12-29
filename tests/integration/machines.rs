//! Items that are assigned to a machine, on the command line.

use std::fs;

use jiff::SignedDuration;
use serde_json::{Value, json};

use crate::auto_review::Board;
use crate::test_hub::TestHub;
use crate::watch::Home;

const RULE: &str = "the name of a machine must be 1 to 32 lowercase letters, digits or hyphens";

fn json_of(board: &Board, args: &[&str]) -> Value {
    serde_json::from_str(&board.ok(&[args, &["--json"]].concat())).expect("valid json")
}

/// The keys that `item list` shows with `args`.
fn listed(board: &Board, args: &[&str]) -> Vec<String> {
    let items = json_of(board, &[&["item", "list"], args].concat());
    let items = items.as_array().expect("items").iter();
    let mut keys: Vec<String> = items
        .map(|item| item["key"].as_str().expect("key").to_string())
        .collect();
    keys.sort_unstable();
    keys
}

/// The machine of every item of the board, in the order of their keys.
fn machines(board: &Board, args: &[&str]) -> Vec<Value> {
    let items = json_of(board, &[args, &["item", "list"]].concat());
    let mut items = items.as_array().expect("items").clone();
    items.sort_by_key(|item| item["id"].as_i64());
    items.iter().map(|item| item["machine"].clone()).collect()
}

/// What the history of an item says about its machine.
fn history(board: &Board, key: &str) -> Vec<String> {
    let shown = json_of(board, &["item", "show", key]);
    let events = shown["events"].as_array().expect("events").iter();
    let events = events.filter(|event| event["kind"] == "machine_changed");
    events
        .map(|event| event["note"].as_str().expect("note").to_string())
        .collect()
}

#[test]
fn an_item_is_assigned_reassigned_and_taken_back() {
    let board = Board::with_an_item("");
    assert_eq!(
        json_of(&board, &["item", "show", "S-1"])["item"]["machine"],
        json!(null)
    );

    let new = json_of(&board, &["item", "new", "second", "--machine", "m4-pro"]);
    assert_eq!(new["machine"], "m4-pro");
    assert_eq!(history(&board, "S-2"), ["assigned to m4-pro"]);

    let edited = board.ok(&["item", "edit", "S-1", "--machine", "mini"]);
    assert!(
        edited.starts_with("S-1 [task] Ready · P3 · - · ▣ mini\n"),
        "{edited}"
    );
    let shown = board.ok(&["item", "show", "S-1"]);
    assert!(shown.contains("\n  machine:     mini\n"), "{shown}");

    board.ok(&["item", "edit", "S-1", "--machine", "air", "--points", "3"]);
    // Other changes leave it alone.
    let edited = json_of(&board, &["item", "edit", "S-1", "--title", "retry"]);
    assert_eq!(edited["machine"], "air");
    let cleared = json_of(&board, &["item", "edit", "S-1", "--clear-machine"]);
    assert_eq!(cleared["machine"], json!(null));
    assert_eq!(cleared["points"], 3);
    assert_eq!(
        history(&board, "S-1"),
        [
            "assigned to mini",
            "reassigned from mini to air",
            "no longer assigned to air"
        ]
    );
}

#[test]
fn a_name_that_no_machine_can_have_is_refused_with_the_rule() {
    let board = Board::with_an_item("");
    let too_long = "m".repeat(33);
    for name in ["Mini", "mac mini", "mini_2", "主机", "", &too_long] {
        for args in [
            &["item", "new", "second", "--machine", name][..],
            &["item", "edit", "S-1", "--machine", name],
            &["item", "list", "--machine", name],
        ] {
            let error = board.fails(args);
            assert!(error.contains(RULE), "{args:?}: {error}");
        }
    }
    let both = [
        "item",
        "edit",
        "S-1",
        "--machine",
        "mini",
        "--clear-machine",
    ];
    assert!(board.fails(&both).contains("cannot be used with"));
    assert_eq!(machines(&board, &[]), [json!(null)]);
}

#[test]
fn the_list_has_a_column_for_machines_once_there_is_one() {
    let board = Board::with_an_item("");
    board.ok(&["item", "new", "登录超时"]);
    let without = "\
KEY    KIND        STATUS       PRI  PTS    START    TITLE
S-1    task        Ready        P3   -               retry uploads
S-2    task        Backlog      P3   -               登录超时
";
    assert_eq!(board.ok(&["item", "list"]), without);

    board.ok(&["item", "edit", "S-2", "--machine", "macbook-pro"]);
    let with = "\
KEY    KIND        STATUS       PRI  PTS    START    MACHINE     TITLE
S-1    task        Ready        P3   -                           retry uploads
S-2    task        Backlog      P3   -               macbook-pro 登录超时
";
    assert_eq!(board.ok(&["item", "list"]), with);

    // As if it had never been.
    board.ok(&["item", "edit", "S-2", "--clear-machine"]);
    assert_eq!(board.ok(&["item", "list"]), without);
}

#[test]
fn the_list_finds_the_items_of_a_machine() {
    let board = Board::with_an_item("");
    for title in ["second", "third", "fourth"] {
        let new = json_of(&board, &["item", "new", title]);
        board.ok(&["item", "move", new["key"].as_str().expect("key"), "ready"]);
    }
    for (key, machine) in [("S-2", "mini"), ("S-3", "mini-2")] {
        board.ok(&["item", "edit", key, "--machine", machine]);
    }

    assert_eq!(listed(&board, &[]), ["S-1", "S-2", "S-3", "S-4"]);
    assert_eq!(listed(&board, &["--machine", "mini"]), ["S-2"]);
    assert_eq!(listed(&board, &["--machine", "vps"]), [""; 0]);
    // An agent here can claim no item of another machine.
    assert_eq!(listed(&board, &["--ready"]), ["S-1", "S-4"]);
    assert_eq!(listed(&board, &["--ready", "--machine", "mini"]), ["S-2"]);
}

#[test]
fn a_plan_can_assign_its_items() {
    let board = Board::with_an_item("");
    let plan = board.temp.path().join("plan.json");
    let from = plan.to_str().expect("UTF-8");
    let write = |machine: &str| {
        let items = json!([
            { "title": "new here" },
            { "title": "new there", "machine": machine },
            { "title": "retry uploads", "existing_key": "S-1", "machine": "air" },
        ]);
        let plan = json!({ "goal": "ship", "days": 7, "items": items });
        fs::write(plan_path(&board), plan.to_string()).expect("plan");
    };

    write("Mini");
    let error = board.fails(&["plan", "--from", from]);
    assert!(
        error.contains(&format!("item 2: {RULE}, not `Mini`")),
        "{error}"
    );

    write("mini");
    let preview = json_of(&board, &["plan", "--from", from, "--dry-run"]);
    let planned = preview["items"].as_array().expect("items").iter();
    let planned: Vec<&Value> = planned.map(|item| &item["machine"]).collect();
    assert_eq!(planned, [&json!(null), &json!("mini"), &json!("air")]);
    let preview = board.ok(&["plan", "--from", from, "--dry-run"]);
    assert!(preview.contains(" new here\n"), "{preview}");
    assert!(preview.contains(" new there  ▣ mini\n"), "{preview}");
    assert!(
        preview.contains(" retry uploads  (reuse S-1)  ▣ air\n"),
        "{preview}"
    );

    // Nothing is created if one of them cannot be assigned.
    board.ok(&["item", "link", "S-1", "--pane", "w9:p9", "--agent", "dev"]);
    let error = board.fails(&["plan", "--from", from]);
    assert_eq!(
        error,
        "Error: S-1 is linked to dev on this computer; unlink it first (`item unlink S-1`)\n"
    );
    assert_eq!(machines(&board, &[]), [json!(null)]);
    board.ok(&["item", "unlink", "S-1"]);

    let applied = json_of(&board, &["plan", "--from", from]);
    assert_eq!(applied["reused"][0]["machine"], "air");
    assert_eq!(
        machines(&board, &[]),
        [json!("air"), json!(null), json!("mini")]
    );
}

fn plan_path(board: &Board) -> std::path::PathBuf {
    board.temp.path().join("plan.json")
}

#[test]
fn a_backup_and_a_transfer_keep_the_machine() {
    let board = Board::with_an_item("");
    board.ok(&["item", "edit", "S-1", "--machine", "mini"]);
    board.ok(&["item", "new", "second"]);
    let assigned = [json!("mini"), json!(null)];
    assert_eq!(machines(&board, &[]), assigned);

    let backup = board.temp.path().join("backup.json");
    let backup = backup.to_str().expect("UTF-8");
    board.ok(&["backup", "--out", backup]);
    board.ok(&["restore", "--from", backup, "--as-slug", "restored"]);
    assert_eq!(machines(&board, &["--board", "restored"]), assigned);
    let shown = json_of(&board, &["--board", "restored", "item", "show", "S-1"]);
    let events = shown["events"].as_array().expect("events").iter();
    assert_eq!(
        events
            .filter(|event| event["kind"] == "machine_changed")
            .count(),
        1
    );

    // One from an earlier version knows nothing about machines.
    let text = fs::read_to_string(backup).expect("backup");
    let mut old: Value = serde_json::from_str(&text).expect("json");
    for item in old["items"].as_array_mut().expect("items") {
        item.as_object_mut()
            .expect("item")
            .remove("machine")
            .expect("machine");
    }
    fs::write(backup, old.to_string()).expect("write");
    board.ok(&["restore", "--from", backup, "--as-slug", "old"]);
    assert_eq!(
        machines(&board, &["--board", "old"]),
        [json!(null), json!(null)]
    );

    board.ok(&["item", "transfer", "S-1", "--to-board", "old"]);
    let there = machines(&board, &["--board", "old"]);
    assert_eq!(there, [json!(null), json!(null), json!("mini")]);
}

/// The background timer, a watcher and a `sync` by hand may all find out at once.
#[test]
fn a_machine_that_stays_offline_is_announced_once_with_all_its_work() {
    let hub = TestHub::start();
    let mac = Home::new();
    mac.ok(&["hub", "connect", &hub.first_code("mac")]);
    mac.ok(&["hub", "invite", "mini"]);
    for key in ["S-1", "S-2"] {
        mac.ok(&["item", "new", "work", "--machine", "mini"]);
        for status in ["ready", "in-progress"] {
            mac.ok(&["item", "move", key, status]);
        }
    }
    let announced = || {
        let sent = mac.notifications();
        let about = sent.lines().filter(|line| line.contains("offline"));
        about.map(str::to_string).collect::<Vec<_>>()
    };
    let sync_at_once = || {
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| mac.ok(&["sync"]));
            }
        });
    };

    let before = mac.ok(&["item", "list", "--json"]);
    hub.last_seen("mini", SignedDuration::from_mins(45));
    mac.ok(&["hub", "status"]);
    sync_at_once();
    // The hub itself may have been away. Then every machine needs a moment to report.
    assert_eq!(announced(), [""; 0]);
    let database = rusqlite::Connection::open(mac.path("state/scrum.db")).expect("database");
    let earlier = SignedDuration::from_mins(2);
    let seen_at = (jiff::Timestamp::now() - earlier).to_string();
    let marked = database.execute(
        "UPDATE facilitator_mark SET value = substr(value, 1, instr(value, ' ')) || ?1
         WHERE key = 'offline:mini'",
        [seen_at],
    );
    assert_eq!(marked.expect("two minutes later"), 1);

    sync_at_once();
    let expected = "herdr-scrum · demo|mini, which works on S-1, S-2, has been offline for 45m; \
                    check whether it is on and connected";
    assert_eq!(announced(), [expected]);
    assert!(mac.run(&["watch", "run"]).status.success());
    assert_eq!(announced().len(), 1);
    assert_eq!(mac.ok(&["item", "list", "--json"]), before);
}
