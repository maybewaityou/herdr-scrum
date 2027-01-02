//! An item that another machine has worked on goes back there for Rework, and what that machine
//! keeps of it goes away once the item is finished. As in [`crate::reports_from_machines`], each
//! of the two computers has a clone and a Herdr of its own.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use crate::auto_review::succeeded;
use crate::common::*;
use crate::progress_from_machines::{minutes_pass, wait_until_saved};
use crate::reports_from_machines::*;
use crate::test_dispatch::{AGENT, PANE};
use crate::test_hub::Fault;
use crate::watch::Home;

/// The board itself works in the main checkout. Whatever is approved is merged.
pub const AUTOMATIC: &str = "[boards.demo]\nworkspace_mode = \"shared\"\n\
                         [review]\nauto = true\nauto_done = true\n\
                         [finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n";
/// Where `mini` keeps the commits that `mac` has sent for S-1.
const INCOMING: &str = "refs/scrum/incoming/s-1";
const BRANCH: &str = "refs/heads/scrum/demo/s-1";

impl Machines {
    /// `mini` has S-1, and Herdr there knows its agent and its worktree.
    fn with_agent(config: &str) -> Self {
        let machines = Self::new(1, config);
        machines.agent_is("idle");
        machines.mini.configure("enabled = true");
        machines.mini.has_workspace_in(&machines.worktree(1));
        machines
    }

    /// `mini` has S-1, and its agent has reported `file`, which is in Review on `mac` now.
    /// Returns the commit.
    pub fn in_review(config: &str, file: &str) -> (Self, String) {
        let machines = Self::with_agent(config);
        let commit = machines.commit(1, file);
        machines.reported(&commit);
        (machines, commit)
    }

    /// The agent reports, and `mac` takes `commit` in.
    pub fn reported(&self, commit: &str) {
        succeeded(self.report(1));
        self.pass_on();
        let take_in = self.take_ins().pop().expect("a tab that takes it in");
        let said = run_tab(&self.mac, &take_in);
        assert!(said.contains("S-1 is in Review"), "{said}");
        assert_eq!(
            (status(&self.mac, 1), self.on_mac(1)),
            ("review".to_string(), commit.to_string())
        );
    }

    /// Herdr on `mini` lists the agent that has done the work, and nobody else.
    pub fn agent_is(&self, status: &str) {
        list_agent(&log(&self.mini), AGENT, PANE, status);
    }

    pub fn agent_has_exited(&self) {
        list_agents(&log(&self.mini), &[]);
    }

    /// Return S-1 as the human does. Returns what the command says.
    pub fn return_it(&self, reason: &str) -> String {
        let said = self.mac.ok(&["item", "rework", "S-1", reason]);
        assert_eq!(status(&self.mac, 1), "in_progress");
        said
    }

    /// `mini` hears of a Rework and does what it can about it.
    pub fn mini_takes_it_up(&self) {
        succeeded(self.mac.tick());
        succeeded(self.mini.tick());
        self.mini_is_done_with_it();
    }

    pub fn mini_is_done_with_it(&self) {
        wait_until("mini has dealt with the rework", || {
            let rework = "SELECT count(*) FROM received_dispatch WHERE rework IS NOT NULL";
            let rework = database(&self.mini).query_row(rework, [], |row| row.get::<_, i64>(0));
            rework.expect("read") == 0
        });
    }

    /// Whether the process that cleans up on `mini` has ended. Its lock is held until then.
    fn clean_up_is_over(&self) -> bool {
        let lock = self.mini.path("state/scrum.hub-clean-up.lock");
        match fs::File::open(&lock) {
            Ok(file) => file.try_lock().is_ok(),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        }
    }

    /// Somebody commits `file` on `main` of `mac`, and the Finalizer of S-1 finds that the work
    /// does not fit to that. Returns the commit.
    pub fn merge_fails(&self, file: &str) -> String {
        let mac = &self.mac;
        let main = self.commit_on_mac(&mac.path("demo"), file);
        decide(mac, "approved", "fine");
        let token = token_for(mac, "item finalize finish");
        let fail = ["item", "finalize", "fail", "S-1", "--needs-rework"];
        let note = format!("it does not fit to {file}");
        let note = ["--note", &note, "--token", &token];
        mac.ok(&[&fail[..], &note[..]].concat());
        run_last_tab(mac);
        assert_eq!(status(mac, 1), "in_progress");
        main
    }

    /// `mini` hears of a Rework that needs commits which are not there, and says so.
    pub fn mini_waits(&self) {
        succeeded(self.mini.tick());
        wait_until("mini has seen that commits are lacking", || {
            let waits = "SELECT count(*) FROM received_dispatch WHERE rework_lacks IS NOT NULL";
            let waits = database(&self.mini).query_row(waits, [], |row| row.get::<_, i64>(0));
            waits.expect("read") == 1
        });
        succeeded(self.mini.tick());
    }

    /// What agents on `mini` were told so far, all of it.
    pub fn told_there(&self, name: &str) -> Vec<String> {
        let log = fs::read_to_string(log(&self.mini)).unwrap_or_default();
        let start = format!("agent prompt {name} ");
        let told = log.split(&start).skip(1);
        told.map(str::to_string).collect()
    }

    pub fn started_there(&self) -> Vec<String> {
        let log = fs::read_to_string(log(&self.mini)).unwrap_or_default();
        let started = log.lines().filter_map(|it| it.strip_prefix("agent start "));
        started
            .map(|it| it.split(' ').next().unwrap_or_default().to_string())
            .collect()
    }

    /// The commit on the branch of S-1 on `mini`.
    pub fn on_mini(&self) -> String {
        git(&self.worktree(1), &["rev-parse", "HEAD"])
    }

    /// `mini` hears that S-1 is finished, and does its part.
    fn mini_cleans_up(&self) {
        succeeded(self.mac.tick());
        succeeded(self.mini.tick());
        wait_until("mini has cleaned up", || {
            let left = "SELECT count(*) FROM item WHERE pane_id IS NOT NULL OR tab_id IS NOT NULL
                                                     OR workspace_id IS NOT NULL";
            let left = database(&self.mini).query_row(left, [], |row| row.get::<_, i64>(0));
            left.expect("read") == 0 && self.clean_up_is_over()
        });
    }

    /// The branch of S-1 on `mini`, and what has come for it.
    fn refs_there(&self) -> String {
        let refs = ["for-each-ref", "--format=%(refname)", "refs/scrum", BRANCH];
        git(&self.mini.path("demo"), &refs)
    }

    /// The Rework has failed on `mini`, and the item is as if it had never been returned.
    pub fn is_the_humans_turn(&self, why: &str) {
        let shown = show(&self.mac, 1);
        assert_eq!(shown["item"]["status"], "review", "{shown}");
        let failed = events(&self.mac, 1, "dispatch_failed");
        let last = failed.last().expect("an event");
        assert!(last.contains("mini") && last.contains(why), "{last}");
        assert!(self.is_up_to_the_human(), "{shown}");
        let told = self.mac.notifications();
        assert!(told.contains(why), "{told}");
    }

    /// Whether something is up to the human on `mac`, where S-1 is the only item.
    fn is_up_to_the_human(&self) -> bool {
        let boards = self.mac.ok(&["boards", "--json"]);
        let boards: Value = serde_json::from_str(&boards).expect("json");
        boards[0]["your_turn"] == 1
    }

    /// The last message of this kind, whoever has sent it.
    pub fn last(&self, kind: &str) -> Value {
        let messages = self.hub.messages().into_iter().rev();
        let last = { messages }.find(|message| message.kind == kind);
        let last = last.unwrap_or_else(|| panic!("no {kind}"));
        serde_json::from_str(&last.payload).expect("json")
    }

    /// Commit a file on `main` of `mac`, as somebody does who works on something else.
    pub fn commit_on_mac(&self, at: &Path, file: &str) -> String {
        fs::write(at.join(file), "from mac\n").expect("write");
        git_run(at, &["add", "."]);
        git_run(at, &["commit", "-q", "-m", file]);
        git(at, &["rev-parse", "HEAD"])
    }

    /// The worktree of S-1 on `mac`.
    fn worktree_on_mac(&self) -> std::path::PathBuf {
        let list = git(&self.mac.path("demo"), &["worktree", "list", "--porcelain"]);
        let is_it = |it: &&str| it.trim_end().ends_with(&branch(1));
        let found = list.split("\n\n").find(is_it).expect("a worktree");
        let path = found.lines().next().expect("a line");
        path.strip_prefix("worktree ").expect("a path").into()
    }
}

fn log(home: &Home) -> std::path::PathBuf {
    home.path("herdr.log")
}

pub fn is_ancestor(repo: &Path, commit: &str, of: &str) -> bool {
    let mut is = with_git("git");
    is.current_dir(repo);
    is.args(["merge-base", "--is-ancestor", commit, of]);
    is.status().expect("run git").success()
}

/// The token in the newest brief that has this `command`.
pub fn token_for(home: &Home, command: &str) -> String {
    let told = fs::read_to_string(log(home)).expect("the log");
    let lines = told.lines().rev().filter(|line| line.contains(command));
    let token = { lines }.find_map(|line| line.split_once("--token "));
    let (_, token) = token.unwrap_or_else(|| panic!("{command}: {told}"));
    token.chars().take_while(char::is_ascii_hexdigit).collect()
}

/// A Reviewer comes to this `verdict` about S-1.
pub fn decide(mac: &Home, verdict: &str, note: &str) {
    run_last_tab(mac);
    let token = token_for(mac, "item review finish");
    let docs = r#"[{"text": "docs are up to date", "met": true}]"#;
    mac.ok(&[
        "item",
        "review",
        "finish",
        "S-1",
        "--verdict",
        verdict,
        "--note",
        note,
        "--token",
        &token,
        "--dod-json",
        docs,
    ]);
    run_last_tab(mac);
}

/// `mini` gets no new items, and neither does `mac` itself, where S-1 is reviewed.
#[test]
fn an_excluded_machine_finishes_what_it_has() {
    let config = "[machines.mini]\nassign = false\n[machines.mac]\nassign = false\n";
    let (machines, _) = Machines::in_review(config, "work");
    machines.return_it("the numbers are wrong");
    machines.mini_takes_it_up();
    let told = machines.told_there(AGENT).concat();
    assert!(told.contains("the numbers are wrong"), "{told}");
    machines.agent_is("working");
    let second = machines.commit(1, "numbers");
    machines.reported(&second);

    // A new agent there is no new item either.
    machines.agent_has_exited();
    machines.return_it("no tests");
    machines.mini_takes_it_up();
    assert_eq!(machines.started_there().len(), 1);
    machines.mac.ok(&["item", "take-back", "S-1"]);
    assert_eq!(status(&machines.mac, 1), "ready");
}

/// It has turned out to be hard, and the human wants only easy items there from now on.
#[test]
fn a_machine_finishes_what_has_become_too_hard_for_it() {
    let (machines, _) = Machines::in_review("", "work");
    let config = "[machines.mini]\nmax_difficulty = \"easy\"\n\
                  [machines.mac]\nmax_difficulty = \"easy\"\n";
    machines.mac.configure(config);
    machines
        .mac
        .ok(&["item", "edit", "S-1", "--difficulty", "hard"]);
    machines.agent_has_exited();
    machines.return_it("no tests");
    machines.mini_takes_it_up();
    assert_eq!(machines.started_there().len(), 1);
    let second = machines.commit(1, "tests");
    machines.reported(&second);
    machines.mac.ok(&["item", "move", "S-1", "done", "--force"]);
    assert_eq!(status(&machines.mac, 1), "done");
}

/// The human returns it while the agent is still there. The Reviewer does so after the agent has
/// exited, and the Finalizer when a new one has done its part.
/// A report has all that was told before it, and a Rework begins from there.
#[test]
fn what_was_saved_goes_with_the_report_and_comes_again_after_a_rework() {
    let machines = Machines::with_agent("");
    let refs = || {
        let refs = ["for-each-ref", "--format=%(refname)", "refs/scrum/saved"];
        git(&machines.mac.path("demo"), &refs)
    };
    let saved = |what: &str| wait_until_saved(&machines, what, Value::is_object);
    let draft = machines.worktree(1).join("draft");
    fs::write(&draft, "half").expect("write");
    saved("the unfinished work is saved");
    assert_eq!(refs(), "refs/scrum/saved/s-1");

    let commit = machines.commit(1, "work");
    machines.reported(&commit);
    assert_eq!(show(&machines.mac, 1)["saved_progress"], Value::Null);
    succeeded(machines.mac.run(&["sync"]));
    assert_eq!(refs(), "");
    let shown = machines.mac.ok(&["item", "show", "S-1"]);
    assert!(
        shown.contains("  progress:    nothing new since the last report\n"),
        "{shown}"
    );
    // The agent has nothing to do, whatever happens in its worktree.
    let messages = machines.has_sent("progress");
    fs::write(&draft, "of somebody else").expect("write");
    minutes_pass(&machines.mini);
    machines.pass_on();
    machines.pass_on();
    assert_eq!(machines.has_sent("progress"), messages);

    machines.return_it("It is too slow");
    machines.mini_takes_it_up();
    fs::write(&draft, "faster").expect("write");
    let again = saved("the work after the rework is saved");
    assert_eq!(again["commit"], commit.as_str());
    wait_until("the newest is saved", || {
        // What was there before the agent went on may have been sent first.
        minutes_pass(&machines.mini);
        machines.pass_on();
        let content = ["show", "refs/scrum/saved/s-1:draft"];
        git(&machines.mac.path("demo"), &content) == "faster"
    });
}

#[test]
fn whoever_returns_an_item_the_machine_that_has_it_goes_on_with_it() {
    let (machines, first) = Machines::in_review(AUTOMATIC, "work");
    let mac = &machines.mac;

    let said = machines.return_it("the numbers are wrong");
    let expected = "S-1 is In Progress again; mini gets the reason and goes on with it";
    assert!(said.contains(expected), "{said}");
    let on_mac = show(mac, 1)["rework"].clone();
    assert_eq!(on_mac["kind"], "human", "{on_mac}");
    assert_eq!(on_mac["by"], "human");
    assert_eq!(on_mac["count"], 1);
    assert_eq!(on_mac["reason"], "the numbers are wrong");
    machines.mini_takes_it_up();
    let on_mini = show(&machines.mini, 1)["rework"].clone();
    for field in ["kind", "by", "reason", "count"] {
        assert_eq!(
            on_mini[field], on_mac[field],
            "{field}: {on_mini} vs {on_mac}"
        );
    }
    let [told] = &machines.told_there(AGENT)[..] else {
        panic!("{:?}", machines.told_there(AGENT));
    };
    assert!(told.contains("\nthe numbers are wrong\n"), "{told}");
    let steps = "--board demo item steps S-1 0/N\n";
    assert_eq!(told.matches(steps).count(), 1, "{told}");
    assert_eq!(status(&machines.mini, 1), "in_progress");
    assert_eq!(machines.last("rework")["by"], "human");
    assert_eq!(machines.last("rework")["head"], first);
    machines.agent_is("working");
    let second = machines.commit(1, "numbers");
    machines.reported(&second);
    assert_eq!(machines.started_there(), [""; 0]);
    assert_eq!(machines.has_sent("started"), 0);

    machines.agent_has_exited();
    decide(mac, "rejected", "no tests");
    assert_eq!(status(mac, 1), "in_progress");
    assert_eq!(events(mac, 1, "auto_rework_requested"), ["no tests"]);
    let shown = show(mac, 1);
    assert_eq!(shown["rework"]["kind"], "review", "{shown}");
    assert_eq!(shown["rework"]["by"], "claude");
    assert_eq!(shown["rework"]["count"], 2);
    machines.mini_takes_it_up();
    assert_eq!(machines.last("rework")["by"], "automatic_review");
    let started = machines.started_there();
    let [agent] = &started[..] else {
        machines.pass_on();
        panic!("{:?}", machines.last("not_started"));
    };
    let brief = machines.told_there(agent).concat();
    for part in ["no tests", "the numbers are wrong", "git merge hub/main"] {
        assert!(brief.contains(part), "{part}: {brief}");
    }
    // It has the same name as the one before.
    let last = machines.told_there(agent).pop().expect("a brief");
    assert_eq!(last.matches(steps).count(), 1, "{last}");
    machines.pass_on();
    assert_eq!(show(mac, 1)["item"]["agent_name"], json!(agent));
    assert_eq!(status(mac, 1), "in_progress");
    let third = machines.commit(1, "tests");
    machines.reported(&third);

    // Somebody has changed the same on `main` since. The Base Branch only goes to those that have
    // joined the board, so `mini` has to say that it lacks something.
    let main = machines.merge_fails("other");
    let shown = show(mac, 1);
    assert_eq!(shown["rework"]["kind"], "merge", "{shown}");
    assert_eq!(shown["rework"]["by"], "finalizer");
    assert_eq!(shown["rework"]["count"], 3);
    succeeded(mac.tick());
    machines.mini_waits();
    machines.mini_takes_it_up();
    assert_eq!(machines.last("rework")["by"], "merge");
    let brief = machines.told_there(machines.started_there().last().expect("an agent"));
    let brief = brief.last().expect("a brief");
    assert!(brief.contains("it does not fit to other"), "{brief}");
    assert_eq!(brief.matches("`git merge hub/main`").count(), 1, "{brief}");
    git_run(
        &machines.worktree(1),
        &["merge", "-q", "--no-edit", "hub/main"],
    );
    machines.reported(&machines.on_mini());

    decide(mac, "approved", "fine");
    let token = token_for(mac, "item finalize finish");
    mac.ok(&["item", "finalize", "finish", "S-1", "--token", &token]);
    assert_eq!(status(mac, 1), "done");
    let repo = mac.path("demo");
    for commit in [&first, &second, &third, &main] {
        assert!(is_ancestor(&repo, commit, "main"), "{commit}");
    }

    // Nothing is left of it on the machine that has done the work.
    machines.mini_cleans_up();
    assert_eq!(status(&machines.mini, 1), "done");
    assert!(!machines.worktree(1).exists());
    assert_eq!(machines.refs_there(), "");
    let log = fs::read_to_string(log(&machines.mini)).expect("the log");
    let closed = log.lines().filter(|line| line.contains(" close "));
    let closed: Vec<_> = closed.collect();
    assert_eq!(closed, ["tab close w1:t2", "workspace close w1"]);
    assert_eq!(machines.mini.notifications(), "");
}

/// What was said before `mini` had the reason is about the round before, however late it comes.
#[test]
fn a_rework_elsewhere_begins_without_the_steps_of_the_round_before() {
    let machines = Machines::with_agent("");
    let Machines { hub, mac, mini, .. } = &machines;
    let steps = |home: &Home| show(home, 1).get("steps").cloned();
    let all = json!({ "done": 5, "total": 5 });
    machines.agent_is("working");
    succeeded(machines.agent(1, &["item", "steps", "S-1", "5/5"]));
    let commit = machines.commit(1, "work");
    machines.reported(&commit);
    assert_eq!(steps(mac), Some(all.clone()));
    let mut told = vec![json!(["working", all, null])];
    assert_eq!(hub.told_about("S-1"), told);
    let kinds = hub.messages().into_iter().map(|message| message.kind);
    let kinds: Vec<_> = kinds.filter(|it| it == "agent" || it == "report").collect();
    assert_eq!(kinds, ["agent", "report"]);

    machines.agent_is("idle");
    mini.ok(&["sync"]);
    succeeded(mini.tick());
    machines.return_it("no tests");
    assert_eq!(steps(mac), None);
    succeeded(mac.tick());
    told.push(json!(["idle", all, null]));
    assert_eq!(hub.told_about("S-1"), told);
    assert_eq!(steps(mac), None);

    machines.mini_takes_it_up();
    assert_eq!(steps(mini), None);
    machines.pass_on();
    // The agent has yet to pick it up, which `mini` may have said as well by now.
    let since = hub.told_about("S-1").split_off(told.len());
    assert_eq!(since[0], json!(["unknown", null, null]));
    assert!(since.iter().all(|told| told[1].is_null()), "{since:?}");
    assert_eq!(steps(mac), None);

    machines.agent_is("working");
    succeeded(machines.agent(1, &["item", "steps", "S-1", "0/2"]));
    mini.ok(&["sync"]);
    machines.pass_on();
    let none = json!({ "done": 0, "total": 2 });
    let last = hub.told_about("S-1").pop();
    assert_eq!(last, Some(json!(["working", none, null])));
    assert_eq!(steps(mac), Some(none));
}

/// The human has merged `main` into the branch of the item before they return it.
#[test]
fn what_the_main_machine_has_added_gets_there_before_the_agent_goes_on() {
    let (machines, first) = Machines::in_review("", "work");
    let (mac, there) = (&machines.mac, machines.worktree(1));
    let here = machines.worktree_on_mac();
    machines.commit_on_mac(&mac.path("demo"), "newer");
    git_run(&here, &["merge", "-q", "--no-edit", "main"]);
    let merged = machines.on_mac(1);
    machines.return_it("no tests");
    machines.mini_takes_it_up();
    assert_eq!(machines.last("rework")["head"], merged);
    assert_eq!(machines.on_mini(), merged);
    assert!(there.join("newer").exists());
    let told = machines.told_there(AGENT).concat();
    assert!(
        told.contains("no tests") && !told.contains(INCOMING),
        "{told}"
    );

    // The agent rewrites everything that was there, and the main machine follows.
    git_run(&there, &["reset", "-q", "--soft", &machines.base()]);
    let rewritten = machines.commit(1, "tests");
    machines.reported(&rewritten);
    assert!(here.join("tests").exists());
    assert!(!is_ancestor(&mac.path("demo"), &first, BRANCH));

    // This time the agent has something that it has not committed.
    let added = machines.commit_on_mac(&here, "added");
    fs::write(there.join("draft"), "half").expect("write");
    machines.return_it("too slow");
    machines.mini_takes_it_up();
    assert_eq!(machines.on_mini(), rewritten);
    let told = machines.told_there(AGENT).pop().expect("the reason");
    assert!(told.contains("too slow"), "{told}");
    assert!(told.contains(&format!("git merge {INCOMING}")), "{told}");
    let other = "it does not count as the one merge of the Base Branch";
    assert!(told.contains(other), "{told}");
    machines.commit(1, "faster");
    git_run(&there, &["merge", "-q", "--no-edit", INCOMING]);
    machines.reported(&machines.on_mini());
    assert!(is_ancestor(&mac.path("demo"), &added, BRANCH));
    assert_eq!(
        fs::read_to_string(here.join("draft")).expect("read"),
        "half"
    );
}

#[test]
fn what_is_not_committed_on_the_main_machine_is_left_to_the_human() {
    let (machines, first) = Machines::in_review("", "work");
    let mac = &machines.mac;
    let here = machines.worktree_on_mac();
    machines.return_it("no tests");
    machines.mini_takes_it_up();
    fs::write(here.join("work"), "tried something\n").expect("write");
    // The agent has rewritten its commit.
    let there = machines.worktree(1);
    fs::write(there.join("tests"), "").expect("write");
    git_run(&there, &["add", "."]);
    git_run(&there, &["commit", "-q", "--amend", "-m", "work and tests"]);
    let second = machines.on_mini();
    succeeded(machines.report(1));
    machines.pass_on();
    // Nobody opens a tab for something that cannot work.
    if let Some(take_in) = machines.take_ins().get(1) {
        tab(mac, take_in).output().expect("run the tab");
    }

    let shown = show(mac, 1);
    let problem = shown["arrived_report"]["problem"].to_string();
    assert!(problem.contains("uncommitted changes"), "{shown}");
    assert_eq!(status(mac, 1), "in_progress");
    assert_eq!(machines.on_mac(1), first);
    let draft = fs::read_to_string(here.join("work"));
    assert_eq!(draft.expect("read"), "tried something\n");
    assert!(machines.is_up_to_the_human(), "{shown}");
    let told = mac.notifications();
    assert!(told.contains("uncommitted changes"), "{told}");

    git_run(&here, &["checkout", "-q", "work"]);
    mac.ok(&["item", "take-in", "S-1"]);
    assert_eq!(
        (status(mac, 1), machines.on_mac(1)),
        ("review".to_string(), second)
    );
}

/// The hub keeps files for a limited time.
#[test]
fn a_rework_whose_commits_the_hub_has_lost_is_up_to_the_human() {
    let (machines, first) = Machines::in_review("", "work");
    let mac = &machines.mac;
    machines.commit_on_mac(&machines.worktree_on_mac(), "added");
    machines.return_it("no tests");
    succeeded(mac.tick());
    let sent = machines.hub.messages().into_iter();
    let sent = { sent }.find(|message| message.kind == "rework");
    let file = sent.and_then(|message| message.file).expect("a bundle");
    machines.hub.set_file("demo", &file, None);

    machines.mini_takes_it_up();
    assert_eq!(machines.told_there(AGENT), [""; 0]);
    assert_eq!(status(&machines.mini, 1), "review");
    machines.pass_on();
    machines.is_the_humans_turn("the hub has lost the file with the commits");
    assert_eq!(machines.on_mini(), first);

    // Another one brings them once more.
    machines.return_it("no tests");
    machines.mini_takes_it_up();
    assert_eq!(machines.on_mini(), machines.on_mac(1));
    assert_eq!(machines.told_there(AGENT).len(), 1);
}

/// `mini` has another clone now, which does not have what the main machine relies on.
#[test]
fn a_rework_that_lacks_commits_is_sent_once_more() {
    let (machines, _) = Machines::in_review("", "work");
    let mac = &machines.mac;
    let newer = machines.commit_on_mac(&mac.path("demo"), "newer");
    git_run(
        &machines.worktree_on_mac(),
        &["merge", "-q", "--no-edit", "main"],
    );
    let base = "UPDATE dispatch SET base_commit = ?1";
    database(mac).execute(base, [&newer]).expect("the base");

    machines.return_it("no tests");
    machines.mini_takes_it_up();
    machines.mini.tick();
    assert_eq!(machines.has_sent("has"), 1);
    assert_eq!(machines.last("has")["dispatch"], machines.dispatches[0].id);
    assert_eq!(machines.told_there(AGENT), [""; 0]);
    machines.mini_takes_it_up();
    assert_eq!(machines.has_sent("rework"), 2);
    assert_eq!(machines.on_mini(), machines.on_mac(1));
    assert_eq!(machines.told_there(AGENT).len(), 1);
    assert_eq!(status(mac, 1), "in_progress");
    assert_eq!(events(mac, 1, "rework_requested").len(), 1);
    assert_eq!(machines.has_sent("not_started"), 0);

    // If that does not help, a third time would not either.
    let (machines, _) = Machines::in_review("", "work");
    let mac = &machines.mac;
    let newer = machines.commit_on_mac(&mac.path("demo"), "newer");
    let here = machines.worktree_on_mac();
    git_run(&here, &["merge", "-q", "--no-edit", "main"]);
    machines.return_it("no tests");
    let sent = "UPDATE dispatch SET reworks_sent = 2";
    database(mac).execute(sent, []).expect("the second one");
    let lacking =
        "UPDATE outgoing_message SET payload = json_set(payload, '$.head', ?1), file = NULL
                   WHERE kind = 'rework'";
    let changed = database(mac).execute(lacking, [&newer]);
    assert_eq!(changed.expect("change"), 1);
    machines.mini_takes_it_up();
    machines.pass_on();
    machines.is_the_humans_turn("still lacks commits");
    assert_eq!(machines.has_sent("rework"), 1);
}

/// First the agent there does not get the reason, then no new one starts, and then the process
/// is gone that was to see to it.
#[test]
fn a_rework_that_no_agent_begins_is_up_to_the_human_again() {
    let (machines, _) = Machines::in_review("", "work");
    let state = machines.mini.path("herdr.log.state");
    machines.agent_is("blocked");
    fs::write(state.join("prompt_blocked"), "").expect("write");
    machines.return_it("no tests");
    machines.mini_takes_it_up();
    machines.pass_on();
    machines.is_the_humans_turn(AGENT);
    fs::remove_file(state.join("prompt_blocked")).expect("remove");

    machines.agent_has_exited();
    fs::write(state.join("agents_broken"), "").expect("write");
    machines.return_it("no tests");
    machines.mini_takes_it_up();
    machines.pass_on();
    machines.is_the_humans_turn("agent did not boot");
    fs::remove_file(state.join("agents_broken")).expect("remove");

    machines.return_it("no tests");
    succeeded(machines.mac.tick());
    // As if somebody else had set out to do it long ago.
    let is_gone = "CREATE TRIGGER gone AFTER UPDATE OF rework ON received_dispatch
                   WHEN NEW.rework IS NOT NULL BEGIN
                     UPDATE received_dispatch SET rework_begun_at = '2026-12-01T00:00:00Z'
                     WHERE id = NEW.id;
                   END";
    let mini = database(&machines.mini);
    mini.execute_batch(is_gone).expect("a trigger");
    machines.pass_on();
    machines.pass_on();
    machines.is_the_humans_turn("beginning the Rework was interrupted");
    mini.execute_batch("DROP TRIGGER gone").expect("drop");

    machines.return_it("no tests");
    machines.mini_takes_it_up();
    let started = machines.started_there();
    let brief = machines.told_there(started.last().expect("an agent"));
    assert_eq!(brief.len(), 1, "{started:?}");
    assert_eq!(status(&machines.mini, 1), "in_progress");
}

/// A `hub rework` process was started just before `config.toml` became unreadable. It begins
/// nothing with the default settings, says why and gives the Rework back; once the file is
/// readable again, the next step begins it.
#[test]
fn a_rework_process_with_an_unreadable_config_gives_the_rework_back_until_it_is_fixed() {
    let (machines, _) = Machines::in_review("", "work");
    let id = machines.dispatches[0].id.clone();
    machines.return_it("no tests");
    succeeded(machines.mac.tick());
    let status_before = status(&machines.mini, 1);

    let config = machines.mini.path("config/config.toml");
    let saved = fs::read_to_string(&config).expect("config");
    write_config(&machines.mini.path("config"), "broken = [");
    machines.mini.tick();
    let query = "SELECT rework IS NOT NULL, rework_begun_at FROM received_dispatch WHERE id = ?1";
    let read = |machines: &Machines| -> (bool, Option<String>) {
        database(&machines.mini)
            .query_row(query, [&id], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("the rework")
    };
    let (has, begun) = read(&machines);
    assert!(has && begun.is_none(), "the Rework waits: {begun:?}");

    // As if a process had set out to begin it just before the file became unreadable.
    let claimed = "UPDATE received_dispatch SET rework_begun_at = '2026-12-01T00:00:00Z',
                   step = 'started' WHERE id = ?1";
    database(&machines.mini)
        .execute(claimed, [&id])
        .expect("claim");
    let said = succeeded(machines.mini.run(&["hub", "rework", "--", &id]));
    assert!(said.contains("config.toml cannot be read"), "{said}");
    let (has, begun) = read(&machines);
    assert!(has && begun.is_none(), "the claim is given back: {begun:?}");
    assert!(
        machines.told_there(AGENT).is_empty(),
        "no agent gets the reason with default settings"
    );
    assert_eq!(status(&machines.mini, 1), status_before);

    write_config(&machines.mini.path("config"), &saved);
    succeeded(machines.mini.tick());
    machines.mini_is_done_with_it();
    machines.pass_on();
    let told = machines.told_there(AGENT);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("no tests"), "{}", told[0]);
    assert_eq!(status(&machines.mini, 1), "in_progress");
    assert_eq!(status(&machines.mac, 1), "in_progress");
}

#[test]
fn a_machine_that_is_offline_gets_the_reason_once_it_is_back() {
    let (machines, _) = Machines::in_review("", "work");
    // Its last message about the agent has not left it yet.
    machines.agent_has_exited();
    machines.hub.fail(Some(Fault::Disconnect));
    machines.mini.tick();
    machines.hub.fail(None);
    let long = jiff::SignedDuration::from_mins(20);
    machines.hub.last_seen("mini", long);
    succeeded(machines.mac.tick());
    let mut rework = machines.mac.command(&["item", "rework", "S-1", "no tests"]);
    let output = rework.output().expect("rework");
    let warned = String::from_utf8_lossy(&output.stderr).to_string();
    succeeded(output);
    let expected = "mini is offline; it gets the reason once it is back";
    assert!(warned.contains(expected), "{warned}");

    machines.mini_takes_it_up();
    let started = machines.started_there();
    assert_eq!(started.len(), 1);
    machines.pass_on();
    machines.pass_on();
    // That the earlier agent has exited does not matter any more.
    assert_eq!(status(&machines.mac, 1), "in_progress");
    assert_eq!(machines.last("agent")["status"], "gone");
}

/// An agent may still be at work then, and have done more than it has reported.
#[test]
fn a_cancelled_item_leaves_only_what_the_main_machine_does_not_have() {
    for (file, is_committed) in [(None, true), (Some("more"), true), (Some("draft"), false)] {
        let (machines, _) = Machines::in_review("", "work");
        machines.mac.ok(&["item", "move", "S-1", "in-progress"]);
        machines.agent_is("working");
        let there = machines.worktree(1);
        match file {
            Some(file) if is_committed => drop(machines.commit(1, file)),
            Some(file) => fs::write(there.join(file), "half").expect("write"),
            None => {}
        }
        machines.mac.ok(&["item", "move", "S-1", "cancelled"]);
        machines.mini_cleans_up();
        machines.mini.tick();

        // The human hears of what stays, and the process that says so is over.
        assert_eq!(status(&machines.mini, 1), "cancelled");
        let log = fs::read_to_string(log(&machines.mini)).expect("the log");
        assert!(log.contains(&format!("\npane close {PANE}\n")), "{log}");
        assert_eq!(there.exists(), !is_committed);
        let told = machines.mini.notifications();
        let Some(file) = file else {
            assert_eq!(machines.refs_there(), "");
            assert_eq!(told, "");
            continue;
        };
        let last = ["log", "-1", "--format=%s", BRANCH];
        let last = git(&machines.mini.path("demo"), &last);
        assert_eq!(last, if is_committed { file } else { "work" });
        assert_eq!(told.lines().count(), 1, "{told}");
        assert!(told.contains("S-1"), "{told}");
    }
}
