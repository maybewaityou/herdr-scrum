//! `item take-back`: an item returns from another machine, which may be offline, against a
//! stand-in for the hub. The databases get what is there once the agent has started.

use std::fs;
use std::process::Output;

use jiff::SignedDuration;
use rusqlite::Connection;
use serde_json::{Value, json};

use crate::common::*;
use crate::dispatches::has_handled_all;
use crate::joined_boards::{LiveConnection, Machines, herdr_log, json_of, open_board, refused};
use crate::messages::send;
use crate::test_dispatch::{AGENT, PANE, TestDispatch, dispatched, received};
use crate::watch::Home;

const BRANCH: &str = "scrum/demo/s-1";
pub const WORKTREE: &str = "scrum-demo-s-1";

/// The computers `mac`, `mini` and `vps`. S-1 of `mac` is at `mini`, whose agent has made one
/// commit there and is about to make another one.
pub struct Three {
    pub machines: Machines,
    vps: Home,
    dispatch: TestDispatch,
    mac_live: LiveConnection,
}

pub fn database(home: &Home) -> Connection {
    Connection::open(home.path("state/scrum.db")).expect("open database")
}

impl Three {
    pub fn new() -> Self {
        let (machines, [mac_live, _]) = Machines::joined();
        let mac = &machines.mac;
        let vps = Home::new();
        let code = mac.ok(&["hub", "invite", "vps"]);
        vps.ok(&["hub", "connect", code.trim()]);
        machines.clone_for(&vps, &[]);
        vps.ok(&["boards", "join"]);

        mac.ok(&["item", "move", "S-1", "ready"]);
        let dispatch = dispatched(&database(mac), "S-1", "mini");
        let mini = &machines.mini;
        arrives(mini, &dispatch);
        let worktree = mini.path(WORKTREE).display().to_string();
        let demo = mini.path("demo");
        git_run(&demo, &["worktree", "add", "-q", "-b", BRANCH, &worktree]);
        let database = mini.path("state/scrum.db");
        record_worktree(&database, "demo", "S-1", &mini.path(WORKTREE));
        let commit = ["commit", "--quiet", "--allow-empty", "-m", "not sent yet"];
        git_run(&mini.path(WORKTREE), &commit);
        fs::write(mini.path(WORKTREE).join("draft.txt"), "half").expect("write");
        Self {
            machines,
            vps,
            dispatch,
            mac_live,
        }
    }

    pub fn mac(&self) -> &Home {
        &self.machines.mac
    }

    pub fn mini(&self) -> &Home {
        &self.machines.mini
    }

    /// Something from the agent at `mini` comes to `mac` now.
    fn comes_late(&self, number: usize, kind: &str, more: Value) {
        let mut payload = self.dispatch.payload();
        let more = more.as_object().expect("an object").clone();
        payload.as_object_mut().expect("an object").extend(more);
        let id = send(&self.machines.hub, self.mac(), number, kind, &payload);
        wait_until("mac has dealt with it", || {
            let messages = self.machines.hub.messages();
            messages.iter().any(|it| it.id == id && it.is_done) && has_handled_all(self.mac())
        });
    }

    /// `mini` has stopped its agent and nothing else, and kept what the agent has made.
    fn wait_for_mini(&self) {
        let mini = self.mini();
        let close = format!("pane close {PANE}");
        wait_until("mini has let go of the item", || {
            local_item(mini) == ("ready".to_string(), None)
        });
        assert_eq!(closed(mini), [close]);
        let subject = git(&mini.path("demo"), &["log", "-1", "--format=%s", BRANCH]);
        assert_eq!(subject.trim(), "not sent yet");
        let draft = fs::read_to_string(mini.path(WORKTREE).join("draft.txt"));
        assert_eq!(draft.expect("the worktree"), "half");
    }
}

/// The item of the dispatch is on the joined board of `home`, and its agent is at work.
fn arrives(home: &Home, dispatch: &TestDispatch) {
    let database = database(home);
    let add = "INSERT INTO item (board_id, key, kind, title, status, created_at, updated_at)
               SELECT board_id, ?1, 'task', 'work', 'ready', '', '' FROM joined_board";
    database.execute(add, [&dispatch.key]).expect("the item");
    received(&database, dispatch);
    let log = herdr_log(home);
    list_agents(
        &log,
        &[(AGENT, PANE, "working"), ("other", "w1:p2", "idle")],
    );
    add_pane(&log, PANE, "w1:t1", "");
}

/// The status and the pane of S-1 in the database of this computer. Its commands show the
/// board of `mac`.
fn local_item(home: &Home) -> (String, Option<String>) {
    let select = "SELECT status, pane_id FROM item WHERE key = 'S-1'";
    let item = database(home).query_row(select, [], |row| Ok((row.get(0)?, row.get(1)?)));
    item.expect("the item")
}

/// All that Herdr on this computer was told to close.
fn closed(home: &Home) -> Vec<String> {
    let log = fs::read_to_string(herdr_log(home)).unwrap_or_default();
    let close = log.lines().filter(|line| line.contains(" close "));
    close.map(str::to_string).collect()
}

/// `item start` for S-1 with an agent on this computer.
fn start(home: &Home) -> Value {
    let mut start = home.command(&["item", "start", "S-1", "--json"]);
    let output = start.env("FAKE_HERDR_LOG", herdr_log(home)).output();
    let output = output.expect("run herdr-scrum");
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).expect("json")
}

fn item(home: &Home) -> Value {
    json_of(home, &["item", "show", "S-1", "--json"])
}

#[test]
fn an_item_comes_back_from_a_machine_that_is_online() {
    let three = Three::new();
    let mac = three.mac();
    // The list of the machines is from before `mini` was there again.
    wait_until("mac knows that mini is online", || {
        let status = json_of(mac, &["hub", "status", "--json"]).to_string();
        status.contains("mini") && !status.contains(r#""online":false"#)
    });

    let says = mac.ok(&["item", "take-back", "S-1"]);

    for part in [
        "S-1 is taken back from mini\n",
        "The agent is stopped. Its worktree and its branch stay on mini.",
        "mini is asked for what is missing here when the agent is stopped.",
        "That also stays there, on the branch scrum/demo/s-1.",
        "S-1 goes back to Ready.",
    ] {
        assert!(says.contains(part), "no {part:?} in {says}");
    }
    let shown = item(mac);
    assert_eq!(shown["item"]["status"], "ready");
    assert_eq!(shown["item"]["machine"], Value::Null);
    assert_ne!(shown["item"]["always_worktree"], true);
    let history = shown["events"].as_array().expect("the history");
    let taken_back = history.iter().filter(|it| it["kind"] == "taken_back");
    let notes: Vec<&Value> = taken_back.map(|it| &it["note"]).collect();
    assert_eq!(notes, ["taken back from mini"]);
    // `mini` hears of it and lets go. Its Live Connection starts only now, so that it has not
    // saved progress of the worktree here before the item is taken back.
    let _mini_live = LiveConnection::of(three.mini());
    three.wait_for_mini();

    let again = refused(mac, &["item", "take-back", "S-1"]);
    assert!(again.contains("S-1 is not at another machine"), "{again}");
}

#[test]
fn an_item_starts_here_while_its_machine_is_offline_and_what_comes_late_has_no_effect() {
    let three = Three::new();
    let mac = three.mac();
    let hub = &three.machines.hub;
    hub.last_seen("mini", SignedDuration::from_mins(12));
    let taken = json_of(mac, &["item", "take-back", "S-1", "--json"]);
    assert_eq!(
        (&taken["key"], &taken["status"]),
        (&json!("S-1"), &json!("ready"))
    );

    // No commits have come back, so it starts as the board says.
    let started = start(mac);
    assert_eq!(started["workspace_mode"], "shared");
    let before = item(mac);
    assert_eq!(before["item"]["status"], "in_progress");

    // The agent there does not know yet that nobody waits for it.
    three.comes_late(
        1,
        "status",
        json!({ "agent": "blocked", "note": "which key?" }),
    );
    three.comes_late(
        2,
        "report",
        json!({ "summary": "done", "head": "1f0c5b0d" }),
    );
    assert_eq!(item(mac)["item"], before["item"]);
    assert_eq!(item(mac)["events"], before["events"]);
    assert_eq!(local_item(three.mini()).0, "in_progress");

    let _mini_live = LiveConnection::of(three.mini());
    three.wait_for_mini();
    assert_eq!(item(mac)["item"], before["item"]);
}

#[test]
fn an_item_goes_to_a_third_machine_after_it_was_taken_back() {
    let three = Three::new();
    let mac = three.mac();
    mac.ok(&["item", "take-back", "S-1"]);
    let next = dispatched(&database(mac), "S-1", "vps");
    arrives(&three.vps, &next);
    let _live = [three.mini(), &three.vps].map(LiveConnection::of);

    three.wait_for_mini();

    three.comes_late(
        1,
        "report",
        json!({ "summary": "done", "head": "1f0c5b0d" }),
    );
    let shown = item(mac);
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["item"]["machine"], "vps");
    // The agent there goes on.
    let at_work = ("in_progress".to_string(), Some(PANE.to_string()));
    assert_eq!(local_item(&three.vps), at_work);
    assert_eq!(closed(&three.vps), [""; 0]);
}

/// Work that has come back is not lost: the next agent goes on with it, in a worktree.
#[test]
fn an_item_whose_commits_have_come_back_goes_on_with_its_branch() {
    let three = Three::new();
    let mac = three.mac();
    let demo = mac.path("demo");
    git_run(&demo, &["checkout", "-q", "-b", BRANCH]);
    git_run(&demo, &["commit", "-q", "--allow-empty", "-m", "reported"]);
    git_run(&demo, &["checkout", "-q", "main"]);
    let report = "UPDATE dispatch SET reported_at = started_at";
    database(mac).execute(report, []).expect("report");

    let says = mac.ok(&["item", "take-back", "S-1"]);
    assert!(
        says.contains("What was reported is on this computer. Nothing has come since."),
        "{says}"
    );
    assert_eq!(item(mac)["item"]["always_worktree"], true);
    let started = start(mac);
    assert_eq!(started["workspace_mode"], "worktree");
    assert_eq!(started["branch"], BRANCH);
    let log = fs::read_to_string(herdr_log(mac)).expect("the log");
    let create = log.lines().find(|line| line.starts_with("worktree create"));
    let create = create.expect("a worktree");
    // Herdr would cut a new branch from this.
    assert!(
        create.contains(BRANCH) && !create.contains("--base"),
        "{create}"
    );
    let subject = git(&demo, &["log", "-1", "--format=%s", BRANCH]);
    assert_eq!(subject.trim(), "reported");
}

#[test]
fn neither_computer_ends_the_connection_while_an_item_is_at_the_other_one() {
    let three = Three::new();
    let (mac, mini) = (three.mac(), three.mini());
    let command = "herdr-scrum --board demo item take-back S-1";
    for (args, what) in [
        (
            &["boards", "unshare"][..],
            "board demo cannot be unshared yet",
        ),
        (&["hub", "revoke", "mini"], "mini cannot be revoked yet"),
        (
            &["hub", "disconnect"],
            "this computer cannot disconnect yet",
        ),
    ] {
        let says = refused(mac, args);
        for part in [what, "S-1 (In Progress, on mini)", command] {
            assert!(says.contains(part), "{args:?}: no {part:?} in {says}");
        }
    }
    for args in [&["boards", "leave"][..], &["hub", "disconnect"]] {
        let says = refused(mini, args);
        for part in [
            "demo: S-1; take them back on mac",
            command,
            "hub disconnect --force",
        ] {
            assert!(says.contains(part), "{args:?}: no {part:?} in {says}");
        }
    }
    assert_eq!(three.machines.hub.machines(), ["mac", "mini", "vps"]);
    assert_eq!(three.machines.hub.joined("demo"), ["mini", "vps"]);

    // Nobody is at `vps`.
    mac.ok(&["hub", "revoke", "vps"]);

    // The way out if `mac` never comes back.
    let mut force = mini.command(&["hub", "disconnect", "--force"]);
    let output = force.env("FAKE_HERDR_LOG", herdr_log(mini)).output();
    let output = output.expect("run herdr-scrum");
    assert!(output.status.success(), "{output:?}");
    three.wait_for_mini();

    mac.ok(&["item", "take-back", "S-1"]);
    for args in [&["hub", "revoke", "mini"][..], &["boards", "unshare"]] {
        mac.ok(args);
    }
    drop(three.mac_live);
    three.machines.mac.ok(&["hub", "disconnect"]);
}

/// `mini` knows that S-1 was taken back, but Herdr did not answer when it was to stop the agent.
fn is_taken_back_but_at_work(mini: &Home) {
    let end = "UPDATE received_dispatch SET step = 'ended', stop_reason = 'taken_back'";
    database(mini).execute(end, []).expect("end");
}

/// `mini` knows that S-1 is Done or cancelled at its Main Machine, but its agent is still at work.
fn is_finished_but_at_work(mini: &Home, reason: &str) {
    let end = format!("UPDATE received_dispatch SET step = 'ended', stop_reason = '{reason}'");
    database(mini).execute(&end, []).expect("end");
}

/// The number of rows in `table` in the database of `home`.
fn rows(home: &Home, table: &str) -> i64 {
    let query = format!("SELECT count(*) FROM {table}");
    database(home)
        .query_row(&query, [], |row| row.get(0))
        .expect("count")
}

/// A command while Herdr does not answer.
fn without_herdr(home: &Home, args: &[&str]) -> Output {
    let mut command = home.command(args);
    let output = command.env("HERDR_BIN_PATH", "/nonexistent/herdr").output();
    output.expect("run herdr-scrum")
}

#[test]
fn a_board_is_left_only_once_the_old_agent_is_stopped() {
    let three = Three::new();
    let mini = three.mini();
    three.mac().ok(&["item", "take-back", "S-1"]);
    is_taken_back_but_at_work(mini);

    for args in [&["boards", "leave"][..], &["hub", "disconnect"]] {
        let output = without_herdr(mini, args);
        let says = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        for part in [
            "demo: S-1: look for the agent: failed to run herdr",
            "run this again once Herdr answers",
            "hub disconnect --force",
        ] {
            assert!(says.contains(part), "{args:?}: no {part:?} in {says}");
        }
        let at_work = ("in_progress".to_string(), Some(PANE.to_string()));
        assert_eq!(local_item(mini), at_work);
    }
    assert_eq!(three.machines.hub.joined("demo"), ["mini", "vps"]);

    let mut leave = mini.command(&["boards", "leave"]);
    let output = leave.env("FAKE_HERDR_LOG", herdr_log(mini)).output();
    let output = output.expect("run herdr-scrum");
    assert!(output.status.success(), "{output:?}");
    three.wait_for_mini();
    assert_eq!(three.machines.hub.joined("demo"), ["vps"]);
}

#[test]
fn a_forced_end_names_the_agents_that_may_still_be_at_work() {
    let three = Three::new();
    let mini = three.mini();
    is_taken_back_but_at_work(mini);
    let output = without_herdr(mini, &["hub", "disconnect", "--force"]);
    let says = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{output:?}");
    let warning = "warning: the agent of S-1 on board demo may still be at work; close its pane \
                   yourself: look for the agent: failed to run herdr";
    assert!(says.contains(warning), "{says}");
    // Herdr still does not answer, but there is no connection any more that could be kept.
    let again = without_herdr(mini, &["hub", "disconnect"]);
    assert!(again.status.success(), "{again:?}");
    let says = String::from_utf8_lossy(&again.stdout);
    assert_eq!(says, "this computer is not connected to a hub\n");
    assert_eq!(local_item(mini).0, "in_progress");
}

#[test]
fn a_finished_item_is_stopped_before_leaving_and_refused_while_herdr_does_not_answer() {
    let three = Three::new();
    let mini = three.mini();
    is_finished_but_at_work(mini, "done");
    let worktree = mini.path(WORKTREE);
    let at_work = ("in_progress".to_string(), Some(PANE.to_string()));

    for args in [&["boards", "leave"][..], &["hub", "disconnect"]] {
        let output = without_herdr(mini, args);
        let says = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        for part in [
            "demo: S-1: look for the agent: failed to run herdr",
            "are already finished",
            "run this again once Herdr answers",
            "hub disconnect --force",
        ] {
            assert!(says.contains(part), "{args:?}: no {part:?} in {says}");
        }
        assert_eq!(local_item(mini), at_work, "{args:?}");
        assert_eq!(rows(mini, "hub"), 1, "{args:?}");
        assert_eq!(rows(mini, "joined_board"), 1, "{args:?}");
        assert!(worktree.is_dir(), "{args:?}");
        let draft = fs::read_to_string(worktree.join("draft.txt")).expect("the draft");
        assert_eq!(draft, "half", "{args:?}");
    }
    assert_eq!(three.machines.hub.joined("demo"), ["mini", "vps"]);

    // Once Herdr answers, leaving stops the agent and tells where only this computer's work
    // stays.
    let mut leave = mini.command(&["boards", "leave"]);
    let output = leave.env("FAKE_HERDR_LOG", herdr_log(mini)).output();
    let output = output.expect("run herdr-scrum");
    assert!(output.status.success(), "{output:?}");
    let says = String::from_utf8_lossy(&output.stderr);
    for part in [
        "warning: S-1 on board demo is finished, but its worktree ",
        "on branch scrum/demo/s-1 stays here: it has changes that are not committed",
    ] {
        assert!(says.contains(part), "no {part:?} in {says}");
    }
    assert_eq!(closed(mini), [format!("pane close {PANE}")]);
    let draft = fs::read_to_string(worktree.join("draft.txt")).expect("the draft");
    assert_eq!(draft, "half");
    let subject = git(&mini.path("demo"), &["log", "-1", "--format=%s", BRANCH]);
    assert_eq!(subject, "not sent yet");
    assert_eq!(local_item(mini), ("done".to_string(), None));
    assert_eq!(three.machines.hub.joined("demo"), ["vps"]);
}

#[test]
fn a_finished_item_with_nothing_left_here_is_removed_before_disconnecting() {
    let three = Three::new();
    let mini = three.mini();
    let tip = git(&mini.path("demo"), &["rev-parse", BRANCH]);
    fs::remove_file(mini.path(WORKTREE).join("draft.txt")).expect("remove draft");
    let end = "UPDATE received_dispatch
               SET step = 'ended', stop_reason = 'done', reported_commit = ?1";
    database(mini).execute(end, [&tip]).expect("finish");

    let mut disconnect = mini.command(&["hub", "disconnect"]);
    let output = disconnect.env("FAKE_HERDR_LOG", herdr_log(mini)).output();
    let output = output.expect("run herdr-scrum");
    assert!(output.status.success(), "{output:?}");
    let says = String::from_utf8_lossy(&output.stderr);
    assert!(!says.contains("stays here"), "{says}");
    assert_eq!(closed(mini), [format!("pane close {PANE}")]);
    assert!(!mini.path(WORKTREE).exists());
    assert_eq!(git(&mini.path("demo"), &["branch", "--list", BRANCH]), "");
    assert_eq!(local_item(mini), ("done".to_string(), None));
    assert_eq!((rows(mini, "hub"), rows(mini, "joined_board")), (0, 0));
}

/// Git ignores what the human has in there, so nothing else would keep it.
#[test]
fn a_finished_item_leaves_a_checkout_that_the_board_has_not_created() {
    let three = Three::new();
    let mini = three.mini();
    let (demo, mine) = (mini.path("demo"), mini.path("mine"));
    let tip = git(&demo, &["rev-parse", BRANCH]);
    fs::remove_file(mini.path(WORKTREE).join("draft.txt")).expect("remove draft");
    let own = mini.path(WORKTREE).display().to_string();
    git_run(&demo, &["worktree", "remove", &own]);
    let place = mine.to_str().expect("UTF-8");
    git_run(&demo, &["worktree", "add", "-q", place, BRANCH]);
    fs::write(demo.join(".git/info/exclude"), "local.env\n").expect("ignore it");
    fs::write(mine.join("local.env"), "mine").expect("write");
    let end = "UPDATE received_dispatch
               SET step = 'ended', stop_reason = 'done', reported_commit = ?1";
    database(mini).execute(end, [&tip]).expect("finish");

    let mut disconnect = mini.command(&["hub", "disconnect"]);
    let output = disconnect.env("FAKE_HERDR_LOG", herdr_log(mini)).output();
    let output = output.expect("run herdr-scrum");

    assert!(output.status.success(), "{output:?}");
    let says = String::from_utf8_lossy(&output.stderr);
    let stays = "its branch scrum/demo/s-1 stays here: it is checked out in ";
    assert!(says.contains(stays), "{says}");
    let kept = fs::read_to_string(mine.join("local.env")).expect("my file");
    assert_eq!(kept, "mine");
    assert_eq!(git(&mine, &["rev-parse", "HEAD"]), tip);
}

#[test]
fn a_forced_end_names_the_finished_items_that_may_still_be_at_work() {
    let three = Three::new();
    let mini = three.mini();
    is_finished_but_at_work(mini, "cancelled");
    let worktree = mini.path(WORKTREE);
    let output = without_herdr(mini, &["hub", "disconnect", "--force"]);
    let says = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{output:?}");
    for part in [
        "warning: the agent of S-1 on board demo may still be at work; close its pane yourself: \
         look for the agent: failed to run herdr",
        "its worktree ",
        "and its branch scrum/demo/s-1 stay here",
    ] {
        assert!(says.contains(part), "no {part:?} in {says}");
    }
    assert_eq!(
        fs::read_to_string(worktree.join("draft.txt")).expect("the draft"),
        "half"
    );
    let branch = git(&worktree, &["rev-parse", "--abbrev-ref", "HEAD"]);
    assert_eq!(branch, BRANCH);
    // Herdr still does not answer, but there is no connection any more that could be kept.
    let again = without_herdr(mini, &["hub", "disconnect"]);
    assert!(again.status.success(), "{again:?}");
    let says = String::from_utf8_lossy(&again.stdout);
    assert_eq!(says, "this computer is not connected to a hub\n");
}

#[test]
fn the_board_asks_before_it_takes_an_item_back() {
    let three = Three::new();
    let mac = three.mac();
    three
        .machines
        .hub
        .last_seen("mini", SignedDuration::from_mins(12));
    mac.configure("[ui]\nrefresh_secs = 1");
    let mut board = open_board(mac);
    board.wait_to_see("first on");
    // S-1 is the only item in progress.
    board.send("/S-1\r");
    board.send("M");
    board.wait_to_see("Take back S-1 from mini?");
    board.wait_to_see("scrum/demo/s-1");
    board.send("n");
    board.wait_until("the question is gone", |shown| {
        !shown.contains("Take back S-1")
    });
    assert_eq!(item(mac)["item"]["machine"], "mini");

    board.send("M");
    board.wait_to_see("Take back S-1 from mini?");
    board.send("y");
    board.wait_to_see("S-1 is taken back from mini; it is Ready now");
    assert_eq!(item(mac)["item"]["status"], "ready");
    let _mini_live = LiveConnection::of(three.mini());
    three.wait_for_mini();
}
