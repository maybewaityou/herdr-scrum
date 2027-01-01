//! A report that comes while the item is being merged: its Finalizer keeps the checkout for
//! itself, and what is new gets its review afterwards instead of being merged.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;

use crate::auto_accept::{BOTH, FINALIZER, REVIEWER, approve, count, review, status};
use crate::auto_review::{Board, succeeded};
use crate::common::{git, list_agents};
use crate::notifications::{everybody_syncs, finalize, finalize_command, finalizer, sent};
use crate::unmerged::{InWorktree, NOTE, needs_rework};

/// Automatic Review leaves the acceptance to the human.
const BY_HUMAN: &str = "[review]\nauto = true\n";
/// The Finalizer begins once a check has passed, and so does each Reviewer.
const CHECK: &str = "[dod]\nitems = [{ text = \"tests pass\", check = \"true\" }]\n";

/// S-1, whose Finalizer is at work after a Reviewer has approved it.
fn merging(acceptance: &str) -> InWorktree {
    let item = InWorktree::started(&format!("{acceptance}{CHECK}"));
    item.commit("work");
    accept(&item, acceptance);
    item
}

/// From the report of the agent to the brief of the Finalizer.
fn accept(item: &InWorktree, acceptance: &str) {
    if acceptance == BOTH {
        return item.accept();
    }
    review(&item.board, acceptance);
    accept_by_hand(item);
}

/// The Reviewer approves it, and then the human accepts it.
fn accept_by_hand(item: &InWorktree) {
    approve(&item.board, BY_HUMAN, false);
    item.board.ok(&["item", "move", "S-1", "done"]);
    assert_eq!(finalizer(&item.board)["state"], "pending");
}

/// The agents that Herdr knows, the Finalizer among them with this `status` if it has one.
fn finalizer_is(item: &InWorktree, status: Option<&str>) {
    let text = |value: &serde_json::Value| value.as_str().expect("text").to_string();
    let developer = item.board.show()["item"].clone();
    let (name, pane) = (text(&developer["agent_name"]), text(&developer["pane_id"]));
    let finalizer = text(&finalizer(&item.board)["pane_id"]);
    let mut agents = vec![(&name[..], &pane[..], "done")];
    agents.extend(status.map(|status| (FINALIZER, &finalizer[..], status)));
    list_agents(&item.board.log, &agents);
}

/// The Finalizer merges it. Herdr ends the command together with the workspace of the item.
fn is_merged(board: &Board) {
    let output = finalize(board, "finish", "merged");
    assert_eq!(status(board), "done", "{output:?}");
}

fn on_main(board: &Board, commit: &str) -> bool {
    git(&board.project, &["log", "--format=%H", "main"]).contains(commit)
}

/// A point while `item finalize finish` runs.
#[derive(Clone, Copy, PartialEq, Debug)]
enum During {
    /// Everything was looked at, and the merge begins.
    Merge,
    /// The Base Branch has the work, and the worktree is still there.
    End,
    /// The Finalizer is about to remove the worktree, and then the item is Done.
    Removal,
}

/// Run `finish`, and have the agent do this at that point, once: `git` and Herdr are started there
/// and wait for it. `false` if it has not got that far.
fn finish_during(item: &InWorktree, at: During, agent: &str) -> (Output, bool) {
    let board = &item.board;
    let place = board.temp.path().join("interruption");
    fs::create_dir(&place).expect("mkdir");
    let (ran, script) = (place.join("ran"), place.join("script"));
    let is_then = match at {
        During::Merge => "true",
        // The worktree has a detached HEAD while it makes the merge commit.
        During::End => "[ \"$(git branch --show-current)\" = main ]",
        During::Removal => "git -C \"$PROJECT\" merge-base --is-ancestor \"$WORK\" main",
    };
    let text = format!(
        "PROJECT='{}' WORK={}\n\
         [ ! -e '{ran}' ] && {is_then} || exit 0\n\
         : > '{ran}'\n\
         unset $(git rev-parse --local-env-vars)\n\
         cd '{}' || exit\n\
         {{ {agent}; }} > '{ran}' 2>&1 || echo failed >> '{ran}'\n",
        board.project.display(),
        item.head(),
        item.checkout.display(),
        ran = ran.display(),
    );
    fs::write(&script, text).expect("write");
    let call = format!("#!/bin/sh\nsh '{}'\n", script.display());
    let mut finish = finalize_command(board, "finish", "merged");
    let hook = |name: &str| board.project.join(".git/hooks").join(name);
    match at {
        During::Merge => executable(&hook("post-checkout"), &call),
        During::End => executable(&hook("post-merge"), &call),
        During::Removal => {
            let herdr = place.join("herdr");
            let real = finish
                .get_envs()
                .find_map(|(name, value)| (name == "HERDR_BIN_PATH").then_some(value?))
                .map(PathBuf::from)
                .expect("the fake Herdr");
            let text = format!(
                "#!/bin/sh\n\
                 [ \"$1 $2\" = 'worktree list' ] && sh '{}'\n\
                 exec '{}' \"$@\"\n",
                script.display(),
                real.display()
            );
            executable(&herdr, &text);
            finish.env("HERDR_BIN_PATH", herdr);
        }
    }
    let output = finish.output().expect("finish");
    for name in ["post-checkout", "post-merge"] {
        let _ = fs::remove_file(hook(name));
    }
    let said = fs::read_to_string(&ran);
    assert!(
        !said.as_ref().is_ok_and(|said| said.contains("failed")),
        "{said:?}"
    );
    (output, said.is_ok())
}

fn executable(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("a directory")).expect("mkdir");
    fs::write(path, text).expect("write");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("make it run");
}

/// What the agent runs to report.
fn to_report(board: &Board) -> String {
    let command = board.command(&[]);
    let program = command.get_program().to_str().expect("utf-8").to_string();
    format!("'{program}' --board demo item move S-1 review --summary more")
}

const TO_COMMIT: &str = "echo more > more && git add more && git commit --quiet -m more";

/// What a human was told, apart from the approvals that wait for them.
fn told(board: &Board) -> Vec<String> {
    let mut sent = sent(board);
    sent.retain(|body| !body.contains("waiting to be accepted"));
    sent
}

#[test]
fn a_report_starts_no_review_beside_a_merge() {
    for acceptance in [BOTH, BY_HUMAN] {
        let item = merging(acceptance);
        let board = &item.board;
        let before = (board.step(), board.round()["id"].clone());
        let tabs = board.tab_commands().len();
        item.commit("more");
        let output = board.report();
        let why = "S-1 is being merged; Automatic Review looks for new commits after that";
        assert!(output.contains(why), "{output}");
        everybody_syncs(board);
        assert_eq!((board.step(), board.round()["id"].clone()), before);
        assert_eq!(board.tab_commands().len(), tabs);
        assert_eq!(finalizer(board)["state"], "pending");
        assert_eq!(count(board, REVIEWER), 1);
        assert_eq!(told(board), [""; 0]);
    }
}

#[test]
fn a_commit_reported_during_a_merge_is_reviewed_before_it_is_merged() {
    for acceptance in [BY_HUMAN, BOTH] {
        let item = merging(acceptance);
        let board = &item.board;
        let more = item.commit("more");
        board.report();

        // The Finalizer does not know of it, and would merge what is on the branch.
        let refused = finalize(board, "finish", "merged");
        assert!(!refused.status.success(), "{refused:?}");
        let why = String::from_utf8_lossy(&refused.stderr).into_owned();
        assert!(why.contains("nothing was merged"), "{why}");
        assert!(why.contains(&more[..7]), "{why}");
        assert_eq!(status(board), "review");
        assert!(!on_main(board, &more));

        // It gets one Reviewer, whoever comes across it, and the human need not hear of it.
        finalizer_is(&item, None);
        everybody_syncs(board);
        everybody_syncs(board);
        assert_eq!(board.step(), "checking");
        assert_eq!(told(board), [""; 0]);
        succeeded(board.run_tab());
        everybody_syncs(board);
        assert_eq!(board.step(), "reviewing");
        assert_eq!(board.events("review_requested"), 2);
        assert!(!on_main(board, &more), "nobody has approved it yet");

        // From here on it is like any other item.
        if acceptance == BOTH {
            approve(board, BOTH, false);
            succeeded(board.run_tab());
        } else {
            accept_by_hand(&item);
        }
        is_merged(board);
        assert!(on_main(board, &more));
        assert_eq!(told(board), [""; 0]);
    }
}

/// The agent only corrects its summary, and has the merge of the Finalizer in its checkout.
#[test]
fn a_report_of_the_same_work_changes_nothing() {
    for acceptance in [BOTH, BY_HUMAN] {
        for merged in [true, false] {
            let item = merging(acceptance);
            let board = &item.board;
            let reviewed = item.head();
            board.commit("elsewhere");
            item.merge_main();
            assert_ne!(item.head(), reviewed);
            board.report();
            if merged {
                is_merged(board);
                assert!(on_main(board, &reviewed));
                continue;
            }
            succeeded(finalize(board, "fail", "no permission"));
            finalizer_is(&item, None);
            everybody_syncs(board);
            assert_eq!(status(board), "review");
            assert_eq!(board.events("review_requested"), 1);
            assert_eq!(
                told(board),
                ["S-1 needs you: the merge failed · no permission"]
            );
        }
    }
}

/// A Finalizer whose merge was cancelled is at work until somebody closes its tab.
#[test]
fn after_a_cancelled_merge_the_review_waits_until_the_finalizer_is_gone() {
    let item = merging(BOTH);
    let board = &item.board;
    item.commit("more");
    board.report();
    finalizer_is(&item, Some("working"));
    board.ok(&["item", "finalize", "cancel", "S-1"]);
    everybody_syncs(board);
    assert_eq!(board.step(), "");

    finalizer_is(&item, None);
    everybody_syncs(board);
    assert_eq!(board.step(), "checking");
    succeeded(board.run_tab());
    assert_eq!(board.step(), "reviewing");
    assert_eq!(board.events("review_requested"), 2);
    assert_eq!(told(board), [""; 0]);
}

/// Its agent has to hear why, and reports again after that.
#[test]
fn a_merge_that_needs_a_change_returns_the_item_all_the_same() {
    let item = merging(BOTH);
    let board = &item.board;
    item.commit("more");
    board.report();
    succeeded(needs_rework(board, NOTE).output().expect("fail"));
    everybody_syncs(board);
    assert_eq!(board.step(), "returning");
    succeeded(board.run_tab());
    assert_eq!(status(board), "in_progress");
    assert_eq!(board.events("review_requested"), 1);
}

/// They have seen the report by then.
#[test]
fn a_human_who_accepts_the_item_once_more_accepts_what_was_reported() {
    let item = merging(BY_HUMAN);
    let board = &item.board;
    let more = item.commit("more");
    board.report();
    board.ok(&["item", "finalize", "cancel", "S-1"]);
    board.ok(&["item", "move", "S-1", "done"]);
    everybody_syncs(board);
    assert_eq!(board.events("review_requested"), 1);
    is_merged(board);
    assert!(on_main(board, &more));
}

/// The report comes when nobody looks for one any more before the merge. Its commit was there
/// before that, so the merge has to leave it out without the report.
#[test]
fn a_commit_is_not_merged_if_its_report_comes_during_the_merge() {
    for acceptance in [BY_HUMAN, BOTH] {
        let item = merging(acceptance);
        let board = &item.board;
        let more = item.commit("more");
        let (finished, ran) = finish_during(&item, During::Merge, &to_report(board));
        assert!(!on_main(board, &more), "{finished:?}");
        assert_eq!(status(board), "review");
        if !ran {
            board.report();
        }

        finalizer_is(&item, None);
        everybody_syncs(board);
        assert_eq!(board.step(), "checking");
        succeeded(board.run_tab());
        assert_eq!(board.step(), "reviewing");
        assert_eq!(board.events("review_requested"), 2);
        assert!(!on_main(board, &more));
    }
}

/// What was accepted is merged by then. The item has more, and is not Done without it.
#[test]
fn an_item_is_not_done_if_something_new_comes_at_the_end_of_its_merge() {
    for acceptance in [BY_HUMAN, BOTH] {
        let item = merging(acceptance);
        let board = &item.board;
        let work = item.head();
        let agent = format!("{TO_COMMIT} && {}", to_report(board));
        let (finished, ran) = finish_during(&item, During::End, &agent);
        assert!(ran && !finished.status.success(), "{finished:?}");
        let more = item.head();
        assert_ne!(more, work);
        assert!(on_main(board, &work) && !on_main(board, &more));
        assert_eq!(status(board), "review");

        finalizer_is(&item, None);
        everybody_syncs(board);
        assert_eq!(board.step(), "checking");
        succeeded(board.run_tab());
        assert_eq!(board.events("review_requested"), 2);
        assert_eq!(told(board), [""; 0]);
        if acceptance == BOTH {
            approve(board, BOTH, false);
            succeeded(board.run_tab());
        } else {
            accept_by_hand(&item);
        }
        item.merge_main();
        is_merged(board);
        assert!(on_main(board, &more));
    }
}

/// The worktree is gone by then. The branch has the work, and the human hears how to get it back.
#[test]
fn an_item_is_not_done_if_something_new_comes_while_its_worktree_is_removed() {
    for acceptance in [BY_HUMAN, BOTH] {
        let item = merging(acceptance);
        let board = &item.board;
        let (work, branch) = (
            item.head(),
            git(&item.checkout, &["branch", "--show-current"]),
        );
        let agent = format!("{TO_COMMIT} && {}", to_report(board));
        let (finished, ran) = finish_during(&item, During::Removal, &agent);
        assert!(ran && !finished.status.success(), "{finished:?}");
        assert!(!item.checkout.exists());
        let more = git(&board.project, &["rev-parse", &branch]);
        assert_ne!(more, work);
        assert!(on_main(board, &work) && !on_main(board, &more));
        assert_eq!(status(board), "review");

        finalizer_is(&item, None);
        everybody_syncs(board);
        assert_eq!(board.step(), "stopped");
        let told = told(board);
        assert!(told.len() == 1 && told[0].contains("worktree"), "{told:?}");
    }
}

/// Nobody judges anything then, and the human has accepted whatever the Finalizer merges.
#[test]
fn without_automatic_review_the_merge_takes_what_is_there() {
    let item = InWorktree::started("");
    let board = &item.board;
    item.commit("work");
    board.report();
    board.ok(&["item", "move", "S-1", "done"]);
    let more = item.commit("more");
    board.report();
    is_merged(board);
    assert!(on_main(board, &more));
}

/// Nobody has reported it, so nothing reviews it, and they have not seen it.
#[test]
fn a_commit_that_came_after_the_acceptance_is_up_to_the_human() {
    let item = merging(BY_HUMAN);
    let board = &item.board;
    let more = item.commit("more");
    let refused = finalize(board, "finish", "merged");
    assert!(!refused.status.success(), "{refused:?}");
    assert!(!on_main(board, &more));
    everybody_syncs(board);
    assert_eq!(board.events("review_requested"), 1);
    let told = told(board);
    let why = "S-1 needs you: the merge failed";
    assert!(told.len() == 1 && told[0].starts_with(why), "{told:?}");
    assert!(told[0].contains(&more[..7]), "{told:?}");

    board.ok(&["item", "move", "S-1", "done"]);
    is_merged(board);
    assert!(on_main(board, &more));
}
