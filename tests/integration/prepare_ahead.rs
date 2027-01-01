//! `[finalize] prepare_ahead`: while an item is merged, the next one is merged and tested on top
//! of it. Most of this is about the opposite: that the item before it is not merged after all,
//! and that nothing of it gets anywhere with the next one.

use std::fs::{self, File};
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Output, Stdio};
use std::time::{Duration, SystemTime};

use rusqlite::Connection;
use rustix::process::{Pid, Signal, kill_process, setsid};
use serde_json::Value;

use crate::auto_review::succeeded;
use crate::common::{
    can_merge_again, git, list_agents, wait_until, while_test_runs, with_git, write_config,
    write_script,
};
use crate::merge_queue::{ACCEPT, FINALIZE, Queue, WORKTREE, developer_pane};

const AHEAD: &str = "[boards.demo.finalize]\nprepare_ahead = true\n";

/// Accepted items, the first of which is being merged.
struct Ahead {
    queue: Queue,
    items: usize,
}

impl Ahead {
    fn new(items: usize, config: &str) -> Self {
        let queue = Queue::accepted(items, &format!("{config}{AHEAD}"));
        Self { queue, items }
    }

    /// The first item is being tested, and the Finalizer of the second one has its brief.
    fn preparing(items: usize, config: &str) -> Self {
        let ahead = Self::new(items, config);
        ahead.test(1);
        ahead.start(2);
        ahead
    }

    /// The tests of the second one have passed as well.
    fn ready(items: usize, config: &str) -> Self {
        let ahead = Self::preparing(items, config);
        ahead.merge_the_one_before(2);
        ahead.report(2, "finish");
        ahead
    }

    fn agent(at: usize) -> String {
        format!("finalize-demo-s-{at}")
    }

    /// The last brief that a Finalizer of an item got. One that is started while Herdr still
    /// lists the one before it has another name.
    fn brief(&self, at: usize) -> String {
        let log = fs::read_to_string(&self.queue.board.log).expect("log");
        let start = format!("agent prompt {}", Self::agent(at));
        let (_, brief) = log.rsplit_once(&start).expect("a brief");
        brief.to_string()
    }

    fn result(&self, at: usize, outcome: &str) -> Output {
        let (key, token) = (format!("S-{at}"), self.token(at));
        let result = ["item", "finalize", outcome, &key, "--note", "said"];
        let result = [&result[..], &["--token", &token]].concat();
        self.queue.board.run(&result)
    }

    fn token(&self, at: usize) -> String {
        let brief = self.brief(at);
        let (_, token) = brief.split_once(" --token ").expect("token");
        token.split_whitespace().next().expect("token").to_string()
    }

    /// The Finalizer of an item merges it in the ordinary way.
    fn finish(&self, at: usize) -> String {
        git(&self.queue.checkout(at), &["merge", "--quiet", "main"]);
        self.report(at, "finish")
    }

    /// What the Finalizer of an item runs as its test.
    fn test(&self, at: usize) {
        let (key, token) = (format!("S-{at}"), self.token(at));
        let test = ["item", "finalize", "test", &key, "--token", &token];
        let test = [&test[..], &["--", "sh", "-c", "echo tested >> ../ran"]].concat();
        let mut test = self.queue.board.command(&test);
        let ran = succeeded(test.output().expect("test"));
        assert_eq!(ran, "", "it only prints what the test does");
    }

    /// The tab that was opened to prepare an item does so, and Herdr knows its Finalizer.
    fn start(&self, at: usize) -> String {
        let command = self.queue.board.tab_commands().pop().expect("a tab");
        let wanted = format!(" item finalize prepare S-{at} --id ");
        assert!(command.contains(&wanted), "{command}");
        let transcript = succeeded(self.queue.board.run_tab());
        self.finalizers_are("working");
        transcript
    }

    /// Herdr lists the Developer Agents, and every Finalizer that was started for an item that
    /// is not merged yet.
    fn finalizers_are(&self, status: &str) {
        let database = self.database();
        let mut agents = Vec::new();
        for at in 1..=self.items {
            agents.push((format!("dev-{at}"), developer_pane(at), "idle"));
            let pane = "SELECT COALESCE(f.pane_id, a.pane_id) FROM item_finalize f
                        JOIN item i ON i.id = f.item_id
                        LEFT JOIN merge_ahead a ON a.finalize_id = f.id
                                               AND a.state NOT IN ('used', 'void')
                        WHERE i.key = ?1 AND f.state IN ('queued', 'pending')";
            let pane = database.query_row(pane, [format!("S-{at}")], |row| row.get(0));
            if let Ok(Some(pane)) = pane {
                agents.push((Self::agent(at), pane, status));
            }
        }
        let agents: Vec<(&str, &str, &str)> = agents
            .iter()
            .map(|(name, pane, status)| (name.as_str(), pane.as_str(), *status))
            .collect();
        list_agents(&self.queue.board.log, &agents);
    }

    fn database(&self) -> Connection {
        let path = self.queue.board.temp.path().join("state/scrum.db");
        Connection::open(path).expect("open database")
    }

    /// Where an item is prepared, and was prepared before.
    fn places(&self, at: usize) -> Vec<PathBuf> {
        let start = format!("scrum-demo-s-{at}-ahead-");
        let there = fs::read_dir(self.queue.board.temp.path()).expect("the directory");
        let there = there.map(|entry| entry.expect("an entry").path());
        let mut places: Vec<PathBuf> = there
            .filter(|path| {
                let name = path.file_name().expect("a name").to_string_lossy();
                name.starts_with(&start) && !name.ends_with(".removed")
            })
            .collect();
        places.sort();
        places
    }

    fn place(&self, at: usize) -> PathBuf {
        self.places(at).pop().expect("a checkout")
    }

    /// The Finalizer that prepares an item does what its brief says. Returns the merge commit.
    fn merge_the_one_before(&self, at: usize) -> String {
        let brief = self.brief(at);
        let merge = brief.lines().map(str::trim);
        let mut merge =
            merge.filter(|line| line.starts_with("git -C ") && line.contains(" merge "));
        let merge = merge.next().expect("what to merge");
        let mut shell = self.queue.board.shell(merge);
        succeeded(shell.output().expect("merge"));
        self.test(at);
        git(&self.place(at), &["rev-parse", "HEAD"])
    }

    fn report(&self, at: usize, outcome: &str) -> String {
        succeeded(self.result(at, outcome))
    }

    fn refused(&self, at: usize, outcome: &str) -> String {
        let output = self.result(at, outcome);
        assert!(!output.status.success(), "{output:?}");
        String::from_utf8(output.stderr).expect("UTF-8")
    }

    fn state(&self, at: usize) -> Value {
        self.queue.round(at)["prepared_ahead"]["state"].clone()
    }

    /// The tab of the item whose turn it is.
    fn turn(&self, at: usize) -> String {
        let command = self.queue.board.tab_commands().pop().expect("a tab");
        let wanted = format!(" item finalize continue S-{at} --id ");
        assert!(command.contains(&wanted), "{command}");
        let transcript = succeeded(self.queue.board.run_tab());
        self.finalizers_are("working");
        transcript
    }

    fn tip(&self, branch: &str) -> String {
        git(&self.queue.board.project, &["rev-parse", branch])
    }

    fn files(&self, branch: &str) -> Vec<String> {
        let files = git(
            &self.queue.board.project,
            &["ls-tree", "--name-only", branch],
        );
        let files = files.lines().filter(|file| file.starts_with("work-"));
        files.map(String::from).collect()
    }

    /// How often something was tested so far.
    fn tests(&self) -> usize {
        self.queue.board.ran().split_whitespace().count()
    }

    /// Nothing is left of what was prepared for an item, whose branch and checkout are as they
    /// were at `commit`.
    #[track_caller]
    fn assert_untouched(&self, at: usize, commit: &str) {
        self.queue.board.ok(&["sync"]);
        assert_eq!(self.places(at), Vec::<PathBuf>::new());
        let listed = git(&self.queue.board.project, &["worktree", "list"]);
        assert!(!listed.contains("-ahead-"), "{listed}");
        let checkout = self.queue.checkout(at);
        assert_eq!(git(&checkout, &["status", "--porcelain"]), "");
        let head = ["rev-parse", "HEAD", &format!("scrum/demo/s-{at}")];
        assert_eq!(git(&checkout, &head), format!("{commit}\n{commit}"));
        assert_eq!(self.queue.round(at)["prepared_ahead"], Value::Null);
        // The tab that has started its Finalizer, and that of the Finalizer.
        let tabs = "SELECT count(*) FROM merge_ahead WHERE start_tab_id IS NOT NULL
                                                         OR NOT is_removed";
        let left: i64 = self
            .database()
            .query_row(tabs, [], |row| row.get(0))
            .expect("count");
        assert_eq!(left, 0);
        let tab = "SELECT tab_id FROM merge_ahead WHERE state = 'void'
                   AND tab_id IS NOT NULL ORDER BY id DESC LIMIT 1";
        let tab: String = self
            .database()
            .query_row(tab, [], |row| row.get(0))
            .expect("a tab");
        let closed = self.queue.board.closed();
        assert!(closed.contains(&tab), "{tab} is not in {closed}");
    }
}

#[test]
fn nothing_is_prepared_unless_the_settings_want_it() {
    let queue = Queue::accepted(2, "");
    let ahead = Ahead { queue, items: 2 };
    ahead.test(1);
    ahead.queue.everybody_syncs();
    assert_eq!(ahead.queue.board.tab_commands(), [""; 0]);
    assert_eq!(ahead.queue.round(2)["prepared_ahead"], Value::Null);
    let shown = ahead.queue.board.ok(&["item", "show", "S-2"]);
    assert!(shown.contains("queued to be merged · 1 ahead"), "{shown}");
}

/// It is merged without a Finalizer that could say so.
#[test]
fn what_the_merge_of_a_prepared_item_also_changes_is_in_its_history() {
    let ahead = Ahead::new(2, "");
    ahead.test(1);
    ahead.queue.everybody_syncs();
    ahead.start(2);
    ahead.merge_the_one_before(2);
    let place = ahead.place(2);
    fs::write(place.join("also"), "more").expect("write");
    git(&place, &["add", "also"]);
    git(&place, &["commit", "-q", "--amend", "--no-edit"]);
    let commit = git(&place, &["rev-parse", "--short=7", "HEAD"]);
    ahead.report(2, "finish");
    ahead.finish(1);

    let transcript = ahead.turn(2);

    assert_eq!(ahead.queue.status(2), "done");
    if !can_merge_again() {
        return;
    }
    let note = format!("merge commit {commit} also changes files that had no conflict: also; see");
    assert!(transcript.contains(&note), "{transcript}");
    let extra = &ahead.queue.show(2)["extra_changes"];
    assert_eq!(extra[0]["files"], serde_json::json!(["also"]), "{extra}");
}

#[test]
fn the_next_item_is_tested_on_top_of_the_one_that_is_merged_and_then_only_merged() {
    let ahead = Ahead::new(3, "");
    // A merge that has nothing to test is over before anything could be prepared.
    ahead.queue.everybody_syncs();
    assert_eq!(ahead.queue.board.tab_commands(), [""; 0]);

    ahead.test(1);
    ahead.queue.everybody_syncs();
    assert_eq!(
        ahead.queue.board.tab_commands().len(),
        1,
        "once, and one item"
    );
    assert_eq!(ahead.state(2), "starting");
    let (first, second) = (ahead.tip("scrum/demo/s-1"), ahead.tip("scrum/demo/s-2"));
    let transcript = ahead.start(2);
    assert!(
        transcript.contains("preparing S-2 ahead, on top of S-1 at "),
        "{transcript}"
    );
    assert_eq!(ahead.state(2), "preparing");
    assert_eq!(ahead.queue.states(), ["pending", "queued", "queued"]);
    let shown = ahead.queue.board.ok(&["item", "show", "S-2"]);
    let standing = "preparing ahead · S-1 is merged first";
    assert!(shown.contains(standing), "{shown}");
    let brief = ahead.queue.board.prompts("finalize-demo-s-2").remove(0);
    let place = ahead.place(2);
    for part in [
        &first,
        place.to_str().expect("UTF-8"),
        "is being merged into `main` right now",
    ] {
        assert!(brief.contains(part), "{part}: {brief}");
    }

    let tested = ahead.merge_the_one_before(2);
    let reported = ahead.report(2, "finish");
    assert!(
        reported.contains("S-2 is prepared ahead; it is merged by itself once S-1 is merged"),
        "{reported}"
    );
    assert_eq!(ahead.state(2), "ready");
    let shown = ahead.queue.board.ok(&["item", "show", "S-2"]);
    let standing = "prepared ahead · waits until S-1 is merged";
    assert!(shown.contains(standing), "{shown}");
    let finalize = &ahead.queue.show(2)["finalize"];
    assert_eq!(finalize["state"], "queued");
    assert_eq!(finalize["prepared_ahead"]["state"], "ready");
    assert_eq!(finalize["prepared_ahead"]["after"], "S-1");
    assert!(
        ahead
            .refused(2, "finish")
            .contains("reported your result for S-2 already")
    );
    // Its Finalizer has nothing left to do, and that needs nobody.
    ahead.finalizers_are("idle");
    ahead.queue.everybody_syncs();
    assert_eq!(ahead.queue.states(), ["pending", "queued", "queued"]);
    assert_eq!(ahead.queue.board.notifications(), "");
    // Until it is its turn, nothing has got anywhere.
    assert_eq!(ahead.tip("scrum/demo/s-2"), second);
    assert_eq!(ahead.files("main"), [""; 0]);

    let tests = ahead.tests();
    ahead.finalizers_are("working");
    ahead.finish(1);
    assert_eq!(ahead.files("main"), ["work-1"]);
    let transcript = ahead.turn(2);
    assert!(
        transcript.contains("S-2 was prepared ahead: merged and moved to Done"),
        "{transcript}"
    );
    assert_eq!(ahead.queue.states()[..2], ["completed", "completed"]);
    assert_eq!(ahead.queue.status(2), "done");
    assert_eq!(ahead.queue.round(2)["note"], "said");
    assert_eq!(ahead.files("main"), ["work-1", "work-2"]);
    assert_eq!(
        (ahead.tests(), ahead.queue.finalizers()),
        (tests, vec!["S-1".into(), "S-2".into()])
    );
    let same = git(&ahead.queue.board.project, &["diff", &tested, "main"]);
    assert_eq!(same, "", "it is what was tested");
    let log = ["log", "--first-parent", "--format=%s", "-2", "main"];
    assert_eq!(
        git(&ahead.queue.board.project, &log),
        "Merge branch 'scrum/demo/s-2'\nMerge branch 'scrum/demo/s-1'"
    );

    // Nothing is left, and the next one has its turn.
    ahead.turn(3);
    ahead.queue.board.ok(&["sync"]);
    assert_eq!(ahead.places(2), Vec::<PathBuf>::new());
    assert!(!ahead.queue.checkout(2).exists());
    let branches = git(
        &ahead.queue.board.project,
        &["branch", "--format=%(refname:short)"],
    );
    assert_eq!(branches, "main\nscrum/demo/s-3");
    let worktrees = git(
        &ahead.queue.board.project,
        &["worktree", "list", "--porcelain"],
    );
    assert_eq!(worktrees.matches("worktree ").count(), 2, "{worktrees}");
    assert_eq!(ahead.queue.states(), ["completed", "completed", "pending"]);
}

/// Whatever keeps the first item from being merged, and however far the second one is.
#[test]
fn an_item_that_is_not_merged_gets_nowhere_with_the_next_one() {
    type End = fn(&Ahead);
    let ends: [(&str, End); 3] = [
        ("failed", |ahead| {
            ahead.report(1, "fail");
        }),
        ("cancelled", |ahead| {
            ahead.queue.board.ok(&["item", "finalize", "cancel", "S-1"]);
        }),
        ("returned", |ahead| {
            let rework = ["item", "finalize", "cancel", "S-1", "--note", "wrong"];
            ahead.queue.board.ok(&rework);
            ahead
                .queue
                .board
                .ok(&["item", "move", "S-1", "in-progress"]);
        }),
    ];
    for (name, end) in ends {
        for is_ready in [false, true] {
            let ahead = match is_ready {
                false => {
                    let ahead = Ahead::preparing(2, "");
                    ahead.merge_the_one_before(2);
                    ahead
                }
                true => Ahead::ready(2, ""),
            };
            let (first, second) = (ahead.tip("scrum/demo/s-1"), ahead.tip("scrum/demo/s-2"));
            end(&ahead);
            // Its Finalizer may not have heard of that.
            let late = ahead.refused(2, "finish");
            assert!(late.contains("S-1 was not merged"), "{name}: {late}");
            let transcript = ahead.turn(2);
            assert!(
                transcript.contains("starting a Finalizer for S-2"),
                "{name}: {transcript}"
            );
            ahead.assert_untouched(2, &second);
            assert_eq!(
                ahead.queue.events(2, "prepared_ahead_void"),
                ["S-1 was not merged"],
                "{name}"
            );
            assert_eq!(ahead.queue.events(2, "finalize_failed"), [""; 0]);

            // From here on it is as if nothing had been prepared.
            assert_eq!(ahead.queue.states()[1], "pending");
            ahead.finish(2);
            assert_eq!(ahead.files("main"), ["work-2"], "{name}");
            let with_first = ["branch", "--contains", &first, "--format=%(refname:short)"];
            let with_first = git(&ahead.queue.board.project, &with_first);
            assert_eq!(with_first, "scrum/demo/s-1", "{name}");
        }
    }
}

/// The Finalizer of the first item has to test again, and so has that of the second one.
#[test]
fn other_commits_on_the_base_branch_make_what_was_prepared_void() {
    let ahead = Ahead::ready(2, "");
    let second = ahead.tip("scrum/demo/s-2");
    ahead.queue.board.commit("work-of-the-human");
    ahead.queue.board.ok(&["sync"]);
    ahead.assert_untouched(2, &second);
    let void = ahead.queue.events(2, "prepared_ahead_void");
    assert_eq!(void, ["main has new commits"]);
    assert_eq!(
        ahead.queue.board.tab_commands().len(),
        1,
        "not on top of the old one"
    );

    git(&ahead.queue.checkout(1), &["merge", "--quiet", "main"]);
    ahead.test(1);
    ahead.start(2);
    ahead.merge_the_one_before(2);
    // This time the Base Branch moves after the first item was merged.
    ahead.finish(1);
    ahead.queue.board.commit("work-of-somebody");
    let transcript = ahead.turn(2);
    let void = "what was prepared ahead does not count: main is not what it was tested with";
    assert!(transcript.contains(void), "{transcript}");
    assert!(
        transcript.contains("starting a Finalizer for S-2"),
        "{transcript}"
    );
    ahead.assert_untouched(2, &second);
    let early = ahead.refused(2, "finish");
    assert!(
        early.contains("main has commits that scrum/demo/s-2 was not tested with"),
        "{early}"
    );
    ahead.finish(2);
    let all = ["work-1", "work-2", "work-of-somebody", "work-of-the-human"];
    assert_eq!(ahead.files("main"), all);
}

/// Three items in a row, each of which is still tested when the one before it is merged.
#[test]
fn a_finalizer_that_is_not_done_yet_merges_the_item_when_its_turn_comes() {
    let ahead = Ahead::preparing(3, "");
    ahead.merge_the_one_before(2);
    ahead.finish(1);
    let transcript = ahead.turn(2);
    let goes_on = "finalize-demo-s-2 has prepared S-2 ahead, and merges it";
    assert!(transcript.contains(goes_on), "{transcript}");
    let round = ahead.queue.round(2);
    assert_eq!(
        (&round["state"], &round["agent"]),
        (&"pending".into(), &"finalize-demo-s-2".into())
    );
    assert_eq!(
        ahead.queue.board.prompts("finalize-demo-s-2").len(),
        1,
        "it knows what to do"
    );

    // It is the one that is merged now, and it was tested: the third one is prepared on top.
    ahead.start(3);
    let built_on = git(&ahead.place(2), &["rev-parse", "HEAD"]);
    ahead.merge_the_one_before(3);
    assert_eq!(git(&ahead.place(3), &["rev-parse", "HEAD^2"]), built_on);
    ahead.report(3, "finish");

    // Nothing but the merge commit of the first one is new, and that has been tested.
    let finished = ahead.report(2, "finish");
    assert!(finished.contains("S-2 merged and finalized"), "{finished}");
    let transcript = ahead.turn(3);
    assert!(
        transcript.contains("S-3 was prepared ahead: merged"),
        "{transcript}"
    );
    assert_eq!(ahead.queue.states(), ["completed"; 3]);
    assert_eq!(ahead.files("main"), ["work-1", "work-2", "work-3"]);
    ahead.queue.board.ok(&["sync"]);
    assert_eq!(
        [ahead.places(2), ahead.places(3)].concat(),
        Vec::<PathBuf>::new()
    );
}

#[test]
fn a_merge_is_refused_if_the_base_branch_is_not_what_it_was_tested_with() {
    let ahead = Ahead::preparing(2, "");
    ahead.merge_the_one_before(2);
    ahead.finish(1);
    ahead.turn(2);
    ahead.queue.board.commit("work-of-the-human");
    let refused = ahead.refused(2, "finish");
    let untested = "main has commits that scrum/demo/s-2 was not tested with";
    assert!(refused.contains(untested), "{refused}");
    let place = ahead.place(2);
    assert!(
        refused.contains(place.to_str().expect("UTF-8")),
        "{refused}"
    );
    assert_eq!(ahead.files("main"), ["work-1", "work-of-the-human"]);
    assert_eq!(ahead.queue.states(), ["completed", "pending"]);

    git(&place, &["merge", "--quiet", "main"]);
    ahead.report(2, "finish");
    assert_eq!(
        ahead.files("main"),
        ["work-1", "work-2", "work-of-the-human"]
    );
}

#[test]
fn a_failure_only_counts_once_the_item_before_it_is_merged() {
    for is_merged in [true, false] {
        let ahead = Ahead::preparing(2, "");
        let second = ahead.tip("scrum/demo/s-2");
        let failed = ahead.report(2, "fail");
        let told = "S-2 could not be prepared ahead; that only counts once S-1 is merged";
        assert!(failed.contains(told), "{failed}");
        ahead.finalizers_are("idle");
        ahead.queue.everybody_syncs();
        assert_eq!(ahead.state(2), "failed");
        assert_eq!(ahead.queue.states(), ["pending", "queued"]);
        assert_eq!(ahead.queue.board.notifications(), "");
        let shown = ahead.queue.board.ok(&["item", "show", "S-2"]);
        let standing = "could not be prepared ahead · counts once S-1 is merged";
        assert!(shown.contains(standing), "{shown}");

        ahead.finalizers_are("working");
        if is_merged {
            ahead.finish(1);
            let transcript = ahead.turn(2);
            assert!(
                transcript.contains("S-2 could not be merged: said"),
                "{transcript}"
            );
            assert_eq!(ahead.queue.states(), ["completed", "failed"]);
            assert_eq!(ahead.queue.events(2, "finalize_failed").len(), 1);
            let notified = ahead.queue.board.notifications();
            assert!(notified.contains("S-2 needs you"), "{notified}");
            assert_eq!(
                ahead.queue.finalizers(),
                ["S-1", "S-2"],
                "nobody tries again"
            );
            assert_eq!(ahead.tip("scrum/demo/s-2"), second);
        } else {
            ahead.report(1, "fail");
            let transcript = ahead.turn(2);
            assert!(
                transcript.contains("starting a Finalizer for S-2"),
                "{transcript}"
            );
            ahead.assert_untouched(2, &second);
            assert_eq!(ahead.queue.events(2, "finalize_failed"), [""; 0]);
            assert_eq!(ahead.queue.states(), ["failed", "pending"]);
        }
    }
}

/// The items that a human moves, returns or takes out of the queue while they are prepared.
#[test]
fn an_item_that_leaves_the_queue_is_not_prepared_any_more() {
    let leaves: [&[&str]; 3] = [
        &["item", "finalize", "cancel", "S-2"],
        &["item", "move", "S-2", "in-progress"],
        &["item", "rework", "S-2", "not like this"],
    ];
    for leave in leaves {
        let ahead = Ahead::preparing(3, "");
        let second = ahead.tip("scrum/demo/s-2");
        ahead.merge_the_one_before(2);
        ahead.queue.board.ok(leave);
        let late = ahead.refused(2, "finish");
        assert!(
            late.contains("S-2 is not prepared ahead any more"),
            "{late}"
        );
        ahead.queue.board.ok(&["sync"]);
        ahead.finalizers_are("working");
        let void = ahead.queue.events(2, "prepared_ahead_void");
        assert_eq!(void, ["it does not wait to be merged any more"]);

        // The next one takes its place.
        let command = ahead.queue.board.tab_commands().pop().expect("a tab");
        assert!(command.contains(" item finalize prepare S-3 "), "{command}");
        ahead.queue.board.ok(&["item", "finalize", "cancel", "S-3"]);
        ahead.assert_untouched(2, &second);
        assert_eq!(ahead.queue.states()[0], "pending");
    }
}

/// Automatic Review looks at the item once more when its turn comes, as if nothing had been
/// prepared.
#[test]
fn an_item_accepted_without_a_human_is_looked_at_again_when_its_turn_comes() {
    for has_changed in [false, true] {
        let queue = Queue::new(2, &format!("{ACCEPT}{AHEAD}"));
        queue.accept(1);
        queue.approve(2);
        succeeded(queue.board.run_tab());
        let ahead = Ahead { queue, items: 2 };
        ahead.finalizers_are("working");
        ahead.test(1);
        ahead.start(2);
        assert_eq!(ahead.queue.show(2)["auto_review"]["step"], "accepting");
        let approved = ahead.tip("scrum/demo/s-2");
        ahead.merge_the_one_before(2);
        ahead.report(2, "finish");
        assert_eq!(ahead.queue.show(2)["auto_review"]["step"], "accepting");
        assert_eq!(ahead.queue.events(2, "auto_accepted"), [""; 0]);

        if has_changed {
            let changed = ahead.queue.commit(2, "work-that-nobody-has-seen");
            ahead.finish(1);
            // Whoever has noticed has not even opened a tab.
            assert_eq!(ahead.queue.turns(), [""; 0]);
            assert_eq!(ahead.queue.states(), ["completed", "cancelled"]);
            assert_eq!(ahead.queue.show(2)["auto_review"]["step"], "stopped");
            assert_eq!(ahead.files("main"), ["work-1"]);
            ahead.assert_untouched(2, &changed);
            let void = ahead.queue.events(2, "prepared_ahead_void");
            assert_eq!(void, ["scrum/demo/s-2 has new commits"]);
            continue;
        }
        ahead.finish(1);
        let transcript = ahead.turn(2);
        assert!(
            transcript.contains("S-2 was prepared ahead: merged"),
            "{transcript}"
        );
        assert_eq!(ahead.queue.show(2)["auto_review"], Value::Null);
        assert_eq!(ahead.queue.round(2)["reviewed_commit"], approved);
        assert_eq!(ahead.queue.events(2, "auto_accepted").len(), 1);
        assert_eq!(ahead.files("main"), ["work-1", "work-2"]);
        assert_eq!(ahead.queue.board.notifications(), "");
    }
}

/// Nobody has seen what a Finalizer adds on its own, wherever it does that and whoever has accepted
/// the item.
fn a_finalizer_that_adds_a_commit_has_failed(ahead: &Ahead) {
    ahead.test(1);
    ahead.start(2);
    ahead.merge_the_one_before(2);
    let place = ahead.place(2);
    git(
        &place,
        &["commit", "--quiet", "--allow-empty", "-m", "sneaked in"],
    );
    let refused = ahead.refused(2, "finish");
    for part in ["newer than the accepted commit", "sneaked in"] {
        assert!(refused.contains(part), "{refused}");
    }
    assert_eq!(ahead.state(2), "failed");
    ahead.finish(1);
    ahead.turn(2);
    assert_eq!(ahead.queue.states(), ["completed", "failed"]);
    assert_eq!(ahead.files("main"), ["work-1"]);
}

#[test]
fn a_finalizer_that_changes_an_item_accepted_by_a_human_has_failed() {
    a_finalizer_that_adds_a_commit_has_failed(&Ahead::new(2, ""));
}

#[test]
fn a_finalizer_that_changes_an_item_accepted_without_a_human_has_failed() {
    let queue = Queue::new(2, &format!("{ACCEPT}{AHEAD}"));
    queue.accept(1);
    queue.approve(2);
    succeeded(queue.board.run_tab());
    let ahead = Ahead { queue, items: 2 };
    ahead.finalizers_are("working");
    a_finalizer_that_adds_a_commit_has_failed(&ahead);
}

/// It would be in vain: the item stays in Review when its turn comes.
#[test]
fn an_item_with_commits_that_nobody_has_accepted_is_not_prepared() {
    let ahead = Ahead::new(2, "");
    let later = ahead.queue.commit(2, "work-that-nobody-has-seen");
    let tabs = ahead.queue.board.tab_commands().len();
    ahead.test(1);
    ahead.queue.board.ok(&["sync"]);
    assert_eq!(ahead.queue.board.tab_commands().len(), tabs);
    assert_eq!(ahead.places(2), Vec::<PathBuf>::new());
    assert_eq!(ahead.tip("scrum/demo/s-2"), later);

    ahead.finish(1);
    succeeded(ahead.queue.board.run_tab());
    assert_eq!(ahead.queue.status(2), "review");
    assert_eq!(ahead.files("main"), ["work-1"]);
}

/// A failure that takes a change to the item returns it once it counts, and not before.
#[test]
fn an_item_that_has_to_change_goes_back_once_the_one_before_it_is_merged() {
    let queue = Queue::new(2, &format!("{ACCEPT}{AHEAD}"));
    queue.accept(1);
    queue.approve(2);
    succeeded(queue.board.run_tab());
    let auto = "[review]\nauto = true\nauto_done = true\n";
    queue
        .board
        .configure(&format!("{auto}{AHEAD}{FINALIZE}{WORKTREE}"));
    let ahead = Ahead { queue, items: 2 };
    let second = ahead.tip("scrum/demo/s-2");
    ahead.finalizers_are("working");
    ahead.test(1);
    ahead.start(2);
    ahead.merge_the_one_before(2);
    let brief = ahead.brief(2);
    assert!(brief.contains("your merge is not on its branch"), "{brief}");

    let (key, token) = ("S-2", ahead.token(2));
    let fail = [
        "item",
        "finalize",
        "fail",
        key,
        "--needs-rework",
        "--token",
        &token,
    ];
    let without = [&fail[..], &["--note", " "]].concat();
    let error = ahead.queue.board.fails(&without);
    assert!(error.contains("a Rework needs a reason"), "{error}");
    let note = "test_uploads fails together with S-1";
    ahead
        .queue
        .board
        .ok(&[&fail[..], &["--note", note]].concat());
    ahead.queue.board.ok(&["sync"]);
    assert_eq!(ahead.queue.show(2)["auto_review"]["step"], "accepting");
    assert_eq!(ahead.queue.states(), ["pending", "queued"]);

    ahead.finish(1);
    let transcript = ahead.turn(2);
    assert!(
        transcript.contains("S-2: returning it for Rework from tab "),
        "{transcript}"
    );
    assert_eq!(ahead.queue.states(), ["completed", "failed"]);
    assert_eq!(ahead.queue.round(2)["note"], note);
    assert_eq!(ahead.queue.show(2)["auto_review"]["step"], "returning");
    assert_eq!(ahead.tip("scrum/demo/s-2"), second);
}

/// What only a sync can see. The item is merged in the ordinary way then.
#[test]
fn a_finalizer_that_is_gone_prepares_nothing_and_is_not_missed() {
    let ahead = Ahead::preparing(2, "");
    let second = ahead.tip("scrum/demo/s-2");
    ahead.queue.agents(&[(1, "working")]);
    ahead.queue.board.ok(&["sync"]);
    assert_eq!(ahead.state(2), "preparing", "Herdr may not know it yet");
    ahead.queue.board.age("merge_ahead", "briefed_at", 60);
    ahead.queue.everybody_syncs();
    ahead.assert_untouched(2, &second);
    let void = ahead.queue.events(2, "prepared_ahead_void");
    assert_eq!(void, ["its finalizer is gone"]);
    assert_eq!(ahead.queue.board.notifications(), "");
    assert_eq!(
        ahead.queue.board.tab_commands().len(),
        1,
        "nobody tries again"
    );
    ahead.finish(1);
    ahead.turn(2);
    ahead.finish(2);
    assert_eq!(ahead.files("main"), ["work-1", "work-2"]);
}

/// The tab for S-2 was opened just before `config.toml` became unreadable. It prepares nothing
/// with the default settings, says why and gives the preparation back; once the file is
/// readable again, the next sync closes that tab and prepares S-2 ahead in a new one.
#[test]
fn a_prepare_tab_with_an_unreadable_config_gives_the_preparation_back_until_it_is_fixed() {
    let ahead = Ahead::new(2, "");
    ahead.test(1);
    let command = ahead.queue.board.tab_commands().pop().expect("a tab");
    let wanted = " item finalize prepare S-2 --id ";
    assert!(command.contains(wanted), "{command}");
    assert_eq!(ahead.state(2), "starting");
    let tab: String = ahead
        .database()
        .query_row(
            "SELECT start_tab_id FROM merge_ahead WHERE state = 'starting' ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .expect("the tab that runs it");

    let config = ahead.queue.board.temp.path().join("config/config.toml");
    let saved = fs::read_to_string(&config).expect("config");
    write_config(&ahead.queue.board.temp.path().join("config"), "broken = [");
    let transcript = succeeded(ahead.queue.board.run_tab());
    assert!(
        transcript.contains("config.toml cannot be read"),
        "{transcript}"
    );
    assert_eq!(
        ahead.queue.finalizers(),
        ["S-1"],
        "no Finalizer starts ahead with default settings"
    );
    assert_eq!(ahead.queue.states(), ["pending", "queued"]);
    assert_eq!(
        ahead.state(2),
        Value::Null,
        "the preparation no longer holds its place"
    );

    write_config(&ahead.queue.board.temp.path().join("config"), &saved);
    ahead.queue.board.ok(&["sync"]);
    let closed = ahead.queue.board.closed();
    assert!(
        closed.lines().any(|line| line == tab),
        "{tab} was not closed: {closed}"
    );
    let command = ahead.queue.board.tab_commands().pop().expect("a tab");
    assert!(command.contains(wanted), "{command}");
    let transcript = succeeded(ahead.queue.board.run_tab());
    assert!(transcript.contains("prepares S-2"), "{transcript}");
    assert_eq!(ahead.state(2), "preparing");
    assert_eq!(ahead.queue.finalizers(), ["S-1", "S-2"]);
}

/// The tab was closed before anything ran in it, or in the middle of it.
#[test]
fn an_interrupted_start_keeps_nobody_waiting() {
    let ahead = Ahead::new(2, "");
    ahead.test(1);
    assert_eq!(ahead.state(2), "starting");
    ahead.queue.board.age("merge_ahead", "started_at", 180);
    ahead.finish(1);
    assert_eq!(
        ahead.queue.events(2, "prepared_ahead_void"),
        ["starting its finalizer was interrupted"]
    );
    let transcript = ahead.turn(2);
    assert!(
        transcript.contains("starting a Finalizer for S-2"),
        "{transcript}"
    );
    ahead.finish(2);
    assert_eq!(ahead.files("main"), ["work-1", "work-2"]);
}

#[test]
fn a_finalizer_that_waits_before_preparing_names_the_commands_in_the_tab() {
    let ahead = Ahead::new(2, "");
    ahead.test(1);
    let state = PathBuf::from(format!("{}.state", ahead.queue.board.log.display()));
    fs::write(state.join("agents_waiting"), "early").expect("write");
    let command = ahead.queue.board.tab_commands().pop().expect("a tab");
    assert!(
        command.contains(" item finalize prepare S-2 --id "),
        "{command}"
    );
    let transcript = succeeded(ahead.queue.board.run_tab());
    assert!(
        transcript.contains("S-2 is not prepared ahead:"),
        "{transcript}"
    );
    assert!(transcript.contains("`item focus S-2`"), "{transcript}");
    assert!(transcript.contains("`item move S-2 done`"), "{transcript}");
    assert!(!transcript.contains("(`f`"), "{transcript}");
    assert!(!transcript.contains("(`d`"), "{transcript}");
}

/// The new checkout lacks what Git ignores, as that of the item did.
#[test]
fn the_new_checkout_is_prepared_like_that_of_an_item() {
    let setup = "[boards.demo.worktree]\nsetup = \"echo ready > ../setup; exit $(cat ../code)\"\n";
    for code in ["0", "3"] {
        let ahead = Ahead::new(2, setup);
        let temp = ahead.queue.board.temp.path().to_path_buf();
        fs::write(temp.join("code"), code).expect("write");
        let second = ahead.tip("scrum/demo/s-2");
        ahead.test(1);
        let transcript = ahead.start(2);
        assert!(transcript.contains("running `echo ready"), "{transcript}");
        assert!(temp.join("setup").exists());
        if code == "0" {
            assert_eq!(ahead.state(2), "preparing");
            continue;
        }
        // That is nobody's problem before its turn.
        assert!(
            transcript.contains("S-2 is not prepared ahead"),
            "{transcript}"
        );
        assert_eq!(ahead.queue.finalizers(), ["S-1"]);
        ahead.queue.board.ok(&["sync"]);
        assert_eq!(ahead.places(2), Vec::<PathBuf>::new());
        assert_eq!(ahead.tip("scrum/demo/s-2"), second);
        assert_eq!(ahead.queue.board.notifications(), "");
        assert_eq!(ahead.queue.states(), ["pending", "queued"]);
    }
}

/// The Finalizer of the first item only waits for the human, and others go on without it.
#[test]
fn an_item_does_not_wait_for_one_whose_finalizer_has_stopped() {
    let ahead = Ahead::ready(2, "");
    let second = ahead.tip("scrum/demo/s-2");
    ahead.queue.board.age("item_finalize", "requested_at", 60);
    ahead.queue.board.age("item_finalize", "briefed_at", 60);
    ahead.queue.board.age("finalizer_test", "ended_at", 60);
    ahead.finalizers_are("idle");
    ahead.queue.board.ok(&["sync"]);
    let transcript = ahead.turn(2);
    assert!(
        transcript.contains("starting a Finalizer for S-2"),
        "{transcript}"
    );
    ahead.assert_untouched(2, &second);
    ahead.finish(2);
    assert_eq!(ahead.files("main"), ["work-2"]);
}

/// The Finalizer of the first item stops without merging it, or waits for the human. What
/// was prepared is void because that item was not merged, not because the Base Branch got
/// other commits.
#[test]
fn an_item_whose_finalizer_stopped_was_not_merged() {
    for status in ["idle", "blocked"] {
        let ahead = Ahead::ready(2, "");
        let second = ahead.tip("scrum/demo/s-2");
        ahead.queue.board.commit("work-of-the-human");
        ahead.queue.board.age("item_finalize", "requested_at", 60);
        ahead.queue.board.age("item_finalize", "briefed_at", 60);
        ahead.queue.board.age("finalizer_test", "ended_at", 60);
        ahead.finalizers_are(status);
        ahead.queue.board.ok(&["sync"]);
        ahead.assert_untouched(2, &second);
        let void = ahead.queue.events(2, "prepared_ahead_void");
        assert_eq!(void, ["S-1 was not merged"], "{status}");
    }
}

/// The Base Branch really got other commits: that is the reason, also when the Finalizer
/// of the first item has stopped.
#[test]
fn other_commits_on_the_base_branch_still_count_when_the_finalizer_stopped() {
    let ahead = Ahead::ready(2, "");
    let second = ahead.tip("scrum/demo/s-2");
    let merged = ["merge", "--quiet", "--no-ff", "-m", "S-1", "scrum/demo/s-1"];
    git(&ahead.queue.board.project, &merged);
    ahead.queue.board.commit("work-of-the-human");
    ahead.queue.board.age("item_finalize", "requested_at", 60);
    ahead.queue.board.age("item_finalize", "briefed_at", 60);
    ahead.queue.board.age("finalizer_test", "ended_at", 60);
    ahead.finalizers_are("idle");
    ahead.queue.board.ok(&["sync"]);
    ahead.assert_untouched(2, &second);
    let void = ahead.queue.events(2, "prepared_ahead_void");
    assert_eq!(void, ["main has new commits"]);
}

/// The Base Branch can be a remote-tracking branch or a tag: the next item is prepared ahead
/// and what was prepared counts when its turn comes.
#[test]
fn the_next_item_is_prepared_ahead_with_a_remote_branch_or_tag() {
    for (base, reference) in [
        ("origin/main", "refs/remotes/origin/main"),
        ("v1", "refs/tags/v1"),
    ] {
        let config = format!("{AHEAD}[boards.demo.worktree]\nbase_branch = \"{base}\"\n");
        let queue = Queue::new(2, &config);
        // Both items are at the same commit, which the Base Branch is at as well.
        git(
            &queue.checkout(2),
            &["reset", "--quiet", "--hard", "scrum/demo/s-1"],
        );
        let work = git(&queue.board.project, &["rev-parse", "scrum/demo/s-1"]);
        git(&queue.board.project, &["update-ref", reference, &work]);
        queue.accept(1);
        queue.accept(2);
        assert_eq!(queue.states(), ["pending", "queued"], "{base}");
        queue.agents(&[(1, "working")]);
        let ahead = Ahead { queue, items: 2 };
        assert_eq!(ahead.queue.round(2)["base_ref"], base);

        ahead.test(1);
        assert_eq!(ahead.state(2), "starting", "{base}");
        let command = ahead.queue.board.tab_commands().pop().expect("a tab");
        let wanted = " item finalize prepare S-2 --id ";
        assert!(command.contains(wanted), "{base}: {command}");
        let transcript = ahead.start(2);
        assert!(
            transcript.contains("preparing S-2 ahead, on top of S-1 at "),
            "{base}: {transcript}"
        );
        assert_eq!(ahead.state(2), "preparing", "{base}");
        ahead.merge_the_one_before(2);
        ahead.report(2, "finish");
        assert_eq!(ahead.state(2), "ready", "{base}");

        ahead.finish(1);
        let transcript = ahead.turn(2);
        assert!(
            transcript.contains("S-2 was prepared ahead: merged and moved to Done"),
            "{base}: {transcript}"
        );
        assert_eq!(
            ahead.queue.states()[..2],
            ["completed", "completed"],
            "{base}"
        );
        assert_eq!(ahead.queue.status(2), "done", "{base}");
        assert_eq!(
            ahead.queue.events(2, "prepared_ahead_void"),
            [""; 0],
            "{base}"
        );
    }
}

/// Stand-ins for `rm`, which only do something else with the files of a checkout.
impl Ahead {
    fn path(&self, name: &str) -> PathBuf {
        self.queue.board.temp.path().join(name)
    }

    /// Deleting takes until the test calls [`Self::let_rm_go_on`]. Once it has begun, there is a
    /// file `rm-has-begun`.
    fn hold_rm(&self) {
        let dir = self.path("");
        let body = format!(
            r#"#!/bin/sh
cd '{dir}'
case "$*" in *.removed)
  touch rm-has-begun
  while [ ! -e rm-may-go-on ] && {test_runs}; do sleep 0.02; done ;;
esac
exec /bin/rm "$@"
"#,
            dir = dir.display(),
            test_runs = while_test_runs(&dir),
        );
        self.replace_rm(&body);
    }

    fn replace_rm(&self, body: &str) -> PathBuf {
        let bin = self.queue.board.bin();
        fs::create_dir_all(&bin).expect("create");
        write_script(bin.join("rm"), body);
        bin.join("rm")
    }

    fn let_rm_go_on(&self) {
        fs::write(self.path("rm-may-go-on"), "").expect("let it go on");
    }

    /// What the process prints that deletes what is left, to stdout and to stderr.
    fn clean_up(&self) -> (String, String) {
        let output = self.queue.board.run(&["item", "finalize", "clean-up"]);
        assert!(output.status.success(), "{output:?}");
        let [out, err] = [output.stdout, output.stderr].map(String::from_utf8);
        (out.expect("UTF-8"), err.expect("UTF-8"))
    }

    /// The files of a checkout that somebody could not delete to the end.
    fn leave(&self, name: &str) -> PathBuf {
        let left = self.path(name);
        fs::create_dir_all(left.join("target/debug")).expect("create");
        fs::write(left.join("target/debug/built"), "").expect("write");
        left
    }
}

/// To close a tab, Herdr ends every process in the session of its shell like this, only not as
/// fast.
fn close_like_herdr(shell: Child) {
    let session = Pid::from_child(&shell);
    let mut ps = with_git("ps");
    let list = succeeded(ps.args(["-A", "-o", "pid="]).output().expect("run ps"));
    let all = list.lines().filter_map(|pid| pid.trim().parse().ok());
    let its_own: Vec<Pid> = all
        .filter_map(Pid::from_raw)
        .filter(|pid| {
            // A kernel thread has session 0, and a process that has ended gives -1.
            // `rustix` asserts that a session it returns is a pid, which ends the test on a
            // host with kernel threads.
            // SAFETY: asking for the session of a process has no preconditions.
            let session_of = unsafe { libc::getsid(pid.as_raw_pid()) };
            session_of == session.as_raw_pid()
        })
        .collect();
    assert!(its_own.contains(&session), "{its_own:?}");
    for signal in [Signal::HUP, Signal::TERM, Signal::KILL] {
        for pid in &its_own {
            // It may have ended by now.
            let _ = kill_process(*pid, signal);
        }
    }
    // This closes the input of the shell.
    let ended = shell.wait_with_output().expect("wait");
    assert!(!ended.status.success(), "{ended:?}");
}

#[test]
fn a_checkout_is_deleted_also_if_the_tab_closes_in_which_that_has_begun() {
    let ahead = Ahead::preparing(2, "");
    let removed = PathBuf::from(format!("{}.removed", ahead.place(2).display()));
    ahead.hold_rm();

    // Its shell reads the next command from here, and stays until Herdr closes the tab.
    let mut shell = ahead.queue.board.shell("sh");
    shell
        .env("HERDR_PLUGIN_STATE_DIR", ahead.path("state"))
        .env("HERDR_PLUGIN_CONFIG_DIR", ahead.path("config"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null());
    // SAFETY: `setsid` may be called between fork and exec.
    unsafe { shell.pre_exec(|| Ok(setsid().map(|_| ())?)) };
    let shell = shell.spawn().expect("open the tab");
    let mut keys = shell.stdin.as_ref().expect("its input");
    let program = env!("CARGO_BIN_EXE_herdr-scrum");
    writeln!(keys, "'{program}' item finalize cancel S-1").expect("run the command");
    wait_until("it is being deleted", || {
        ahead.path("rm-has-begun").exists()
    });
    close_like_herdr(shell);

    assert!(removed.is_dir());
    ahead.let_rm_go_on();
    wait_until("nothing is left", || !removed.exists());
}

#[test]
fn a_sync_has_what_is_left_of_checkouts_deleted_without_waiting_for_that() {
    let ahead = Ahead::preparing(2, "");
    let in_use = ahead.place(2);
    let left = [
        "scrum-demo-s-2-ahead-7.removed",
        "scrum-demo-s-9-ahead-12.removed",
    ]
    .map(|name| ahead.leave(name));
    // Nobody has named these like that to have them deleted.
    let others = [
        "scrum-demo-s-2-ahead-8",
        "scrum-demo-s-2-ahead-x.removed",
        "mine.removed",
    ];
    let others = others.map(|name| ahead.leave(name));
    ahead.hold_rm();

    ahead.queue.board.ok(&["sync"]);
    wait_until("it is being deleted", || {
        ahead.path("rm-has-begun").exists()
    });
    // One process is enough for all of them.
    ahead.queue.board.ok(&["sync"]);
    assert_eq!(ahead.clean_up(), ("".to_string(), "".to_string()));
    assert!(left.iter().all(|left| left.is_dir()));

    ahead.let_rm_go_on();
    wait_until("nothing is left", || left.iter().all(|left| !left.exists()));
    assert!(others.iter().all(|other| other.join("target").is_dir()));
    assert_eq!(ahead.state(2), "preparing");
    assert!(in_use.join(".git").exists());
}

#[test]
fn what_cannot_be_deleted_is_left_alone_for_an_hour() {
    let ahead = Ahead::preparing(2, "");
    let left = ahead.leave("scrum-demo-s-2-ahead-7.removed");
    let rm = ahead.replace_rm("#!/bin/sh\nexit 1\n");
    let path = left.canonicalize().expect("its real path");
    let path = path.display();
    let failed = format!("{path}: some of it cannot be deleted\n");
    assert_eq!(ahead.clean_up(), ("".to_string(), failed));

    fs::remove_file(&rm).expect("delete the stand-in");
    assert_eq!(ahead.clean_up(), ("".to_string(), "".to_string()));
    assert!(left.join("target/debug/built").exists());

    let mark = File::options()
        .write(true)
        .open(left.join(".herdr-scrum-not-deleted"));
    let an_hour_ago = SystemTime::now() - Duration::from_secs(60 * 60 + 1);
    let mark = mark.expect("a mark").set_modified(an_hour_ago);
    mark.expect("make it older");
    let deleted = format!("{path}: deleted\n");
    assert_eq!(ahead.clean_up(), (deleted, "".to_string()));
    assert!(!left.exists());
}
