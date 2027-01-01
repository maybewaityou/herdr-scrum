//! The Merge Queue: a board merges one item at a time, and the next one follows by
//! itself, without a board that is open.

use std::fs;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

use crate::auto_review::{Board, succeeded};
use crate::common::{
    end_session, git, list_agents, open_workspace, record_worktree, track_workspaces, write_config,
};
use crate::unread_output::nobody;

pub const WORKTREE: &str = "[boards.demo]\nworkspace_mode = \"worktree\"\n";
pub const FINALIZE: &str = "[finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n";
pub const ACCEPT: &str = "[review]\nauto_done = true\n";

/// A board with items in Review, each of which has a commit in a Worktree of its own.
pub struct Queue {
    pub board: Board,
    items: usize,
}

impl Queue {
    /// `config` is about more than merging, which every one of them does.
    pub fn new(items: usize, config: &str) -> Self {
        let board = Board::with_an_item(&format!("{config}{FINALIZE}{WORKTREE}"));
        track_workspaces(&board.log);
        open_workspace(&board.herdr, &board.log, &board.project, "demo");
        let queue = Self { board, items };
        for at in 1..=items {
            let key = format!("S-{at}");
            if at > 1 {
                queue.board.ok(&["item", "new", &format!("item {at}")]);
                queue.board.ok(&["item", "move", &key, "ready"]);
            }
            let (checkout, branch) = (queue.checkout(at), format!("scrum/demo/s-{at}"));
            let path = checkout.to_str().expect("UTF-8");
            let add = ["worktree", "add", "--quiet", "-b", &branch, path, "main"];
            git(&queue.board.project, &add);
            let database = queue.board.temp.path().join("state/scrum.db");
            record_worktree(&database, "demo", &key, &checkout);
            queue.commit(at, &format!("work-{at}"));
            queue.board.ok(&["item", "move", &key, "in-progress"]);
            let (pane, agent) = (developer_pane(at), format!("dev-{at}"));
            let link = ["item", "link", &key, "--pane", &pane, "--agent", &agent];
            queue.board.ok(&link);
            queue.report(at);
        }
        queue.agents(&[]);
        queue
    }

    /// Accepted by a human one after the other.
    pub fn accepted(items: usize, config: &str) -> Self {
        let queue = Self::new(items, config);
        for at in 1..=items {
            queue.accept(at);
        }
        assert_eq!(queue.states()[0], "pending");
        assert_eq!(queue.states()[1..], vec!["queued"; items - 1]);
        queue.agents(&[(1, "working")]);
        queue
    }

    pub fn checkout(&self, at: usize) -> PathBuf {
        self.board.temp.path().join(format!("scrum-demo-s-{at}"))
    }

    pub fn commit(&self, at: usize, file: &str) -> String {
        let checkout = self.checkout(at);
        fs::write(checkout.join(file), "").expect("write");
        git(&checkout, &["add", "."]);
        git(&checkout, &["commit", "--quiet", "-m", file]);
        git(&checkout, &["rev-parse", "HEAD"])
    }

    pub fn report(&self, at: usize) -> String {
        let key = format!("S-{at}");
        let report = ["item", "move", &key, "review", "--summary", "it works"];
        self.board.ok(&report)
    }

    pub fn accept(&self, at: usize) -> String {
        self.board.ok(&["item", "move", &format!("S-{at}"), "done"])
    }

    /// Have a Reviewer approve an item, which is then accepted without a human.
    pub fn approve(&self, at: usize) -> String {
        let key = format!("S-{at}");
        self.board.ok(&["item", "review", "start", &key]);
        let token = self.token(&format!("review-demo-s-{at}"));
        let verdict = ["--verdict", "approved", "--note", "fine", "--token", &token];
        let finish = [&["item", "review", "finish", &key][..], &verdict].concat();
        self.board.ok(&finish)
    }

    /// The token in the last brief of an agent.
    pub fn token(&self, agent: &str) -> String {
        let brief = self.board.prompts(agent).pop().expect("a brief");
        let (_, token) = brief.rsplit_once(" --token ").expect("token");
        token.split_whitespace().next().expect("token").to_string()
    }

    /// What the Finalizer of an item reports.
    pub fn result(&self, at: usize, outcome: &str) -> Command {
        let token = self.token(&format!("finalize-demo-s-{at}"));
        let key = format!("S-{at}");
        let result = [
            "item", "finalize", outcome, &key, "--note", "said", "--token",
        ];
        self.board.command(&[&result[..], &[&token]].concat())
    }

    /// The Finalizer brings the item up to date, as it is told to, and is done with it.
    pub fn finish(&self, at: usize) -> String {
        git(&self.checkout(at), &["merge", "--quiet", "main"]);
        succeeded(self.result(at, "finish").output().expect("finish"))
    }

    pub fn round(&self, at: usize) -> Value {
        let show = ["item", "finalize", "show", &format!("S-{at}"), "--json"];
        let shown: Value = serde_json::from_str(&self.board.ok(&show)).expect("valid json");
        shown["current"].clone()
    }

    pub fn show(&self, at: usize) -> Value {
        let shown = self
            .board
            .ok(&["item", "show", &format!("S-{at}"), "--json"]);
        serde_json::from_str(&shown).expect("valid json")
    }

    pub fn status(&self, at: usize) -> String {
        let shown = self.show(at);
        shown["item"]["status"]
            .as_str()
            .expect("status")
            .to_string()
    }

    /// How the merge of each item stands.
    pub fn states(&self) -> Vec<String> {
        let state = |at| self.round(at)["state"].as_str().unwrap_or("-").to_string();
        (1..=self.items).map(state).collect()
    }

    pub fn events(&self, at: usize, kind: &str) -> Vec<String> {
        let shown = self.show(at);
        let events = shown["events"].as_array().expect("events").iter();
        let events = events.filter(|event| event["kind"] == kind);
        let note = |event: &Value| event["note"].as_str().unwrap_or_default().to_string();
        events.map(note).collect()
    }

    /// Which Finalizers were started so far.
    pub fn finalizers(&self) -> Vec<String> {
        let log = fs::read_to_string(&self.board.log).expect("log");
        let started = log
            .lines()
            .filter_map(|line| line.strip_prefix("agent start "));
        let names = started.filter_map(|line| line.split(' ').next());
        let names = names.filter_map(|name| name.strip_prefix("finalize-demo-"));
        names.map(str::to_uppercase).collect()
    }

    /// The items whose turn a tab was opened for.
    pub fn turns(&self) -> Vec<String> {
        let commands = self.board.tab_commands();
        let turns = commands.iter().filter_map(|command| {
            let (_, turn) = command.split_once(" item finalize continue ")?;
            turn.split(' ').next().map(String::from)
        });
        turns.collect()
    }

    /// What Herdr lists: the Developer Agents, and these Finalizers.
    pub fn agents(&self, finalizers: &[(usize, &str)]) {
        let mut agents: Vec<(String, String, &str)> = (1..=self.items)
            .map(|at| (format!("dev-{at}"), developer_pane(at), "idle"))
            .collect();
        for (at, status) in finalizers {
            let pane = self.round(*at)["pane_id"]
                .as_str()
                .expect("pane")
                .to_string();
            agents.push((format!("finalize-demo-s-{at}"), pane, status));
        }
        let agents: Vec<(&str, &str, &str)> = agents
            .iter()
            .map(|(name, pane, status)| (name.as_str(), pane.as_str(), *status))
            .collect();
        list_agents(&self.board.log, &agents);
    }

    /// Every process that may find out about something does so at the same time.
    pub fn everybody_syncs(&self) {
        let start = |args: &[&str]| {
            let mut command = self.board.command(args);
            command.stdout(Stdio::null()).spawn().expect("start a sync")
        };
        let all = ["sync", "--watch", "--all-boards", "--polls", "1"];
        let syncs = [&["sync"][..], &["sync"], &["sync"], &all, &all].map(start);
        for mut sync in syncs {
            assert!(sync.wait().expect("wait").success());
        }
    }
}

pub fn developer_pane(at: usize) -> String {
    format!("w1:p{at}0")
}

fn text(output: Output) -> String {
    let text = [output.stdout, output.stderr].concat();
    String::from_utf8(text).expect("UTF-8")
}

/// One is accepted by a human and one by Automatic Review.
#[test]
fn an_item_waits_until_the_one_before_it_is_merged() {
    let queue = Queue::new(2, ACCEPT);
    let started = queue.accept(1);
    assert!(started.contains("finalize started for S-1"), "{started}");
    let reviewed = queue.commit(2, "more");
    queue.approve(2);
    let transcript = succeeded(queue.board.run_tab());
    let waits = "S-2 is queued to be merged · 1 ahead";
    assert!(transcript.contains(waits), "{transcript}");
    assert_eq!(queue.states(), ["pending", "queued"]);
    assert_eq!(queue.show(2)["auto_review"]["step"], "accepting");

    // Nobody starts it before.
    queue.agents(&[(1, "working")]);
    queue.everybody_syncs();
    assert_eq!(
        (queue.finalizers(), queue.turns()),
        (vec!["S-1".into()], vec![])
    );

    let finished = queue.finish(1);
    let next = "S-2: its turn to be merged; starting a Finalizer from tab ";
    assert!(finished.contains(next), "{finished}");
    assert_eq!([queue.status(1), queue.status(2)], ["done", "review"]);
    assert_eq!(queue.turns(), ["S-2"]);
    // Others come by while the tab opens.
    queue.agents(&[]);
    queue.everybody_syncs();
    assert_eq!(queue.turns(), ["S-2"]);
    let transcript = succeeded(queue.board.run_tab());
    assert!(
        transcript.contains("finalize-demo-s-2 merges S-2"),
        "{transcript}"
    );
    assert_eq!(queue.finalizers(), ["S-1", "S-2"]);
    assert_eq!(queue.show(2)["auto_review"], Value::Null);
    assert_eq!(queue.round(2)["reviewed_commit"], reviewed);

    // S-1 is in the Base Branch by now, so one merge and one test are enough.
    let finished = queue.finish(2);
    assert!(finished.contains("S-2 merged and finalized"), "{finished}");
    assert_eq!(queue.finalizers(), ["S-1", "S-2"]);
    let files = git(&queue.board.project, &["ls-tree", "--name-only", "main"]);
    for file in ["work-1", "work-2", "more"] {
        assert!(files.contains(file), "{files}");
    }
    assert_eq!(queue.events(2, "auto_accepted").len(), 1);
    assert_eq!(queue.board.notifications(), "");
}

/// The tab for S-2 was opened just before `config.toml` became unreadable. It starts no
/// Finalizer with the default settings, says why and gives the turn back; once the file is
/// readable again, the next sync merges S-2.
#[test]
fn a_merge_tab_with_an_unreadable_config_gives_the_turn_back_until_it_is_fixed() {
    let queue = Queue::new(2, ACCEPT);
    let started = queue.accept(1);
    assert!(started.contains("finalize started for S-1"), "{started}");
    queue.approve(2);
    succeeded(queue.board.run_tab());
    queue.agents(&[(1, "working")]);
    let finished = queue.finish(1);
    assert!(
        finished.contains("S-2: its turn to be merged"),
        "{finished}"
    );
    assert_eq!(queue.turns(), ["S-2"]);

    let config = queue.board.temp.path().join("config/config.toml");
    let saved = fs::read_to_string(&config).expect("config");
    write_config(&queue.board.temp.path().join("config"), "broken = [");
    let transcript = succeeded(queue.board.run_tab());
    assert!(
        transcript.contains("config.toml cannot be read"),
        "{transcript}"
    );
    assert_eq!(
        queue.finalizers(),
        ["S-1"],
        "no Finalizer starts with default settings"
    );
    assert_eq!(queue.states(), ["completed", "queued"]);
    assert_eq!(queue.status(2), "review");

    write_config(&queue.board.temp.path().join("config"), &saved);
    queue.board.ok(&["sync"]);
    assert_eq!(
        queue.turns(),
        ["S-2", "S-2"],
        "the next sync takes the turn up again"
    );
    let transcript = succeeded(queue.board.run_tab());
    assert!(
        transcript.contains("finalize-demo-s-2 merges S-2"),
        "{transcript}"
    );
    assert_eq!(queue.finalizers(), ["S-1", "S-2"]);
    assert_eq!(queue.states(), ["completed", "pending"]);
}

/// Several people and processes accept at once.
#[test]
fn items_accepted_at_the_same_moment_have_one_finalizer() {
    let queue = Queue::new(4, ACCEPT);
    queue.approve(4);
    let accept = |at: usize| {
        let mut command = queue
            .board
            .command(&["item", "move", &format!("S-{at}"), "done"]);
        command.stdout(Stdio::null()).spawn().expect("accept")
    };
    let mut all = Vec::from([1, 2, 3].map(accept));
    let mut tab = queue.board.tab();
    all.push(tab.stdout(Stdio::null()).spawn().expect("the tab"));
    for mut process in all {
        assert!(process.wait().expect("wait").success());
    }

    let mut states = queue.states();
    states.sort();
    assert_eq!(states, ["pending", "queued", "queued", "queued"]);
    let mut ahead: Vec<i64> = (1..=4)
        .filter_map(|at| queue.round(at)["ahead"].as_i64())
        .collect();
    ahead.sort_unstable();
    assert_eq!(ahead, [1, 2, 3]);
    assert_eq!((queue.finalizers().len(), queue.turns().len()), (1, 0));

    // The order is that of the rounds, whoever has accepted the item.
    let mut rounds: Vec<(i64, usize)> = (1..=4)
        .map(|at| (queue.round(at)["id"].as_i64().expect("id"), at))
        .collect();
    rounds.sort_unstable();
    for (_, at) in &rounds {
        if queue.states()[at - 1] == "queued" {
            succeeded(queue.board.run_tab());
        }
        queue.finish(*at);
    }
    let order: Vec<String> = rounds.iter().map(|(_, at)| format!("S-{at}")).collect();
    assert_eq!(queue.finalizers(), order);
    assert_eq!(queue.states(), ["completed"; 4]);
}

#[test]
fn a_merge_that_fails_or_is_cancelled_lets_the_next_one_begin() {
    let queue = Queue::accepted(3, "");
    let failed = succeeded(queue.result(1, "fail").output().expect("fail"));
    assert!(failed.contains("S-2: its turn to be merged"), "{failed}");
    succeeded(queue.board.run_tab());
    assert_eq!(queue.states(), ["failed", "pending", "queued"]);

    let cancelled = queue.board.ok(&["item", "finalize", "cancel", "S-2"]);
    assert!(
        cancelled.contains("cancelled the pending finalize"),
        "{cancelled}"
    );
    assert!(
        cancelled.contains("S-3: its turn to be merged"),
        "{cancelled}"
    );
    succeeded(queue.board.run_tab());
    assert_eq!(queue.states(), ["failed", "cancelled", "pending"]);
    assert_eq!(queue.status(2), "review");
    assert_eq!(queue.turns(), ["S-2", "S-3"]);
}

/// What only a sync can see: the Finalizer has stopped, asks something or is gone.
#[test]
fn a_finalizer_that_waits_for_the_human_does_not_keep_the_others_waiting() {
    for status in ["done", "blocked", "gone"] {
        let queue = Queue::accepted(2, "");
        match status {
            "gone" => queue.agents(&[]),
            status => queue.agents(&[(1, status)]),
        }
        queue.board.age("item_finalize", "requested_at", 60);
        queue.board.age("item_finalize", "briefed_at", 60);
        queue.everybody_syncs();
        assert_eq!(queue.turns(), ["S-2"], "{status}");
        succeeded(queue.board.run_tab());
        let first = if status == "gone" {
            "cancelled"
        } else {
            "pending"
        };
        assert_eq!(queue.states(), [first, "pending"], "{status}");
        if status == "gone" {
            continue;
        }

        // It gets its answer. The merge checks whether the Base Branch has moved.
        queue.agents(&[(1, "working"), (2, "working")]);
        queue.finish(2);
        let early = queue.result(1, "finish").output().expect("finish");
        assert!(!early.status.success(), "{early:?}");
        assert!(text(early).contains("commits that scrum/demo/s-1 was not tested with"));
        queue.finish(1);
        assert_eq!(queue.states(), ["completed"; 2], "{status}");
    }
}

/// Older versions opened the workspace of the board in the Worktree of an item, and Herdr takes it
/// for that of the item.
#[test]
fn the_end_of_a_merge_leaves_the_workspace_of_the_board_open() {
    let queue = Queue::new(2, "");
    let Board { herdr, log, .. } = &queue.board;
    let shared = open_workspace(herdr, log, &queue.checkout(1), "demo · scrum");
    queue.accept(1);
    queue.accept(2);
    // It is not used any more either.
    assert_eq!(
        (shared.as_str(), &queue.round(1)["workspace_id"]),
        ("w2", &json!("w1"))
    );

    queue.finish(1);
    let log = fs::read_to_string(&queue.board.log).expect("log");
    assert!(!log.contains("workspace close"), "{log}");
    assert_eq!(queue.turns(), ["S-2"]);
}

/// Agents like to end their commands with `2>&1 | head`.
#[test]
fn a_merge_ends_the_same_when_nobody_reads_the_result() {
    for json in [&[][..], &["--json"]] {
        let queue = Queue::accepted(2, "");
        assert_eq!(queue.round(1)["workspace_id"], "w2");
        git(&queue.checkout(1), &["merge", "--quiet", "main"]);

        let mut finish = queue.result(1, "finish");
        finish.args(json).stdout(nobody()).stderr(nobody());
        let status = finish.status().expect("finish");

        assert!(status.success(), "{status}");
        assert_eq!(queue.status(1), "done");
        assert_eq!(queue.turns(), ["S-2"]);
        let log = fs::read_to_string(&queue.board.log).expect("log");
        assert!(log.contains("workspace close w2\n"), "{log}");
    }
}

/// The sandbox of a Finalizer may keep it from Herdr.
#[test]
fn the_next_sync_goes_on_where_a_result_could_not() {
    let queue = Queue::accepted(2, "");
    let mut failing = queue.result(1, "fail");
    let failing = failing.env("HERDR_BIN_PATH", "/usr/bin/false").output();
    let said = succeeded(failing.expect("fail"));
    assert!(
        said.contains("S-2: the next sync starts its Finalizer"),
        "{said}"
    );
    assert_eq!(queue.states(), ["failed", "queued"]);
    assert_eq!(queue.round(2)["ahead"], 0);

    // The event hook hears that the Finalizer is done.
    let event = json!({
        "event": "pane_agent_status_changed",
        "data": { "pane_id": queue.round(1)["pane_id"], "agent_status": "done" },
    });
    let mut hook = queue.board.command(&["agent-event"]);
    hook.env("HERDR_PLUGIN_EVENT_JSON", event.to_string());
    let said = succeeded(hook.output().expect("the hook"));
    assert!(said.contains("S-2: its turn to be merged"), "{said}");
    queue.everybody_syncs();
    assert_eq!(queue.turns(), ["S-2"]);
    succeeded(queue.board.run_tab());
    assert_eq!(queue.states(), ["failed", "pending"]);
}

#[test]
fn a_finalizer_that_does_not_start_lets_the_next_one_begin() {
    let queue = Queue::accepted(3, "");
    let state = PathBuf::from(format!("{}.state", queue.board.log.display()));
    queue.finish(1);
    let command = queue.board.tab_commands().pop().expect("a tab");
    fs::write(state.join("agents_broken"), "").expect("write");
    let transcript = text(queue.board.run_tab());
    assert!(transcript.contains("agent did not boot"), "{transcript}");
    fs::remove_file(state.join("agents_broken")).expect("remove");
    assert!(
        transcript.contains("S-3: its turn to be merged"),
        "{transcript}"
    );
    assert_eq!(queue.states(), ["completed", "failed", "queued"]);
    let news = queue.board.notifications();
    assert_eq!(news.lines().count(), 1, "{news}");
    assert!(
        news.contains("S-2") && news.contains("agent did not boot"),
        "{news}"
    );

    // A tab that comes too late does nothing.
    let late = text(queue.board.shell(&command).output().expect("run"));
    assert!(late.contains("S-2 is not being merged"), "{late}");
    assert_eq!(queue.finalizers(), ["S-1", "S-2"]);

    // Somebody closes the tab of S-3 before it has done anything.
    queue.board.age("item_finalize", "opened_at", 60);
    queue.everybody_syncs();
    assert_eq!(queue.states()[2], "queued", "a shell may take a while");
    queue.board.age("item_finalize", "opened_at", 60);
    queue.everybody_syncs();
    assert_eq!(queue.states()[2], "failed");
    assert_eq!(
        queue.events(3, "finalize_failed"),
        ["starting its Finalizer was interrupted"]
    );
}

#[test]
fn a_finalizer_that_waits_at_its_start_names_the_commands_in_the_tab() {
    let queue = Queue::accepted(2, "");
    let state = PathBuf::from(format!("{}.state", queue.board.log.display()));
    queue.finish(1);
    fs::write(state.join("agents_waiting"), "early").expect("write");
    let transcript = text(queue.board.run_tab());
    assert!(transcript.contains("`item focus S-2`"), "{transcript}");
    assert!(transcript.contains("`item move S-2 done`"), "{transcript}");
    assert!(!transcript.contains("(`f`"), "{transcript}");
    assert!(!transcript.contains("(`d`"), "{transcript}");
    assert_eq!(queue.round(2)["state"], "failed");
    let note = queue.round(2)["note"].as_str().expect("a note").to_string();
    assert!(note.contains("answer it (`f` on the board)"), "{note}");
    assert!(note.contains("accept the item again (`d`)"), "{note}");
}

/// Only what was reviewed is merged without a human (ADR 0003).
#[test]
fn an_item_accepted_without_a_human_is_not_merged_once_it_has_changed() {
    type Change = fn(&Queue);
    let changes: [(Change, &str); 3] = [
        (
            |queue| {
                queue.commit(2, "later");
            },
            "is not at the reviewed commit",
        ),
        (
            |queue| fs::write(queue.checkout(2).join("work-2"), "changed").expect("write"),
            "uncommitted changes",
        ),
        (
            |queue| {
                queue.board.ok(&["item", "new", "a blocker"]);
                queue.board.ok(&["item", "depend", "S-2", "--on", "S-4"]);
            },
            "S-4",
        ),
    ];
    for (change, reason) in changes {
        // It may also change while the tab opens.
        for early in [true, false] {
            let queue = Queue::new(3, ACCEPT);
            queue.accept(1);
            queue.approve(2);
            succeeded(queue.board.run_tab());
            queue.accept(3);
            assert_eq!(queue.states(), ["pending", "queued", "queued"]);
            if early {
                change(&queue);
            }
            queue.finish(1);
            if !early {
                assert_eq!(queue.turns(), ["S-2"]);
                change(&queue);
                succeeded(queue.board.run_tab());
            }

            assert_eq!(queue.turns().last().unwrap(), "S-3", "{reason}, {early}");
            succeeded(queue.board.run_tab());
            assert_eq!(queue.finalizers(), ["S-1", "S-3"], "{reason}, {early}");
            assert_eq!(queue.states()[1], "cancelled");
            assert_eq!(queue.status(2), "review");
            let review = queue.show(2)["auto_review"].clone();
            assert_eq!(review["stop_cause"], "not_accepted", "{review}");
            let news = queue.board.notifications();
            assert_eq!(news.lines().count(), 1, "{news}");
            assert!(
                news.contains("S-2 needs you") && news.contains(reason),
                "{news}"
            );
        }
    }
}

/// Nor is more than the human has accepted. Nobody tests it in vain, and they hear which commits are
/// new.
fn new_commits_keep_a_queued_item_from_being_merged(early: bool) {
    let queue = Queue::accepted(3, "");
    let change = || [queue.commit(2, "later"), queue.commit(2, "even-later")];
    let early_change = early.then(change);
    queue.finish(1);
    assert_eq!(queue.turns(), ["S-2"]);
    let new = early_change.unwrap_or_else(change);
    queue.board.run_tab();

    assert_eq!(queue.finalizers(), ["S-1"], "{early}");
    assert_eq!(queue.status(2), "review");
    assert_eq!(queue.turns(), ["S-2", "S-3"], "{early}");
    let news = queue.board.notifications();
    assert_eq!(news.lines().count(), 1, "{news}");
    for part in ["S-2 needs you", &new[0][..7], &new[1][..7], "even-later"] {
        assert!(news.contains(part), "{early}: {part} in {news}");
    }
    succeeded(queue.board.run_tab());
    queue.finish(3);

    // They have seen it by now.
    queue.accept(2);
    queue.finish(2);
    assert_eq!(queue.status(2), "done");
    let main = git(&queue.board.project, &["ls-tree", "--name-only", "main"]);
    assert!(main.contains("even-later"), "{main}");
}

#[test]
fn an_item_accepted_by_a_human_is_not_merged_with_commits_from_before_its_turn() {
    new_commits_keep_a_queued_item_from_being_merged(true);
}

/// The tab opens at that moment.
#[test]
fn an_item_accepted_by_a_human_is_not_merged_with_commits_from_its_turn() {
    new_commits_keep_a_queued_item_from_being_merged(false);
}

#[test]
fn a_queued_item_says_so_and_needs_nobody() {
    let queue = Queue::accepted(3, "");
    let place = "queued to be merged · 2 ahead";
    let shown = queue.board.ok(&["item", "show", "S-3"]);
    assert!(shown.contains(&format!("finalize:    {place}")), "{shown}");
    let shown = queue.board.ok(&["item", "finalize", "show", "S-3"]);
    assert!(shown.contains(place), "{shown}");
    assert_eq!(queue.show(3)["finalize"]["state"], "queued");
    assert_eq!(queue.show(3)["finalize"]["ahead"], 2);
    assert_eq!(queue.round(3)["ahead"], 2);
    assert_eq!(queue.round(1)["ahead"], Value::Null);

    let again = queue.board.fails(&["item", "move", "S-3", "done"]);
    assert!(again.contains("S-3 is already accepted"), "{again}");
    assert!(again.contains("`item finalize cancel S-3`"), "{again}");
    queue.board.fails(&["item", "finalize", "start", "S-3"]);
    queue.everybody_syncs();
    assert_eq!(queue.board.notifications(), "");
    let boards = queue.board.ok(&["boards", "--json"]);
    let boards: Value = serde_json::from_str(&boards).expect("valid json");
    assert_eq!(boards[0]["your_turn"], 0, "{boards}");

    let cancelled = queue.board.ok(&["item", "finalize", "cancel", "S-2"]);
    assert!(
        cancelled.contains("S-2 is out of the merge queue"),
        "{cancelled}"
    );
    assert_eq!(queue.states(), ["pending", "cancelled", "queued"]);
    assert_eq!(queue.status(2), "review");
    assert_eq!(queue.round(3)["ahead"], 1);
    // It can be accepted again, and is the last one then.
    let start = [
        "item", "finalize", "start", "S-2", "--agent", "codex", "--json",
    ];
    let queued: Value = serde_json::from_str(&queue.board.ok(&start)).expect("valid json");
    assert_eq!(queued["finalize"]["ahead"], 2);
    queue.finish(1);
    succeeded(queue.board.run_tab());
    queue.finish(3);
    succeeded(queue.board.run_tab());
    assert_eq!(queue.states(), ["completed", "pending", "completed"]);
    let log = fs::read_to_string(&queue.board.log).expect("log");
    let started = log
        .lines()
        .find(|line| line.starts_with("agent start finalize-demo-s-2 "));
    assert!(
        started.expect("S-2").contains("--kind codex"),
        "{started:?}"
    );
}

/// Cancelling a review keeps an item that Automatic Review has accepted, but does not take
/// back what a human has accepted.
#[test]
fn cancelling_the_review_of_a_queued_item_depends_on_who_accepted_it() {
    let queue = Queue::new(4, ACCEPT);
    let cancel = |at: usize| {
        [
            "item",
            "review",
            "cancel",
            ["S-1", "S-2", "S-3", "S-4"][at - 1],
        ]
    };
    queue.accept(1);
    // Without a review, and with an approval that the human was faster than.
    queue.accept(2);
    queue.approve(3);
    queue.accept(3);
    queue.approve(4);
    succeeded(queue.board.run_tab());
    assert_eq!(queue.states(), ["pending", "queued", "queued", "queued"]);
    assert_ne!(queue.show(3)["auto_review"]["step"], "accepting");
    assert_eq!(queue.show(4)["auto_review"]["step"], "accepting");

    for at in [2, 3] {
        let before = queue.round(at);
        let refused = queue.board.fails(&cancel(at));
        let why = format!(
            "S-{at} is already accepted and waits to be merged (queued to be merged · {} ahead); \
             `item finalize cancel S-{at}` takes it out of the merge queue",
            at - 1
        );
        assert!(refused.contains(&why), "{refused}");
        assert_eq!(queue.round(at), before);
    }
    let kept = queue.board.ok(&cancel(4));
    assert!(kept.contains("not accepted automatically"), "{kept}");
    assert_eq!(queue.states(), ["pending", "queued", "queued", "cancelled"]);
    assert_eq!(queue.status(4), "review");

    // There is no review to cancel, and no place in the queue either.
    queue.board.ok(&["item", "finalize", "cancel", "S-2"]);
    for at in [1, 2, 4] {
        let refused = queue.board.fails(&cancel(at));
        let why = format!("item S-{at} has no pending review");
        assert!(refused.contains(&why), "{refused}");
    }
    assert_eq!(
        queue.states(),
        ["pending", "cancelled", "queued", "cancelled"]
    );
}

#[test]
fn a_queued_item_leaves_the_queue_with_whatever_happens_to_it() {
    let queue = Queue::accepted(5, "");
    queue
        .board
        .ok(&["item", "rework", "S-2", "a test is missing"]);
    queue.report(3);
    queue.board.ok(&["item", "archive", "S-4"]);
    queue.board.ok(&["item", "move", "S-5", "done", "--force"]);
    assert_eq!(
        queue.states(),
        [
            "pending",
            "cancelled",
            "cancelled",
            "cancelled",
            "cancelled"
        ]
    );
    assert_eq!(queue.status(2), "in_progress");
    assert_eq!(queue.status(3), "review");
    assert_eq!(queue.status(5), "done");
    let finished = queue.finish(1);
    assert!(!finished.contains("its turn"), "{finished}");
    assert_eq!(queue.finalizers(), ["S-1"]);
}

/// An item goes back to its agent while its Finalizer is at work: the next one follows.
#[test]
fn an_item_that_is_returned_while_it_is_merged_makes_room() {
    let queue = Queue::accepted(2, "");
    queue.agents(&[(1, "done")]);
    queue.board.age("item_finalize", "briefed_at", 60);
    // Nobody else has looked since it stopped.
    queue.board.ok(&["item", "move", "S-1", "in-progress"]);
    assert_eq!(queue.turns(), ["S-2"]);
    assert_eq!(queue.states()[0], "cancelled");
}

#[test]
fn two_boards_merge_at_the_same_time() {
    let queue = Queue::accepted(2, "");
    let other = queue.board.temp.path().join("other");
    fs::create_dir_all(&other).expect("other");
    crate::common::git_init(&other);
    let there = |args: &[&str]| {
        let mut command = queue.board.command(args);
        succeeded(command.current_dir(&other).output().expect("run"))
    };
    there(&["item", "new", "elsewhere"]);
    for status in ["ready", "in-progress", "review"] {
        there(&["item", "move", "S-1", status]);
    }
    let checkout = queue.board.temp.path().join("scrum-other-s-1");
    let path = checkout.to_str().expect("UTF-8");
    let branch = "scrum/other/s-1";
    git(&other, &["worktree", "add", "--quiet", "-b", branch, path]);
    let database = queue.board.temp.path().join("state/scrum.db");
    record_worktree(&database, "other", "S-1", &checkout);
    let state = PathBuf::from(format!("{}.state", queue.board.log.display()));
    fs::write(state.join("worktree_path"), path).expect("write");
    fs::write(state.join("worktree_branch"), branch).expect("write");

    let started = there(&["item", "move", "S-1", "done"]);
    assert!(started.contains("finalize started for S-1"), "{started}");
    assert!(
        started.contains(&format!("branch:    {branch}")),
        "{started}"
    );
    assert_eq!(queue.states(), ["pending", "queued"]);
}

/// Without a branch there is nothing to merge, and nothing to wait for.
#[test]
fn items_without_a_branch_do_not_queue() {
    let board = Board::new(FINALIZE);
    board.ok(&["item", "new", "another"]);
    for status in ["ready", "in-progress"] {
        board.ok(&["item", "move", "S-2", status]);
    }
    board.ok(&["item", "link", "S-2", "--pane", "w1:p7", "--agent", "dev-2"]);
    for key in ["S-1", "S-2"] {
        board.ok(&["item", "move", key, "review"]);
        let started = board.ok(&["item", "move", key, "done"]);
        assert!(
            started.contains(&format!("finalize started for {key}")),
            "{started}"
        );
    }
}

/// The Herdr session of S-1 and S-3, in which all items are accepted.
const WORK: &str = "work.sock";
/// That of S-2.
const PLAY: &str = "play.sock";
/// One that has no item.
const REST: &str = "rest.sock";

impl Queue {
    /// S-1 to S-3 are accepted, and S-2 is in another Herdr session than the others.
    fn in_two_sessions() -> Self {
        let queue = Self::new(3, "");
        for (at, session) in [(1, WORK), (2, PLAY), (3, WORK)] {
            let (key, pane) = (format!("S-{at}"), developer_pane(at));
            let link = ["item", "link", &key, "--pane", &pane, "--agent"];
            queue.run_in(session, &[&link[..], &[&format!("dev-{at}")]].concat());
            queue.run_in(WORK, &["item", "move", &key, "done"]);
        }
        assert_eq!(queue.states(), ["pending", "queued", "queued"]);
        queue
    }

    fn socket(&self, session: &str) -> PathBuf {
        self.board.temp.path().join(session)
    }

    /// The session exists until this is dropped.
    fn open(&self, session: &str) -> UnixListener {
        UnixListener::bind(self.socket(session)).expect("listen")
    }

    fn run_in(&self, session: &str, args: &[&str]) -> String {
        self.finish_in(session, self.board.command(args))
    }

    fn finish_in(&self, session: &str, mut command: Command) -> String {
        let command = command.env("HERDR_SOCKET_PATH", self.socket(session));
        succeeded(command.output().expect("run"))
    }
}

/// S-2 is in another Herdr session, whose tabs nobody can open from here.
#[test]
fn an_item_is_merged_in_the_herdr_session_that_it_is_in() {
    let queue = Queue::in_two_sessions();
    let (_work, playing) = (queue.open(WORK), queue.open(PLAY));
    queue.run_in(WORK, &["item", "finalize", "cancel", "S-1"]);
    queue.run_in(WORK, &["sync"]);
    assert_eq!(queue.turns(), Vec::<String>::new(), "S-2 is before S-3");
    let said = queue.run_in(PLAY, &["sync"]);
    assert!(said.contains("S-2: its turn to be merged"), "{said}");
    queue.finish_in(PLAY, queue.board.tab());
    assert_eq!(queue.states(), ["cancelled", "pending", "queued"]);
    queue.run_in(WORK, &["sync"]);
    assert_eq!(queue.turns(), ["S-2"]);

    // That session ends, and its Finalizer with it. It could also be an update of Herdr, so
    // S-3 waits for a while.
    end_session(playing);
    queue.board.age("item_finalize", "requested_at", 60);
    for _ in 0..2 {
        queue.run_in(WORK, &["sync"]);
        assert_eq!(queue.states(), ["cancelled", "pending", "queued"]);
        assert_eq!(queue.turns(), ["S-2"]);
        queue.board.age("unreachable_session", "since", 60);
    }
    assert_eq!(queue.board.notifications(), "");
    let said = queue.run_in(WORK, &["sync"]);
    assert!(
        said.contains("S-2: finalize aborted (finalizer exited)"),
        "{said}"
    );
    assert!(said.contains("S-3: its turn to be merged"), "{said}");
    assert_eq!(queue.states()[1], "cancelled");
    assert_eq!(queue.events(2, "finalize_aborted").len(), 1);
    assert_eq!(queue.events(2, "finalize_stopped").len(), 0);
    let news = queue.board.notifications();
    assert_eq!(news.lines().count(), 1, "{news}");
}

/// Nobody else would merge S-2, and two sessions find that out at the same moment.
#[test]
fn an_item_whose_herdr_session_has_ended_is_merged_by_another_one() {
    let queue = Queue::in_two_sessions();
    let (_work, playing, _rest) = (queue.open(WORK), queue.open(PLAY), queue.open(REST));
    queue.run_in(WORK, &["item", "finalize", "cancel", "S-1"]);
    queue.run_in(REST, &["sync"]);
    assert_eq!(queue.turns(), Vec::<String>::new());

    end_session(playing);
    let syncs = [WORK, REST, WORK, REST, WORK, REST].map(|session| {
        let mut sync = queue.board.command(&["sync"]);
        sync.env("HERDR_SOCKET_PATH", queue.socket(session));
        let sync = sync.stdout(Stdio::piped()).stderr(Stdio::piped());
        (session, sync.spawn().expect("start a sync"))
    });
    let said = syncs.map(|(session, sync)| {
        let said = succeeded(sync.wait_with_output().expect("wait"));
        (session, said)
    });
    assert_eq!(
        queue.turns(),
        ["S-2"],
        "before S-3, and only once: {said:?}"
    );
    let first = said
        .iter()
        .find(|(_, said)| said.contains("S-2: its turn to be merged"));
    let (here, _) = first.expect("one of them says so");
    queue.finish_in(here, queue.board.tab());
    assert_eq!(queue.states(), ["cancelled", "pending", "queued"]);
    assert_eq!(queue.finalizers(), ["S-1", "S-2"]);

    // It is like any other merge from here on.
    queue.agents(&[(2, "working")]);
    for session in [WORK, REST] {
        queue.run_in(session, &["sync"]);
    }
    assert_eq!(queue.states(), ["cancelled", "pending", "queued"]);
    git(&queue.checkout(2), &["merge", "--quiet", "main"]);
    let finished = queue.finish_in(here, queue.result(2, "finish"));
    assert!(finished.contains("S-2 merged and finalized"), "{finished}");
    assert_eq!(queue.status(2), "done");
    queue.run_in(WORK, &["sync"]);
    assert_eq!(queue.turns(), ["S-2", "S-3"]);
    assert_eq!(queue.board.notifications(), "");
}

/// A session in which nothing happens starts nothing.
#[test]
fn an_item_of_another_session_does_not_keep_the_others_waiting_forever() {
    let queue = Queue::in_two_sessions();
    let _playing = queue.open(PLAY);
    queue.run_in(WORK, &["item", "finalize", "cancel", "S-1"]);
    queue.board.age("item_finalize", "due_at", 60);
    queue.run_in(WORK, &["sync"]);
    assert_eq!(queue.turns(), Vec::<String>::new());
    queue.board.age("item_finalize", "due_at", 60);
    queue.run_in(WORK, &["sync"]);
    assert_eq!(queue.turns(), ["S-3"]);
    assert_eq!(queue.states()[1], "queued", "its turn is still to come");
}
