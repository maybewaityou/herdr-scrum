//! `item start` for items that another machine works on, against a stand-in for the hub. The
//! tests say what that machine answers.

use std::cell::Cell;
use std::fs;
use std::path::PathBuf;
use std::process::Output;
use std::thread::sleep;
use std::time::Duration;

use jiff::SignedDuration;
use rusqlite::Connection;
use serde_json::{Value, json};

use crate::common::{git, git_run, wait_until, with_git, write_config};
use crate::live_connection::Process;
use crate::messages::{main_machine, send};
use crate::screen::Screen;
use crate::test_hub::{Fault, Message, TestHub};
use crate::watch::Home;

pub const AGENT: &str = "scrum-demo-s-1";

/// The computer `mac` with the board `demo`, whose items S-1 to S-3 are Ready, and a clone of
/// its repository as `mini` has it, which is Online and has joined the board.
pub struct Machines {
    pub hub: TestHub,
    pub mac: Home,
    /// How many messages `mini` has sent.
    sent: Cell<usize>,
}

impl Machines {
    pub fn new() -> Self {
        let hub = TestHub::start();
        let mac = main_machine(&hub);
        hub.last_seen("mini", SignedDuration::ZERO);
        // Only what the items are about is told.
        mac.configure("enabled = true");
        mac.ok(&["watch", "install"]);
        for (key, title) in [("S-1", "first"), ("S-2", "second"), ("S-3", "third")] {
            mac.ok(&["item", "new", title]);
            mac.ok(&["item", "move", key, "ready"]);
        }
        let machines = Self {
            hub,
            mac,
            sent: Cell::new(0),
        };
        let from = machines.mac.path("demo");
        let clone = machines.clone_at_mini();
        fs::create_dir(&clone).expect("dir");
        let from = from.to_str().expect("UTF-8");
        git_run(&clone, &["clone", "--quiet", from, "."]);
        machines
    }

    pub fn clone_at_mini(&self) -> PathBuf {
        self.mac.path("clone")
    }

    /// Commit something on `main` here, and return the commit.
    pub fn commit(&self, name: &str) -> String {
        let repo = self.mac.path("demo");
        fs::write(repo.join(name), name).expect("write");
        git(&repo, &["add", name]);
        git(&repo, &["commit", "--quiet", "-m", name]);
        git(&repo, &["rev-parse", "main"])
    }

    /// Have `mini` send a message.
    pub fn answer(&self, kind: &str, payload: &Value) {
        self.sent.set(self.sent.get() + 1);
        send(&self.hub, &self.mac, self.sent.get(), kind, payload);
    }

    /// The same about a Dispatch, and handle it here.
    pub fn answer_to(&self, start: &Message, kind: &str, more: &Value) {
        let mut payload = json!({ "format": 1, "key": key(start), "dispatch": start.id });
        let more = more.as_object().expect("an object").clone();
        payload.as_object_mut().expect("an object").extend(more);
        self.answer(kind, &payload);
        self.tick();
    }

    /// `mini` has these commits, and says so.
    fn has(&self, commits: &[&str]) {
        let payload = json!({ "format": 1, "commits": commits, "dispatch": null });
        self.answer("has", &payload);
        self.tick();
    }

    pub fn tick(&self) {
        let output = self.mac.tick();
        assert!(output.status.success(), "{output:?}");
    }

    /// Run a command that starts an agent on this computer as well.
    pub fn start_here(&self, args: &[&str]) -> String {
        let mut command = self.mac.command(args);
        let output = command
            .env("FAKE_HERDR_LOG", self.mac.path("herdr.log"))
            .output();
        let output = output.expect("run herdr-scrum");
        assert!(output.status.success(), "{args:?}: {output:?}");
        text(&output.stdout)
    }

    /// The `start` messages that the hub has got.
    pub fn starts(&self) -> Vec<Message> {
        let messages = self.hub.messages().into_iter();
        messages.filter(|it| it.kind == "start").collect()
    }

    /// The only one.
    pub fn start(&self) -> Message {
        let mut starts = self.starts();
        assert_eq!(starts.len(), 1, "{starts:?}");
        starts.remove(0)
    }

    /// `mini` gets all messages for it.
    pub fn pick_up(&self) {
        let mini = self.hub.machine_id("mini");
        self.hub
            .change_messages(|it| it.is_taken |= it.to == mini && !it.is_withdrawn);
    }

    pub fn database(&self) -> Connection {
        Connection::open(self.mac.path("state/scrum.db")).expect("open database")
    }

    /// What could not be sent is tried again with the next step.
    fn do_not_wait(&self) {
        let again = "UPDATE outgoing_message SET retry_at = failed_at";
        self.database().execute(again, []).expect("again");
    }

    /// Everything about dispatches has happened that much earlier.
    pub fn wait(&self, minutes: i64) {
        let earlier = |column: &str| {
            format!("{column} = strftime('%Y-%m-%dT%H:%M:%SZ', {column}, '-{minutes} minutes')")
        };
        let columns = [earlier("dispatched_at"), earlier("sent_at")].join(", ");
        let update = format!("UPDATE dispatch SET {columns}");
        self.database().execute(&update, []).expect("age");
    }

    pub fn show(&self, key: &str) -> Value {
        let shown = self.mac.ok(&["item", "show", key, "--json"]);
        serde_json::from_str(&shown).expect("json")
    }

    pub fn status(&self, key: &str) -> String {
        let shown = self.show(key);
        shown["item"]["status"]
            .as_str()
            .expect("status")
            .to_string()
    }

    /// The notes of this kind of event in the history of an item.
    pub fn history(&self, key: &str, kind: &str) -> Vec<String> {
        let shown = self.show(key);
        let events = shown["events"].as_array().expect("events").iter();
        let events = events.filter(|event| event["kind"] == kind);
        events
            .map(|event| event["note"].as_str().expect("note").to_string())
            .collect()
    }

    /// The item is up to the human, who has heard `why` exactly once, and nothing goes on.
    #[track_caller]
    pub fn has_failed(&self, key: &str, why: &str) {
        let shown = self.show(key);
        assert_eq!(shown["item"]["status"], "ready");
        assert_eq!(shown["item"]["machine"], "mini");
        assert_eq!(shown["dispatch"], Value::Null);
        assert_eq!(
            self.history(key, "dispatch_failed").pop().as_deref(),
            Some(why)
        );
        let before = self.starts().len();
        self.tick();
        self.tick();
        assert_eq!(self.starts().len(), before, "nobody tries again");
        let told = self.mac.notifications();
        let told: Vec<_> = told.lines().filter(|line| line.contains(key)).collect();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].contains(&format!("it was not started · {why}")),
            "{told:?}"
        );
        assert_eq!(self.waiting_for_the_human(), 1);
    }

    /// How many items it is the turn of the human for.
    pub fn waiting_for_the_human(&self) -> usize {
        let boards = self.mac.ok(&["boards", "--json"]);
        let boards: Value = serde_json::from_str(&boards).expect("json");
        let turns = boards[0]["your_turn"].as_u64().expect("a number");
        usize::try_from(turns).expect("a few")
    }

    pub fn refused(&self, args: &[&str]) -> String {
        let output = self.mac.run(args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        text(&output.stderr)
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("utf-8")
}

/// Run a command from a message as a human would paste it, with the settings of `home`.
fn run_as_a_human(home: &Home, command: &str) {
    let mut shell = with_git("sh");
    let configured = home.command(&[]);
    for (name, value) in configured.get_envs() {
        if let Some(value) = value {
            shell.env(name, value);
        }
    }
    shell.args(["-c", command]).current_dir(home.path("demo"));
    let output = shell.output().expect("run the command");
    assert!(output.status.success(), "{command}: {output:?}");
}

pub fn payload(message: &Message) -> Value {
    serde_json::from_str(&message.payload).expect("json")
}

pub fn key(start: &Message) -> String {
    payload(start)["key"].as_str().expect("a key").to_string()
}

#[test]
fn an_item_starts_on_another_machine_with_the_settings_of_this_one() {
    let machines = Machines::new();
    let Machines { hub, mac, .. } = &machines;
    let old = git(&machines.clone_at_mini(), &["rev-parse", "main"]);
    machines.has(&[&old]);
    machines.commit("one");
    let commit = machines.commit("two");
    // Work that is not on the Base Branch stays here.
    git(&mac.path("demo"), &["branch", "other"]);
    write_config(
        &mac.path("config"),
        "agent_language = \"zh\"\n[worktree]\nsetup = \"pnpm install\"\n\
         [dod]\nenforce = \"block\"\ntimeout_secs = 90\n\
         items = [{ text = \"tests pass\", check = \"cargo test\" }, { text = \"docs\" }]\n",
    );
    mac.ok(&[
        "item",
        "edit",
        "S-1",
        "--points",
        "3",
        "--priority",
        "1",
        "--label",
        "web",
        "--description",
        "why",
        "--acceptance",
        "- it works",
    ]);

    let started = mac.ok(&["item", "start", "S-1", "--on", "mini", "--json"]);
    let started: Value = serde_json::from_str(&started).expect("json");
    let start = machines.start();
    assert_eq!(
        started,
        json!({
            "key": "S-1",
            "machine": "mini",
            "dispatch": start.id,
            "agent": "claude",
            "branch": "scrum/demo/s-1",
            "base_branch": "main",
            "base_commit": commit,
            "setup": "pnpm install",
            "dry_run": false,
            "earlier_work": null,
            "warning": null,
        })
    );
    assert_eq!(start.to, hub.machine_id("mini"));
    assert_eq!(
        payload(&start),
        json!({
            "format": 1,
            "key": "S-1",
            "item": {
                "title": "first",
                "kind": "task",
                "points": 3,
                "priority": 1,
                "labels": ["web"],
                "description": "why",
                "acceptance": "- it works",
            },
            "branch": "scrum/demo/s-1",
            "base": { "branch": "main", "commit": commit },
            "agent": "claude",
            "language": "zh",
            "setup": "pnpm install",
            "definition_of_done": [
                { "text": "tests pass", "check": "cargo test" },
                { "text": "docs", "check": null },
            ],
            "check_timeout_secs": 90,
        })
    );

    // The Bundle has the two commits, and needs the one that is there.
    let bundle = mac.path("bundle");
    let file = start.file.as_deref().expect("a bundle");
    fs::write(&bundle, hub.file("demo", file)).expect("write");
    let bundle = bundle.to_str().expect("UTF-8");
    let clone = machines.clone_at_mini();
    let verified = git(&clone, &["bundle", "verify", bundle]);
    assert!(verified.contains(&old), "{verified}");
    let packed = fs::read(bundle).expect("read");
    let header = String::from_utf8_lossy(&packed);
    let header: Vec<&str> = header
        .split("\n\n")
        .next()
        .expect("a header")
        .lines()
        .collect();
    assert_eq!(header.len(), 3, "{header:?}");
    git(&clone, &["bundle", "unbundle", bundle]);
    let new = git(
        &clone,
        &["rev-list", "--count", &format!("{old}..{commit}")],
    );
    assert_eq!(new, "2");
    assert_eq!(machines.show("S-1")["item"]["machine"], "mini");
}

#[test]
fn an_item_is_ready_until_the_agent_has_started_there() {
    let machines = Machines::new();
    let Machines { mac, .. } = &machines;
    mac.ok(&["item", "edit", "S-1", "--machine", "mini"]);
    let started = mac.ok(&["item", "start", "S-1"]);
    let says = "dispatched S-1 to mini; it stays Ready until its agent has started there\n";
    assert!(started.starts_with(says), "{started}");

    let shown = machines.show("S-1");
    let start = machines.start();
    assert_eq!(shown["item"]["status"], "ready");
    assert_eq!(shown["dispatch"]["id"], start.id);
    assert_eq!(shown["dispatch"]["machine"], "mini");
    assert_eq!(shown["dispatch"]["started_at"], Value::Null);
    let shown = mac.ok(&["item", "show", "S-1"]);
    let says = "  start:       dispatched to mini ";
    assert!(
        shown.contains(says) && shown.contains("its agent has not started yet"),
        "{shown}"
    );
    let listed = mac.ok(&["item", "list"]);
    let line = listed.lines().find(|line| line.starts_with("S-1 "));
    assert!(line.expect("S-1").contains(" starting "), "{listed}");
    let ready = mac.ok(&["item", "list", "--ready", "--json"]);
    assert!(
        !ready.contains("\"S-1\"") && ready.contains("\"S-2\""),
        "{ready}"
    );

    // Nobody can start it a second time, here or there, and only `mini` knows when it works.
    for args in [
        &["item", "start", "S-1"][..],
        &["item", "start", "S-1", "--force"],
        &["item", "start", "S-1", "--on", "mini"],
        &["item", "start", "S-1", "--on", "mac"],
        &["item", "start", "S-1", "--queue"],
        &["item", "move", "S-1", "in-progress"],
    ] {
        let why = machines.refused(args);
        assert!(
            why.contains("S-1 has been dispatched to mini"),
            "{args:?}: {why}"
        );
    }
    machines.pick_up();
    machines.wait(60);
    machines.tick();
    assert_eq!(machines.status("S-1"), "ready", "mini will answer");
    assert_eq!(machines.starts().len(), 1);
    assert_eq!(machines.waiting_for_the_human(), 0);

    machines.answer_to(&start, "started", &json!({ "agent_name": AGENT }));
    let shown = machines.show("S-1");
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["item"]["agent_name"], AGENT);
    assert_eq!(
        machines.history("S-1", "started"),
        [format!("{AGENT} on mini")]
    );
    let commit = git(&mac.path("demo"), &["rev-parse", "--short=7", "main"]);
    let dispatched = machines.history("S-1", "dispatched");
    assert_eq!(dispatched, [format!("to mini from main at {commit}")]);
    assert_eq!(mac.notifications(), "", "nobody has to do anything");
}

#[test]
fn several_items_start_at_once_each_where_it_belongs() {
    let machines = Machines::new();
    let Machines { hub, mac, .. } = &machines;
    mac.ok(&["item", "edit", "S-1", "--machine", "mini"]);
    mac.ok(&["item", "edit", "S-3", "--machine", "mini"]);
    let started = machines.start_here(&["item", "start", "S-3", "S-2", "S-1", "--json"]);
    let started: Value = serde_json::from_str(&started).expect("json");
    let started = started.as_array().expect("an array").iter();
    let started: Vec<_> = started.map(|it| (&it["key"], &it["machine"])).collect();
    let mini = &json!("mini");
    assert_eq!(
        started,
        [
            (&json!("S-3"), mini),
            (&json!("S-2"), &Value::Null),
            (&json!("S-1"), mini)
        ]
    );
    let starts = machines.starts();
    assert_eq!(starts.iter().map(key).collect::<Vec<_>>(), ["S-3", "S-1"]);
    // `mini` has said nothing about its commits, and both need the same.
    assert!(starts[0].file.is_some() && starts[0].file == starts[1].file);
    let uploads = hub.requests().into_iter();
    assert_eq!(uploads.filter(|it| it == "blobs.begin").count(), 1);
    assert_eq!(machines.status("S-2"), "in_progress");
    assert_eq!(machines.status("S-1"), "ready");

    // One that cannot start keeps all of them from it.
    mac.ok(&["item", "new", "fourth"]);
    mac.ok(&["item", "new", "fifth"]);
    mac.ok(&["item", "move", "S-4", "ready"]);
    let why = machines.refused(&["item", "start", "S-4", "S-5", "--on", "mini"]);
    assert!(why.contains("S-5 is Backlog"), "{why}");
    assert_eq!(machines.starts().len(), 2);
}

/// `--on` with the name of this computer is a normal start here.
#[test]
fn an_item_can_be_taken_from_another_machine_to_be_started_here() {
    let machines = Machines::new();
    machines
        .mac
        .ok(&["item", "edit", "S-1", "--machine", "mini"]);
    machines.start_here(&["item", "start", "S-1", "--on", "mac"]);
    let shown = machines.show("S-1");
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["item"]["machine"], "mac");
    assert!(shown["item"]["pane_id"].is_string(), "{shown}");
    assert!(machines.starts().is_empty());
}

#[test]
fn a_dry_run_changes_nothing_and_asks_nobody() {
    let machines = Machines::new();
    let before = machines.hub.requests().len();
    let shown = machines
        .mac
        .ok(&["item", "start", "S-1", "--on", "mini", "--dry-run"]);
    let says = "dry run for S-1 (no changes)\nmachine: mini\nagent:     claude\n";
    assert!(shown.starts_with(says), "{shown}");
    assert_eq!(machines.hub.requests().len(), before);
    assert_eq!(machines.show("S-1")["item"]["machine"], Value::Null);
    assert_eq!(machines.show("S-1")["dispatch"], Value::Null);
}

#[test]
fn an_item_that_cannot_start_there_says_why_and_stays_as_it_was() {
    let machines = Machines::new();
    let Machines { hub, mac, .. } = &machines;
    let start = ["item", "start", "S-1", "S-2", "--on", "mini"];
    let assigned = |machine: &Value| {
        let shown = machines.show("S-1");
        assert_eq!(shown["item"]["status"], "ready");
        assert_eq!(shown["item"]["machine"], *machine);
        assert_eq!(shown["dispatch"], Value::Null);
    };
    let refused = |args: &[&str], expected: &str| {
        let why = machines.refused(args);
        assert_eq!(why.trim_end(), format!("Error: {expected}"), "{args:?}");
    };

    hub.last_seen("mini", SignedDuration::from_hours(5));
    refused(
        &start,
        "S-1, S-2 cannot be started on mini, which has been offline for 5h; `item start --queue` \
         waits until it is back, and `--on NAME` starts it on another machine",
    );
    hub.last_seen("mini", SignedDuration::ZERO);
    hub.leave("demo", "mini");
    refused(
        &start,
        "S-1, S-2 cannot be started on mini, which has not joined the board demo; run `boards \
         join` over there, in its clone of the repository",
    );
    hub.join("demo", "mini");
    mac.ok(&["hub", "invite", "air"]);
    hub.join("demo", "air");
    refused(
        &["item", "start", "S-1", "--on", "air"],
        "S-1 cannot be started on air: nobody has used its connection code yet; `hub invite \
         air` has printed it, and `hub connect CODE` there uses it",
    );
    let why = machines.refused(&["item", "start", "S-1", "--on", "nowhere"]);
    assert!(
        why.contains("nowhere") && why.contains("air, mac, mini"),
        "{why}"
    );
    assigned(&Value::Null);

    let why = machines.refused(&["item", "start", "S-1", "--on", "mini", "--agent-arg=-x"]);
    assert!(why.contains("--agent-arg"), "{why}");
    // Nothing else is different from a start here.
    mac.ok(&["item", "depend", "S-1", "--on", "S-3"]);
    refused(
        &start,
        "S-1 is blocked by S-3; finish those first or pass --force\n`item start --queue` starts \
         an item with open dependencies by itself once they are Done",
    );
    mac.ok(&["item", "edit", "S-1", "--machine", "mini"]);
    assigned(&json!("mini"));

    mac.ok(&["boards", "unshare"]);
    refused(
        &["item", "start", "S-1", "--force"],
        "S-1 is assigned to the machine mini, so it cannot be started here, and its board is \
         not shared with other machines; `boards share` shares it, and `item edit S-1 \
         --clear-machine` cancels the assignment",
    );
    let why = machines.refused(&["item", "start", "S-2", "--on", "mini"]);
    assert!(why.contains("the board of S-2 is not shared"), "{why}");
    assert!(machines.starts().is_empty());
}

/// An item that was started from a remote-tracking branch or a tag keeps that Base Branch while
/// its branch exists. The dispatch says so, and gives the command that keeps its work and
/// continues from the local branch.
#[test]
fn an_item_started_from_a_remote_base_keeps_its_work_with_a_local_base() {
    for (base, reference) in [
        ("origin/main", "refs/remotes/origin/main"),
        ("v1", "refs/tags/v1"),
    ] {
        let machines = Machines::new();
        let Machines { mac, .. } = &machines;
        let repo = mac.path("demo");
        let main = git(&repo, &["rev-parse", "main"]);
        git(&repo, &["update-ref", reference, &main]);
        // The item was started from the Base Branch and has a commit on its branch since.
        let earlier = mac.path("earlier");
        let earlier = earlier.to_str().expect("UTF-8");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "scrum/demo/s-1",
                earlier,
                "main",
            ],
        );
        let earlier = PathBuf::from(earlier);
        fs::write(earlier.join("work"), "progress\n").expect("write");
        git(&earlier, &["add", "work"]);
        git(&earlier, &["commit", "--quiet", "-m", "progress"]);
        let work = git(&earlier, &["rev-parse", "HEAD"]);
        git(
            &repo,
            &["worktree", "remove", earlier.to_str().expect("UTF-8")],
        );
        machines
            .database()
            .execute("UPDATE item SET base_branch = ?1 WHERE key = 'S-1'", [base])
            .expect("record the Base Branch");
        mac.configure("enabled = true\n[boards.demo.worktree]\nbase_branch = \"main\"\n");

        let why = machines.refused(&["item", "start", "S-1", "--on", "mini"]);
        assert!(
            why.contains(&format!("S-1 was started from {base}")),
            "{why}"
        );
        assert!(why.contains("its branch scrum/demo/s-1 exists"), "{why}");
        assert!(
            why.contains("[worktree] base_branch does not apply"),
            "{why}"
        );
        let command = why
            .split('`')
            .find(|part| part.contains("item edit S-1 --base-branch main"))
            .unwrap_or_else(|| panic!("a runnable command in: {why}"))
            .to_string();
        assert!(machines.starts().is_empty());

        run_as_a_human(mac, &command);
        assert_eq!(machines.show("S-1")["item"]["base_branch"], "main");

        let started = mac.ok(&["item", "start", "S-1", "--on", "mini", "--json"]);
        let started: Value = serde_json::from_str(&started).expect("json");
        assert_eq!(started["base_branch"], "main");
        let earlier_work = started["earlier_work"].as_str().expect("earlier work");
        assert!(earlier_work.contains("scrum/demo/s-1"), "{earlier_work}");
        let start = machines.start();
        let start = payload(&start);
        assert_eq!(start["format"], 2);
        assert_eq!(start["base"]["branch"], "main");
        assert_eq!(start["continue"]["commit"], work);
    }
}

/// Another Machine follows the Base Branch as its own local branch. A remote-tracking branch,
/// a tag or a revision such as `main~1` is refused before anything is dispatched, with what to
/// set instead.
#[test]
fn an_item_with_a_remote_branch_or_tag_as_base_is_not_dispatched() {
    for (base, reference) in [
        ("origin/main", Some("refs/remotes/origin/main")),
        ("v1", Some("refs/tags/v1")),
        ("main~1", None),
        ("main^{commit}", None),
    ] {
        let machines = Machines::new();
        let mac = &machines.mac;
        let repo = mac.path("demo");
        // A parent for `main~1`, and a commit for it and `main^{commit}` to resolve to.
        git(
            &repo,
            &["commit", "--quiet", "--allow-empty", "-m", "second"],
        );
        let main = git(&repo, &["rev-parse", "main"]);
        if let Some(reference) = reference {
            git(&repo, &["update-ref", reference, &main]);
        }
        mac.configure(&format!(
            "enabled = true\n[boards.demo.worktree]\nbase_branch = \"{base}\"\n"
        ));

        let why = machines.refused(&["item", "start", "S-1", "--on", "mini"]);
        let not_local = format!("base branch {base} is not a local branch");
        assert!(why.contains(&not_local), "{base}: {why}");
        assert!(why.contains("[worktree] base_branch"), "{base}: {why}");
        assert!(machines.starts().is_empty(), "{base}");
        let shown = machines.show("S-1");
        assert_eq!(shown["item"]["status"], "ready", "{base}");
        assert_eq!(shown["item"]["machine"], Value::Null, "{base}");
        assert_eq!(shown["dispatch"], Value::Null, "{base}");
    }
}

#[test]
fn an_agent_that_could_not_start_is_up_to_the_human() {
    let machines = Machines::new();
    let start = ["item", "start", "S-1", "--on", "mini"];
    machines.mac.ok(&start);
    machines.pick_up();
    let first = machines.start();
    let reason = "the setup failed: pnpm is not installed";
    machines.answer_to(&first, "not_started", &json!({ "reason": reason }));
    machines.has_failed("S-1", &format!("on mini: {reason}"));

    // The human starts it again. What comes about the first time does not count any more.
    machines.mac.ok(&["item", "start", "S-1"]);
    let second = machines.starts().pop().expect("a start");
    assert_ne!(first.id, second.id);
    machines.answer_to(&first, "started", &json!({ "agent_name": AGENT }));
    assert_eq!(machines.status("S-1"), "ready");
    machines.answer_to(&second, "started", &json!({ "agent_name": AGENT }));
    assert_eq!(machines.status("S-1"), "in_progress");
}

#[test]
fn a_dispatch_that_nobody_picks_up_is_taken_back_after_two_minutes() {
    let machines = Machines::new();
    machines.mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    let start = machines.start();
    machines.wait(1);
    machines.tick();
    assert!(!machines.start().is_withdrawn);
    assert_eq!(machines.show("S-1")["dispatch"]["id"], start.id);

    machines.wait(1);
    machines.tick();
    assert!(machines.start().is_withdrawn);
    machines.has_failed("S-1", "mini did not pick it up within two minutes");
    // It cannot have got it, but if it says so all the same, that has no effect.
    machines.answer_to(&start, "started", &json!({ "agent_name": AGENT }));
    assert_eq!(machines.status("S-1"), "ready");
    assert_eq!(machines.show("S-1")["dispatch"], Value::Null);
}

/// After hours without a connection, an agent must not start all of a sudden.
#[test]
fn a_dispatch_that_does_not_reach_the_hub_in_time_is_over() {
    let machines = Machines::new();
    let Machines { hub, mac, .. } = &machines;
    hub.fail_after(0, "messages.send", Some(Fault::Disconnect));
    let output = mac.run(&["item", "start", "S-1", "--on", "mini"]);
    let warning = text(&output.stderr);
    assert!(output.status.success(), "{warning}");
    machines.tick();
    assert_eq!(machines.show("S-1")["dispatch"]["machine"], "mini");
    machines.wait(16);
    hub.fail_after(0, "messages.send", None);
    machines.tick();
    assert!(machines.starts().is_empty());
    machines.has_failed("S-1", "it could not be sent to mini in time");
}

#[test]
fn a_machine_that_leaves_the_board_starts_nothing() {
    let machines = Machines::new();
    machines.mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    machines.pick_up();
    machines.hub.leave("demo", "mini");
    machines.wait(2);
    machines.tick();
    machines.has_failed("S-1", "mini has left the board");
}

/// Nothing would ever come of these, so the Dispatch is over at once.
#[test]
fn a_start_that_can_never_be_sent_is_up_to_the_human() {
    let refuse = |machines: &Machines| {
        let fault = Fault::Error {
            code: "PAYLOAD_TOO_LARGE".to_string(),
            status: 413,
            data: Value::Null,
        };
        machines.hub.fail_after(0, "messages.send", Some(fault));
    };
    let lose_the_bundle = |machines: &Machines| {
        let files = machines.mac.path("state/hub-files");
        for file in fs::read_dir(&files).expect("the files") {
            fs::remove_file(file.expect("a file").path()).expect("remove");
        }
        machines.hub.fail_after(0, "blobs.begin", None);
    };
    for (prepare, why) in [
        (&refuse as &dyn Fn(&Machines), "the hub"),
        (&lose_the_bundle, "its file is not there any more"),
    ] {
        let machines = Machines::new();
        // Until then, the hub cannot be reached.
        for procedure in ["messages.send", "blobs.begin"] {
            machines
                .hub
                .fail_after(0, procedure, Some(Fault::Disconnect));
        }
        machines.mac.ok(&["item", "start", "S-1", "--on", "mini"]);
        assert_eq!(machines.show("S-1")["dispatch"]["machine"], "mini");
        machines.hub.fail_after(0, "messages.send", None);
        machines.hub.fail_after(0, "blobs.begin", None);
        prepare(&machines);
        machines.do_not_wait();
        machines.tick();
        machines.tick();
        let note = machines.history("S-1", "dispatch_failed").pop();
        let note = note.expect("it has failed");
        assert!(note.contains(why), "{note}");
        machines.has_failed("S-1", &note);
        assert!(machines.starts().is_empty());
    }
}

#[test]
fn a_machine_that_does_not_understand_the_start_is_named() {
    let machines = Machines::new();
    machines.mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    machines.pick_up();
    let start = machines.start();
    let more = json!({ "message": start.id, "program_version": "0.9.0" });
    machines.answer_to(&start, "not_understood", &more);
    machines.has_failed(
        "S-1",
        "mini does not understand it; update `herdr-scrum` there",
    );
}

#[test]
fn a_machine_that_lacks_commits_gets_them_once_more() {
    let machines = Machines::new();
    let Machines { hub, mac, .. } = &machines;
    let old = git(&machines.clone_at_mini(), &["rev-parse", "main"]);
    let middle = machines.commit("one");
    let new = machines.commit("two");
    // It had the commit once.
    machines.has(&[&middle]);
    mac.ok(&["item", "start", "S-1", "--on", "mini", "--agent", "codex"]);
    let first = machines.start();
    machines.pick_up();
    let lacks = |start: &Message| {
        let payload = json!({ "format": 1, "commits": [old], "dispatch": start.id });
        machines.answer("has", &payload);
        machines.tick();
    };
    lacks(&first);

    let starts = machines.starts();
    assert_eq!(starts.len(), 2, "{starts:?}");
    let second = &starts[1];
    assert_ne!(first.id, second.id);
    assert_eq!(payload(&first), payload(second), "the agent as well");
    assert_eq!(payload(second)["agent"], "codex");
    let bundle = mac.path("bundle");
    let file = second.file.as_deref().expect("a bundle");
    fs::write(&bundle, hub.file("demo", file)).expect("write");
    let clone = machines.clone_at_mini();
    git(
        &clone,
        &["bundle", "unbundle", bundle.to_str().expect("UTF-8")],
    );
    git(&clone, &["cat-file", "-e", &new]);
    let shown = machines.show("S-1");
    assert_eq!(shown["item"]["status"], "ready");
    assert_eq!(shown["dispatch"]["id"], second.id);
    let history = machines.history("S-1", "dispatched");
    assert_eq!(history.len(), 2);
    assert_eq!(
        history.iter().filter(|it| it.contains("once more")).count(),
        1,
        "{history:?}"
    );
    assert_eq!(
        mac.notifications(),
        "",
        "the human has nothing to do with it"
    );

    // The first one is over, whatever comes of it.
    machines.answer_to(&first, "started", &json!({ "agent_name": AGENT }));
    assert_eq!(machines.status("S-1"), "ready");
    // It would go on like this forever.
    lacks(second);
    assert_eq!(machines.starts().len(), 2);
    machines.has_failed(
        "S-1",
        "mini still lacks commits after it got them once more",
    );
    // For the human it is a new beginning.
    mac.ok(&["item", "start", "S-1"]);
    lacks(&machines.starts().pop().expect("a start"));
    assert_eq!(machines.starts().len(), 4);
}

/// Whoever stays connected sends it, and hears at once that the agent has started.
#[test]
fn the_live_connection_sends_what_a_command_has_dispatched() {
    let machines = Machines::new();
    let Machines { hub, mac, .. } = &machines;
    let _live = Process::start(mac.command(&["hub", "run"]));
    wait_until("connected", || {
        let status = mac.ok(&["hub", "status", "--json"]);
        let status: Value = serde_json::from_str(&status).expect("json");
        status["live_connection"]["state"] == "connected"
    });
    mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    wait_until("dispatched", || !machines.starts().is_empty());
    let start = machines.start();
    let payload = json!({ "format": 1, "key": "S-1", "dispatch": start.id, "agent_name": AGENT });
    machines.answer("started", &payload);
    wait_until("started", || machines.status("S-1") == "in_progress");
    assert!(
        hub.messages()
            .iter()
            .all(|it| it.kind == "start" || it.is_done)
    );
}

/// Wherever a command is killed, the item is dispatched or it is not, and whoever runs it
/// again does not dispatch it twice.
#[test]
fn an_item_is_dispatched_once_although_the_command_is_killed_again_and_again() {
    let machines = Machines::new();
    let Machines { hub, mac, .. } = &machines;
    let old = git(&machines.clone_at_mini(), &["rev-parse", "main"]);
    machines.has(&[&old]);
    machines.commit("one");
    let start = ["item", "start", "S-1", "S-2", "S-3", "--on", "mini"];
    let starting = |key: &str| machines.show(key)["dispatch"].is_object();
    let keys = ["S-1", "S-2", "S-3"];
    let mut in_the_middle = 0;
    let mut timer_in_the_middle = 0;
    let mut done = false;
    for index in 0..60 {
        let before = hub.requests().len();
        let left: Vec<&str> = keys.into_iter().filter(|key| !starting(key)).collect();
        let is_sent = machines.starts().len() == keys.len();
        if left.is_empty() && is_sent {
            done = true;
            break;
        }
        // None can be done before the test kills it, until the timer has been killed twice. How
        // many commands come before the timer depends on the computer.
        if timer_in_the_middle < 2 {
            hub.hold("messages.send");
        }
        // The background timer goes on where there is nothing left to dispatch.
        let mut process = if left.is_empty() {
            Process::start(mac.start(&mac.job()))
        } else {
            let args = [&["item", "start"], &left[..], &start[5..]].concat();
            Process::start(mac.command(&args))
        };
        // Each gets a little further than the last one.
        wait_until("under way", || {
            process.has_ended()
                || hub.holds("messages.send")
                || hub.requests().len() > before + index / 4
        });
        sleep(Duration::from_millis(index as u64 * 7 % 40));
        if !process.has_ended() {
            in_the_middle += 1;
            timer_in_the_middle += usize::from(left.is_empty());
        }
        drop(process);
        hub.stop_holding("messages.send");
        for key in keys {
            let shown = machines.show(key);
            assert_eq!(shown["item"]["status"], "ready");
            assert_eq!(
                shown["item"]["machine"] == "mini",
                shown["dispatch"].is_object()
            );
        }
    }
    assert!(done, "{:?}", machines.starts());
    assert!(in_the_middle > 2, "{in_the_middle}");
    assert!(timer_in_the_middle > 1, "{timer_in_the_middle}");
    machines.tick();
    let mut starts: Vec<_> = machines.starts().iter().map(key).collect();
    starts.sort_unstable();
    assert_eq!(starts, keys);
    for start in machines.starts() {
        assert_eq!(machines.show(&key(&start))["dispatch"]["id"], start.id);
        assert_eq!(machines.history(&key(&start), "dispatched").len(), 1);
    }
}

/// The same for what the timer does after that: each request may be the last one.
#[test]
fn nothing_gets_lost_wherever_the_hub_is_cut_off() {
    let machines = Machines::new();
    let Machines { hub, mac, .. } = &machines;
    let old = git(&machines.clone_at_mini(), &["rev-parse", "main"]);
    let middle = machines.commit("one");
    machines.has(&[&middle]);
    let tick_until = |what: &str, done: &dyn Fn() -> bool| {
        for after in 0..40 {
            machines.do_not_wait();
            hub.cut_off(Some((after / 2, after % 2 == 1)));
            let _: Output = mac.tick();
            hub.cut_off(None);
            if done() {
                return;
            }
        }
        panic!("in vain: {what}");
    };
    // The Machine is asked for before anything is dispatched, so that has to work.
    hub.fail_after(0, "messages.send", Some(Fault::Disconnect));
    mac.ok(&["item", "start", "S-1", "S-2", "--on", "mini"]);
    hub.fail_after(0, "messages.send", None);
    tick_until("sent", &|| machines.starts().len() == 2);
    machines.pick_up();
    let [first, second] = <[Message; 2]>::try_from(machines.starts()).expect("two");
    machines.answer(
        "has",
        &json!({ "format": 1, "commits": [old], "dispatch": first.id }),
    );
    let more = json!({ "format": 1, "key": "S-2", "dispatch": second.id, "reason": "no pnpm" });
    machines.answer("not_started", &more);
    tick_until("dispatched again", &|| machines.starts().len() == 3);
    tick_until("over", &|| {
        !machines.history("S-2", "dispatch_failed").is_empty()
    });
    machines.has_failed("S-2", "on mini: no pnpm");
    assert_eq!(machines.starts().len(), 3);
    let last = machines.starts().pop().expect("a start");
    assert_eq!(machines.show("S-1")["dispatch"]["id"], last.id);
    machines.wait(2);
    tick_until("taken back", &|| {
        !machines.history("S-1", "dispatch_failed").is_empty()
    });
    assert_eq!(machines.history("S-1", "dispatch_failed").len(), 1);
    // The last step may have been cut off before it could tell that.
    machines.tick();
    let told = mac.notifications();
    assert_eq!(told.lines().count(), 2, "{told}");
}

/// `s` on the board: the marked items start where they belong, and the cards say how that goes.
#[test]
fn marked_items_start_on_their_machines_from_the_board() {
    let machines = Machines::new();
    let Machines { hub, mac, .. } = &machines;
    machines.tick();
    for key in ["S-1", "S-3"] {
        mac.ok(&["item", "edit", key, "--machine", "mini"]);
    }
    let mut command = mac.command(&["board"]);
    command
        .env("TERM", "xterm-256color")
        .env("FAKE_HERDR_LOG", mac.path("herdr.log"));
    let mut board = Screen::show(command, mac.temp.path());
    board.wait_to_see("Ready (3)");
    // All three are marked.
    board.send("l j j s");
    board.wait_to_see("Start 3 marked item(s)");
    board.wait_to_see("S-1  starts now on mini");
    board.wait_to_see("S-3  starts now on mini");
    assert!(machines.starts().is_empty());
    board.send("\t\t\r");
    wait_until("dispatched", || machines.starts().len() == 2);
    // A narrow card has it on two lines.
    board.wait_to_see("│    ▣ mini ·      ││");
    board.wait_to_see("│      starting    ││");
    board.wait_to_see("dispatched to mini: S-1, S-3");
    wait_until("S-2 has left Ready", || machines.status("S-2") != "ready");
    let starts = machines.starts();
    assert_eq!(starts.iter().map(key).collect::<Vec<_>>(), ["S-1", "S-3"]);

    for start in &starts {
        assert_eq!(machines.status(&key(start)), "ready");
        machines.answer_to(start, "started", &json!({ "agent_name": AGENT }));
    }
    board.wait_until("In Progress", |shown| !shown.contains("      starting "));
    assert_eq!(machines.status("S-1"), "in_progress");

    // Only the hub knows that `mini` has left, which it says when the item is dispatched.
    mac.ok(&["item", "new", "fourth", "--machine", "mini"]);
    mac.ok(&["item", "move", "S-4", "ready"]);
    hub.leave("demo", "mini");
    board.wait_to_see("Ready (1)");
    board.send("g");
    board.send("hhhhhhl");
    board.send("s");
    board.wait_to_see("starts now on mini");
    board.send("\t\t\r");
    // The board asks the hub while the item waits, and its worker asks as well. Whoever finds out
    // first says it in its own way.
    board.wait_until("why S-4 does not start", |shown| {
        let reasons = ["which has not joined this board", "mini has left the board"];
        reasons.iter().any(|why| shown.contains(why))
    });
    assert_eq!(machines.status("S-4"), "ready");
    assert_eq!(machines.show("S-4")["dispatch"], Value::Null);
}
