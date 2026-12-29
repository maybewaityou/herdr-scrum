//! An item that another machine works on, as the board of each of the two machines treats it.
//! No command dispatches one yet, so these tests begin with what the databases then have.

use rusqlite::Connection;
use serde_json::Value;

use crate::common::{git_init, git_run};
use crate::messages::main_machine;
use crate::test_dispatch::{self, TestDispatch, dispatched, received};
use crate::test_hub::TestHub;
use crate::watch::Home;

pub fn database(home: &Home) -> Connection {
    Connection::open(home.path("state/scrum.db")).expect("open database")
}

/// Whether all messages that have arrived at this computer have taken effect. The hub hears
/// earlier that it need not keep them.
pub fn has_handled_all(home: &Home) -> bool {
    let waits = "SELECT EXISTS (SELECT 1 FROM incoming_message WHERE state = 'waiting')";
    let waits = database(home).query_row(waits, [], |row| row.get::<_, bool>(0));
    !waits.expect("the messages")
}

/// Why a command was refused.
fn refused(home: &Home, args: &[&str]) -> String {
    let output = home.run(args);
    assert!(!output.status.success(), "{args:?}");
    String::from_utf8(output.stderr).expect("utf-8")
}

pub fn item(home: &Home, key: &str) -> Value {
    let shown = home.ok(&["item", "show", key, "--json"]);
    let shown: Value = serde_json::from_str(&shown).expect("json");
    shown["item"].clone()
}

/// The Main Machine, whose item S-1 is at `mini`, where its agent has started.
fn mac_with_an_item_at_mini(hub: &TestHub) -> (Home, TestDispatch) {
    let mac = main_machine(hub);
    mac.ok(&["item", "new", "work"]);
    mac.ok(&["item", "move", "S-1", "ready"]);
    let dispatch = dispatched(&database(&mac), "S-1", "mini");
    (mac, dispatch)
}

/// The same item on `mini`, with its agent at work.
fn mini_with_the_item(dispatch: &TestDispatch) -> Home {
    let mini = Home::new();
    mini.ok(&["item", "new", "work"]);
    mini.ok(&["item", "move", "S-1", "ready"]);
    received(&database(&mini), dispatch);
    mini
}

#[test]
fn the_main_machine_does_not_take_an_agent_elsewhere_for_gone() {
    let hub = TestHub::start();
    let (mac, _) = mac_with_an_item_at_mini(&hub);
    mac.ok(&["item", "new", "here"]);
    mac.ok(&["item", "move", "S-2", "ready"]);
    // Nobody hears of an agent in the first seconds, and Herdr lists none of the two.
    let database = database(&mac);
    let age = "UPDATE item SET status = 'in_progress', updated_at = '2026-12-01T00:00:00Z',
                               agent_name = COALESCE(agent_name, 'scrum-demo-s-2')";
    database.execute(age, []).expect("age");
    mac.ok(&["sync"]);
    assert_eq!(item(&mac, "S-1")["status"], "in_progress");
    assert_eq!(item(&mac, "S-1")["agent_name"], test_dispatch::AGENT);
    assert_eq!(item(&mac, "S-2")["status"], "review");

    for args in [
        &["item", "archive", "S-1"][..],
        &["item", "edit", "S-1", "--clear-machine"][..],
    ] {
        let why = refused(&mac, args);
        assert!(why.contains("S-1 has been dispatched to mini"), "{why}");
    }

    // A cancelled item is at no machine.
    mac.ok(&["item", "move", "S-1", "cancelled"]);
    let outcome = database.query_row("SELECT outcome FROM dispatch", [], |row| {
        row.get::<_, String>(0)
    });
    assert_eq!(outcome.expect("the dispatch"), "cancelled");
    mac.ok(&["item", "archive", "S-1"]);
}

#[test]
fn the_other_machine_leaves_the_review_to_the_main_machine() {
    let hub = TestHub::start();
    let (_mac, dispatch) = mac_with_an_item_at_mini(&hub);
    let mini = mini_with_the_item(&dispatch);
    let repo = mini.path("demo");
    git_init(&repo);
    git_run(
        &repo,
        &["worktree", "add", "-q", "-b", "scrum/demo/s-1", "../s-1"],
    );
    mini.configure("[review]\nauto = true\n");
    mini.ok(&["item", "new", "own"]);
    for status in ["ready", "in-progress"] {
        mini.ok(&["item", "move", "S-2", status]);
    }
    let own_pane = "w5:p1";
    mini.ok(&["item", "link", "S-2", "--pane", own_pane, "--agent", "dev"]);
    for (key, pane) in [("S-1", test_dispatch::PANE), ("S-2", own_pane)] {
        // As the agent itself does.
        let mut report = mini.command(&["item", "move", key, "review", "--summary", "done"]);
        let report = report.env("HERDR_PANE_ID", pane).output();
        assert!(
            report.as_ref().is_ok_and(|it| it.status.success()),
            "{report:?}"
        );
        assert_eq!(item(&mini, key)["status"], "review");
    }
    let reviewed: Vec<String> = {
        let database = database(&mini);
        let mut stmt = database
            .prepare("SELECT i.key FROM auto_review a JOIN item i ON i.id = a.item_id")
            .expect("the table");
        let keys = stmt.query_map([], |row| row.get(0)).expect("read");
        keys.collect::<Result<_, _>>().expect("read")
    };
    assert_eq!(reviewed, ["S-2"]);
    // Without Automatic Review the human would be asked to do it.
    mini.configure("enabled = true");
    mini.ok(&["sync"]);
    let told = mini.notifications();
    assert!(!told.contains("S-1") && told.contains("S-2"), "{told}");

    let why = refused(&mini, &["item", "move", "S-1", "done"]);
    assert!(why.contains("S-1 came from the main machine"), "{why}");
}

/// A restored board is another one, which no other machine knows.
#[test]
fn a_restored_item_is_at_no_machine_and_from_none() {
    let hub = TestHub::start();
    let (mac, dispatch) = mac_with_an_item_at_mini(&hub);
    let mini = mini_with_the_item(&dispatch);
    for home in [&mac, &mini] {
        let file = home.path("backup.json");
        let file = file.to_str().expect("UTF-8");
        home.ok(&["backup", "--out", file]);
        home.ok(&["restore", "--from", file, "--as-slug", "restored"]);
        let restored = home.ok(&["--board", "restored", "item", "show", "S-1", "--json"]);
        let restored: Value = serde_json::from_str(&restored).expect("json");
        assert_eq!(restored["item"]["always_worktree"], true);
        assert_eq!(restored["item"]["machine"], item(home, "S-1")["machine"]);
        assert_eq!(restored["item"]["agent_name"], Value::Null);
        // It belongs to this computer alone, and the other one stays as it was.
        home.ok(&["--board", "restored", "item", "archive", "S-1"]);
        let why = refused(home, &["item", "archive", "S-1"]);
        assert!(why.contains("S-1"), "{why}");
    }
    assert_eq!(item(&mac, "S-1")["machine"], "mini");
}
