//! Automatic Review when a process is killed between two things that it writes down: the next
//! sync goes on with what has come of it.

use std::fs;
use std::path::PathBuf;
use std::process::Stdio;

use rusqlite::Connection;

use crate::auto_accept::{REVIEWER, count, status};
use crate::auto_review::{AUTO, Board, succeeded};
use crate::auto_rework::{under_review, without_verdict};
use crate::common::{wait_until, write_script};
use crate::notifications::{everybody_syncs, sent};

/// Change what the database says about the Automatic Review of S-1.
fn set(board: &Board, what: &str) {
    let database = Connection::open(board.temp.path().join("state/scrum.db")).expect("open");
    let changed = database
        .execute(&format!("UPDATE auto_review SET {what}"), [])
        .expect("change");
    assert_eq!(changed, 1);
}

/// S-1 has a Reviewer at work, and the process that has started it was killed before it could
/// write down that the item is being reviewed.
fn start_was_killed() -> Board {
    let board = under_review(AUTO);
    set(&board, "step = 'asking'");
    // The system has released the lock, and nobody has removed its file.
    fs::write(board.temp.path().join("state/scrum.auto-1.lock"), "").expect("lock");
    board
}

/// What the Reviewer says, whose sandbox keeps it from Herdr.
fn judge(board: &Board, verdict: &str) {
    let mut finish = board.verdict(verdict, "no tests");
    finish.env("HERDR_BIN_PATH", "/usr/bin/false");
    succeeded(finish.output().expect("finish"));
}

/// The verdict has had its consequences, and only once.
fn goes_on_after(board: &Board, verdict: &str) {
    everybody_syncs(board);
    if verdict == "approved" {
        assert_eq!(board.step(), "approved");
        let approved = "S-1 needs you: approved and waiting to be accepted";
        let sent = sent(board);
        assert!(sent.len() == 1 && sent[0].starts_with(approved), "{sent:?}");
    } else {
        assert_eq!(board.step(), "returning");
        succeeded(board.run_tab());
        assert_eq!(status(board), "in_progress");
        assert_eq!(sent(board), [""; 0]);
    }
    let returned = usize::from(verdict == "rejected");
    assert_eq!(board.events("auto_rework_requested"), returned);
    assert_eq!(count(board, REVIEWER), 1);
    assert_eq!(board.events("review_requested"), 1);
}

#[test]
fn a_reviewer_is_waited_for_although_its_start_was_killed() {
    let board = Board::new(AUTO);
    let slow = PathBuf::from(format!("{}.state", board.log.display())).join("agents_slow");
    fs::write(&slow, "").expect("slow agents down");
    board.report();
    let mut start = board.tab();
    let mut start = start.stdout(Stdio::null()).spawn().expect("start");
    wait_until("the review begins", || !board.review().is_null());
    start.kill().expect("kill");
    start.wait().expect("wait");
    fs::remove_file(&slow).expect("speed agents up");
    assert_eq!(board.step(), "asking");

    everybody_syncs(&board);
    assert_eq!(board.step(), "reviewing");
    assert_eq!(board.review()["state"], "pending");
    assert_eq!(count(&board, REVIEWER), 1);
    assert_eq!(board.events("review_requested"), 1);
    assert_eq!(sent(&board), [""; 0]);
}

#[test]
fn a_verdict_counts_although_the_start_of_its_reviewer_was_killed() {
    for verdict in ["approved", "rejected"] {
        // Whoever notices first that the process is gone: a sync, or the Reviewer.
        for synced in [true, false] {
            let board = start_was_killed();
            if synced {
                everybody_syncs(&board);
                assert_eq!(board.step(), "reviewing");
            }
            judge(&board, verdict);
            goes_on_after(&board, verdict);
        }
    }
}

/// The process that reports is killed right after the report is on record: the first time that it
/// runs `git` from then on. The report needs no second one.
#[test]
fn a_report_is_reviewed_although_its_process_was_killed() {
    for checks in [
        "",
        "[dod]\nitems = [{ text = \"tests pass\", check = \"true\" }]\n",
    ] {
        let board = Board::new(&format!("{AUTO}{checks}"));
        board.commit("work");
        let state = board.temp.path().join("state");
        fs::create_dir_all(board.bin()).expect("create the directory");
        write_script(
            board.bin().join("git"),
            format!(
                "#!/bin/sh\n\
                 if [ ! -e '{state}/killed' ] && grep -q 'it works' '{state}'/scrum.db*; then\n\
                 : > '{state}/killed'; kill -9 $PPID; exit 1; fi\n\
                 PATH=${{PATH#*:}} exec git \"$@\"\n",
                state = state.display()
            ),
        );
        let report = ["item", "move", "S-1", "review", "--summary", "it works"];
        let killed = board.run(&report);
        assert!(killed.status.code().is_none(), "{killed:?}");
        assert_eq!(status(&board), "review");
        assert_eq!(board.events("completion_reported"), 1);
        assert!(board.tab_commands().is_empty());

        everybody_syncs(&board);
        everybody_syncs(&board);
        let step = if checks.is_empty() {
            "asking"
        } else {
            "checking"
        };
        assert_eq!(board.step(), step);
        assert_eq!(board.tab_commands().len(), 1, "one process begins");
        succeeded(board.run_tab());
        assert_eq!(board.step(), "reviewing");
        assert_eq!(count(&board, REVIEWER), 1);
        assert_eq!(sent(&board), [""; 0]);
    }
}

/// The Reviewer whose start was killed judges that commit already.
#[test]
fn a_commit_is_not_reviewed_twice_because_a_start_was_killed() {
    let board = start_was_killed();
    let first = board.review()["id"].clone();
    for synced in [false, true] {
        if synced {
            board.ok(&["sync"]);
        }
        let output = board.report();
        assert!(!output.contains("starting a Reviewer"), "{output}");
        assert_eq!(board.review()["id"], first);
        assert_eq!(board.review()["state"], "pending");
    }
    everybody_syncs(&board);
    assert_eq!(board.step(), "reviewing");
    assert_eq!(count(&board, REVIEWER), 1);
}

#[test]
fn a_late_verdict_counts_although_the_process_that_recorded_it_was_killed() {
    for verdict in ["approved", "rejected"] {
        let board = without_verdict(AUTO);
        fs::write(board.temp.path().join("notifications"), "").expect("forget");
        judge(&board, verdict);
        // As it was before the Reviewer's process went on with it.
        set(
            &board,
            "step = 'stopped', stop_cause = 'no_verdict', note = 'review-demo-s-1', \
             opened_at = NULL, reason = NULL",
        );
        goes_on_after(&board, verdict);
    }
}
