//! `item focus`: jumping in Herdr to where an item is being worked on. The TUI
//! key uses the same service.

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use serde_json::{Value, json};

use crate::common::*;

const DEVELOPER: &str = "scrum-demo-project-s-1";
const REVIEWER: &str = "review-demo-project-s-1";
const FINALIZER: &str = "finalize-demo-project-s-1";

/// S-1 on a board in a Git repository.
struct Desk {
    root: tempfile::TempDir,
    project: PathBuf,
    herdr: PathBuf,
    log: PathBuf,
}

impl Desk {
    fn new(workspace_mode: &str) -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let project = root.path().join("demo-project");
        fs::create_dir_all(&project).expect("project dir");
        git_init(&project);
        write_config(
            &root.path().join("config"),
            &format!("workspace_mode = \"{workspace_mode}\"\n[finalize]\nagent = \"claude\"\n"),
        );
        let (herdr, log) = fake_herdr(root.path());
        let desk = Self {
            root,
            project,
            herdr,
            log,
        };
        desk.run(&["item", "new", "fix the login"]);
        desk
    }

    /// S-1 is in progress: its agent was started in w8:t1 (`worktree`) or in
    /// w9:t1 (`shared`), and has exited since.
    fn started(workspace_mode: &str) -> Self {
        let desk = Self::new(workspace_mode);
        desk.run(&["item", "move", "S-1", "ready"]);
        desk.run(&["item", "start", "S-1"]);
        desk
    }

    fn scrum(&self, args: &[&str]) -> Output {
        scrum_with_fake(
            &self.root.path().join("state"),
            &self.root.path().join("config"),
            &self.project,
            &self.herdr,
            &self.log,
            None,
            args,
        )
    }

    fn run(&self, args: &[&str]) {
        let output = self.scrum(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
    }

    /// Where `item focus S-1` goes, as `[place, target]`.
    fn focus(&self) -> Value {
        let output = self.scrum(&["item", "focus", "S-1", "--json"]);
        assert!(output.status.success(), "{output:?}");
        let focused: Value = serde_json::from_slice(&output.stdout).expect("json");
        assert_eq!(focused["key"], "S-1");
        json!([focused["place"], focused["target"]])
    }

    fn focus_error(&self) -> String {
        let output = self.scrum(&["item", "focus", "S-1"]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        String::from_utf8_lossy(&output.stderr).trim().to_string()
    }

    fn running(&self, agent: &str) {
        list_agent(&self.log, agent, "w8:p1", "working");
    }

    fn close(&self, kind: &str, id: &str) {
        close_surface(&self.herdr, &self.log, kind, id);
    }

    fn state(&self) -> PathBuf {
        PathBuf::from(format!("{}.state", self.log.display()))
    }

    fn last_call(&self) -> String {
        let log = fs::read_to_string(&self.log).expect("read fake herdr log");
        log.lines().last().expect("a call").to_string()
    }
}

#[test]
fn focus_follows_the_agent_whose_turn_it_is() {
    let desk = Desk::started("worktree");
    desk.running(DEVELOPER);
    assert_eq!(desk.focus(), json!(["agent", DEVELOPER]));

    desk.run(&["item", "move", "S-1", "review"]);
    assert_eq!(desk.focus(), json!(["agent", DEVELOPER]));

    desk.run(&["item", "review", "start", "S-1"]);
    desk.running(REVIEWER);
    assert_eq!(desk.focus(), json!(["agent", REVIEWER]));

    // The round is over, so the item is the Developer Agent's again.
    desk.run(&["item", "review", "cancel", "S-1"]);
    desk.running(DEVELOPER);
    assert_eq!(desk.focus(), json!(["agent", DEVELOPER]));

    desk.run(&["item", "move", "S-1", "done"]);
    desk.running(FINALIZER);
    assert_eq!(desk.focus(), json!(["agent", FINALIZER]));
}

#[test]
fn without_its_agent_an_item_is_found_by_tab_then_workspace_then_worktree() {
    let desk = Desk::started("worktree");
    assert_eq!(desk.focus(), json!(["tab", "w8:t1"]));

    desk.close("tab", "w8:t1");
    assert_eq!(desk.focus(), json!(["workspace", "w8"]));

    desk.close("workspace", "w8");
    let worktree = desk.state().join("wt-checkout");
    let worktree = worktree.to_str().expect("utf8");
    assert_eq!(desk.focus(), json!(["worktree", worktree]));
    let reopened = desk.last_call();
    assert!(reopened.starts_with("worktree open "), "{reopened}");
    assert!(
        reopened.ends_with(&format!(
            "--path {worktree} --label [S-1] fix the login --focus"
        )),
        "{reopened}"
    );
}

#[test]
fn a_reviewer_that_exited_is_found_by_its_own_tab() {
    let desk = Desk::started("worktree");
    desk.run(&["item", "move", "S-1", "review"]);
    desk.run(&["item", "review", "start", "S-1"]);
    // Even though the Developer Agent still runs.
    desk.running(DEVELOPER);

    assert_eq!(desk.focus(), json!(["tab", "w8:t2"]));
}

/// After a restart Herdr gives the id of a closed workspace to the next one, so
/// w8 is another item's here.
#[test]
fn a_reused_workspace_id_does_not_lead_to_another_item() {
    let desk = Desk::started("worktree");
    fs::write(desk.state().join("worktree_workspace"), "w5").expect("reopen the worktree as w5");

    assert_eq!(desk.focus(), json!(["workspace", "w5"]));

    fs::remove_file(desk.state().join("worktree_workspace")).expect("close w5");
    assert_eq!(desk.focus()[0], "worktree");
}

#[test]
fn a_worktree_is_found_without_a_link() {
    let desk = Desk::started("worktree");
    desk.run(&["item", "unlink", "S-1"]);

    assert_eq!(desk.focus(), json!(["workspace", "w8"]));
}

#[test]
fn focus_says_why_there_is_nothing_to_jump_to() {
    let desk = Desk::new("shared");
    assert_eq!(desk.focus_error(), "Error: S-1 has not been started yet");

    desk.run(&["item", "move", "S-1", "ready"]);
    desk.run(&["item", "start", "S-1"]);
    assert_eq!(desk.focus(), json!(["tab", "w9:t1"]));
    desk.close("workspace", "w9");
    assert_eq!(
        desk.focus_error(),
        "Error: S-1: its agent, tab and workspace are closed"
    );

    desk.run(&["item", "unlink", "S-1"]);
    assert_eq!(
        desk.focus_error(),
        "Error: S-1 has no agent, workspace or worktree"
    );
}

#[test]
fn a_merged_item_says_where_its_work_went() {
    let desk = Desk::started("worktree");
    desk.run(&["item", "move", "S-1", "review"]);
    desk.run(&["item", "move", "S-1", "done"]);
    let token = finalize_token_from_log(&desk.log);
    // Ends with the workspace it runs in, so the exit code says nothing.
    desk.scrum(&["item", "finalize", "finish", "S-1", "--token", &token]);

    assert_eq!(
        desk.focus_error(),
        "Error: S-1 is merged into main; its worktree is gone"
    );
}

/// A Herdr that does not answer has not lost the agent.
#[test]
fn trouble_with_herdr_is_reported_as_such() {
    let mut desk = Desk::started("worktree");
    desk.herdr = desk.root.path().join("missing");

    let error = desk.focus_error();
    assert!(error.starts_with("Error: failed to run herdr"), "{error}");
}
