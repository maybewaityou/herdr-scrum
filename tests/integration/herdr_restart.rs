//! Herdr has started again. It gives the ids of closed workspaces to new ones then, so what is on
//! record under such an id can be somebody else's. What it has restored keeps its ids, and so does
//! everything when it only hands its panes over to a new server, as an update does.

use std::fs::{self, File};
use std::process::{Child, Stdio};

use serde_json::{Value, json};

use crate::common::{list_agents, list_agents_as, run_in_pane, start};
use crate::workspaces::Desk;

/// What the agent of S-1 is called.
const AGENT: &str = "scrum-demo-s-1";
const SHARED: &str = "demo · scrum";
const OWN: &str = "[S-1] retry uploads";

/// A Herdr in which the user has a workspace `mine`, and S-1 one of its own or the shared one.
struct Herdr {
    desk: Desk,
    /// What runs in the panes: it has begun with the server, or before the work on S-1.
    shells: Vec<Child>,
}

impl Herdr {
    /// S-1 is in progress, and its agent waits.
    fn at_work(mode: &str) -> Self {
        let mut herdr = Self {
            desk: Desk::new(mode, 2),
            shells: Vec::new(),
        };
        herdr.make_socket();
        herdr.desk.open(&herdr.desk.0.project, "mine");
        // An agent runs in a shell that was there before the board takes it down.
        let shells = [herdr.shell(), herdr.shell(), herdr.shell()];
        herdr.desk.start(1);
        for (pane, shell) in herdr.panes().iter().zip(shells) {
            run_in_pane(&herdr.desk.0.log, pane, shell);
        }
        herdr
    }

    /// The same with its work in Review.
    fn in_review(mode: &str) -> Self {
        let herdr = Self::at_work(mode);
        match mode {
            "worktree" => herdr.desk.commit_and_report(1, "first"),
            _ => {
                herdr.desk.0.commit("first");
                herdr.desk.0.report();
            }
        }
        herdr
    }

    /// Every server makes its socket anew.
    fn make_socket(&self) {
        let socket = self.desk.0.temp.path().join("herdr.sock");
        let _ = fs::remove_file(&socket);
        File::create(socket).expect("its socket");
    }

    fn shell(&mut self) -> u32 {
        let mut shell = start("sleep");
        let shell = shell.arg("600").stdin(Stdio::null()).spawn();
        self.shells.push(shell.expect("a shell"));
        self.shells.last().expect("the shell").id()
    }

    /// Every pane gets a shell that begins now.
    fn start_shells(&mut self) {
        for pane in self.panes() {
            let shell = self.shell();
            run_in_pane(&self.desk.0.log, &pane, shell);
        }
    }

    fn panes(&self) -> Vec<String> {
        let listed = self.desk.herdr(&["pane", "list"]);
        let panes = listed["panes"].as_array().expect("panes").iter();
        panes
            .map(|pane| pane["pane_id"].as_str().expect("an id").to_string())
            .collect()
    }

    /// Herdr starts again an hour later. It restores what was open, with new shells.
    fn restart(&mut self) {
        for (table, column) in [("item_event", "at"), ("herdr_run", "seen_at")] {
            self.desk.0.age(table, column, 3600);
        }
        self.make_socket();
        self.start_shells();
    }

    /// The workspace of S-1 is closed and Herdr starts again. Somebody else's gets its id, with
    /// the agent `other` in it, in the same pane as the one of S-1 was. Returns that id.
    fn give_its_ids_to_another(&mut self, status: &str) -> String {
        self.give_its_ids_to("other", status, None)
    }

    /// The same, with an agent of this `name` and `session`.
    fn give_its_ids_to(&mut self, name: &str, status: &str, session: Option<&str>) -> String {
        let item = self.desk.item(1);
        let id = item["workspace_id"].as_str().expect("a workspace");
        list_agents(&self.desk.0.log, &[]);
        self.desk.herdr(&["workspace", "close", id]);
        self.restart();
        self.open_another(id);
        let pane = item["pane_id"].as_str().expect("a pane");
        // Its panes are numbered from 1, like those before it.
        while !self.panes().iter().any(|it| it == pane) {
            self.desk.open_tab(id, self.desk.0.temp.path());
        }
        self.start_shells();
        let mut agent = json!({
            "agent": "claude", "name": name, "pane_id": pane, "agent_status": status,
        });
        if let Some(session) = session {
            agent["agent_session"] = json!({ "value": session });
        }
        self.agents_are(json!([agent]));
        id.to_string()
    }

    fn open_another(&self, id: &str) {
        let opened = self.desk.open(self.desk.0.temp.path(), "other");
        assert_eq!(opened, id, "the id of the one that was closed");
    }

    fn agents_are(&self, agents: Value) {
        let agents = agents.as_array().expect("agents").clone();
        list_agents_as(&self.desk.0.log, agents);
    }

    /// What Herdr says about the agent of S-1, in which `changed` is different.
    fn agent_is(&self, changed: Value) {
        let mut agent = json!({
            "agent": "claude", "name": AGENT, "pane_id": self.pane(), "agent_status": "idle",
        });
        let changed = changed.as_object().expect("fields").clone();
        agent.as_object_mut().expect("an agent").extend(changed);
        self.agents_are(json!([agent]));
    }

    /// The reason for a Rework goes to this agent, which goes on with S-1 where it is.
    fn is_reworked_by(&self, agent: &str) {
        let link = self.link();
        let (workspaces, before) = (self.desk.workspaces(), self.desk.0.prompts(agent).len());
        self.rework();
        let prompts = self.desk.0.prompts(agent);
        assert_eq!(prompts.len(), before + 1, "{}", self.desk.log());
        assert!(prompts[before].contains("no tests"), "{}", prompts[before]);
        assert_eq!(self.link(), link);
        assert_eq!(self.desk.workspaces(), workspaces);
    }

    /// Where S-1 is, as the board knows it.
    fn link(&self) -> [Value; 3] {
        let item = self.desk.item(1);
        ["workspace_id", "tab_id", "pane_id"].map(|id| item[id].clone())
    }

    fn pane(&self) -> String {
        let pane = self.desk.item(1)["pane_id"].clone();
        pane.as_str().expect("a pane").to_string()
    }

    fn sync(&self) -> Value {
        // Herdr has known for a while what the agents do.
        self.desk.0.age("item", "updated_at", 60);
        self.desk.0.ok(&["sync"]);
        self.desk.item(1)["status"].clone()
    }

    fn rework(&self) {
        self.desk.0.ok(&["item", "rework", "S-1", "no tests"]);
        assert_eq!(self.desk.item(1)["status"], "in_progress");
    }

    fn cannot_focus(&self) {
        let said = self.desk.0.fails(&["item", "focus", "S-1"]);
        let closed = "its agent, tab and workspace are closed";
        assert!(said.contains(closed), "{said}");
    }

    /// The database as the version before this one has left it.
    fn forget_the_run(&self) {
        let database = self.desk.0.temp.path().join("state/scrum.db");
        let database = rusqlite::Connection::open(database).expect("open");
        let older = "DROP TABLE herdr_run; PRAGMA user_version = 78;";
        database.execute_batch(older).expect("the older version");
    }
}

impl Drop for Herdr {
    fn drop(&mut self) {
        for shell in &mut self.shells {
            let _ = shell.kill();
            let _ = shell.wait();
        }
    }
}

#[test]
fn the_reason_for_a_rework_does_not_go_to_an_agent_that_has_got_the_pane() {
    let mut herdr = Herdr::in_review("worktree");
    herdr.give_its_ids_to_another("idle");

    herdr.rework();

    assert_eq!(herdr.desk.0.prompts("other"), [""; 0]);
    let briefs = herdr.desk.0.prompts(AGENT);
    assert_eq!(briefs.len(), 2, "{briefs:?}");
    assert!(briefs[1].contains("no tests"), "{}", briefs[1]);
    assert_eq!(herdr.desk.workspaces(), ["mine", "other", OWN]);
}

#[test]
fn an_item_does_not_follow_an_agent_that_has_got_the_pane() {
    let mut herdr = Herdr::at_work("shared");
    herdr.give_its_ids_to_another("blocked");

    // As when its agent exits.
    assert_eq!(herdr.sync(), "review");
    herdr.agents_are(json!([{
        "agent": "claude", "name": "other", "pane_id": "w2:p1", "agent_status": "working",
    }]));
    assert_eq!(herdr.sync(), "review");
}

#[test]
fn an_agent_that_has_got_the_pane_does_not_keep_an_item_from_its_start() {
    let mut herdr = Herdr::at_work("shared");
    let pane = herdr.pane();
    herdr.desk.0.ok(&["item", "link", "S-2", "--pane", &pane]);
    herdr.give_its_ids_to_another("idle");

    herdr.desk.0.ok(&["item", "start", "S-2"]);

    assert_eq!(herdr.desk.item(2)["status"], "in_progress");
    assert_eq!(herdr.desk.workspaces(), ["mine", "other", SHARED]);
}

#[test]
fn a_workspace_with_the_id_of_the_shared_one_is_left_alone() {
    let mut herdr = Herdr::at_work("shared");
    let id = herdr.give_its_ids_to_another("idle");
    let tabs = herdr.desk.tabs(&id);

    herdr.cannot_focus();
    assert!(!herdr.desk.log().contains(&format!("focus {id}")));
    herdr.desk.0.ok(&["item", "start", "S-2"]);

    assert_eq!(herdr.desk.workspaces(), ["mine", "other", SHARED]);
    assert_eq!(herdr.desk.tabs(&id), tabs);
    assert!(!herdr.desk.log().contains("workspace rename"));
}

#[test]
fn a_workspace_with_the_id_of_that_of_an_item_gets_no_tab() {
    let mut herdr = Herdr::in_review("per-item");
    let id = herdr.give_its_ids_to_another("idle");
    let tabs = herdr.desk.tabs(&id);

    herdr.cannot_focus();
    herdr.desk.0.ok(&["item", "move", "S-1", "done"]);

    assert_eq!(herdr.desk.tabs(&id), tabs);
    assert_eq!(herdr.desk.workspaces(), ["mine", "other", SHARED]);
}

#[test]
fn a_workspace_that_has_got_the_id_gets_no_badges() {
    let mut herdr = Herdr::at_work("worktree");
    let id = herdr.give_its_ids_to_another("idle");
    let before = herdr.desk.log().len();

    herdr.desk.0.ok(&["startup"]);

    let log = herdr.desk.log().split_off(before);
    assert!(log.contains("workspace list"), "{log}");
    assert!(!log.contains(&format!("report-metadata {id}")), "{log}");
}

#[test]
fn an_item_goes_on_after_herdr_has_restored_its_agent() {
    for mode in ["shared", "per-item", "worktree"] {
        let mut herdr = Herdr::in_review(mode);
        let link = herdr.link();
        herdr.restart();

        assert_eq!(herdr.sync(), "review", "{mode}");
        assert_eq!(herdr.link(), link, "{mode}");
        herdr.is_reworked_by(AGENT);
    }
}

#[test]
fn an_agent_with_another_name_is_known_after_a_restart_if_a_sync_has_seen_it() {
    let mut herdr = Herdr::in_review("worktree");
    herdr.agent_is(json!({ "name": "helper" }));
    herdr.sync();
    herdr.restart();

    herdr.is_reworked_by("helper");
}

#[test]
fn an_agent_without_a_name_is_known_by_its_session() {
    let mut herdr = Herdr::in_review("worktree");
    let session = json!({ "kind": "id", "value": "5f0c" });
    herdr.agent_is(json!({ "name": null, "agent_session": session }));
    let pane = herdr.pane();
    // What the board calls the workspace would tell as well.
    let workspace = herdr.link()[0].as_str().expect("a workspace").to_string();
    herdr
        .desk
        .herdr(&["workspace", "rename", &workspace, "demo"]);
    herdr.sync();
    herdr.restart();

    herdr.is_reworked_by(&pane);
}

#[test]
fn a_workspace_with_another_name_is_known_after_a_restart_if_a_sync_has_seen_it() {
    let mut herdr = Herdr::in_review("worktree");
    let workspace = herdr.link()[0].as_str().expect("a workspace").to_string();
    herdr
        .desk
        .herdr(&["workspace", "rename", &workspace, "uploads"]);
    list_agents(&herdr.desk.0.log, &[]);
    herdr.sync();
    herdr.restart();

    herdr.desk.0.ok(&["item", "focus", "S-1"]);

    let log = herdr.desk.log();
    assert!(log.contains("\ntab focus w2:t1\n"), "{log}");
}

/// An update of Herdr does this. Nobody can have seen what has changed since the last sync.
#[test]
fn a_new_server_that_takes_over_the_panes_changes_nothing() {
    let herdr = Herdr::in_review("worktree");
    let workspace = herdr.link()[0].as_str().expect("a workspace").to_string();
    herdr.agent_is(json!({ "name": "helper" }));
    herdr
        .desk
        .herdr(&["workspace", "rename", &workspace, "demo"]);
    herdr.make_socket();

    herdr.is_reworked_by("helper");
}

#[test]
fn an_agent_in_another_pane_is_still_found_by_its_session() {
    let mut herdr = Herdr::in_review("worktree");
    let workspace = herdr.link()[0].as_str().expect("a workspace").to_string();
    herdr.agent_is(json!({
        "agent_session": { "value": "5f0c" },
    }));
    herdr.sync();
    herdr.agent_is(json!({
        "pane_id": "w1:p2",
        "agent_session": { "value": "5f0c" },
    }));
    herdr.desk.herdr(&["workspace", "close", &workspace]);
    herdr.restart();
    herdr.open_another(&workspace);

    herdr.rework();

    let prompts = herdr.desk.0.prompts(AGENT);
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    assert!(prompts[1].contains("no tests"), "{}", prompts[1]);
    assert_eq!(herdr.desk.workspaces(), ["mine", "other"]);
}

/// The pane id is given to another agent of the same name, with another session.
#[test]
fn an_agent_with_the_same_name_on_a_reused_pane_does_not_get_the_reason() {
    let mut herdr = Herdr::in_review("worktree");
    herdr.agent_is(json!({
        "agent_session": { "value": "5f0c" },
    }));
    herdr.sync();
    herdr.give_its_ids_to(AGENT, "idle", Some("9a1"));

    herdr.desk.0.ok(&["item", "rework", "S-1", "no tests"]);

    let prompts = herdr.desk.0.prompts(AGENT);
    assert!(
        prompts.iter().all(|prompt| !prompt.contains("no tests")),
        "{prompts:?}"
    );
    assert_eq!(herdr.desk.item(1)["status"], "in_progress");
    assert_ne!(herdr.desk.item(1)["agent_name"], AGENT);
}

/// Herdr restarts and restores the session, so the same agent keeps its work.
#[test]
fn an_item_goes_on_after_herdr_has_restored_its_session() {
    for mode in ["shared", "per-item", "worktree"] {
        let mut herdr = Herdr::in_review(mode);
        herdr.agent_is(json!({
            "agent_session": { "value": "5f0c" },
        }));
        herdr.sync();
        herdr.restart();

        herdr.is_reworked_by(AGENT);
    }
}

/// The same after a restart, for a prompt.
#[test]
fn a_prompt_reaches_the_agent_of_a_session_that_herdr_has_restored() {
    let mut herdr = Herdr::in_review("worktree");
    herdr.agent_is(json!({
        "agent_session": { "value": "5f0c" },
    }));
    herdr.sync();
    herdr.restart();
    let before = herdr.desk.0.prompts(AGENT).len();

    herdr.desk.0.ok(&["item", "prompt", "S-1", "go on"]);

    let prompts = herdr.desk.0.prompts(AGENT);
    assert_eq!(prompts.len(), before + 1, "{prompts:?}");
    assert!(prompts[before].contains("go on"), "{}", prompts[before]);
}

/// The database has nothing yet that tells the runs of Herdr apart.
#[test]
fn an_item_goes_on_after_the_upgrade() {
    for mode in ["shared", "per-item", "worktree"] {
        let herdr = Herdr::in_review(mode);
        // Only the shell in its pane tells that it is the one of the item.
        let workspace = herdr.link()[0].as_str().expect("a workspace").to_string();
        herdr.agent_is(json!({ "name": "helper" }));
        herdr
            .desk
            .herdr(&["workspace", "rename", &workspace, "demo"]);
        herdr.forget_the_run();

        herdr.is_reworked_by("helper");
    }
}

#[test]
fn an_item_goes_on_after_the_upgrade_and_a_restart() {
    let mut herdr = Herdr::in_review("worktree");
    herdr.restart();
    herdr.forget_the_run();

    herdr.is_reworked_by(AGENT);
}

#[test]
fn an_id_that_somebody_else_had_before_the_upgrade_is_not_trusted() {
    let mut herdr = Herdr::in_review("worktree");
    herdr.give_its_ids_to_another("idle");
    herdr.forget_the_run();

    herdr.rework();

    assert_eq!(herdr.desk.0.prompts("other"), [""; 0]);
    assert_eq!(herdr.desk.0.prompts(AGENT).len(), 2);
}
