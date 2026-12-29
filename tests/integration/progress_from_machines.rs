//! Work that an agent on another machine has not finished yet: the main machine keeps it every few
//! minutes, says from when it is, and goes on with it once the item is taken back. As in
//! [`crate::reports_from_machines`], each of the two computers has a clone and a Herdr of its own.
//! The steps with the hub start the processes that look at the worktree and keep the commits.

use std::fs;

use serde_json::{Value, json};

use crate::auto_review::succeeded;
use crate::common::*;
use crate::reports_from_machines::*;
use crate::watch::Home;

const SAVED: &str = "refs/scrum/saved/s-1";

/// What `mac` has saved of S-1, or `null`.
fn saved(mac: &Home) -> Value {
    show(mac, 1)["saved_progress"].clone()
}

/// The file of S-1 that is saved on `mac`.
fn saved_file(mac: &Home, name: &str) -> String {
    let file = format!("{SAVED}:{name}");
    git(&mac.path("demo"), &["show", &file])
}

/// The line about it in the text of `item show`.
fn progress_line(home: &Home) -> Option<String> {
    let shown = home.ok(&["item", "show", "S-1"]);
    let line = shown.lines().find_map(|it| it.strip_prefix("  progress: "));
    line.map(|line| line.trim().to_string())
}

/// Both computers go on until `mac` has saved something that `is_it`.
///
/// `mini` may have looked at the worktree right before the test wrote anything there. It does not
/// wait here until it looks again.
pub fn wait_until_saved(machines: &Machines, what: &str, is_it: impl Fn(&Value) -> bool) -> Value {
    let mini = database(&machines.mini);
    wait_until(what, || {
        let again = "UPDATE sent_progress SET look_again_at = NULL WHERE sent_at IS NULL";
        mini.execute(again, []).expect("time passes");
        machines.pass_on();
        is_it(&saved(&machines.mac))
    });
    saved(&machines.mac)
}

/// Act as if `mini` had sent its last message some minutes ago.
pub fn minutes_pass(mini: &Home) {
    let past = "UPDATE sent_progress SET sent_at = '2026-12-28T08:30:00Z', look_again_at = NULL";
    database(mini).execute(past, []).expect("time passes");
}

#[test]
fn unfinished_work_is_kept_here_and_goes_on_the_branch_when_the_item_is_taken_back() {
    let machines = Machines::new(1, "");
    let Machines { mac, mini, .. } = &machines;
    assert_eq!(progress_line(mac).as_deref(), Some("nothing saved so far"));
    assert_eq!(saved(mac), Value::Null);
    let first = machines.commit(1, "one");
    let worktree = machines.worktree(1);
    fs::write(worktree.join("draft"), "half").expect("write");

    let shown = wait_until_saved(&machines, "the work is saved", Value::is_object);

    assert_eq!(saved_file(mac, "draft"), "half");
    assert_eq!(
        (&shown["machine"], &shown["commit"], &shown["last"]),
        (&json!("mini"), &json!(first), &json!(false))
    );
    assert_eq!(shown["changes_left_out"], false);
    let changes = git(&mac.path("demo"), &["rev-parse", SAVED]);
    assert_eq!(shown["changes"], changes.as_str());
    let at = shown["at"].as_str().expect("a time");
    at.parse::<jiff::Timestamp>().expect("RFC 3339");
    let line = progress_line(mac).expect("a line");
    assert!(
        line.starts_with("saved as of ") && line.ends_with(", with what was not committed"),
        "{line}"
    );
    assert_eq!(status(mac, 1), "in_progress");
    let status = git(&worktree, &["status", "--porcelain"]);
    assert_eq!(status, "?? draft");
    for home in [mac, mini] {
        let status = home.ok(&["hub", "status"]);
        assert!(!status.contains("unfinished work"), "{status}");
    }

    // The agent goes on until `mini` hears that the item was taken back.
    let second = machines.commit(1, "two");
    fs::write(worktree.join("notes"), "nearly").expect("write");
    let said = mac.ok(&["item", "take-back", "S-1"]);
    for part in [
        "mini is online",
        "What the agent had done by ",
        " is on this computer, with what was not committed then.",
        "mini is asked for what is missing here when the agent is stopped.",
        &format!("the work from mini is on the branch {}, at ", branch(1)),
        &format!("what was not committed is kept at {SAVED}"),
    ] {
        assert!(said.contains(part), "no {part:?} in {said}");
    }
    assert_eq!(machines.on_mac(1), first);
    let line = progress_line(mac).expect("a line");
    assert!(line.ends_with("; mini was asked for the rest"), "{line}");

    wait_until_saved(&machines, "the last changes have come", |it| {
        it["last"] == true
    });
    assert_eq!(machines.on_mac(1), second);
    assert_eq!(saved_file(mac, "notes"), "nearly");
    let parent = git(&mac.path("demo"), &["rev-parse", &format!("{SAVED}^")]);
    assert_eq!(parent, second);
    assert_eq!(show(mac, 1)["item"]["always_worktree"], true);
    assert_eq!(events(mac, 1, "progress_saved").len(), 2);
    let line = progress_line(mac).expect("a line");
    assert!(!line.contains("asked"), "{line}");
    // `mini` keeps its worktree and its branch.
    let there = fs::read_to_string(worktree.join("notes"));
    assert_eq!(there.expect("the worktree"), "nearly");

    // Nobody needs it any more.
    mac.ok(&["item", "move", "S-1", "cancelled"]);
    succeeded(mac.run(&["sync"]));
    let refs = git(&mac.path("demo"), &["for-each-ref", "refs/scrum/saved"]);
    assert_eq!(refs, "");
    assert_eq!((saved(mac), progress_line(mac)), (Value::Null, None));
}

#[test]
fn both_computers_say_what_is_too_large_to_be_sent() {
    let machines = Machines::new(1, "");
    let Machines { mac, mini, .. } = &machines;
    let first = machines.commit(1, "one");
    // It cannot be compressed: every number is the hash of the one before it.
    let mut state = 1_u64;
    let noise = (0..17 * 1024 * 1024 / 8).flat_map(|_| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state.to_le_bytes()
    });
    let noise: Vec<u8> = noise.collect();
    fs::write(machines.worktree(1).join("video"), noise).expect("write");

    let shown = wait_until_saved(&machines, "the commit is saved", Value::is_object);

    assert_eq!(
        (&shown["commit"], &shown["changes"]),
        (&json!(first), &Value::Null)
    );
    assert_eq!(shown["changes_left_out"], true);
    let line = progress_line(mac).expect("a line");
    assert!(
        line.ends_with("; what was not committed is only on mini"),
        "{line}"
    );
    let status = mini.ok(&["hub", "status"]);
    let why = "WARNING S-1: what is not committed is only here: with it, ";
    assert!(
        status.contains("  unfinished work not sent:\n") && status.contains(why),
        "{status}"
    );
    let status: Value = serde_json::from_str(&mini.ok(&["hub", "status", "--json"])).expect("json");
    let not_sent = status["progress_not_sent"].as_array().expect("a list");
    assert_eq!(not_sent.len(), 1, "{status}");
    let said = mac.ok(&["item", "take-back", "S-1"]);
    assert!(
        said.contains("was too large to send, so it is only on mini."),
        "{said}"
    );
    assert_eq!(machines.on_mac(1), first);
}
