//! An item that was accepted without a human and cannot be merged without a change to
//! it goes back to its agent by itself, and comes to Done the same way later.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::auto_accept::{
    ACCEPT, BOTH, FINALIZE, FINALIZER, approve, count, review, status, under_review,
};
use crate::auto_review::{Board, succeeded};
use crate::common::{git, list_agents};
use crate::notifications::{everybody_syncs, finalize, finalizer, sent};

/// The merge at the beginning takes the place of the one before the checks.
fn merges_once(told: &str) {
    assert_eq!(told.matches("`git merge main`").count(), 1, "{told}");
    let rule = "do not merge and check again, even if `main` has new commits";
    assert!(told.contains(rule), "{told}");
}

/// Without a check, nobody is told to merge before the checks.
const CHECK: &str = "[dod]\nitems = [{ text = \"tests pass\", check = \"true\" }]\n";
const WORKTREE: &str = "[boards.demo]\nworkspace_mode = \"worktree\"\n";
pub const NOTE: &str = "2 tests fail: `retry` was renamed on main";

/// S-1 in a worktree of its own.
pub struct InWorktree {
    pub board: Board,
    config: String,
    pub checkout: PathBuf,
    /// Its Developer Agent.
    agent: String,
}

impl InWorktree {
    /// It was accepted without a human, and its Finalizer is at work.
    fn merging(review: &str) -> Self {
        let new = Self::started(review);
        new.commit("work");
        new.accept();
        new
    }

    /// Its agent has begun to work on it.
    pub fn started(review: &str) -> Self {
        let config = format!("{review}{FINALIZE}{WORKTREE}");
        let board = Board::with_an_item(&config);
        board.ok(&["item", "start", "S-1", "--agent", "claude"]);
        let state = PathBuf::from(format!("{}.state", board.log.display()));
        let item = board.show()["item"].clone();
        let text = |field: &str| item[field].as_str().expect(field).to_string();
        let agent = text("agent_name");
        list_agents(&board.log, &[(&agent, &text("pane_id"), "done")]);
        Self {
            board,
            config,
            checkout: state.join("wt-checkout"),
            agent,
        }
    }

    pub fn commit(&self, file: &str) -> String {
        fs::write(self.checkout.join(file), "").expect("write");
        git(&self.checkout, &["add", "."]);
        git(&self.checkout, &["commit", "--quiet", "-m", file]);
        self.head()
    }

    pub fn head(&self) -> String {
        git(&self.checkout, &["rev-parse", "HEAD"])
    }

    /// What the Finalizer begins with.
    pub fn merge_main(&self) {
        git(&self.checkout, &["merge", "--quiet", "--no-edit", "main"]);
    }

    /// From the report of the agent to the brief of the Finalizer.
    pub fn accept(&self) {
        review(&self.board, &self.config);
        approve(&self.board, &self.config, false);
        succeeded(self.board.run_tab());
        assert_eq!(finalizer(&self.board)["state"], "pending");
    }
}

/// The command from its brief with which the Finalizer says that the item has to change.
pub fn needs_rework(board: &Board, note: &str) -> Command {
    let brief = board.prompts(FINALIZER).pop().expect("a brief");
    let command = brief
        .lines()
        .find(|line| line.contains(" item finalize fail S-1 --needs-rework --note "));
    let (_, token) = command
        .and_then(|line| line.rsplit_once(" --token "))
        .unwrap_or_else(|| panic!("no command in {brief}"));
    fail_for_rework(board, note, token)
}

fn fail_for_rework(board: &Board, note: &str, token: &str) -> Command {
    board.command(&[
        "item",
        "finalize",
        "fail",
        "S-1",
        "--needs-rework",
        "--note",
        note,
        "--token",
        token,
    ])
}

/// The Finalizer cannot reach Herdr, so nobody has set out to return S-1 yet.
fn unmerged(board: &Board) -> String {
    let mut fail = needs_rework(board, NOTE);
    fail.env("HERDR_BIN_PATH", "/usr/bin/false");
    let output = succeeded(fail.output().expect("fail"));
    assert_eq!((status(board), board.step()), returning());
    output
}

fn returning() -> (String, String) {
    ("review".to_string(), "returning".to_string())
}

fn stopped() -> (String, String) {
    ("review".to_string(), "stopped".to_string())
}

fn history(board: &Board) -> Vec<(String, String)> {
    let shown = board.show();
    let events = shown["events"].as_array().expect("events").iter();
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    events
        .map(|event| (text(&event["kind"]), text(&event["note"])))
        .collect()
}

#[test]
fn an_item_that_has_to_change_to_be_merged_is_returned_and_merged_later() {
    // Whether or not the Finalizer has undone its merge.
    for undone in [false, true] {
        let item = InWorktree::merging(BOTH);
        let board = &item.board;
        let reviewed = item.head();
        board.commit("renamed on main");
        git(&item.checkout, &["merge", "--quiet", "--no-edit", "main"]);
        if undone {
            git(&item.checkout, &["reset", "--quiet", "--hard", &reviewed]);
        }
        let told = board.prompts(&item.agent).len();
        let output = succeeded(needs_rework(board, NOTE).output().expect("fail"));
        for part in [
            "S-1 finalize failed; Automatic Review returns the item for Rework\n",
            "S-1: returning it for Rework from tab w8:t",
        ] {
            assert!(output.contains(part), "{part} in {output}");
        }
        assert_eq!((status(board), board.step()), returning());

        // The Base Branch does not wait for the agent.
        let newest = board.commit("newer on main");
        board.configure(&format!("{}{CHECK}", item.config));
        succeeded(board.run_tab());
        board.configure(&item.config);
        assert_eq!(
            (status(board), board.step()),
            ("in_progress".into(), "".into())
        );
        assert_eq!(board.show()["item"]["agent_name"], item.agent.as_str());
        let prompts = board.prompts(&item.agent);
        assert_eq!(prompts.len(), told + 1);
        let message = prompts.last().expect("a message");
        let reason = format!("The merge into `main` failed:\n{NOTE}");
        for part in [
            "was approved and accepted, but its merge into `main` failed",
            &reason,
            "First run `git merge main` in the item's checkout",
            "reviewed again, and then accepted and merged automatically",
        ] {
            assert!(message.contains(part), "{part} in {message}");
        }
        merges_once(message);

        // Everybody can see why it has come back.
        let history = history(board);
        let failed = ("finalize_failed".to_string(), NOTE.to_string());
        let at = history.iter().position(|event| *event == failed);
        let rest = &history[at.expect("the failure") + 1..];
        let rework = ("auto_rework_requested".to_string(), reason.clone());
        assert!(rest.contains(&rework), "{history:?}");
        let text = board.ok(&["item", "show", "S-1"]);
        assert!(text.contains("The merge into `main` failed:"), "{text}");
        let shown = board.show();
        assert_eq!(shown["rework"]["kind"], "merge", "{shown}");
        assert_eq!(shown["rework"]["by"], "finalizer");
        assert_eq!(shown["rework"]["count"], 1);
        assert!(
            shown["rework"]["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("The merge into `main` failed:")),
            "{shown}"
        );
        assert!(
            text.lines().any(|line| {
                line.starts_with("  rework:      merge · Finalizer · ")
                    && line.ends_with(" · 1st time")
            }),
            "{text}"
        );

        // The agent does as it is told, and everything takes its usual course.
        git(&item.checkout, &["merge", "--quiet", "--no-edit", "main"]);
        git(
            &item.checkout,
            &["merge-base", "--is-ancestor", &newest, "HEAD"],
        );
        let solved = item.commit("solved");
        item.accept();
        assert_eq!(finalizer(board)["reviewed_commit"], solved);
        finalize(board, "finish", "merged");
        assert_eq!(status(board), "done");
        let main = git(&board.project, &["log", "--format=%H", "main"]);
        assert!(main.contains(&solved), "{main}");
        assert_eq!(board.events("auto_rework_requested"), 1);
        assert_eq!(board.events("auto_accepted"), 2);
        everybody_syncs(board);
        assert_eq!(sent(board), [""; 0]);
    }
}

/// Codex does not let its commands reach the Herdr socket.
#[test]
fn after_a_finalizer_in_a_sandbox_the_next_sync_returns_the_item_once() {
    let item = InWorktree::merging(BOTH);
    let board = &item.board;
    let tabs = board.tab_commands().len();
    let told = board.prompts(&item.agent).len();
    let output = unmerged(board);
    assert!(output.contains("S-1: the next sync returns it"), "{output}");
    assert_eq!(board.tab_commands().len(), tabs);
    let text = board.ok(&["item", "show", "S-1"]);
    assert!(text.contains("returning for Rework"), "{text}");

    everybody_syncs(board);
    everybody_syncs(board);
    assert_eq!(board.tab_commands().len(), tabs + 1);
    let start = || {
        let mut tab = board.tab();
        tab.stdout(Stdio::null()).stderr(Stdio::null());
        tab.spawn().expect("run the tab's command")
    };
    for process in &mut [start(), start(), start()] {
        process.wait().expect("wait");
    }
    everybody_syncs(board);
    assert_eq!(status(board), "in_progress");
    assert_eq!(board.events("auto_rework_requested"), 1);
    assert_eq!(board.prompts(&item.agent).len(), told + 1);
    assert_eq!(sent(board), [""; 0]);
}

#[test]
fn an_agent_that_is_gone_is_replaced() {
    let item = InWorktree::merging(BOTH);
    let board = &item.board;
    list_agents(&board.log, &[]);
    succeeded(needs_rework(board, NOTE).output().expect("fail"));
    board.configure(&format!("{}{CHECK}", item.config));
    succeeded(board.run_tab());
    assert_eq!(status(board), "in_progress");
    let agent = board.show()["item"]["agent_name"].clone();
    let agent = agent.as_str().expect("an agent");
    let brief = board.prompts(agent).pop().expect("a brief");
    let reason = format!("The merge into `main` failed:\n{NOTE}");
    for part in [&reason, "First run `git merge main`"] {
        assert!(brief.contains(part), "{part} in {brief}");
    }
    merges_once(&brief);
    let log = fs::read_to_string(&board.log).expect("log");
    assert!(!log.contains("agent prompt dev "), "{log}");
    assert_eq!(sent(board), [""; 0]);
}

/// There is no branch to bring up to date, but the reason stays the same.
#[test]
fn an_item_without_a_branch_of_its_own_is_returned_as_well() {
    let config = format!("{BOTH}{FINALIZE}");
    let board = under_review(&config);
    approve(&board, &config, false);
    succeeded(board.run_tab());
    succeeded(needs_rework(&board, NOTE).output().expect("fail"));
    succeeded(board.run_tab());
    assert_eq!(status(&board), "in_progress");
    let message = board.prompts("dev").pop().expect("a message");
    let reason = format!("Finalizing the item failed:\n{NOTE}");
    assert!(message.contains(&reason), "{message}");
    assert!(!message.contains("`git merge "), "{message}");
}

const ONCE: &str = "[review]\nauto = true\nauto_done = true\nmax_rework = 1\n";

/// The merge fails when no automatic Rework is left.
fn stays_in_review(board: &Board) {
    let details = format!("{NOTE}\nin upload.rs");
    let output = needs_rework(board, &details).output().expect("fail");
    let output = succeeded(output);
    let stays = "S-1 finalize failed; the item stays in Review\n";
    let why = format!("S-1 needs you: no automatic Rework left; the merge failed: {NOTE}");
    for part in [stays, &why] {
        assert!(output.contains(part), "{part} in {output}");
    }
    let tabs = board.tab_commands().len();
    everybody_syncs(board);
    board.ok(&["sync"]);
    assert_eq!((status(board), board.step()), stopped());
    assert_eq!(board.tab_commands().len(), tabs);
    assert_eq!(sent(board), [why]);
    let text = board.ok(&["item", "show", "S-1"]);
    assert!(text.contains("the merge failed: 2 tests fail"), "{text}");
}

fn reject(board: &Board) {
    let rejected = board.verdict("rejected", "no tests").output();
    succeeded(rejected.expect("finish"));
}

#[test]
fn merges_that_fail_are_only_returned_up_to_the_limit() {
    let none = InWorktree::merging(&format!("{BOTH}max_rework = 0\n"));
    stays_in_review(&none.board);
    assert_eq!(none.board.events("auto_rework_requested"), 0);

    let item = InWorktree::merging(ONCE);
    succeeded(needs_rework(&item.board, NOTE).output().expect("fail"));
    succeeded(item.board.run_tab());
    item.commit("solved");
    item.accept();
    stays_in_review(&item.board);
    assert_eq!(item.board.events("auto_rework_requested"), 1);
}

#[test]
fn a_merge_that_fails_after_a_rejection_shares_its_limit() {
    let config = format!("{ONCE}{FINALIZE}");
    let board = under_review(&config);
    reject(&board);
    succeeded(board.run_tab());
    board.commit("tests");
    review(&board, &config);
    approve(&board, &config, false);
    succeeded(board.run_tab());
    stays_in_review(&board);
}

#[test]
fn a_rejection_after_a_merge_that_failed_shares_its_limit() {
    let item = InWorktree::merging(ONCE);
    let board = &item.board;
    succeeded(needs_rework(board, NOTE).output().expect("fail"));
    succeeded(board.run_tab());
    item.commit("solved");
    review(board, &item.config);
    reject(board);
    everybody_syncs(board);
    assert_eq!((status(board), board.step()), stopped());
    let sent = sent(board);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("no automatic Rework left"), "{sent:?}");
}

/// Whoever deals with an unmerged item comes before its return, and before the tab that
/// returns it.
mod whoever_deals_with_an_unmerged_item_comes_first {
    use super::*;

    #[test]
    fn by_accepting_it() {
        let done = ["item", "move", "S-1", "done"];
        the_human_comes_first(&[&done], "review", |board| {
            assert_eq!(count(board, FINALIZER), 2, "the human's own");
            let brief = board.prompts(FINALIZER).pop().expect("a brief");
            assert!(!brief.contains("--needs-rework"), "{brief}");
            finalize(board, "finish", "merged");
            assert_eq!(status(board), "done");
            assert!(board.show()["automatic_acceptance"].is_null());
        });
    }

    #[test]
    fn by_returning_it() {
        let rework = ["item", "rework", "S-1", "do it differently"];
        the_human_comes_first(&[&rework], "in_progress", |_| {});
    }

    #[test]
    fn by_having_it_reviewed() {
        let review = ["item", "review", "start", "S-1"];
        the_human_comes_first(&[&review], "review", |_| {});
    }

    #[test]
    fn by_keeping_it_in_review() {
        let keep = ["item", "review", "cancel", "S-1"];
        the_human_comes_first(&[&keep], "review", |_| {});
    }

    #[test]
    fn by_cancelling_it() {
        let resume = ["item", "move", "S-1", "in-progress"];
        let cancel = ["item", "move", "S-1", "cancelled"];
        the_human_comes_first(&[&resume, &cancel], "cancelled", |_| {});
    }
}

fn the_human_comes_first(acts: &[&[&str]], now: &str, and_then: fn(&Board)) {
    // Before a tab was opened that returns it, and after that.
    for opened in [false, true] {
        let item = InWorktree::merging(BOTH);
        let board = &item.board;
        unmerged(board);
        if opened {
            board.ok(&["sync"]);
        }
        for args in acts {
            board.ok(args);
        }
        let told = board.prompts(&item.agent).len();
        if opened {
            board.run_tab();
        }
        everybody_syncs(board);
        assert_eq!(status(board), now, "opened: {opened}");
        assert_ne!(board.step(), "returning", "opened: {opened}");
        assert_eq!(board.events("auto_rework_requested"), 0, "opened: {opened}");
        assert_eq!(board.prompts(&item.agent).len(), told, "opened: {opened}");
        assert_eq!(sent(board), [""; 0], "opened: {opened}");
        and_then(board);
    }
}

#[test]
fn an_unmerged_item_can_be_kept_in_review() {
    let keep = ["item", "review", "cancel", "S-1"];
    let item = InWorktree::merging(BOTH);
    unmerged(&item.board);
    let output = item.board.ok(&keep);
    let kept = "S-1 is not returned for Rework automatically any more";
    assert!(output.contains(kept), "{output}");
    let refused = item.board.fails(&keep);
    assert!(refused.contains("no pending review"), "{refused}");
}

#[test]
fn every_other_failure_is_for_the_human() {
    let left_to_the_human = |board: &Board, why: &str| {
        everybody_syncs(board);
        board.ok(&["sync"]);
        assert_eq!(status(board), "review");
        assert_ne!(board.step(), "returning");
        assert_eq!(board.events("finalize_failed"), 1);
        assert_eq!(board.events("auto_rework_requested"), 0);
        let sent = sent(board);
        let failures = sent.iter().filter(|body| body.contains("the merge failed"));
        assert_eq!(failures.collect::<Vec<_>>(), [why]);
        assert_eq!(sent.last().map(String::as_str), Some(why));
    };
    let token = |board: &Board| {
        let brief = board.prompts(FINALIZER).pop().expect("a brief");
        let (_, token) = brief.rsplit_once(" --token ").expect("token");
        token.split_whitespace().next().expect("token").to_string()
    };
    let ignored = |board: &Board| {
        let failed = fail_for_rework(board, NOTE, &token(board));
        let output = { failed }.output().expect("fail");
        let warning = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(warning.contains("--needs-rework ignored"), "{warning}");
        let output = succeeded(output);
        assert!(output.contains("the item stays in Review"), "{output}");
    };
    let changed = format!("S-1 needs you: the merge failed · {NOTE}");

    // The Finalizer does not say that a change would help.
    let item = InWorktree::merging(BOTH);
    succeeded(finalize(&item.board, "fail", "no permission to write"));
    let why = "S-1 needs you: the merge failed · no permission to write";
    left_to_the_human(&item.board, why);

    // Without Automatic Review, now or when the merge began.
    let item = InWorktree::merging(BOTH);
    let off = item.config.replace("auto = true\n", "");
    item.board.configure(&off);
    ignored(&item.board);
    left_to_the_human(&item.board, &changed);
    let config = format!("{ACCEPT}{FINALIZE}");
    let board = under_review(&config);
    approve(&board, &config, false);
    succeeded(board.run_tab());
    let brief = board.prompts(FINALIZER).pop().expect("a brief");
    assert!(brief.contains("without a human"), "{brief}");
    assert!(!brief.contains("--needs-rework"), "{brief}");
    ignored(&board);
    left_to_the_human(&board, &changed);

    // The human has accepted it.
    let config = format!("[review]\nauto = true\n{FINALIZE}");
    let board = under_review(&config);
    approve(&board, &config, false);
    board.ok(&["item", "move", "S-1", "done"]);
    let brief = board.prompts(FINALIZER).pop().expect("a brief");
    assert!(!brief.contains("--needs-rework"), "{brief}");
    ignored(&board);
    left_to_the_human(&board, &changed);
}

#[test]
fn a_rework_needs_a_reason() {
    let item = InWorktree::merging(BOTH);
    let board = &item.board;
    let refused = needs_rework(board, " ").output().expect("fail");
    let why = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(!refused.status.success(), "{refused:?}");
    assert!(why.contains("a Rework needs a reason"), "{why}");
    let args = ["item", "finalize", "fail", "S-1", "--needs-rework"];
    let why = board.fails(&[&args[..], &["--token", "x"]].concat());
    assert!(why.contains("--note"), "{why}");
    assert_eq!(finalizer(board)["state"], "pending", "it can say so now");

    let mut fail = needs_rework(board, NOTE);
    let output = succeeded(fail.arg("--json").output().expect("fail"));
    let failed: Value = serde_json::from_str(&output).expect("nothing but JSON");
    assert_eq!(failed["state"], "failed");
    assert_eq!(failed["note"], NOTE);
    assert_eq!(board.step(), "returning");
}
