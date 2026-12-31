//! An agent of an item in Review is Waiting for Approval. The item is in Blocked until the agent has
//! an answer, and nothing that belongs to its review changes.

use std::fs;

use serde_json::{Value, json};

use crate::auto_review::{AUTO, Board, CHECKS, PANE, succeeded};
use crate::common::list_agents;
use crate::notifications::{everybody_syncs, finalize, finalizer, sent};

const FINALIZE: &str = "[finalize]\nagent = \"claude\"\n";

/// S-1 in Review, with an agent that is at work on it.
struct Reviewed {
    board: Board,
    role: &'static str,
    name: String,
    pane: String,
}

impl Reviewed {
    /// `role` is that of the agent.
    fn by(role: &'static str) -> Self {
        let board = Board::new(FINALIZE);
        board.report();
        let (name, pane) = match role {
            "developer" => ("dev".into(), PANE.into()),
            "reviewer" => {
                board.ok(&["item", "review", "start", "S-1"]);
                let review = board.review();
                (
                    review["reviewer_agent"].clone(),
                    review["reviewer_pane"].clone(),
                )
            }
            _ => {
                board.ok(&["item", "move", "S-1", "done"]);
                let round = finalizer(&board);
                (round["agent"].clone(), round["pane_id"].clone())
            }
        };
        let [name, pane] = [name, pane].map(|it: Value| it.as_str().expect("text").to_string());
        let reviewed = Self {
            board,
            role,
            name,
            pane,
        };
        reviewed.agent_is("working");
        reviewed
    }

    /// Herdr says so, and somebody looks. Returns what `sync` prints.
    fn agent_is(&self, status: &str) -> String {
        let agents = [("dev", PANE, "done"), (&*self.name, &*self.pane, status)];
        let agents = &agents[usize::from(self.role == "developer")..];
        list_agents(&self.board.log, agents);
        self.board.ok(&["sync"])
    }

    fn json(&self, args: &[&str]) -> Value {
        let printed = self.board.ok(&[args, &["--json"]].concat());
        serde_json::from_str(&printed).expect("valid json")
    }

    /// Everything about the review of the item, apart from the agent that waits.
    fn records(&self) -> Value {
        let mut review = self.board.review();
        let mut merge = finalizer(&self.board);
        for round in [&mut review, &mut merge] {
            if let Some(round) = round.as_object_mut() {
                round.remove("waiting_since");
            }
        }
        json!([review, merge, self.board.round()])
    }

    /// The keys that `item list` has for this status.
    fn listed(&self, status: &str) -> usize {
        let items = self.json(&["item", "list", "--status", status]);
        items.as_array().expect("a list").len()
    }
}

#[test]
fn every_command_says_that_an_agent_waits_in_review() {
    for (role, who, asked) in [
        ("developer", "Developer Agent", "agent"),
        ("reviewer", "Reviewer", "reviewer"),
        ("finalizer", "Finalizer", "finalizer"),
    ] {
        let reviewed = Reviewed::by(role);
        let (board, name) = (&reviewed.board, &reviewed.name);
        let before = reviewed.records();
        assert_eq!(
            [reviewed.listed("review"), reviewed.listed("blocked")],
            [1, 0]
        );

        let synced = reviewed.agent_is("blocked");
        let change = format!("S-1: Review -> Blocked ({asked} blocked)");
        assert!(synced.contains(&change), "{synced}");
        assert_eq!(
            [reviewed.listed("review"), reviewed.listed("blocked")],
            [0, 1]
        );
        let listed = reviewed.json(&["item", "list", "--status", "blocked"]);
        for item in [&listed[0], &board.show()["item"]] {
            assert_eq!(item["status"], "blocked", "{role}");
            assert_eq!(item["blocked_by"], "agent", "{role}");
            assert_eq!(item["waiting"]["role"], role);
            assert_eq!(item["waiting"]["agent"], **name);
        }
        let exported = board.ok(&["export", "--format", "json"]);
        let exported: Value = serde_json::from_str(&exported).expect("valid json");
        let exported = &exported["items"][0];
        assert_eq!(exported["status"], "blocked", "{role}");
        assert_eq!(exported["blocked_by"], "agent", "{role}");
        assert_eq!(exported["waiting"]["role"], role, "{role}");
        let shown = board.ok(&["item", "show", "S-1"]);
        let waits = format!("the {who} {name} is Waiting for Approval");
        assert!(
            shown.contains("Blocked") && shown.contains(&waits),
            "{shown}"
        );
        assert!(shown.contains("item focus S-1"), "{shown}");
        let standup = reviewed.json(&["standup"]);
        assert_eq!(standup["blockers"][0]["key"], "S-1", "{standup}");
        let impediments = {
            let found = board.ok(&["report", "impediments", "--format", "json"]);
            serde_json::from_str::<Value>(&found).expect("valid json")
        };
        assert_eq!(
            impediments["impediments"][0]["raised_by"], "agent",
            "{impediments}"
        );
        assert_eq!(
            board.fails(&["item", "unblock", "S-1"]).trim(),
            format!(
                "Error: S-1 goes on by itself once its {who} has an answer; `item focus S-1` takes \
             you there"
            )
        );
        board.ok(&["item", "focus", "S-1"]);
        let calls = fs::read_to_string(&board.log).expect("the log of Herdr");
        assert_eq!(calls.lines().last(), Some(&*format!("agent focus {name}")));

        // The human is told once, whoever finds out.
        everybody_syncs(board);
        let its = if role == "developer" { "agent" } else { who };
        let said = format!("S-1 needs you: its {its} is Waiting for Approval");
        let told = sent(board);
        assert_eq!(
            told.iter().filter(|text| **text == said).count(),
            1,
            "{told:?}"
        );
        assert_eq!(
            told.iter().filter(|text| text.contains("Waiting")).count(),
            1
        );
        assert_eq!(reviewed.records(), before, "{role}");

        let synced = reviewed.agent_is("working");
        let change = format!("S-1: Blocked -> Review ({asked} working)");
        assert!(synced.contains(&change), "{synced}");
        assert!(!synced.contains("no Completion Report"), "{synced}");
        assert_eq!(
            [reviewed.listed("review"), reviewed.listed("blocked")],
            [1, 0]
        );
        assert_eq!(board.show()["item"].get("waiting"), None);
        assert_eq!(reviewed.records(), before, "{role}");
        assert_eq!(sent(board), told, "{role}");
    }
}

/// The warning of `item archive` names the column, as the board shows it.
#[test]
fn archiving_an_item_in_review_warns_with_its_column() {
    for (waiting, expected) in [(false, "review"), (true, "blocked")] {
        let reviewed = Reviewed::by("developer");
        if waiting {
            reviewed.agent_is("blocked");
        }
        let output = reviewed.board.run(&["item", "archive", "S-1"]);
        assert!(output.status.success(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            stderr,
            format!("warning: S-1 was {expected}; archiving removes it from sprint stats\n")
        );
    }
}

/// `item refine --json` prints the item as `item show --json` does, with the column as status.
#[test]
fn refine_json_shows_the_column_of_an_item_that_waits() {
    let reviewed = Reviewed::by("developer");
    reviewed.agent_is("blocked");
    let file = reviewed.board.temp.path().join("refine.json");
    fs::write(&file, r#"{"points":3}"#).expect("write refinement");
    let refined = reviewed.json(&[
        "item",
        "refine",
        "S-1",
        "--from",
        file.to_str().expect("path"),
        "--apply",
    ]);
    assert_eq!(refined["applied"], true, "{refined}");
    let shown = reviewed.board.show()["item"].clone();
    assert_eq!(refined["item"]["status"], shown["status"], "{refined}");
    assert_eq!(refined["item"]["status"], "blocked", "{refined}");
    assert_eq!(refined["item"]["blocked_by"], "agent", "{refined}");
    assert_eq!(refined["item"]["waiting"]["role"], "developer", "{refined}");
    assert_eq!(refined["item"]["waiting"], shown["waiting"], "{refined}");
}

/// `plan --json` prints reused items by their column, as `item show --json` does, in both modes.
#[test]
fn plan_json_shows_the_column_of_a_reused_item_that_waits() {
    for mode in ["new", "append"] {
        let reviewed = Reviewed::by("developer");
        reviewed.agent_is("blocked");
        let board = &reviewed.board;
        if mode == "append" {
            board.ok(&["sprint", "start", "--name", "active", "--days", "7"]);
        }
        let file = board.temp.path().join("plan.json");
        fs::write(
            &file,
            r#"{"goal":"reuse","days":7,"items":[{"title":"reuse it","existing_key":"S-1"}]}"#,
        )
        .expect("write plan");
        let path = file.to_str().expect("path");
        let result = match mode {
            "new" => reviewed.json(&["plan", "--from", path, "--name", "new-sprint"]),
            _ => reviewed.json(&["plan", "--from", path, "--mode", "append"]),
        };
        let shown = board.show()["item"].clone();
        let reused = &result["reused"][0];
        assert_eq!(reused["key"], "S-1", "{mode}: {result}");
        assert_eq!(reused["status"], shown["status"], "{mode}: {result}");
        assert_eq!(reused["status"], "blocked", "{mode}: {result}");
        assert_eq!(reused["blocked_by"], "agent", "{mode}: {result}");
        assert_eq!(reused["waiting"], shown["waiting"], "{mode}: {result}");
        assert_eq!(shown["status"], "blocked", "{mode}: {shown}");

        // Its stored status is still Review: a backup keeps it without the wait.
        let backup_path = board.temp.path().join(format!("backup-{mode}.json"));
        board.ok(&["backup", "--out", backup_path.to_str().expect("path")]);
        let backup: Value =
            serde_json::from_slice(&fs::read(&backup_path).expect("read")).expect("valid json");
        let stored = backup["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|item| item["key"] == "S-1")
            .expect("S-1 in the backup");
        assert_eq!(stored["status"], "review", "{mode}: {stored}");
    }
}

/// The agent had an answer before anybody has seen it at work again.
#[test]
fn a_result_counts_while_the_item_is_in_blocked() {
    let reviewed = Reviewed::by("reviewer");
    let board = &reviewed.board;
    reviewed.agent_is("blocked");
    succeeded(board.verdict("approved", "fine").output().expect("run"));
    assert_eq!(board.show()["item"]["status"], "review");
    assert_eq!(board.review()["state"], "approved");

    let reviewed = Reviewed::by("finalizer");
    reviewed.agent_is("blocked");
    assert_eq!(reviewed.board.show()["item"]["status"], "blocked");
    succeeded(finalize(&reviewed.board, "finish", "merged"));
    assert_eq!(reviewed.board.show()["item"]["status"], "done");

    let reviewed = Reviewed::by("developer");
    let board = &reviewed.board;
    reviewed.agent_is("blocked");
    let mut again = board.command(&["item", "move", "S-1", "review", "--summary", "more"]);
    again.env("HERDR_PANE_ID", PANE);
    succeeded(again.output().expect("run"));
    assert_eq!(board.show()["item"]["status"], "review");
    assert_eq!(board.show()["completion_report"]["summary"], "more");
}

/// Automatic Review goes on from where it was, and does not begin again.
#[test]
fn an_automatic_review_goes_on_after_the_answer() {
    let board = Board::new(&format!("{AUTO}{CHECKS}"));
    list_agents(&board.log, &[("dev", PANE, "done")]);
    board.commit("ok");
    board.report();
    succeeded(board.run_tab());
    assert_eq!(board.step(), "reviewing");
    // Its tab is closed a moment after the checks have ended.
    let round = || {
        let mut round = board.round();
        round["tab_id"].take();
        round
    };
    let checks = round();
    assert_eq!(checks["state"], "passed");
    let review = board.review();
    let [name, pane] = ["reviewer_agent", "reviewer_pane"].map(|it| {
        let text = review[it].as_str().expect("a Reviewer");
        text.to_string()
    });
    for (status, shown) in [
        ("blocked", "blocked"),
        ("working", "review"),
        ("blocked", "blocked"),
    ] {
        list_agents(&board.log, &[("dev", PANE, "done"), (&name, &pane, status)]);
        everybody_syncs(&board);
        assert_eq!(board.show()["item"]["status"], shown);
        assert_eq!(board.step(), "reviewing");
        assert_eq!(round(), checks);
        assert_eq!(board.review()["id"], review["id"]);
    }
    succeeded(board.verdict("approved", "fine").output().expect("run"));
    assert_eq!(board.show()["item"]["status"], "review");
    assert_eq!(board.step(), "approved");
}

/// It is about this moment, so whoever restores the backup does not get to see it.
#[test]
fn a_backup_has_the_status_of_an_item_whose_agent_waits() {
    let reviewed = Reviewed::by("developer");
    reviewed.agent_is("blocked");
    let backup_path = reviewed.board.temp.path().join("backup.json");
    let backup_path = backup_path.to_str().expect("a path");
    reviewed.board.ok(&["backup", "--out", backup_path]);
    let backup: Value =
        serde_json::from_slice(&fs::read(backup_path).expect("read")).expect("json");
    let item = &backup["items"][0];
    assert_eq!(
        (&item["status"], item.get("waiting")),
        (&json!("review"), None),
        "{item}"
    );
    let events = backup["events"]["S-1"].as_array().expect("events");
    assert!(
        events.iter().any(|event| event["kind"] == "agent_waiting"),
        "{events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|event| event["kind"] == "agent_wait_over"),
        "{events:?}"
    );

    // The wait has not ended in the backup; restoring ends it, so the impediment log is clean.
    reviewed
        .board
        .ok(&["restore", "--from", backup_path, "--as-slug", "restored"]);
    let restored = reviewed.json(&["--board", "restored", "item", "show", "S-1"]);
    assert_eq!(restored["item"]["status"], "review");
    assert_eq!(restored["item"].get("waiting"), None);
    let found = reviewed.board.ok(&[
        "--board",
        "restored",
        "report",
        "impediments",
        "--format",
        "json",
    ]);
    let found: Value = serde_json::from_str(&found).expect("valid json");
    let impediments = found["impediments"].as_array().expect("impediments");
    assert!(!impediments.is_empty(), "{found}");
    assert!(
        impediments
            .iter()
            .all(|impediment| impediment["to"].is_string()),
        "{found}"
    );
}
