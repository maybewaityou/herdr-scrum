//! What an agent has finished on another machine, on its way through the hub into Review on the
//! main machine and from there to Done. Each of the two computers has a clone of the repository
//! and a Herdr of its own, and stand-ins play the hub and the agents.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use rusqlite::Connection;
use serde_json::{Value, json};

use crate::auto_review::succeeded;
use crate::common::*;
use crate::live_connection::Process;
use crate::test_dispatch::{self, TestDispatch, dispatched, received};
use crate::test_hub::{Fault, TestHub};
use crate::watch::Home;

/// Every computer notes what it has checked in its own home directory.
pub const CHECKS: &str = r#"
[dod]
enforce = "block"
items = [
    { text = "tests pass", check = 'echo tests >> "$HOME/ran"' },
    { text = "no warnings", check = 'echo lint >> "$HOME/ran"; test ! -e "$HOME/strict"' },
    { text = "docs are up to date" },
]
"#;

/// The board `demo` of `mac`, whose items are all at `mini`, where an agent works on each.
pub struct Machines {
    pub hub: TestHub,
    pub mac: Home,
    pub mini: Home,
    pub dispatches: Vec<TestDispatch>,
}

impl Machines {
    pub fn new(items: usize, config: &str) -> Self {
        let hub = TestHub::start();
        let [mac, mini] = [(); 2].map(|()| Home::new());
        let repo = mac.path("demo");
        git_init(&repo);
        git_run(&mini.path("demo"), &["clone", "-q", text(&repo), "."]);
        for home in [&mac, &mini] {
            keep_herdr_log(home);
        }
        // The first line belongs to the notifications.
        mac.configure(&format!("enabled = true\n{config}{CHECKS}"));
        mini.configure(CHECKS);

        mac.ok(&["hub", "connect", &hub.first_code("mac")]);
        mac.ok(&["boards", "share"]);
        let code = mac.ok(&["hub", "invite", "mini"]);
        mini.ok(&["hub", "connect", code.trim()]);
        hub.join("demo", "mini");
        for home in [&mac, &mini] {
            home.ok(&["watch", "install"]);
            for _ in 0..items {
                home.ok(&["item", "new", "work"]);
            }
            for at in 1..=items {
                home.ok(&["item", "move", &key(at), "ready"]);
            }
        }
        let mut machines = Self {
            hub,
            mac,
            mini,
            dispatches: Vec::new(),
        };
        for at in 1..=items {
            machines.dispatch(at);
            machines.receive(at);
        }
        machines
    }

    /// Record that `mini` gets the item, and that its agent has started there.
    pub fn dispatch(&mut self, at: usize) {
        let database = database(&self.mac);
        let dispatch = dispatched(&database, &key(at), "mini");
        let base = "UPDATE dispatch SET base_commit = ?1 WHERE id = ?2";
        database
            .execute(base, [&self.base(), &dispatch.id])
            .expect("the base");
        self.dispatches.push(dispatch);
    }

    /// The same on `mini`, for the last dispatch.
    pub fn receive(&self, at: usize) {
        let database = database(&self.mini);
        let dispatch = self.dispatches.last().expect("a dispatch");
        received(&database, dispatch);
        let dod = json!([
            { "text": "tests pass", "check": "echo tests >> \"$HOME/ran\"" },
            {
                "text": "no warnings",
                "check": "echo lint >> \"$HOME/ran\"; test ! -e \"$HOME/strict\""
            },
            { "text": "docs are up to date", "check": null },
        ]);
        let start = "UPDATE received_dispatch
                     SET payload = json_set(payload, '$.base.commit', ?1,
                                            '$.definition_of_done', json(?2))
                     WHERE id = ?3";
        let values = [&self.base(), &dod.to_string(), &dispatch.id];
        database.execute(start, values).expect("the start");
        let worktree = self.worktree(at);
        let add = ["worktree", "add", "-q", "-b", &branch(at), text(&worktree)];
        git_run(&self.mini.path("demo"), &add);
        let key = format!("S-{at}");
        record_worktree(&self.mini.path("state/scrum.db"), "demo", &key, &worktree);
    }

    pub fn base(&self) -> String {
        git(&self.mac.path("demo"), &["rev-parse", "main"])
    }

    /// Where the agent works on `mini`.
    pub fn worktree(&self, at: usize) -> PathBuf {
        self.mini.path(&format!("scrum-demo-s-{at}"))
    }

    pub fn commit(&self, at: usize, file: &str) -> String {
        let worktree = self.worktree(at);
        fs::write(worktree.join(file), "done\n").expect("write");
        git_run(&worktree, &["add", "."]);
        git_run(&worktree, &["commit", "-q", "-m", file]);
        git(&worktree, &["rev-parse", "HEAD"])
    }

    /// What the agent on `mini` runs.
    pub fn agent(&self, at: usize, args: &[&str]) -> Output {
        let mut command = self.mini.command(args);
        command.current_dir(self.worktree(at));
        command.env("HERDR_PANE_ID", test_dispatch::PANE);
        command.output().expect("run herdr-scrum")
    }

    /// The Completion Report of the agent.
    pub fn report(&self, at: usize) -> Output {
        let key = key(at);
        let report = ["item", "move", &key, "review", "--summary", "It is done"];
        let follow_up = format!("Item {at} is slow");
        self.agent(at, &[&report[..], &["--follow-up", &follow_up]].concat())
    }

    /// Both computers do their next step with the hub.
    pub fn pass_on(&self) {
        self.mini.tick();
        self.mac.tick();
    }

    pub fn has_sent(&self, kind: &str) -> usize {
        let messages = self.hub.messages().into_iter();
        messages.filter(|message| message.kind == kind).count()
    }

    /// The commit on the branch of an item on `mac`.
    pub fn on_mac(&self, at: usize) -> String {
        commit_of_item(&self.mac, at)
    }

    /// The tabs on `mac` that were opened to take in a report.
    pub fn take_ins(&self) -> Vec<String> {
        let mut commands = tab_commands(&self.mac);
        commands.retain(|command| command.contains(" item take-in "));
        commands
    }
}

/// Have the fake Herdr of a computer remember what it was told, whoever starts it, and Git know
/// who commits there.
pub fn keep_herdr_log(home: &Home) {
    let repo = home.path("demo");
    git_run(&repo, &["config", "user.name", "Test"]);
    git_run(&repo, &["config", "user.email", "test@example.com"]);
    let bin = home.path("bin");
    fs::rename(bin.join("herdr"), bin.join("fake-herdr")).expect("rename");
    let script = format!(
        "#!/bin/sh\n\
         if [ -e '{}' ]; then echo 'no server is running' >&2; exit 1; fi\n\
         FAKE_HERDR_LOG='{}' exec '{}' \"$@\"\n",
        home.path("broken").display(),
        home.path("herdr.log").display(),
        bin.join("fake-herdr").display()
    );
    write_script(bin.join("herdr"), &script);
    track_workspaces(&home.path("herdr.log"));
}

/// The commit on the branch of an item.
pub fn commit_of_item(home: &Home, at: usize) -> String {
    git(&home.path("demo"), &["rev-parse", &branch(at)])
}

pub fn key(at: usize) -> String {
    format!("S-{at}")
}

pub fn branch(at: usize) -> String {
    format!("scrum/demo/s-{at}")
}

pub fn text(path: &Path) -> &str {
    path.to_str().expect("UTF-8")
}

pub fn database(home: &Home) -> Connection {
    Connection::open(home.path("state/scrum.db")).expect("open database")
}

pub fn show(home: &Home, at: usize) -> Value {
    let shown = home.ok(&["item", "show", &key(at), "--json"]);
    serde_json::from_str(&shown).expect("json")
}

pub fn status(home: &Home, at: usize) -> String {
    let shown = show(home, at);
    shown["item"]["status"]
        .as_str()
        .expect("status")
        .to_string()
}

/// The notes of all events of this kind.
pub fn events(home: &Home, at: usize, kind: &str) -> Vec<String> {
    let shown = show(home, at);
    let events = shown["events"].as_array().expect("events").iter();
    let events = events.filter(|event| event["kind"] == kind);
    let note = |event: &Value| event["note"].as_str().unwrap_or_default().to_string();
    events.map(note).collect()
}

/// Which checks and setup commands ran on a computer.
pub fn ran(home: &Home) -> String {
    let ran = fs::read_to_string(home.path("ran")).unwrap_or_default();
    ran.lines().collect::<Vec<_>>().join(" ")
}

pub fn refused(output: Output) -> String {
    assert!(!output.status.success(), "{output:?}");
    String::from_utf8(output.stderr).expect("UTF-8")
}

/// What tabs were told to run, oldest first.
pub fn tab_commands(home: &Home) -> Vec<String> {
    let log = fs::read_to_string(home.path("herdr.log")).unwrap_or_default();
    log.lines()
        .filter_map(|line| line.strip_prefix("pane run "))
        .map(|line| line.split_once(' ').expect("a command").1.to_string())
        .collect()
}

/// The shell of a tab that was told to run `command`.
pub fn tab(home: &Home, command: &str) -> Command {
    let mut shell = with_git("sh");
    // `exec` lets a test kill the command without a shell around it.
    shell
        .args(["-c", &format!("exec {command}")])
        .current_dir(home.path("demo"))
        .env_clear()
        .env("HOME", home.temp.path())
        .env("HERDR_SCRUM_TEST_PID", std::process::id().to_string())
        .env("HERDR_SOCKET_PATH", "/sessions/work/herdr.sock")
        .env(
            "PATH",
            format!(
                "{}:{}",
                home.path("bin").display(),
                path_with_git("/usr/bin:/bin")
            ),
        );
    shorten_fixed_times(&mut shell);
    keep_settle_grace(&mut shell);
    shell
}

pub fn run_tab(home: &Home, command: &str) -> String {
    succeeded(tab(home, command).output().expect("run the tab's command"))
}

/// The newest tab goes on with what is due for an item in Review.
pub fn run_last_tab(home: &Home) -> String {
    run_tab(home, tab_commands(home).last().expect("a tab"))
}

/// S-1 is in Review with a report from `mini`, and from here on it goes like with an agent on
/// this computer: a Reviewer approves it, and a Finalizer merges it.
pub fn review_and_merge(mac: &Home, commit: &str) {
    run_last_tab(mac);
    let log = mac.path("herdr.log");
    let token = review_token_from_log(&log);
    let docs = r#"[{"text": "docs are up to date", "met": true}]"#;
    mac.ok(&[
        "item",
        "review",
        "finish",
        "S-1",
        "--verdict",
        "approved",
        "--note",
        "fine",
        "--token",
        &token,
        "--dod-json",
        docs,
    ]);
    run_last_tab(mac);
    let token = finalize_token_from_log(&log);
    mac.ok(&["item", "finalize", "finish", "S-1", "--token", &token]);
    assert_eq!(status(mac, 1), "done");
    let repo = mac.path("demo");
    git_run(&repo, &["merge-base", "--is-ancestor", commit, "main"]);
    assert!(repo.join("work").exists());
    // `mini` has checked this very commit, and nothing else was merged.
    assert_eq!(ran(mac), "");
}

#[test]
fn what_another_machine_has_finished_is_reviewed_and_merged_here() {
    // The board itself works in the main checkout.
    let config = "[boards.demo]\nworkspace_mode = \"shared\"\n\
                  [review]\nauto = true\nauto_done = true\n\
                  [finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n";
    let machines = Machines::new(1, config);
    let Machines { mac, mini, .. } = &machines;
    let why = refused(mac.run(&["item", "check", "S-1"]));
    assert!(
        why.contains("S-1 is being worked on at mini, so its checks run there"),
        "{why}"
    );
    assert_eq!(ran(mac), "");

    // A report needs a summary, and everything has to be committed.
    let why = refused(machines.agent(1, &["item", "move", "S-1", "review"]));
    assert!(why.contains("--summary"), "{why}");
    fs::write(machines.worktree(1).join("work"), "half done\n").expect("write");
    let why = refused(machines.report(1));
    assert!(
        why.contains("S-1 worktree has uncommitted changes ("),
        "{why}"
    );
    machines.pass_on();
    assert_eq!(status(mini, 1), "in_progress");
    assert_eq!(machines.has_sent("report"), 0);

    let commit = machines.commit(1, "work");
    succeeded(machines.agent(1, &["item", "check", "S-1"]));
    assert_eq!(ran(mini), "tests lint");
    let said = succeeded(machines.report(1));
    assert!(said.contains("the Completion Report goes to mac"), "{said}");
    assert_eq!(status(mini, 1), "review");
    // Whoever decides about it does so on the main machine.
    assert_eq!(show(mini, 1)["follow_ups"], json!([]));

    machines.pass_on();
    assert_eq!(status(mac, 1), "in_progress");
    assert_eq!(show(mac, 1)["arrived_report"]["machine"], "mini");
    let [take_in] = &machines.take_ins()[..] else {
        panic!("{:?}", machines.take_ins());
    };
    let said = run_tab(mac, take_in);
    assert!(said.contains("S-1 is in Review"), "{said}");
    assert_eq!(
        (status(mac, 1), machines.on_mac(1)),
        ("review".into(), commit.clone())
    );
    let shown = show(mac, 1);
    assert_eq!(shown["completion_report"]["summary"], "It is done");
    assert_eq!(shown["follow_ups"][0]["text"], "Item 1 is slow");
    assert_eq!(shown["arrived_report"], Value::Null);
    let shown = mac.ok(&["item", "show", "S-1"]);
    assert!(
        shown.contains("tests pass  (check passed on mini)"),
        "{shown}"
    );

    review_and_merge(mac, &commit);
}

/// A Completion Report that has arrived is still taken in while `config.toml` cannot be read.
#[test]
fn an_arrived_report_is_taken_in_without_readable_settings() {
    let machines = Machines::new(1, "");
    let Machines { mac, mini, .. } = &machines;
    let commit = machines.commit(1, "work");
    succeeded(machines.report(1));
    mini.tick();
    write_config(&mac.path("config"), "broken = [");
    mac.tick();
    let tabs = machines.take_ins();
    assert_eq!(tabs.len(), 1, "{tabs:?}");
    assert_eq!(show(mac, 1)["arrived_report"]["machine"], "mini");
    let said = run_tab(mac, &tabs[0]);
    assert!(said.contains("S-1 is in Review"), "{said}");
    assert_eq!(
        (status(mac, 1), machines.on_mac(1)),
        ("review".into(), commit)
    );
    assert_eq!(show(mac, 1)["completion_report"]["summary"], "It is done");
}

/// The criteria are those of the board here. An agent there cannot change them: its board refuses
/// every `item edit`, see [`crate::received`].
#[test]
fn the_reviewer_hears_of_criteria_that_have_changed_since_the_dispatch() {
    let machines = Machines::new(1, "");
    let Machines { mac, .. } = &machines;
    mac.ok(&["item", "edit", "S-1", "--accept", "- answers"]);

    machines.commit(1, "work");
    succeeded(machines.report(1));
    machines.pass_on();
    run_last_tab(mac);
    assert_eq!(status(mac, 1), "review");
    let brief = mac.ok(&["item", "review", "start", "S-1", "--dry-run"]);
    for part in [
        "\n\nAcceptance criteria:\n1. answers\n\nChanged after the start: ",
        " by a human:\n> (none)\n\n",
        "\n> It is done\n(end of the Completion Report)\n",
    ] {
        assert!(brief.contains(part), "no {part} in {brief}");
    }
}

#[test]
fn what_did_not_pass_on_the_other_machine_is_checked_here() {
    let machines = Machines::new(1, "[review]\nauto = true\n");
    let Machines { mac, mini, .. } = &machines;
    fs::write(mini.path("strict"), "").expect("write");
    let commit = machines.commit(1, "work");
    refused(machines.agent(1, &["item", "check", "S-1"]));
    succeeded(machines.report(1));
    machines.pass_on();
    run_tab(mac, &machines.take_ins()[0]);
    let shown = mac.ok(&["item", "show", "S-1"]);
    assert!(
        shown.contains("tests pass  (check passed on mini)"),
        "{shown}"
    );
    assert!(
        shown.contains("no warnings  (check failed on mini)"),
        "{shown}"
    );
    assert!(
        shown.contains("test ! -e \"$HOME/strict\"` failed on mini"),
        "{shown}"
    );

    run_last_tab(mac);
    assert_eq!(ran(mac), "lint");
    let shown = show(mac, 1);
    assert_eq!(shown["dod"]["checked_commit"], commit);
    let entries = &shown["dod"]["entries"];
    assert_eq!(entries[0]["check_machine"], "mini");
    assert_eq!(entries[1]["check_passed"], true);
    assert_eq!(entries[1]["check_machine"], Value::Null);
}

#[test]
fn reports_that_come_together_do_not_hold_up_each_other() {
    let tests = std::process::id();
    let config = format!(
        "[finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n\
         [worktree]\nsetup = 'while [ -e slow ] && [ ! -e \"$HOME/go\" ] && \
         kill -0 {tests} 2>/dev/null; do sleep 0.05; done'\n"
    );
    let machines = Machines::new(3, &config);
    let mac = &machines.mac;
    for (at, file) in [(1, "slow"), (2, "second"), (3, "third")] {
        machines.commit(at, file);
        succeeded(machines.report(at));
    }
    machines.pass_on();
    let tabs = machines.take_ins();
    assert_eq!(tabs.len(), 3, "{tabs:?}");

    let started = tabs.iter().map(|command| {
        let mut tab = tab(mac, command);
        tab.stdout(Stdio::null()).spawn().expect("a tab")
    });
    let mut started: Vec<_> = started.collect();
    for tab in &mut started[1..] {
        assert!(tab.wait().expect("wait").success());
    }
    let states = || [1, 2, 3].map(|at| status(mac, at));
    assert_eq!(states(), ["in_progress", "review", "review"]);
    // Nobody begins with the first one again meanwhile.
    machines.pass_on();
    assert_eq!(machines.take_ins().len(), 3);
    fs::write(mac.path("go"), "").expect("write");
    assert!(started[0].wait().expect("wait").success());
    assert_eq!(states(), ["review"; 3]);

    // One merge at a time.
    for at in 1..=3 {
        mac.ok(&["item", "move", &key(at), "done"]);
    }
    let merge = |at: usize| {
        let shown = mac.ok(&["item", "finalize", "show", &key(at), "--json"]);
        let shown: Value = serde_json::from_str(&shown).expect("json");
        shown["current"]["state"]
            .as_str()
            .expect("a state")
            .to_string()
    };
    assert_eq!(
        [merge(1), merge(2), merge(3)],
        ["pending", "queued", "queued"]
    );
}

#[test]
fn a_report_gets_through_whatever_is_interrupted() {
    let tests = std::process::id();
    let config = format!(
        "[worktree]\nsetup = 'echo setup >> \"$HOME/ran\"; \
         while [ ! -e \"$HOME/go\" ] && kill -0 {tests} 2>/dev/null; do sleep 0.05; done'\n"
    );
    let machines = Machines::new(1, &config);
    let Machines { hub, mac, mini, .. } = &machines;
    let commit = machines.commit(1, "work");
    hub.fail(Some(Fault::Disconnect));
    // The agent can end after this.
    succeeded(machines.report(1));
    machines.pass_on();
    hub.fail(None);
    assert_eq!(machines.has_sent("report"), 0);
    wait_until("the report is sent", || {
        mini.tick();
        machines.has_sent("report") == 1
    });

    // Somebody has closed the tab before it ran anything.
    mac.tick();
    assert_eq!(machines.take_ins().len(), 1);
    mac.tick();
    assert_eq!(machines.take_ins().len(), 1, "it may still be about to");
    let age = "UPDATE report_attempt SET begun_at = '2026-12-01T00:00:00Z'";
    database(mac).execute(age, []).expect("age");
    mac.tick();
    assert_eq!(machines.take_ins().len(), 2);

    // The next one is killed while it prepares the worktree.
    let preparing = Process::start(tab(mac, &machines.take_ins()[1]));
    wait_until("it prepares", || ran(mac) == "setup");
    drop(preparing);
    assert_eq!(status(mac, 1), "in_progress");
    fs::write(mac.path("go"), "").expect("write");
    mac.tick();
    let tabs = machines.take_ins();
    assert_eq!(tabs.len(), 3);
    run_tab(mac, &tabs[2]);
    assert_eq!(
        (status(mac, 1), machines.on_mac(1)),
        ("review".into(), commit)
    );
    assert_eq!(ran(mac), "setup setup");

    // It has arrived once, whoever tries again.
    for old in &tabs {
        let said = run_tab(mac, old);
        assert!(
            said.contains("nothing is left to take in for S-1"),
            "{said}"
        );
    }
    machines.pass_on();
    assert_eq!(machines.take_ins().len(), 3);
    assert_eq!(events(mac, 1, "completion_reported").len(), 1);
    assert_eq!(show(mac, 1)["follow_ups"].as_array().map(Vec::len), Some(1));
    let closed = fs::read_to_string(mac.path("herdr.log.state/closed")).expect("closed");
    let tabs = closed.lines().filter(|id| id.contains(":t"));
    assert_eq!(tabs.count(), 3, "{closed}");
    let left = database(mac).query_row("SELECT count(*) FROM report_attempt", [], |row| {
        row.get::<_, i64>(0)
    });
    assert_eq!(left.expect("count"), 0);
}

#[test]
fn a_report_waits_until_herdr_answers() {
    let machines = Machines::new(1, "");
    let mac = &machines.mac;
    let commit = machines.commit(1, "work");
    succeeded(machines.report(1));
    fs::write(mac.path("broken"), "").expect("write");
    machines.pass_on();
    let problem = "the report of S-1 from mini has to wait: ";
    let shown = mac.ok(&["item", "show", "S-1"]);
    assert!(shown.contains(problem), "{shown}");
    assert!(
        shown.contains("`item take-in S-1` tries again now"),
        "{shown}"
    );
    machines.pass_on();
    refused(mac.run(&["item", "take-in", "S-1"]));
    assert_eq!(status(mac, 1), "in_progress");
    let told = mac.notifications();
    let count = told.lines().filter(|line| line.contains(problem)).count();
    assert_eq!(count, 1, "{told}");

    fs::remove_file(mac.path("broken")).expect("remove");
    let said = mac.ok(&["item", "take-in", "S-1"]);
    assert!(said.contains("S-1 is in Review"), "{said}");
    assert_eq!(
        (status(mac, 1), machines.on_mac(1)),
        ("review".into(), commit)
    );
}

#[test]
fn a_worktree_that_cannot_be_prepared_waits_for_the_human() {
    let config = "[review]\nauto = true\n\
                  [worktree]\nsetup = 'test -e \"$HOME/go\" || { echo no database; exit 1; }'\n";
    let machines = Machines::new(1, config);
    let mac = &machines.mac;
    let commit = machines.commit(1, "work");
    succeeded(machines.report(1));
    machines.pass_on();
    run_tab(mac, &machines.take_ins()[0]);

    let review = |step: &str| {
        let shown = show(mac, 1);
        assert_eq!(shown["item"]["status"], "review");
        assert_eq!(shown["auto_review"]["step"], step, "{shown}");
        shown["auto_review"]["note"].to_string()
    };
    assert!(review("stopped").contains("no database"));
    let told = mac.notifications();
    assert!(
        told.contains("its worktree could not be prepared"),
        "{told}"
    );
    mac.ok(&["item", "take-in", "S-1"]);
    review("stopped");

    fs::write(mac.path("go"), "").expect("write");
    mac.ok(&["item", "take-in", "S-1"]);
    review("checking");
    assert_eq!(machines.on_mac(1), commit);
    assert_eq!(events(mac, 1, "completion_reported").len(), 1);
    let why = refused(mac.run(&["item", "take-in", "S-1"]));
    assert!(why.contains("waits to be taken in"), "{why}");
}

#[test]
fn a_late_report_changes_nothing_and_its_commits_are_kept() {
    let mut machines = Machines::new(1, "");
    let commit = machines.commit(1, "work");
    machines.mac.ok(&["item", "take-back", "S-1"]);
    machines.dispatch(1);
    // It still belongs to the first dispatch.
    succeeded(machines.report(1));
    machines.pass_on();
    let mac = &machines.mac;
    let said = run_tab(mac, &machines.take_ins()[0]);
    assert!(said.contains("S-1 stays as it is"), "{said}");

    assert_eq!(status(mac, 1), "in_progress");
    let repo = mac.path("demo");
    assert_eq!(git(&repo, &["branch", "--list", &branch(1)]), "");
    let [note] = &events(mac, 1, "report_not_used")[..] else {
        panic!("{:?}", show(mac, 1)["events"]);
    };
    let place = "refs/scrum/incoming/s-1-0b0e5c1a";
    let kept = format!("for an earlier dispatch; it is kept at {place}: It is done");
    assert!(note.ends_with(&kept), "{note}");
    assert_eq!(git(&repo, &["rev-parse", place]), commit);
    assert_eq!(events(mac, 1, "completion_reported"), [""; 0]);
    machines.pass_on();
    assert_eq!(machines.take_ins().len(), 1);
}

#[test]
fn what_the_merge_adds_is_tested_here() {
    let config = "[finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n";
    let machines = Machines::new(2, config);
    let mac = &machines.mac;
    for (at, file) in [(1, "first"), (2, "second")] {
        machines.commit(at, file);
        succeeded(machines.agent(at, &["item", "check", &key(at)]));
        succeeded(machines.report(at));
    }
    machines.pass_on();
    for take_in in machines.take_ins() {
        run_tab(mac, &take_in);
    }
    let log = mac.path("herdr.log");
    let brief = |at: usize| {
        let before = fs::read_to_string(&log).expect("log").len();
        mac.ok(&["item", "move", &key(at), "done"]);
        let log = fs::read_to_string(&log).expect("log");
        log[before..].to_string()
    };
    let [settled, again] = [
        "do not test it again",
        "Test even if it says Already up to date",
    ];
    let first = brief(1);
    assert!(first.contains(settled) && !first.contains(again), "{first}");
    let token = finalize_token_from_log(&log);
    mac.ok(&["item", "finalize", "finish", "S-1", "--token", &token]);

    // `mini` has checked the second one without the first.
    let second = brief(2);
    assert!(
        second.contains(again) && !second.contains(settled),
        "{second}"
    );
}

#[test]
fn a_report_during_the_merge_waits_until_it_is_over() {
    let config = "[finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n";
    let machines = Machines::new(1, config);
    let mac = &machines.mac;
    let approved = machines.commit(1, "work");
    succeeded(machines.report(1));
    machines.pass_on();
    run_tab(mac, &machines.take_ins()[0]);
    mac.ok(&["item", "move", "S-1", "done"]);

    let late = machines.commit(1, "late");
    succeeded(machines.report(1));
    machines.pass_on();
    let problem = show(mac, 1)["arrived_report"]["problem"].to_string();
    assert!(problem.contains("is being merged"), "{problem}");
    assert_eq!(machines.on_mac(1), approved);
    assert!(!mac.notifications().contains("has to wait"));

    let token = finalize_token_from_log(&mac.path("herdr.log"));
    mac.ok(&["item", "finalize", "finish", "S-1", "--token", &token]);
    let said = mac.ok(&["item", "take-in", "S-1"]);
    assert!(said.contains("S-1 stays as it is"), "{said}");
    let repo = mac.path("demo");
    let kept = git(&repo, &["rev-parse", "refs/scrum/incoming/s-1-0b0e5c1a"]);
    assert_eq!((status(mac, 1), kept), ("done".into(), late));
    assert!(!repo.join("late").exists());
}

#[test]
fn a_report_without_its_commit_is_of_no_use() {
    let machines = Machines::new(1, "");
    let mac = &machines.mac;
    machines.commit(1, "work");
    succeeded(machines.report(1));
    machines.pass_on();
    let other = "UPDATE incoming_message SET payload = json_set(payload, '$.commit', ?1)
                 WHERE kind = 'report'";
    let changed = database(mac).execute(other, [machines.base()]);
    assert_eq!(changed.expect("change"), 1);

    let said = run_tab(mac, &machines.take_ins()[0]);
    assert!(said.contains("S-1 stays as it is"), "{said}");
    assert_eq!(status(mac, 1), "in_progress");
    let [note] = &events(mac, 1, "report_not_used")[..] else {
        panic!("{:?}", show(mac, 1)["events"]);
    };
    let told = mac.notifications();
    assert!(told.contains("have its agent report again"), "{told}");
    assert!(told.contains(note), "{note} in {told}");

    // It is not in the way of the next one.
    let commit = machines.commit(1, "more");
    succeeded(machines.report(1));
    machines.pass_on();
    run_tab(mac, &machines.take_ins()[1]);
    assert_eq!(
        (status(mac, 1), machines.on_mac(1)),
        ("review".into(), commit)
    );
}
