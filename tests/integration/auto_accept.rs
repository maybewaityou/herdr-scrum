//! `review.auto_done`: what a Reviewer has approved is accepted and merged
//! without a human.

use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use rusqlite::Connection;

use crate::auto_review::{Board, PANE, succeeded};
use crate::common::{PATIENCE, git, list_agent, list_agents};
use crate::notifications::{everybody_syncs, finalize, finalizer, sent};

pub const BOTH: &str = "[review]\nauto = true\nauto_done = true\n";
pub const ACCEPT: &str = "[review]\nauto_done = true\n";
pub const FINALIZE: &str = "[finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n";
pub const REVIEWER: &str = "review-demo-s-1";
pub const FINALIZER: &str = "finalize-demo-s-1";
const NOT_ACCEPTED: &str = "S-1 needs you: approved, but it could not be accepted · ";

/// `check` has to pass before an item is Done.
fn blocking(check: &str) -> String {
    let entry = format!("{{ text = \"tests pass\", check = \"{check}\" }}");
    format!("[dod]\nenforce = \"block\"\nitems = [{entry}]\n")
}

pub fn status(board: &Board) -> String {
    let shown = board.show();
    let status = shown["item"]["status"].as_str();
    status.expect("status").to_string()
}

/// A board on which S-1 has a Reviewer at work: one that the human asked for,
/// unless `config` has them come by themselves.
pub fn under_review(config: &str) -> Board {
    let board = Board::new(config);
    list_agent(&board.log, "dev", PANE, "done");
    board.commit("work");
    review(&board, config);
    board
}

pub fn review(board: &Board, config: &str) {
    board.report();
    if config.contains("auto = true") {
        succeeded(board.run_tab());
    } else {
        board.ok(&["item", "review", "start", "S-1"]);
    }
    assert_eq!(board.review()["state"], "pending");
}

/// Approve S-1 as the Reviewer does, whose sandbox may keep it from Herdr.
pub fn approve(board: &Board, config: &str, sandbox: bool) -> String {
    let mut verdict = board.verdict("approved", "fine");
    if config.contains("[dod]") {
        verdict.args(["--dod-json", r#"[{"text": "tests pass", "met": true}]"#]);
    }
    if sandbox {
        verdict.env("HERDR_BIN_PATH", "/usr/bin/false");
    }
    succeeded(verdict.output().expect("finish"))
}

/// Approved in a sandbox: nobody has set out to accept S-1 yet.
fn approved(config: &str) -> Board {
    let board = under_review(config);
    approve(&board, config, true);
    assert_eq!((status(&board), board.step()), waiting());
    board
}

fn waiting() -> (String, String) {
    ("review".to_string(), "accepting".to_string())
}

pub fn count(board: &Board, agent: &str) -> usize {
    let log = fs::read_to_string(&board.log).expect("log");
    let start = format!("agent start {agent} ");
    log.lines().filter(|line| line.starts_with(&start)).count()
}

#[test]
fn a_reported_item_is_checked_reviewed_and_merged_without_a_human() {
    let check = blocking("echo test >> ${log}.ran");
    let mode = "[boards.demo]\nworkspace_mode = \"worktree\"\n";
    let config = format!("{BOTH}{FINALIZE}{check}{mode}");
    let board = Board::with_an_item("");
    let ran = PathBuf::from(format!("{}.ran", board.log.display()));
    board.configure(&config.replace("${log}", &board.log.display().to_string()));
    board.ok(&["item", "start", "S-1", "--agent", "claude"]);
    let checkout = PathBuf::from(format!("{}.state", board.log.display())).join("wt-checkout");
    fs::write(checkout.join("work.txt"), "work\n").expect("write");
    git(&checkout, &["add", "."]);
    git(&checkout, &["commit", "--quiet", "-m", "work"]);
    let commit = git(&checkout, &["rev-parse", "HEAD"]);

    // The checks and the Reviewer.
    board.report();
    succeeded(board.run_tab());
    assert_eq!(board.step(), "reviewing");
    let brief = board.prompts(REVIEWER).pop().expect("a brief");
    assert!(brief.contains("merged into its Base Branch"), "{brief}");
    let output = approve(&board, &config, false);
    assert!(output.contains("it is accepted next"), "{output}");
    assert!(
        output.contains("S-1: accepting it from tab w8:t"),
        "{output}"
    );
    assert_eq!((status(&board), board.step()), waiting());

    // The Done gate and the Finalizer.
    let transcript = succeeded(board.run_tab());
    assert!(
        transcript.contains(&format!("{FINALIZER} merges S-1")),
        "{transcript}"
    );
    assert_eq!((status(&board), board.step()), ("review".into(), "".into()));
    let ran = fs::read_to_string(ran).expect("ran");
    assert_eq!(ran, "test\n", "it has passed on this commit");
    let brief = board.prompts(FINALIZER).pop().expect("a brief");
    let accepted = format!(
        "without a human once a Reviewer had approved commit {}",
        &commit[..7]
    );
    for part in [&accepted, "Commit nothing but the merge"] {
        assert!(brief.contains(part), "{part} in {brief}");
    }
    assert_eq!(finalizer(&board)["reviewed_commit"], commit);

    // Herdr kills it together with its workspace.
    let output = finalize(&board, "finish", "merged");
    assert_eq!(status(&board), "done", "{output:?}");
    let main = git(&board.project, &["log", "--format=%H", "main"]);
    assert!(main.contains(&commit), "{main}");
    let grounds = format!("reviewer {REVIEWER} approved commit {}", &commit[..7]);
    assert_eq!(board.show()["automatic_acceptance"]["note"], grounds);
    let text = board.ok(&["item", "show", "S-1"]);
    assert!(
        text.contains(&format!("  accepted:    automatically ({grounds})\n")),
        "{text}"
    );
    assert!(text.contains("auto_accepted"), "{text}");
    everybody_syncs(&board);
    assert_eq!(sent(&board), [""; 0]);
}

/// Codex does not let its commands reach the Herdr socket.
#[test]
fn after_a_reviewer_in_a_sandbox_the_next_sync_accepts_the_item() {
    in_a_sandbox(BOTH);
}

#[test]
fn a_reviewer_that_a_human_asked_for_may_be_in_a_sandbox_as_well() {
    in_a_sandbox(ACCEPT);
}

fn in_a_sandbox(review: &str) {
    for hook in [false, true] {
        for finalizer in ["", FINALIZE] {
            let config = format!("{review}{finalizer}{}", blocking("true"));
            let board = under_review(&config);
            let tabs = board.tab_commands().len();
            let output = approve(&board, &config, true);
            assert!(
                output.contains("S-1: the next sync accepts it ("),
                "{output}"
            );
            assert_eq!((status(&board), board.step()), waiting());
            assert_eq!(board.tab_commands().len(), tabs);

            let pane = board.review()["reviewer_pane"].clone();
            let pane = pane.as_str().expect("a pane");
            let agents = [("dev", PANE, "done"), (REVIEWER, pane, "done")];
            list_agents(&board.log, &agents);
            let output = if hook {
                let event = serde_json::json!({
                    "event": "pane_agent_status_changed",
                    "data": { "pane_id": pane, "agent_status": "done" },
                });
                let mut command = board.command(&["agent-event"]);
                command.env("HERDR_PLUGIN_EVENT_JSON", event.to_string());
                succeeded(command.output().expect("run the hook"))
            } else {
                board.ok(&["sync"])
            };
            assert!(output.contains("S-1: accepting it from tab"), "{output}");
            succeeded(board.run_tab());
            if !finalizer.is_empty() {
                assert_eq!(status(&board), "review", "the Finalizer is not done");
                succeeded(finalize(&board, "finish", "merged"));
            }
            assert_eq!(status(&board), "done", "{config}");
            assert_eq!(board.events("auto_accepted"), 1);
            assert_eq!(count(&board, FINALIZER), usize::from(!finalizer.is_empty()));
            everybody_syncs(&board);
            assert_eq!(sent(&board), [""; 0]);
        }
    }
}

#[test]
fn many_processes_accept_an_item_once() {
    for finalizer in ["", FINALIZE] {
        let config = format!("{BOTH}{finalizer}");
        let board = approved(&config);
        let tabs = board.tab_commands().len();
        everybody_syncs(&board);
        everybody_syncs(&board);
        assert_eq!(board.tab_commands().len(), tabs + 1);

        // Even if its command ran more than once.
        let start = || {
            let mut tab = board.tab();
            tab.stdout(Stdio::null()).stderr(Stdio::null());
            tab.spawn().expect("run the tab's command")
        };
        let mut all = [start(), start(), start()];
        for process in &mut all {
            process.wait().expect("wait");
        }
        everybody_syncs(&board);
        assert_eq!(count(&board, FINALIZER), usize::from(!finalizer.is_empty()));
        assert_eq!(board.events("auto_accepted"), 1);
        assert_eq!(board.events("auto_done_failed"), 0);
        assert_eq!(status(&board) == "done", finalizer.is_empty());
        assert_eq!(sent(&board), [""; 0]);
    }
}

/// When something happens to an item that is accepted automatically: before the verdict,
/// before the next sync, or before its tab accepts it.
#[derive(Clone, Copy, PartialEq)]
enum Before {
    Verdict,
    Sync,
    Tab,
}

/// A module with a test for each [`Before`]. Unlike the rounds of a loop, tests run at the
/// same time.
macro_rules! at_every_moment {
    ($($name:ident: $scenario:ident($($arg:expr),+);)+) => {$(
        mod $name {
            use super::*;

            #[test]
            fn before_the_verdict() {
                $scenario($($arg,)+ Before::Verdict);
            }

            #[test]
            fn before_the_next_sync() {
                $scenario($($arg,)+ Before::Sync);
            }

            #[test]
            fn before_its_tab_accepts_it() {
                $scenario($($arg,)+ Before::Tab);
            }
        }
    )+};
}

mod only_what_was_reviewed_is_accepted {
    use super::*;

    at_every_moment! {
        not_a_new_commit: changed_after_the_review(BOTH, commit, CHANGED);
        not_a_change: changed_after_the_review(BOTH, change, UNCOMMITTED);
        not_a_new_file: changed_after_the_review(BOTH, add, UNCOMMITTED);
        not_a_hidden_file: changed_after_the_review(BOTH, add_unseen, UNCOMMITTED);
    }
}

mod only_what_a_reviewer_of_the_human_saw_is_accepted {
    use super::*;

    at_every_moment! {
        not_a_new_commit: changed_after_the_review(ACCEPT, commit, CHANGED);
        not_a_change: changed_after_the_review(ACCEPT, change, UNCOMMITTED);
        not_a_new_file: changed_after_the_review(ACCEPT, add, UNCOMMITTED);
        not_a_hidden_file: changed_after_the_review(ACCEPT, add_unseen, UNCOMMITTED);
    }
}

const CHANGED: &str = "its checkout is not at the reviewed commit ";
const UNCOMMITTED: &str = "its checkout has uncommitted changes";

fn commit(board: &Board) {
    board.commit("more");
}

fn change(board: &Board) {
    fs::write(board.project.join("work"), "changed").expect("write");
}

fn add(board: &Board) {
    fs::write(board.project.join("left behind"), "").expect("write");
}

fn add_unseen(board: &Board) {
    let hide = ["config", "status.showUntrackedFiles", "no"];
    git(&board.project, &hide);
    add(board);
}

fn changed_after_the_review(review: &str, act: fn(&Board), why: &str, moment: Before) {
    let config = format!("{review}{FINALIZE}");
    let board = under_review(&config);
    not_accepted_after(&board, &config, act, why, moment);
    let sent = sent(&board);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let why = format!("{NOT_ACCEPTED}{why}");
    assert!(sent[0].starts_with(&why), "{sent:?}");
    let text = board.ok(&["item", "show", "S-1"]);
    assert!(
        text.contains("auto review: needs you (approved, but it could not be accepted: "),
        "{text}"
    );

    // The human looks at it and accepts it all the same.
    if board.run(&["item", "move", "S-1", "done"]).status.success() {
        succeeded(finalize(&board, "finish", "merged"));
    }
    assert_eq!(status(&board), "done");
    assert!(board.show()["automatic_acceptance"].is_null());
}

/// S-1 is approved, but because of what `act` does at that `moment` it stays in Review.
fn not_accepted_after(
    board: &Board,
    config: &str,
    act: impl Fn(&Board),
    why: &str,
    moment: Before,
) {
    if moment == Before::Verdict {
        act(board);
    }
    approve(board, config, true);
    if moment == Before::Sync {
        act(board);
    }
    if moment == Before::Tab {
        board.ok(&["sync"]);
        act(board);
        let transcript = succeeded(board.run_tab());
        assert!(transcript.contains(why), "{transcript}");
    }
    everybody_syncs(board);
    board.ok(&["sync"]);
    assert_eq!(
        (status(board), board.step()),
        ("review".into(), "stopped".into())
    );
    assert_eq!(count(board, FINALIZER), 0);
}

#[test]
fn what_the_done_gate_leaves_behind_was_not_reviewed_either() {
    let config = format!("{ACCEPT}{}", blocking("touch left"));
    let board = under_review(&config);
    approve(&board, &config, false);
    succeeded(board.run_tab());
    everybody_syncs(&board);
    assert_eq!(status(&board), "review");
    let why = format!("{NOT_ACCEPTED}its checkout has uncommitted changes");
    assert_eq!(sent(&board), [why]);
}

#[test]
fn without_git_there_is_nothing_to_compare() {
    let board = Board::new(ACCEPT);
    fs::remove_dir_all(board.project.join(".git")).expect("remove the repository");
    review(&board, ACCEPT);
    approve(&board, ACCEPT, false);
    succeeded(board.run_tab());
    assert_eq!(status(&board), "done");
    let shown = board.show();
    let grounds = format!("reviewer {REVIEWER} approved it");
    assert_eq!(shown["automatic_acceptance"]["note"], grounds);
}

/// Git is there, and nobody knows what the Reviewer has looked at.
#[test]
fn a_repository_without_a_commit_is_not_taken_for_none() {
    for (config, left_behind) in [(BOTH, true), (ACCEPT, true), (ACCEPT, false)] {
        let board = Board::new(config);
        fs::remove_dir_all(board.project.join(".git")).expect("remove the repository");
        git(&board.project, &["init", "--quiet"]);
        if left_behind {
            fs::write(board.project.join("work"), "").expect("write");
        }
        review(&board, config);
        approve(&board, config, true);
        everybody_syncs(&board);
        assert_eq!(
            (status(&board), board.step()),
            ("review".into(), "stopped".into())
        );
        let why = format!("{NOT_ACCEPTED}it is not known which commit was reviewed");
        assert_eq!(sent(&board), [why]);

        board.ok(&["item", "move", "S-1", "done"]);
        assert_eq!(status(&board), "done");
    }
}

/// The guard of the start does not see a dependency that is added after it.
mod an_item_with_open_dependencies_is_left_to_the_human {
    use super::*;

    at_every_moment! {
        without_a_finalizer: depends_on_unfinished_items("");
        with_a_finalizer: depends_on_unfinished_items(FINALIZE);
    }

    #[test]
    fn but_finished_ones_do_not_count() {
        let board = under_review(BOTH);
        depend(&board);
        for blocker in ["S-2", "S-3"] {
            board.ok(&["item", "move", blocker, "cancelled"]);
        }
        approve(&board, BOTH, false);
        succeeded(board.run_tab());
        assert_eq!(status(&board), "done");
    }
}

/// S-4 is finished, S-2 and S-3 are not.
fn depend(board: &Board) {
    for blocker in ["S-2", "S-3", "S-4"] {
        board.ok(&["item", "new", "needed first"]);
        board.ok(&["item", "depend", "S-1", "--on", blocker]);
    }
    board.ok(&["item", "move", "S-4", "cancelled"]);
}

fn depends_on_unfinished_items(finalizer: &str, moment: Before) {
    let why = "it depends on unfinished items: S-2, S-3";
    let config = format!("{BOTH}{finalizer}");
    let board = under_review(&config);
    not_accepted_after(&board, &config, depend, why, moment);
    assert_eq!(board.events("auto_accepted"), 0);
    assert_eq!(sent(&board), [format!("{NOT_ACCEPTED}{why}")]);

    // The human knows whether it matters.
    board.ok(&["item", "move", "S-1", "done"]);
    if !finalizer.is_empty() {
        succeeded(finalize(&board, "finish", "merged"));
    }
    assert_eq!(status(&board), "done");
    assert!(board.show()["automatic_acceptance"].is_null());
}

#[test]
fn what_keeps_an_item_from_done_is_announced_once() {
    let once = |board: &Board, why: &str| {
        everybody_syncs(board);
        board.ok(&["sync"]);
        assert_eq!(status(board), "review", "{why}");
        assert!(board.show()["automatic_acceptance"].is_null());
        let sent = sent(board);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].starts_with(why), "{why} in {sent:?}");
    };

    // The Definition of Done.
    let config = format!("{ACCEPT}{FINALIZE}{}", blocking("echo 'no' >&2; exit 3"));
    let board = under_review(&config);
    approve(&board, &config, false);
    succeeded(board.run_tab());
    let why = "it does not meet the Definition of Done: tests pass (`echo 'no' >&2; exit 3` exit 3";
    once(&board, &format!("{NOT_ACCEPTED}{why}"));

    // The Finalizer does not boot, or does not get its brief.
    for failure in ["agents_broken", "prompt_blocked"] {
        let config = format!("{BOTH}{FINALIZE}");
        let board = under_review(&config);
        approve(&board, &config, false);
        let state = PathBuf::from(format!("{}.state", board.log.display()));
        fs::write(state.join(failure), "").expect("break agents");
        succeeded(board.run_tab());
        once(&board, NOT_ACCEPTED);
        assert_ne!(finalizer(&board)["state"], "pending");
    }

    // It gives up on the merge, or is gone.
    let merging = || {
        let config = format!("{BOTH}{FINALIZE}");
        let board = under_review(&config);
        approve(&board, &config, false);
        succeeded(board.run_tab());
        assert_eq!(finalizer(&board)["state"], "pending");
        board
    };
    let board = merging();
    succeeded(finalize(&board, "fail", "two conflicts"));
    once(&board, "S-1 needs you: the merge failed · two conflicts");
    let board = merging();
    board.age("item_finalize", "requested_at", 600);
    once(&board, "S-1 needs you: the merge failed · finalizer ");

    // The tab was closed before it had begun.
    let board = approved(BOTH);
    board.ok(&["sync"]);
    everybody_syncs(&board);
    assert_eq!(board.step(), "accepting", "the shell is starting");
    board.age("auto_review", "opened_at", 180);
    once(
        &board,
        &format!("{NOT_ACCEPTED}accepting it was interrupted"),
    );
    succeeded(board.run_tab());
    assert_eq!(status(&board), "review", "nobody waits for it any more");
}

#[test]
fn a_finalizer_that_was_started_is_not_taken_for_an_interruption() {
    let config = format!("{BOTH}{FINALIZE}");
    let board = under_review(&config);
    approve(&board, &config, false);
    succeeded(board.run_tab());
    // The process was killed right after that.
    Connection::open(board.temp.path().join("state/scrum.db"))
        .expect("open database")
        .execute("UPDATE auto_review SET superseded_at = NULL", [])
        .expect("bring it back");
    assert_eq!(board.step(), "accepting");
    board.age("auto_review", "opened_at", 180);
    board.ok(&["sync"]);
    assert_eq!(board.step(), "");
    assert_eq!(board.events("auto_done_failed"), 0);
    succeeded(finalize(&board, "finish", "merged"));
    assert_eq!(status(&board), "done");
}

#[test]
fn whoever_deals_with_an_approved_item_comes_before_its_acceptance() {
    let done = ["item", "move", "S-1", "done"];
    let cancel = ["item", "review", "cancel", "S-1"];
    let rework = ["item", "rework", "S-1", "no tests"];
    let review = ["item", "review", "start", "S-1"];
    for (args, now) in [
        (&done[..], "done"),
        (&cancel, "review"),
        (&rework, "in_progress"),
        (&review, "review"),
    ] {
        // Before a tab was opened for it, and after that.
        for opened in [false, true] {
            let board = approved(BOTH);
            if opened {
                board.ok(&["sync"]);
            }
            board.ok(args);
            assert_eq!(status(&board), now);
            if opened {
                board.run_tab();
            }
            everybody_syncs(&board);
            assert_eq!(status(&board), now, "{args:?}");
            assert_ne!(board.step(), "accepting", "{args:?}");
            assert_eq!(board.events("auto_accepted"), 0, "{args:?}");
            assert_eq!(sent(&board), [""; 0], "{args:?}");
        }
    }
    let board = approved(BOTH);
    let output = board.ok(&cancel);
    assert!(output.contains("not accepted automatically"), "{output}");
    let refused = board.fails(&cancel);
    assert!(refused.contains("no pending review"), "{refused}");
}

/// Until its agent has booted, the acceptance looks as if it could be cancelled.
#[test]
fn an_item_that_a_finalizer_has_taken_over_is_not_kept_by_cancelling_its_review() {
    let cancel = ["item", "review", "cancel", "S-1"];
    let refused = |board: &Board| {
        let refused = board.fails(&cancel);
        assert!(refused.contains(FINALIZER), "{refused}");
        let instead = "`item finalize cancel S-1`";
        assert!(refused.contains(instead), "{refused}");
        assert_eq!(finalizer(board)["state"], "pending");
    };
    let config = format!("{BOTH}{FINALIZE}");
    for cancelled in [false, true] {
        let board = under_review(&config);
        approve(&board, &config, false);
        let state = PathBuf::from(format!("{}.state", board.log.display()));
        let slow = state.join("agents_slow");
        fs::write(&slow, "").expect("slow agents down");
        let mut tab = board.tab();
        let mut tab = tab.stdout(Stdio::null()).spawn().expect("accept");
        let deadline = Instant::now() + PATIENCE;
        while finalizer(&board)["state"] != "pending" {
            assert!(Instant::now() < deadline, "no Finalizer");
            std::thread::sleep(Duration::from_millis(20));
        }

        assert_eq!(board.step(), "accepting", "it is starting");
        refused(&board);
        assert_eq!(board.step(), "accepting", "nothing has changed");
        if cancelled {
            board.ok(&["item", "finalize", "cancel", "S-1"]);
        }
        fs::remove_file(&slow).expect("let it boot");
        assert!(tab.wait().expect("wait").success());
        assert_eq!(board.step(), "");
        if cancelled {
            assert!(board.prompts(FINALIZER).is_empty(), "nobody merges it");
        } else {
            refused(&board);
            let finished = finalize(&board, "finish", "merged");
            assert!(finished.status.success(), "{finished:?}");
        }
        everybody_syncs(&board);
        assert_eq!(status(&board), if cancelled { "review" } else { "done" });
        assert_eq!(sent(&board), [""; 0]);
        let over = board.fails(&cancel);
        assert!(over.contains("no pending review"), "{over}");
    }
}

#[test]
fn a_new_report_comes_before_the_acceptance() {
    // It is reviewed once more, if there is anything new.
    let board = approved(BOTH);
    board.report();
    assert_eq!(board.step(), "accepting", "nothing has changed");
    board.commit("more");
    board.report();
    assert_eq!(board.step(), "asking");
    everybody_syncs(&board);
    assert_eq!(status(&board), "review");
    assert_eq!(board.events("auto_accepted"), 0);
    assert_eq!(sent(&board), [""; 0]);

    // Without Automatic Review, the human decides what it means.
    let report = |board: &Board| {
        let mut report = board.command(&["item", "move", "S-1", "review", "--summary", "more"]);
        succeeded(report.env("HERDR_PANE_ID", PANE).output().expect("report"))
    };
    let board = approved(ACCEPT);
    report(&board);
    assert_eq!(board.step(), "accepting", "nothing has changed");
    board.commit("more");
    let why = "it was reported again after its review";
    assert!(report(&board).contains(why));
    everybody_syncs(&board);
    assert_eq!(
        (status(&board), board.step()),
        ("review".into(), "stopped".into())
    );
    assert_eq!(sent(&board), [format!("{NOT_ACCEPTED}{why}")]);
}

#[test]
fn the_settings_at_the_time_of_the_approval_count() {
    let waits =
        format!("S-1 needs you: approved and waiting to be accepted · reviewer {REVIEWER}: fine");
    // The human was to accept it, and is not overtaken.
    for review in ["[review]\nauto = true\n", ""] {
        let board = under_review(review);
        let output = approve(&board, review, false);
        assert!(output.contains("item stays in Review"), "{output}");
        board.configure(BOTH);
        everybody_syncs(&board);
        assert_eq!(status(&board), "review");
        assert_ne!(board.step(), "accepting");
        assert_eq!(board.events("auto_accepted"), 0);
        assert_eq!(sent(&board), [waits.as_str()]);
    }
    // They have turned it off before anybody accepted it.
    for (review, opened) in [("[review]\nauto = true\n", false), ("", false), ("", true)] {
        let board = approved(BOTH);
        if opened {
            board.ok(&["sync"]);
        }
        board.configure(review);
        if opened {
            succeeded(board.run_tab());
        }
        everybody_syncs(&board);
        assert_eq!(status(&board), "review");
        assert_ne!(board.step(), "accepting");
        assert_eq!(board.events("auto_accepted"), 0);
        assert_eq!(sent(&board), [waits.as_str()]);
    }
}

#[test]
fn a_board_can_keep_the_acceptance_to_the_human() {
    let config = format!("{BOTH}[boards.demo.review]\nauto_done = false\n");
    let board = under_review(&config);
    let brief = board.prompts(REVIEWER).pop().expect("a brief");
    assert!(brief.contains("for a human to accept"), "{brief}");
    approve(&board, &config, false);
    everybody_syncs(&board);
    assert_eq!(
        (status(&board), board.step()),
        ("review".into(), "approved".into())
    );
    assert_eq!(sent(&board).len(), 1);
}

#[test]
fn a_rejected_item_is_returned_first_and_accepted_later() {
    let config = format!("{BOTH}max_rework = 1\n{FINALIZE}");
    let board = under_review(&config);
    let reject = |note: &str| succeeded(board.verdict("rejected", note).output().expect("finish"));
    reject("no tests");
    succeeded(board.run_tab());
    assert_eq!(status(&board), "in_progress");
    board.commit("tests");
    review(&board, &config);
    approve(&board, &config, false);
    succeeded(board.run_tab());
    succeeded(finalize(&board, "finish", "merged"));
    assert_eq!(status(&board), "done");
    assert_eq!(sent(&board), [""; 0]);

    // The limit holds.
    let config = format!("{BOTH}max_rework = 0\n");
    let board = under_review(&config);
    succeeded(board.verdict("rejected", "no tests").output().unwrap());
    everybody_syncs(&board);
    assert_eq!(board.step(), "stopped");
    let sent = sent(&board);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("no automatic Rework left"), "{sent:?}");
}

#[test]
fn the_acceptance_waits_for_checks_that_a_human_runs() {
    let tests = std::process::id();
    let check = format!(
        "touch began; while [ -f ../hold ] && kill -0 {tests} 2>/dev/null; do sleep 0.05; done; \
         rm began"
    );
    let config = format!("{ACCEPT}{}", blocking(&check));
    let board = under_review(&config);
    let hold = board.temp.path().join("hold");
    fs::write(&hold, "").expect("hold the check");
    let mut check = board.command(&["item", "check", "S-1"]);
    let mut check = check.stdout(Stdio::null()).spawn().expect("check");
    board.wait_for_round("running");
    approve(&board, &config, false);
    everybody_syncs(&board);
    assert_eq!((status(&board), board.step()), waiting());
    assert!(board.tab_commands().is_empty(), "it would be refused");

    fs::remove_file(&hold).expect("let it end");
    assert!(check.wait().expect("wait").success());
    assert_eq!(board.tab_commands().len(), 1, "it goes on after them");
    succeeded(board.run_tab());
    assert_eq!(status(&board), "done");
    assert_eq!(sent(&board), [""; 0]);
}
