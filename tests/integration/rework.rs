//! `item rework`: returning an item from Review, with the reason.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Output, Stdio};

use rusqlite::Connection;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::common::{
    fake_herdr, git, git_init, git_run, herdr_scrum, item_in_review_with_fake, list_agent,
    list_agents_as, review_token_from_log, scrum_with_fake, write_config,
};
use crate::screen::Screen;

const AGENT: &str = "scrum-demo-project-s-1";

/// A board whose S-1 was started and is in Review. Its agent is gone until
/// [`Demo::agent_is`] says otherwise.
struct Demo {
    temp: TempDir,
    state: PathBuf,
    config: PathBuf,
    project: PathBuf,
    herdr: PathBuf,
    log: PathBuf,
}

impl Demo {
    fn new(config_body: &str) -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let state = temp.path().join("state");
        let config = temp.path().join("config");
        let project = temp.path().join("demo-project");
        fs::create_dir_all(&project).expect("project dir");
        git_init(&project);
        write_config(&config, config_body);
        let (herdr, log) = fake_herdr(temp.path());
        item_in_review_with_fake(&state, &config, &project, &herdr, &log);
        fs::write(&log, "").expect("forget the calls of the start");
        Self {
            temp,
            state,
            config,
            project,
            herdr,
            log,
        }
    }

    fn worktree() -> Self {
        Self::new("workspace_mode = \"worktree\"\n")
    }

    fn agent_is(&self, status: &str) {
        let pane = self.item()["pane_id"].as_str().expect("pane").to_string();
        list_agent(&self.log, AGENT, &pane, status);
    }

    fn herdr_state(&self, name: &str) -> PathBuf {
        PathBuf::from(format!("{}.state", self.log.display())).join(name)
    }

    fn run(&self, args: &[&str]) -> Output {
        scrum_with_fake(
            &self.state,
            &self.config,
            &self.project,
            &self.herdr,
            &self.log,
            None,
            args,
        )
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).expect("valid json")
    }

    fn rework_from_stdin(&self, reason: &str) -> Output {
        let mut child = herdr_scrum()
            .args(["item", "rework", "S-1", "--from-file", "-"])
            .current_dir(&self.project)
            .env("HERDR_PLUGIN_STATE_DIR", &self.state)
            .env("HERDR_PLUGIN_CONFIG_DIR", &self.config)
            .env("HERDR_BIN_PATH", &self.herdr)
            .env("FAKE_HERDR_LOG", &self.log)
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn herdr-scrum");
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(reason.as_bytes()).expect("write stdin");
        drop(stdin);
        child.wait_with_output().expect("wait for herdr-scrum")
    }

    /// The rework must be refused and leave the item alone; returns the error.
    fn refused(&self, args: &[&str]) -> String {
        let before = self.show();
        let output = self.run(args);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(self.show()["events"], before["events"]);
        assert_eq!(self.item()["status"], before["item"]["status"]);
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    fn show(&self) -> Value {
        self.json(&["item", "show", "S-1", "--json"])
    }

    /// Open the board in a terminal.
    fn board(&self) -> Screen {
        let mut command = herdr_scrum();
        command
            .arg("board")
            .current_dir(&self.project)
            .env("HERDR_PLUGIN_STATE_DIR", &self.state)
            .env("HERDR_PLUGIN_CONFIG_DIR", &self.config)
            .env("HERDR_BIN_PATH", &self.herdr)
            .env("FAKE_HERDR_LOG", &self.log)
            .env_remove("HERDR_PANE_ID")
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON");
        Screen::show(command, self.temp.path())
    }

    fn item(&self) -> Value {
        self.show()["item"].clone()
    }

    fn events(&self, kind: &str) -> Vec<Value> {
        let shown = self.show();
        let events = shown["events"].as_array().expect("events").iter();
        events
            .filter(|event| event["kind"] == kind)
            .cloned()
            .collect()
    }

    fn herdr_calls(&self) -> String {
        fs::read_to_string(&self.log).expect("read fake herdr log")
    }

    fn started_agents(&self) -> usize {
        let calls = self.herdr_calls();
        calls
            .lines()
            .filter(|line| line.starts_with("agent start"))
            .count()
    }
}

fn stdout(output: &Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn a_running_agent_gets_the_reason_from_stdin() {
    let demo = Demo::worktree();
    demo.agent_is("done");

    let output = demo.rework_from_stdin("The retry has no test.\nUse `backoff`, not $SLEEP.\n");

    assert_eq!(
        stdout(&output),
        format!("S-1 is In Progress again; sent the reason to {AGENT}\n")
    );
    let item = demo.item();
    assert_eq!(item["status"], "in_progress");
    assert_eq!(item["agent_name"], AGENT);

    let calls = demo.herdr_calls();
    assert!(
        calls.contains(&format!("agent prompt {AGENT} Scrum item S-1")),
        "{calls}"
    );
    assert!(
        calls.contains("Reason:\nThe retry has no test.\nUse `backoff`, not $SLEEP.\n"),
        "{calls}"
    );
    // It works on a branch and has to report again, like after a start.
    assert!(calls.contains("Commit the completed work"), "{calls}");
    assert!(
        calls.contains("--board demo-project item move S-1 review --summary"),
        "{calls}"
    );
    assert_eq!(demo.started_agents(), 0, "{calls}");

    let events = demo.events("rework_requested");
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["from_status"], "review");
    assert_eq!(events[0]["to_status"], "in_progress");
    assert_eq!(
        events[0]["note"],
        "The retry has no test.\nUse `backoff`, not $SLEEP."
    );
}

/// The name is given by hand, and another agent of the same name must not get the reason.
#[test]
fn the_reason_does_not_go_to_another_agent_with_the_same_name() {
    let demo = Demo::worktree();
    let agent = |pane: &str, session: &str| {
        json!({
            "agent": "claude", "name": "claude", "pane_id": pane, "agent_status": "idle",
            "agent_session": { "value": session },
        })
    };
    list_agents_as(&demo.log, vec![agent("w1:p1", "old")]);
    demo.json(&[
        "item", "link", "S-1", "--pane", "w1:p1", "--agent", "claude", "--json",
    ]);
    list_agents_as(&demo.log, vec![agent("w1:p2", "new")]);
    fs::write(&demo.log, "").expect("forget the calls so far");

    let outcome = demo.json(&["item", "rework", "S-1", "no tests", "--json"]);

    assert_eq!(outcome["item"]["status"], "in_progress");
    assert!(outcome["started"].is_object(), "{outcome}");
    let warnings = outcome["warnings"].as_array().expect("warnings");
    assert!(
        warnings.iter().any(|warning| warning
            .as_str()
            .unwrap_or_default()
            .contains("another agent")),
        "{warnings:?}"
    );
    let calls = demo.herdr_calls();
    assert!(!calls.contains("agent prompt claude"), "{calls}");
    let brief = outcome["started"]["prompt"].as_str().expect("brief");
    assert!(brief.contains("no tests"), "{brief}");
}

/// The agent is the same when its session is the same, whatever it is called now.
#[test]
fn the_reason_reaches_the_same_agent_after_it_is_renamed() {
    let demo = Demo::worktree();
    let agent = |name: &str, pane: &str, session: &str| {
        json!({
            "agent": "claude", "name": name, "pane_id": pane, "agent_status": "done",
            "agent_session": { "value": session },
        })
    };
    list_agents_as(&demo.log, vec![agent("claude", "w1:p1", "old")]);
    demo.json(&[
        "item", "link", "S-1", "--pane", "w1:p1", "--agent", "claude", "--json",
    ]);
    list_agents_as(&demo.log, vec![agent("helper", "w1:p1", "old")]);
    fs::write(&demo.log, "").expect("forget the calls so far");

    let outcome = demo.json(&["item", "rework", "S-1", "no tests", "--json"]);

    assert!(outcome["started"].is_null(), "{outcome}");
    let calls = demo.herdr_calls();
    assert!(calls.contains("agent prompt helper"), "{calls}");
    assert!(calls.contains("no tests"), "{calls}");
}

/// A moved tab leaves the pane and the session, which still show that it is the same agent.
#[test]
fn the_reason_reaches_the_same_agent_after_it_moved_to_another_tab() {
    let demo = Demo::worktree();
    let agent = |tab: &str| {
        json!({
            "agent": "claude", "name": "claude", "pane_id": "w1:p1",
            "tab_id": tab, "agent_status": "done",
            "agent_session": { "value": "old" },
        })
    };
    list_agents_as(&demo.log, vec![agent("w1:t1")]);
    demo.json(&[
        "item", "link", "S-1", "--pane", "w1:p1", "--tab", "w1:t1", "--agent", "claude", "--json",
    ]);
    list_agents_as(&demo.log, vec![agent("w1:t2")]);
    fs::write(&demo.log, "").expect("forget the calls so far");

    let outcome = demo.json(&["item", "rework", "S-1", "no tests", "--json"]);

    assert!(outcome["started"].is_null(), "{outcome}");
    let calls = demo.herdr_calls();
    assert!(calls.contains("agent prompt claude"), "{calls}");
    assert!(calls.contains("no tests"), "{calls}");
}

#[test]
fn a_gone_agent_is_replaced_in_the_same_worktree_with_every_reason() {
    let demo = Demo::worktree();
    let checkout = demo.herdr_state("wt-checkout");
    fs::write(checkout.join("work.txt"), "first try\n").expect("write");
    git_run(&checkout, &["add", "work.txt"]);
    git_run(&checkout, &["commit", "--quiet", "-m", "first try"]);
    demo.agent_is("done");
    demo.json(&["item", "rework", "S-1", "the first reason", "--json"]);
    demo.json(&["item", "move", "S-1", "review", "--json"]);
    fs::remove_file(demo.herdr_state("agents.json")).expect("stop the agent");
    fs::write(&demo.log, "").expect("forget the calls so far");

    let outcome = demo.json(&["item", "rework", "S-1", "the second reason", "--json"]);

    assert_eq!(outcome["item"]["status"], "in_progress");
    assert_eq!(outcome["agent"], AGENT);
    assert_eq!(outcome["warnings"], serde_json::json!([]));
    let started = &outcome["started"];
    assert_eq!(started["worktree_path"], checkout.to_str().unwrap());
    assert_eq!(started["branch"], "scrum/demo-project/s-1");

    let calls = demo.herdr_calls();
    assert!(!calls.contains("worktree create"), "{calls}");
    assert_eq!(demo.started_agents(), 1, "{calls}");
    assert_eq!(
        git(&checkout, &["log", "-1", "--format=%s"]),
        "first try",
        "the work is still there"
    );
    let brief = started["prompt"].as_str().expect("brief");
    assert!(calls.contains(brief), "{calls}");
    assert!(brief.contains("returned from Review 2 times"), "{brief}");
    let first = brief.find("by a human:\nthe first reason\n");
    let second = brief.find("by a human:\nthe second reason\n");
    assert!(first.is_some() && first < second, "{brief}");

    // The link follows the new agent.
    let item = demo.item();
    assert_eq!(item["agent_name"], started["agent_name"]);
    assert_eq!(item["pane_id"], started["pane_id"]);
    assert_eq!(demo.events("rework_requested").len(), 2);
    assert_eq!(demo.events("started").len(), 2);
}

/// The work stays where it is, whatever the settings say by now.
#[test]
fn a_new_agent_finds_the_worktree_after_the_mode_changed() {
    let demo = Demo::worktree();
    write_config(&demo.config, "workspace_mode = \"shared\"\n");

    let outcome = demo.json(&["item", "rework", "S-1", "no tests", "--json"]);

    let checkout = demo.herdr_state("wt-checkout");
    assert_eq!(outcome["started"]["workspace_mode"], "worktree");
    assert_eq!(
        outcome["started"]["worktree_path"],
        checkout.to_str().unwrap()
    );
}

#[test]
fn an_unlinked_item_gets_a_new_agent_of_the_wanted_kind() {
    let demo = Demo::new("");
    demo.json(&["item", "unlink", "S-1", "--json"]);

    let output = demo.run(&[
        "item",
        "rework",
        "S-1",
        "no tests",
        "--agent",
        "codex",
        "--agent-arg",
        "--fast",
    ]);

    assert_eq!(
        stdout(&output),
        format!("S-1 is In Progress again; started {AGENT} with the reason\n")
    );
    let calls = demo.herdr_calls();
    assert!(
        calls.contains(&format!("agent start {AGENT} --kind codex")),
        "{calls}"
    );
    assert!(calls.contains("-- --fast"), "{calls}");
    assert!(!calls.contains("Commit the completed work"), "{calls}");
}

#[test]
fn an_agent_waiting_for_approval_has_to_be_answered_first() {
    let demo = Demo::worktree();
    let rework = ["item", "rework", "S-1", "no tests"];

    demo.agent_is("blocked");
    let listed = demo.refused(&rework);
    assert!(!demo.herdr_calls().contains("agent prompt"));

    // It can also stop to ask between the check and the message.
    demo.agent_is("working");
    fs::write(demo.herdr_state("prompt_blocked"), "").expect("block prompts");
    let refused = demo.refused(&rework);

    for error in [listed, refused] {
        assert!(error.contains("stays in Review"), "{error}");
        assert!(error.contains("Waiting for Approval"), "{error}");
        assert!(
            error.contains(&format!("herdr agent focus {AGENT}")),
            "{error}"
        );
    }
    assert_eq!(demo.started_agents(), 0);
}

#[test]
fn a_new_agent_that_does_not_get_the_reason_leaves_the_item_in_review() {
    let demo = Demo::worktree();
    for failure in ["agents_broken", "prompt_blocked"] {
        fs::write(demo.herdr_state(failure), "").expect("break agents");

        let output = demo.run(&["item", "rework", "S-1", "no tests"]);

        assert_eq!(output.status.code(), Some(1), "{failure}: {output:?}");
        assert_eq!(demo.item()["status"], "review", "{failure}");
        assert!(demo.events("rework_requested").is_empty(), "{failure}");
        fs::remove_file(demo.herdr_state(failure)).expect("repair agents");
    }

    // Nothing is in the way of another try.
    demo.json(&["item", "rework", "S-1", "no tests", "--json"]);
    assert_eq!(demo.item()["status"], "in_progress");
    assert_eq!(demo.events("rework_requested").len(), 1);
}

/// The new agent never got to the item, so the work is still that of the one before it.
#[test]
fn a_new_agent_that_cannot_start_leaves_the_name_of_the_one_before_it_on_the_card() {
    const WORKTREE: &str = "workspace_mode = \"worktree\"\n";
    let demo = Demo::worktree();
    let rework = [
        "item", "rework", "S-1", "no tests", "--agent", "codex", "--json",
    ];
    let fails = |event: &str| {
        let output = demo.run(&rework);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(demo.item()["status"], "review");
        assert_eq!(demo.events(event).len(), 1, "{output:?}");
        // Enter opens the details of the item in Review, the only one on the board.
        let mut board = demo.board();
        board.wait_to_see("✳ claude");
        board.send("llll\r");
        board.wait_to_see("last agent   ✳ claude");
        assert!(!board.shown().contains("codex"), "{}", board.shown());
    };

    write_config(
        &demo.config,
        &format!("{WORKTREE}[worktree]\nsetup = \"exit 4\"\n"),
    );
    fails("preparation_failed");
    write_config(&demo.config, WORKTREE);
    let broken = demo.herdr_state("agents_broken");
    fs::write(&broken, "").expect("break agents");
    fails("start_failed");
    fs::remove_file(broken).expect("repair agents");

    // The name on the card is nobody to talk to.
    let refused = demo.refused(&["item", "prompt", "S-1", "hello"]);
    assert!(refused.contains("has no linked agent"), "{refused}");
    assert!(!demo.herdr_calls().contains("agent prompt"));

    let outcome = demo.json(&rework);
    assert_eq!(outcome["started"]["agent_name"], AGENT);
    assert_eq!(demo.events("rework_requested").len(), 1);
    let codex = json!({
        "agent": "codex", "name": AGENT, "pane_id": outcome["started"]["pane_id"],
        "agent_status": "working",
    });
    list_agents_as(&demo.log, vec![codex]);
    let board = demo.board();
    board.wait_to_see("⬡ codex");
    assert!(!board.shown().contains("claude"), "{}", board.shown());
}

#[test]
fn only_a_review_item_that_nobody_works_on_can_be_returned() {
    let demo = Demo::worktree();
    let rework = ["item", "rework", "S-1", "no tests"];

    demo.json(&["item", "review", "start", "S-1", "--json"]);
    let error = demo.refused(&rework);
    assert!(error.contains("is being reviewed by"), "{error}");
    let token = review_token_from_log(&demo.log);
    demo.json(&[
        "item",
        "review",
        "finish",
        "S-1",
        "--verdict",
        "rejected",
        "--note",
        "no tests",
        "--token",
        &token,
        "--json",
    ]);

    demo.json(&[
        "item", "finalize", "start", "S-1", "--agent", "claude", "--json",
    ]);
    let error = demo.refused(&rework);
    assert!(error.contains("item finalize cancel S-1"), "{error}");
    demo.json(&["item", "finalize", "cancel", "S-1", "--json"]);

    demo.json(&["item", "rework", "S-1", "no tests", "--json"]);
    let error = demo.refused(&rework);
    assert!(error.contains("S-1 is In Progress"), "{error}");
}

#[test]
fn a_rework_needs_one_reason() {
    let demo = Demo::new("");

    let none = demo.refused(&["item", "rework", "S-1"]);
    assert!(none.contains("provide REASON or --from-file"), "{none}");
    let both = demo.refused(&["item", "rework", "S-1", "no tests", "--from-file", "-"]);
    assert!(
        both.contains("either REASON or --from-file, not both"),
        "{both}"
    );
    let blank = demo.refused(&["item", "rework", "S-1", " \n"]);
    assert!(blank.contains("needs a reason"), "{blank}");
}

/// A restore must not turn the rounds into something Automatic Review would
/// not count.
#[test]
fn a_backup_keeps_the_reworks() {
    let demo = Demo::new("");
    demo.json(&["item", "rework", "S-1", "no tests", "--json"]);
    let file = demo.temp.path().join("backup.json");
    let file = file.to_str().expect("utf-8 path");
    demo.run(&["backup", "--out", file]);

    let restored = demo.run(&["restore", "--from", file, "--as-slug", "copy"]);

    stdout(&restored);
    let shown = demo.json(&["--board", "copy", "item", "show", "S-1", "--json"]);
    let events = shown["events"].as_array().expect("events");
    let rework = events
        .iter()
        .find(|event| event["kind"] == "rework_requested")
        .expect("the rework");
    assert_eq!(rework["note"], "no tests");
    assert_eq!(rework["rework"]["kind"], "human");
    assert_eq!(shown["rework"]["kind"], "human");
    assert_eq!(shown["rework"]["by"], "human");
    assert_eq!(shown["rework"]["count"], 1);
}

/// The kind of a return is kept with it, and the latest reason is what `item show`
/// shows first, in both its text and its JSON.
#[test]
fn a_rework_is_shown_with_its_kind_who_when_and_how_often() {
    let demo = Demo::new("");
    demo.json(&[
        "item",
        "rework",
        "S-1",
        "first reason\nsecond line",
        "--json",
    ]);

    let shown = demo.show();
    let rework = &shown["rework"];
    assert_eq!(rework["kind"], "human");
    assert_eq!(rework["by"], "human");
    assert_eq!(rework["reason"], "first reason\nsecond line");
    assert_eq!(rework["count"], 1);
    let at = rework["at"].as_str().expect("a time");
    at.parse::<jiff::Timestamp>().expect("RFC 3339");
    let text = stdout(&demo.run(&["item", "show", "S-1"]));
    let line = text
        .lines()
        .find(|line| line.starts_with("  rework:"))
        .expect("a return line");
    assert!(line.starts_with("  rework:      by you · "), "{line}");
    assert!(line.ends_with(" · 1st time"), "{line}");
    assert!(
        text.contains("  rework:      by you · ")
            && text.contains("\n    first reason\n    second line\n"),
        "{text}"
    );

    demo.json(&["item", "move", "S-1", "review", "--json"]);
    demo.json(&["item", "rework", "S-1", "second reason", "--json"]);
    let shown = demo.show();
    assert_eq!(shown["rework"]["count"], 2);
    assert_eq!(shown["rework"]["reason"], "second reason");
    assert_eq!(shown["rework"]["kind"], "human");
    let text = stdout(&demo.run(&["item", "show", "S-1"]));
    let line = text
        .lines()
        .find(|line| line.starts_with("  rework:"))
        .expect("a return line");
    assert!(line.ends_with(" · 2nd time"), "{line}");
    assert!(text.contains("\n    second reason\n"), "{text}");
    assert!(
        text.contains("first reason"),
        "the older one stays in the history: {text}"
    );

    // Once accepted, it is no longer a return of the current work.
    demo.json(&["item", "move", "S-1", "review", "--json"]);
    demo.json(&["item", "move", "S-1", "done", "--json"]);
    let shown = demo.show();
    assert!(shown["rework"].is_null(), "{shown}");
    let text = stdout(&demo.run(&["item", "show", "S-1"]));
    assert!(
        text.lines().all(|line| !line.starts_with("  rework:")),
        "{text}"
    );
}

/// A record from before kinds were kept says only that the item was returned.
#[test]
fn an_old_rework_without_a_kind_says_only_that_it_was_returned() {
    let demo = Demo::new("");
    demo.json(&["item", "rework", "S-1", "no tests", "--json"]);
    let database = Connection::open(demo.state.join("scrum.db")).expect("open database");
    database
        .execute(
            "UPDATE item_event SET payload_json = NULL WHERE kind = 'rework_requested'",
            [],
        )
        .expect("forget the kind");

    let shown = demo.show();
    let rework = &shown["rework"];
    assert!(rework["kind"].is_null(), "{rework}");
    assert_eq!(rework["by"], "human");
    assert_eq!(rework["reason"], "no tests");
    assert_eq!(rework["count"], 1);
    let text = stdout(&demo.run(&["item", "show", "S-1"]));
    let line = text
        .lines()
        .find(|line| line.starts_with("  rework:"))
        .expect("a return line");
    assert!(
        line.starts_with("  rework:      you returned it · "),
        "{line}"
    );
    assert!(line.ends_with(" · 1st time"), "{line}");
}

/// The board of a returned item: the mark on the card and the reason in both details.
#[test]
fn the_board_shows_a_return_on_the_card_and_in_both_details() {
    let demo = Demo::new("");
    demo.agent_is("done");
    demo.json(&[
        "item",
        "rework",
        "S-1",
        "The retry has no test.\nSecond line.",
        "--json",
    ]);
    let mut board = demo.board();
    // Six columns on 120 cells leave no room for the kind of the return.
    board.wait_to_see("↩ returned");
    // In Progress is the second column to the right of the Backlog.
    board.send("lli");
    board.wait_to_see("rework:      by you · ");
    board.wait_to_see("The retry has no test.");
    board.wait_to_see("Second line.");
    board.send("\r");
    board.wait_to_see("Rework");
    board.wait_to_see("  The retry has no test.");
    board.wait_to_see("  Second line.");
}

/// Moving an item back to In Progress with `item move` is not a Rework: it has no
/// reason, and its card is left alone.
#[test]
fn an_item_moved_back_by_hand_is_not_returned_for_rework() {
    let demo = Demo::new("");
    demo.agent_is("idle");
    demo.json(&["item", "move", "S-1", "in-progress", "--json"]);
    let shown = demo.show();
    assert_eq!(shown["item"]["status"], "in_progress", "{shown}");
    assert!(shown["rework"].is_null(), "{shown}");
    let text = stdout(&demo.run(&["item", "show", "S-1"]));
    assert!(
        text.lines().all(|line| !line.starts_with("  rework:")),
        "{text}"
    );
    let board = demo.board();
    board.wait_to_see("S-1");
    assert!(!board.shown().contains('↩'), "{}", board.shown());

    // A return that has been back in Review is over on the card, and moving it back
    // by hand does not bring the mark again. The details still show it until Done.
    let demo = Demo::new("");
    demo.json(&["item", "rework", "S-1", "no tests", "--json"]);
    demo.json(&["item", "move", "S-1", "review", "--json"]);
    demo.agent_is("idle");
    demo.json(&["item", "move", "S-1", "in-progress", "--json"]);
    let shown = demo.show();
    assert_eq!(shown["item"]["status"], "in_progress", "{shown}");
    assert_eq!(shown["rework"]["kind"], "human", "{shown}");
    let text = stdout(&demo.run(&["item", "show", "S-1"]));
    assert!(
        text.lines()
            .any(|line| line.starts_with("  rework:      by you · ")),
        "{text}"
    );
    let mut board = demo.board();
    board.wait_to_see("S-1");
    board.send("ll");
    assert!(!board.shown().contains('↩'), "{}", board.shown());
}
