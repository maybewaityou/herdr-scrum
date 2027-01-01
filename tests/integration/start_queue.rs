//! The Start Queue: a human says what is to be done, and the agents start once that is
//! possible, without a board that is open.

use std::fs;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

use crate::auto_review::{Board, succeeded};
use crate::common::{end_session, git, open_workspace, track_workspaces, write_config};
use crate::test_hub::TestHub;

pub const WORKTREE: &str = "[boards.demo]\nworkspace_mode = \"worktree\"\n";
pub const FINALIZE: &str = "[finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n";
pub const ONE: &str = "[wip_limits]\nin_progress = 1\n";
const TWO: &str = "[wip_limits]\nin_progress = 2\n";

/// A board with items in Ready. The fake `herdr` gives each a Worktree of its own.
pub struct Queue {
    pub board: Board,
    items: usize,
}

impl Queue {
    pub fn new(items: usize, config: &str) -> Self {
        let board = Board::with_an_item(&format!("{config}{WORKTREE}"));
        track_workspaces(&board.log);
        open_workspace(&board.herdr, &board.log, &board.project, "demo");
        for at in 2..=items {
            board.ok(&["item", "new", &format!("item {at}")]);
            board.ok(&["item", "move", &format!("S-{at}"), "ready"]);
        }
        Self { board, items }
    }

    fn state(&self) -> PathBuf {
        state(&self.board)
    }

    pub fn depends(&self, at: usize, on: usize) {
        let (key, on) = (format!("S-{at}"), format!("S-{on}"));
        self.board.ok(&["item", "depend", &key, "--on", &on]);
    }

    /// `item start --queue` with these items.
    pub fn queue(&self, items: &[usize]) -> String {
        let keys: Vec<String> = items.iter().map(|at| format!("S-{at}")).collect();
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        let start = [&["item", "start"][..], &keys, &["--queue"]].concat();
        self.board.ok(&start)
    }

    fn unqueue(&self, at: usize) -> String {
        self.board.ok(&["item", "unqueue", &format!("S-{at}")])
    }

    pub fn moved(&self, at: usize, status: &str) -> String {
        self.board
            .ok(&["item", "move", &format!("S-{at}"), status, "--force"])
    }

    /// Where the branch of an item is checked out.
    pub fn checkout(&self, at: usize) -> PathBuf {
        let list = git(&self.board.project, &["worktree", "list", "--porcelain"]);
        let branch = format!("branch refs/heads/scrum/demo/s-{at}");
        let found = list.split("\n\n").find(|entry| entry.ends_with(&branch));
        let found = found.unwrap_or_else(|| panic!("{branch}: {list}"));
        let path = found
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("worktree "));
        PathBuf::from(path.expect("its path"))
    }

    pub fn show(&self, at: usize) -> Value {
        self.json(&["item", "show", &format!("S-{at}"), "--json"])
    }

    pub fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.board.ok(args)).expect("valid json")
    }

    pub fn statuses(&self) -> Vec<String> {
        let status = |at| {
            let shown = self.show(at);
            let status = shown["item"]["status"].as_str().expect("status");
            status.to_string()
        };
        (1..=self.items).map(status).collect()
    }

    pub fn events(&self, at: usize, kind: &str) -> Vec<String> {
        let shown = self.show(at);
        let events = shown["events"].as_array().expect("events").iter();
        let events = events.filter(|event| event["kind"] == kind);
        let note = |event: &Value| event["note"].as_str().unwrap_or_default().to_string();
        events.map(note).collect()
    }

    /// The items whose agents were started so far.
    pub fn started(&self) -> Vec<String> {
        let log = fs::read_to_string(&self.board.log).unwrap_or_default();
        let started = log
            .lines()
            .filter_map(|line| line.strip_prefix("agent start "));
        let names = started.filter_map(|line| line.split(' ').next());
        let names = names.filter_map(|name| name.strip_prefix("scrum-demo-"));
        names.map(str::to_uppercase).collect()
    }

    /// The items whose turn a tab was opened for.
    pub fn turns(&self) -> Vec<String> {
        let commands = self.board.tab_commands();
        let turns = commands.iter().filter_map(|command| {
            let (_, turn) = command.split_once(" item start-queued ")?;
            turn.split(' ').next().map(String::from)
        });
        turns.collect()
    }

    /// The items that need the human.
    pub fn your_turns(&self) -> i64 {
        let boards = self.json(&["boards", "--json"]);
        boards[0]["your_turn"].as_i64().expect("your_turn")
    }

    /// Every process that may find out about something does so at the same time.
    pub fn everybody_syncs(&self) {
        let start = |args: &[&str]| {
            let mut command = self.board.command(args);
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
            command.spawn().expect("start a sync")
        };
        let all = ["sync", "--watch", "--all-boards", "--polls", "1"];
        let syncs = [&["sync"][..], &["sync"], &["sync"], &all, &all].map(start);
        for sync in syncs {
            succeeded(sync.wait_with_output().expect("wait"));
        }
    }
}

fn state(board: &Board) -> PathBuf {
    PathBuf::from(format!("{}.state", board.log.display()))
}

fn text(output: Output) -> String {
    let text = [output.stdout, output.stderr].concat();
    String::from_utf8(text).expect("UTF-8")
}

/// S-2 waits for room. While `config.toml` cannot be read, a move that makes room and a sync
/// start nothing; once the file is readable again, the next sync starts it.
#[test]
fn an_unreadable_config_pauses_the_start_queue_until_it_is_fixed() {
    let queue = Queue::new(2, ONE);
    queue.queue(&[1, 2]);
    assert_eq!(queue.started(), ["S-1"]);
    assert_eq!(queue.statuses(), ["in_progress", "ready"]);

    write_config(&queue.board.temp.path().join("config"), "broken = [");
    let output = queue.board.run(&["item", "move", "S-1", "review"]);
    assert!(output.status.success(), "{output:?}");
    let output = queue.board.run(&["sync"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        queue.turns(),
        Vec::<String>::new(),
        "no tab starts S-2 without readable settings"
    );
    assert_eq!(queue.statuses(), ["review", "ready"]);

    queue.board.configure(&format!("{ONE}{WORKTREE}"));
    queue.board.ok(&["sync"]);
    assert_eq!(queue.turns(), ["S-2"]);
}

/// The tab for S-2 was opened just before `config.toml` became unreadable. It starts nothing
/// with the default settings, says why and gives the place back; once the file is readable
/// again, the next sync starts S-2.
#[test]
fn a_start_tab_with_an_unreadable_config_gives_the_place_back_until_it_is_fixed() {
    let queue = Queue::new(2, ONE);
    queue.queue(&[1, 2]);
    assert_eq!(queue.started(), ["S-1"]);
    queue.board.ok(&["item", "move", "S-1", "review"]);
    assert_eq!(queue.turns(), ["S-2"]);
    assert!(!queue.show(2)["queued_start"]["starting_since"].is_null());

    let config = queue.board.temp.path().join("config/config.toml");
    let saved = fs::read_to_string(&config).expect("config");
    write_config(&queue.board.temp.path().join("config"), "broken = [");
    let transcript = succeeded(queue.board.run_tab());
    assert!(
        transcript.contains("config.toml cannot be read"),
        "{transcript}"
    );
    assert_eq!(
        queue.started(),
        ["S-1"],
        "no agent starts with default settings"
    );
    assert_eq!(queue.statuses(), ["review", "ready"]);
    assert!(
        queue.show(2)["queued_start"]["starting_since"].is_null(),
        "the place is given back"
    );

    write_config(&queue.board.temp.path().join("config"), &saved);
    queue.board.ok(&["sync"]);
    assert_eq!(
        queue.turns(),
        ["S-2", "S-2"],
        "the next sync starts it again"
    );
    let transcript = succeeded(queue.board.run_tab());
    assert!(transcript.contains("works on S-2"), "{transcript}");
    assert_eq!(queue.statuses(), ["review", "in_progress"]);
}

/// S-2 builds on S-1. S-3 is Ready as well, but nobody has asked for it.
#[test]
fn an_item_starts_by_itself_once_what_it_builds_on_is_done() {
    let queue = Queue::new(3, FINALIZE);
    queue.depends(2, 1);
    let said = queue.queue(&[1, 2]);
    assert!(
        said.contains("S-2: queued to start · waits for S-1"),
        "{said}"
    );
    assert!(said.contains("item unqueue"), "{said}");
    assert_eq!(queue.started(), ["S-1"]);

    // S-1 is written, reported and accepted. S-2 waits until it is merged.
    let checkout = queue.checkout(1);
    fs::write(checkout.join("from-s-1"), "").expect("write");
    git(&checkout, &["add", "."]);
    git(&checkout, &["commit", "--quiet", "-m", "S-1"]);
    queue.board.report();
    queue.board.ok(&["item", "move", "S-1", "done"]);
    queue.everybody_syncs();
    assert_eq!(queue.statuses(), ["review", "ready", "ready"]);
    assert_eq!(queue.turns(), Vec::<String>::new());

    let brief = queue.board.prompts("finalize-demo-s-1").pop();
    let brief = brief.expect("a brief");
    let (_, token) = brief.rsplit_once(" --token ").expect("token");
    let token = token.split_whitespace().next().expect("token");
    let finish = ["item", "finalize", "finish", "S-1", "--token", token];
    let finished = queue.board.ok(&finish);
    let next = "S-2: its turn to be started; starting it from tab ";
    let (_, tab) = finished.split_once(next).expect(&finished);
    let tab = tab.lines().next().expect("a tab");
    // Others come by while the tab opens.
    queue.everybody_syncs();
    assert_eq!(queue.turns(), ["S-2"]);

    let command = queue.board.tab_commands().pop().expect("a tab");
    let transcript = succeeded(queue.board.run_tab());
    assert!(transcript.contains("works on S-2"), "{transcript}");
    assert_eq!(queue.statuses(), ["done", "in_progress", "ready"]);
    let checkout = queue.checkout(2);
    assert!(checkout.join("from-s-1").exists(), "{}", checkout.display());
    assert_eq!(queue.show(2)["queued_start"], Value::Null);
    assert_eq!(queue.board.prompts("scrum-demo-s-2").len(), 1);

    // The tab has done its work, and nobody does it again.
    let closed = || queue.board.closed().lines().filter(|it| *it == tab).count();
    assert_eq!(closed(), 0);
    queue.board.ok(&["sync"]);
    assert_eq!(closed(), 1, "{tab}: {}", queue.board.closed());
    let again = text(queue.board.shell(&command).output().expect("run"));
    assert!(
        again.contains("S-2 is not to be started any more"),
        "{again}"
    );
    queue.everybody_syncs();
    assert_eq!(queue.started(), ["S-1", "S-2"]);
    assert_eq!(queue.board.notifications(), "");
}

#[test]
fn only_so_many_items_are_in_progress_and_the_first_in_the_queue_comes_first() {
    let queue = Queue::new(5, TWO);
    // The order is that of the command.
    let said = queue.queue(&[2, 1, 4, 3]);
    let next = "S-4: queued to start · next once In Progress has room";
    assert!(said.contains(next), "{said}");
    let last = "S-3: queued to start · waits for room, 1 ahead";
    assert!(said.contains(last), "{said}");
    let in_progress = || {
        let statuses = queue.statuses();
        statuses.iter().filter(|it| *it == "in_progress").count()
    };
    assert_eq!(in_progress(), 2);
    queue.everybody_syncs();
    assert_eq!(queue.turns(), Vec::<String>::new());

    let said = queue.board.ok(&["item", "move", "S-1", "review"]);
    assert!(said.contains("S-4: its turn to be started"), "{said}");
    // S-4 has the place before it is In Progress.
    queue.everybody_syncs();
    assert_eq!(queue.turns(), ["S-4"]);
    succeeded(queue.board.run_tab());
    assert_eq!(in_progress(), 2);

    // Two places at once, and a third item that nobody has asked for.
    queue.moved(2, "review");
    queue.moved(4, "blocked");
    queue.everybody_syncs();
    assert_eq!(queue.turns(), ["S-4", "S-3"]);
    succeeded(queue.board.run_tab());
    queue.everybody_syncs();
    assert_eq!(
        queue.statuses(),
        ["review", "review", "in_progress", "blocked", "ready"]
    );
    assert_eq!(queue.started().len(), 4);
}

/// This computer is `mac`. Three items of `mini` are In Progress, which is more than may be
/// there and here.
#[test]
fn what_another_machine_works_on_takes_up_no_room_here() {
    let hub = TestHub::start();
    let queue = Queue::new(7, &format!("{ONE}[wip_limits.machines]\nmini = 2\n"));
    let ok = |args: &[&str]| queue.board.ok(args);
    ok(&["hub", "connect", &hub.first_code("mac")]);
    ok(&["hub", "invite", "mini"]);
    for (at, machine) in [(1, "mini"), (2, "mini"), (3, "mini"), (4, "mac")] {
        ok(&["item", "edit", &format!("S-{at}"), "--machine", machine]);
    }
    let move_there = |at: usize| {
        let key = format!("S-{at}");
        let args = ["item", "move", &key, "in-progress"];
        text(queue.board.command(&args).output().expect("move"))
    };
    for at in [1, 2] {
        let said = move_there(at);
        assert!(!said.contains("WIP limit"), "{said}");
    }
    let said = move_there(3);
    let warning = "In Progress has 3 item(s) on mini; the WIP limit there is 2";
    assert!(said.contains(warning), "{said}");

    // Everybody wants the one place here at the same time.
    let start = |at: usize| {
        let mut command = queue
            .board
            .command(&["item", "start", &format!("S-{at}"), "--queue"]);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        command.spawn().expect("start")
    };
    for started in [4, 5, 6, 7].map(start) {
        succeeded(started.wait_with_output().expect("wait"));
    }
    let here = || {
        let statuses = queue.statuses().split_off(3);
        let at_work = statuses.iter().filter(|it| *it == "in_progress").count();
        (at_work, queue.started().len())
    };
    assert_eq!(here(), (1, 1));
    queue.everybody_syncs();
    assert_eq!(queue.turns(), Vec::<String>::new(), "no room");

    // The next one starts as soon as that one is finished, whatever `mini` does.
    let first = queue.started().remove(0);
    ok(&["item", "move", &first, "review"]);
    queue.everybody_syncs();
    assert_eq!(queue.turns().len(), 1);
    succeeded(queue.board.run_tab());
    assert_eq!(here(), (1, 2));
}

/// S-2 waits for S-1, which nobody works on.
#[test]
fn an_item_that_waits_for_another_lets_later_ones_pass() {
    let queue = Queue::new(4, ONE);
    queue.depends(2, 1);
    queue.queue(&[3]);
    let said = queue.queue(&[2, 4]);
    assert!(
        said.contains("S-2: queued to start · waits for S-1"),
        "{said}"
    );
    queue.moved(3, "review");
    assert_eq!(queue.turns(), ["S-4"]);
    succeeded(queue.board.run_tab());
    assert_eq!(
        queue.statuses(),
        ["ready", "ready", "review", "in_progress"]
    );

    // Once S-1 is Done, S-2 only waits for room.
    for status in ["in-progress", "review", "done"] {
        queue.moved(1, status);
    }
    queue.everybody_syncs();
    assert_eq!(queue.turns(), ["S-4"]);
    assert_eq!(queue.show(2)["queued_start"]["waits_for"], json!([]));
    queue.moved(4, "review");
    assert_eq!(queue.turns(), ["S-4", "S-2"]);
}

#[test]
fn a_queued_item_says_so_and_needs_nobody() {
    let queue = Queue::new(3, ONE);
    queue.depends(3, 2);
    let start = ["item", "start", "S-1", "S-2", "S-3", "--queue", "--json"];
    let started = queue.json(&[&start[..], &["--agent", "codex"]].concat());
    assert_eq!(started[0]["key"], "S-1");
    assert_eq!(started[0]["agent_name"], "scrum-demo-s-1");
    assert_eq!(started[1]["key"], "S-2");
    assert_eq!(started[1]["queued_start"]["waits_for"], json!([]));
    assert_eq!(started[2]["queued_start"]["waits_for"], json!(["S-2"]));

    let shown = queue.board.ok(&["item", "show", "S-3"]);
    let line = shown
        .lines()
        .find(|line| line.trim_start().starts_with("start:"));
    let line = line.unwrap_or_else(|| panic!("{shown}"));
    assert!(
        line.ends_with("queued to start · waits for S-2 (codex)"),
        "{line}"
    );
    let queued = queue.show(2)["queued_start"].clone();
    assert_eq!(
        (&queued["agent"], &queued["ahead"]),
        (&json!("codex"), &json!(0))
    );
    assert_eq!(queued["starting_since"], Value::Null);
    assert_eq!(queue.show(1)["queued_start"], Value::Null);
    assert_eq!(
        queue.events(2, "start_queued"),
        ["waits until In Progress has room"]
    );
    assert_eq!(queue.events(3, "start_queued"), ["waits for S-2"]);
    queue.everybody_syncs();
    assert_eq!(
        (queue.your_turns(), queue.board.notifications()),
        (0, String::new())
    );

    // It is not queued twice, and nothing else is then.
    let again = queue
        .board
        .fails(&["item", "start", "S-2", "S-3", "--queue"]);
    assert!(again.contains("`item unqueue S-2`"), "{again}");
    assert!(again.contains("`item unqueue S-3`"), "{again}");

    let left = queue.unqueue(2);
    assert!(
        left.contains("S-2 is out of the start queue; it stays Ready"),
        "{left}"
    );
    // One is enough for that. Only the board leaves it out and queues the others.
    let again = queue
        .board
        .fails(&["item", "start", "S-2", "S-3", "--queue"]);
    assert!(again.contains("`item unqueue S-3`"), "{again}");
    assert!(!again.contains("`item unqueue S-2`"), "{again}");
    assert_eq!(queue.show(2)["queued_start"], Value::Null);
    let left = queue.json(&["item", "unqueue", "S-3", "--json"]);
    assert_eq!(left, json!([{ "key": "S-3", "was_starting": false }]));
    let nothing = queue.board.fails(&["item", "unqueue", "S-3"]);
    assert!(
        nothing.contains("S-3 is not in the start queue"),
        "{nothing}"
    );
    queue.moved(1, "review");
    queue.everybody_syncs();
    assert_eq!(queue.statuses(), ["review", "ready", "ready"]);
    assert_eq!(queue.turns(), Vec::<String>::new());
    assert_eq!(queue.board.notifications().matches("S-2").count(), 0);

    // The agent is the one that was chosen, also from a tab.
    queue.moved(1, "in-progress");
    queue
        .board
        .ok(&["item", "start", "S-2", "--queue", "--agent", "gemini"]);
    queue.moved(1, "review");
    succeeded(queue.board.run_tab());
    let log = fs::read_to_string(&queue.board.log).expect("log");
    let started = log
        .lines()
        .find(|line| line.starts_with("agent start scrum-demo-s-2 "));
    assert!(
        started.expect("S-2").contains("--kind gemini"),
        "{started:?}"
    );
}

#[test]
fn the_list_says_which_items_are_in_the_queue() {
    let queue = Queue::new(5, ONE);
    queue
        .board
        .ok(&["item", "edit", "S-2", "--title", "登录超时"]);
    let edit = ["item", "edit", "S-3", "--title", "支付 api 重试", "--kind"];
    queue.board.ok(&[&edit[..], &["improvement"]].concat());
    queue.depends(4, 3);
    queue.queue(&[1, 2, 3, 4]);
    queue.moved(1, "review");
    assert_eq!(queue.turns(), ["S-2"]);

    let table = queue.board.ok(&["item", "list"]);
    let mut lines = table.lines();
    let heading = lines.next().expect("a heading");
    let start = heading.find("START").expect("START");
    let title = heading.find("TITLE").expect("TITLE");
    // Everything before the titles is ASCII, so bytes are columns.
    let mut rows: Vec<_> = lines
        .map(|line| {
            let key = line.split(' ').next().expect("a key");
            (key, line[start..title].trim_end(), &line[title..])
        })
        .collect();
    rows.sort_unstable();
    assert_eq!(
        rows[1..],
        [
            ("S-2", "starting", "登录超时"),
            ("S-3", "queued", "支付 api 重试"),
            ("S-4", "queued", "item 4"),
            ("S-5", "", "item 5"),
        ],
        "{table}"
    );
    assert_eq!((rows[0].0, rows[0].1), ("S-1", ""), "{table}");

    let listed = queue.json(&["item", "list", "--json"]);
    let listed = listed.as_array().expect("items");
    assert_eq!(listed.len(), 5);
    for listed in listed {
        let key = listed["key"].as_str().expect("key");
        let shown = queue.json(&["item", "show", key, "--json"]);
        let mut expected = shown["item"].clone();
        expected["queued_start"] = shown["queued_start"].clone();
        assert_eq!(*listed, expected);
        let is_queued = ["S-2", "S-3", "S-4"].contains(&key);
        assert_eq!(listed["queued_start"].is_object(), is_queued, "{listed}");
    }

    let keys = |args: &[&str]| {
        let listed = queue.json(&[&["item", "list", "--json"], args].concat());
        let listed = listed.as_array().expect("items").iter();
        let mut keys: Vec<_> = listed.map(|item| item["key"].to_string()).collect();
        keys.sort_unstable();
        keys.join(" ").replace('"', "")
    };
    assert_eq!(keys(&["--ready"]), "S-5");
    // The limit counts what is left.
    assert_eq!(keys(&["--ready", "--limit", "1"]), "S-5");
    assert_eq!(keys(&["--status", "ready"]), "S-2 S-3 S-4 S-5");

    queue.unqueue(3);
    assert_eq!(keys(&["--ready"]), "S-3 S-5");
}

#[test]
fn the_sprint_says_which_items_are_in_the_queue() {
    let queue = Queue::new(1, ONE);
    queue.board.ok(&["sprint", "start"]);
    for at in 2..=4 {
        queue.board.ok(&["item", "new", &format!("item {at}")]);
        queue.moved(at, "ready");
    }
    queue.queue(&[2, 3]);

    let sprint = queue.json(&["sprint", "current", "--json"]);
    let listed = queue.json(&["item", "list", "--sprint", "current", "--json"]);
    assert_eq!(sprint["items"], listed);
    let items = sprint["items"].as_array().expect("items").iter();
    let mut queued: Vec<_> = items
        .map(|item| (item["key"].as_str(), item.get("queued_start")))
        .map(|(key, queued)| (key.expect("key"), queued.expect("queued_start").is_object()))
        .collect();
    queued.sort_unstable();
    assert_eq!(queued, [("S-2", false), ("S-3", true), ("S-4", false)]);
}

#[test]
fn a_dry_run_queues_and_starts_nothing() {
    let queue = Queue::new(2, "");
    queue.depends(2, 1);
    let start = ["item", "start", "S-1", "S-2", "--queue", "--dry-run"];
    let said = queue.board.ok(&start);
    assert!(
        said.contains("S-2: queued to start · waits for S-1"),
        "{said}"
    );
    assert!(said.contains("scrum-demo-s-1"), "{said}");
    assert_eq!(queue.statuses(), ["ready", "ready"]);
    assert_eq!(queue.show(2)["queued_start"], Value::Null);
    assert_eq!(queue.started(), Vec::<String>::new());
}

/// Whatever becomes of an item outside of Ready, its agent is not started later.
#[test]
fn an_item_that_leaves_ready_leaves_the_queue() {
    let queue = Queue::new(5, "");
    for at in 2..=5 {
        queue.depends(at, 1);
    }
    queue.queue(&[2, 3, 4, 5]);
    queue.moved(2, "backlog");
    queue.board.ok(&["item", "archive", "S-3"]);
    queue.moved(4, "cancelled");
    // A human does not want to wait.
    queue.board.ok(&["item", "start", "S-5", "--force"]);
    assert_eq!(
        queue.events(5, "start_unqueued"),
        ["a human started it before its turn"]
    );
    for at in 2..=5 {
        assert_eq!(queue.show(at)["queued_start"], Value::Null, "S-{at}");
    }
    for status in ["in-progress", "review", "done"] {
        queue.moved(1, status);
    }
    queue.everybody_syncs();
    assert_eq!(queue.turns(), Vec::<String>::new());
    assert_eq!(queue.started(), ["S-5"]);
    assert_eq!(queue.board.notifications(), "");

    // Only a Ready item can wait.
    let refused = queue.board.fails(&["item", "start", "S-2", "--queue"]);
    assert!(refused.contains("S-2 is Backlog"), "{refused}");
}

/// Without `--queue`, a start is what it was. Only the message knows of the queue.
#[test]
fn a_plain_start_refuses_what_cannot_start_now() {
    let queue = Queue::new(3, ONE);
    queue.depends(2, 1);
    let refused = queue.board.fails(&["item", "start", "S-1", "S-2"]);
    assert_eq!(
        refused.trim_end(),
        "Error: S-2 is blocked by S-1; finish those first or pass --force\n\
         `item start --queue` starts an item with open dependencies by itself once they are Done"
    );
    assert_eq!(queue.started(), Vec::<String>::new());
    // The limit is only a warning on the board then.
    queue.board.ok(&["item", "start", "S-1", "S-3"]);
    assert_eq!(queue.statuses(), ["in_progress", "ready", "in_progress"]);
    // Nothing that a flag cannot help with has the advice.
    let refused = queue.board.fails(&["item", "start", "S-1"]);
    assert!(!refused.contains("--queue"), "{refused}");
}

/// S-2 fails in its tab. S-3 is not held up, and S-2 waits for the human.
#[test]
fn an_agent_that_does_not_start_is_left_to_the_human_once() {
    let queue = Queue::new(4, ONE);
    queue.queue(&[1, 2, 3]);
    fs::write(queue.state().join("agents_broken"), "").expect("write");
    queue.moved(1, "review");
    let transcript = succeeded(queue.board.run_tab());
    fs::remove_file(queue.state().join("agents_broken")).expect("remove");
    assert!(transcript.contains("agent did not boot"), "{transcript}");
    assert!(
        transcript.contains("S-3: its turn to be started"),
        "{transcript}"
    );

    queue.everybody_syncs();
    let news = queue.board.notifications();
    let news: Vec<&str> = news.lines().filter(|line| line.contains("S-2")).collect();
    assert_eq!(news.len(), 1, "{news:?}");
    assert!(
        news[0].contains("it was not started") && news[0].contains("agent did not boot"),
        "{news:?}"
    );
    assert_eq!(queue.statuses(), ["review", "ready", "ready", "ready"]);
    assert_eq!(queue.events(2, "queued_start_failed").len(), 1);
    assert_eq!(queue.show(2)["queued_start"], Value::Null);
    let turns = queue.your_turns();
    // It is not tried again.
    succeeded(queue.board.run_tab());
    queue.moved(3, "review");
    queue.everybody_syncs();
    assert_eq!(queue.started(), ["S-1", "S-2", "S-3"]);

    // Queued again, moved away or started, it needs nobody.
    queue.moved(4, "in-progress");
    let before = queue.your_turns();
    queue.queue(&[2]);
    assert_eq!(queue.your_turns(), before - 1, "{turns}");
    queue.unqueue(2);
    assert_eq!(queue.your_turns(), before - 1);
}

#[test]
fn a_setup_that_fails_for_an_item_that_starts_at_once_is_the_humans_turn_too() {
    let queue = Queue::new(2, "[worktree]\nsetup = \"echo no space left; exit 3\"\n");
    let failed = queue.board.run(&["item", "start", "S-1", "S-2", "--queue"]);
    assert!(!failed.status.success(), "{failed:?}");
    let failed = text(failed);
    assert!(failed.contains("2 of 2 items did not start"), "{failed}");
    queue.everybody_syncs();
    assert_eq!(queue.statuses(), ["ready", "ready"]);
    assert_eq!((queue.your_turns(), queue.turns()), (2, vec![]));
    let news = queue.board.notifications();
    assert_eq!(news.lines().count(), 2, "{news}");
    assert_eq!(news.matches("no space left").count(), 2, "{news}");

    queue.moved(1, "backlog");
    assert_eq!(queue.your_turns(), 1);
    queue.board.configure(WORKTREE);
    queue.board.ok(&["item", "start", "S-2"]);
    assert_eq!(queue.your_turns(), 0);
}

/// Somebody has to confirm something before the agent takes its brief.
#[test]
fn an_agent_with_a_question_is_left_to_the_human() {
    let queue = Queue::new(2, ONE);
    queue.queue(&[1, 2]);
    fs::write(queue.state().join("agents_waiting"), "").expect("write");
    queue.moved(1, "review");
    succeeded(queue.board.run_tab());
    fs::remove_file(queue.state().join("agents_waiting")).expect("remove");
    queue.everybody_syncs();
    assert_eq!(queue.statuses()[1], "ready");
    let news = queue.board.notifications();
    let news: Vec<&str> = news.lines().filter(|line| line.contains("S-2")).collect();
    assert_eq!(news.len(), 1, "{news:?}");
    assert!(news[0].contains("Waiting for Approval"), "{news:?}");
}

/// S-2 and S-3 were queued because S-1 would be there.
#[test]
fn an_item_whose_dependency_is_cancelled_is_left_to_the_human() {
    let queue = Queue::new(4, "");
    for at in [2, 3] {
        queue.depends(at, 1);
    }
    queue.depends(4, 2);
    queue.queue(&[2, 3, 4]);
    queue.moved(1, "cancelled");
    queue.everybody_syncs();
    assert_eq!(queue.statuses(), ["cancelled", "ready", "ready", "ready"]);
    assert_eq!(queue.turns(), Vec::<String>::new());
    let reason = "S-1, which it waited for, was cancelled";
    for at in [2, 3] {
        assert_eq!(queue.events(at, "queued_start_failed"), [reason]);
    }
    assert_eq!(queue.show(4)["queued_start"]["waits_for"], json!(["S-2"]));
    assert_eq!(queue.your_turns(), 2);
    let news = queue.board.notifications();
    assert_eq!(news.lines().count(), 2, "{news}");
    assert_eq!(news.matches(reason).count(), 2, "{news}");

    // The human decides that S-2 does not need it.
    queue.queue(&[2]);
    assert_eq!(
        (queue.statuses()[1].as_str(), queue.your_turns()),
        ("in_progress", 1)
    );
}

/// A human changes their mind while the tab opens.
#[test]
fn an_item_can_be_taken_out_while_its_agent_is_about_to_start() {
    let queue = Queue::new(3, ONE);
    queue.queue(&[1, 2, 3]);
    queue.moved(1, "review");
    assert_eq!(queue.turns(), ["S-2"]);
    let shown = queue.board.ok(&["item", "show", "S-2"]);
    assert!(shown.contains("starting its agent"), "{shown}");
    let command = queue.board.tab_commands().pop().expect("a tab");

    let left = queue.unqueue(2);
    assert!(left.contains("S-3: its turn to be started"), "{left}");
    let late = text(queue.board.shell(&command).output().expect("run"));
    assert!(late.contains("S-2 is not to be started any more"), "{late}");
    succeeded(queue.board.run_tab());
    assert_eq!(queue.started(), ["S-1", "S-3"]);
    assert_eq!(queue.statuses(), ["review", "ready", "in_progress"]);
    assert_eq!(queue.board.notifications().matches("S-2").count(), 0);
}

/// Somebody closes the tab of S-2 before it has done anything.
#[test]
fn a_start_that_is_interrupted_is_left_to_the_human() {
    let queue = Queue::new(3, ONE);
    queue.queue(&[1, 2, 3]);
    queue.moved(1, "review");
    queue.everybody_syncs();
    assert_eq!(queue.turns(), ["S-2"], "a shell may take a while");
    for _ in 0..2 {
        queue.board.age("queued_start", "opened_at", 60);
    }
    queue.everybody_syncs();
    assert_eq!(queue.turns(), ["S-2", "S-3"]);
    assert_eq!(
        queue.events(2, "queued_start_failed"),
        ["starting its agent was interrupted"]
    );
}

/// Creating two Worktrees at once can fail, and the fake `herdr` always does then.
#[test]
fn worktrees_are_created_one_at_a_time_whoever_starts_the_items() {
    let queue = Queue::new(6, TWO);
    // One process that starts two, and others that a human starts besides.
    let start = |args: &[&str]| {
        let mut command = queue.board.command(args);
        let command = command.stdout(Stdio::piped()).stderr(Stdio::piped());
        command.spawn().expect("start")
    };
    let all = ["item", "start", "S-1", "S-2", "S-5", "S-6", "--queue"];
    let starts = [
        start(&all),
        start(&["item", "start", "S-3"]),
        start(&["item", "start", "S-4"]),
    ];
    for start in starts {
        succeeded(start.wait_with_output().expect("wait"));
    }
    let created = fs::read_dir(queue.state().join("wt")).expect("worktrees");
    let created = created.count();
    assert_eq!(queue.started().len(), created);
    assert!((2..=4).contains(&created), "{created}");

    // The rest of them, from tabs that open at the same time.
    for at in 1..=4 {
        if queue.statuses()[at - 1] == "in_progress" {
            queue.moved(at, "review");
        }
    }
    queue.everybody_syncs();
    let tabs = queue.board.tab_commands();
    let tabs: Vec<_> = tabs
        .iter()
        .map(|command| start_tab(&queue, command))
        .collect();
    for tab in tabs {
        let transcript = succeeded(tab.wait_with_output().expect("wait"));
        assert!(transcript.contains("works on"), "{transcript}");
    }
    let statuses = queue.statuses();
    let in_progress = statuses.iter().filter(|status| *status == "in_progress");
    assert_eq!(in_progress.count(), 2, "{statuses:?}");
    let log = fs::read_to_string(&queue.board.log).expect("log");
    let tried = log
        .lines()
        .filter(|line| line.starts_with("worktree create"));
    assert_eq!(tried.count(), queue.started().len(), "none was tried twice");
}

fn start_tab(queue: &Queue, command: &str) -> std::process::Child {
    let mut tab = queue.board.shell(command);
    let tab = tab.stdout(Stdio::piped()).stderr(Stdio::piped());
    tab.spawn().expect("the tab")
}

fn in_session(queue: &Queue, socket: &Path, mut command: Command) -> String {
    let command = command.env("HERDR_SOCKET_PATH", socket);
    let said = succeeded(command.output().expect("run"));
    assert!(
        !said.contains("warning"),
        "{said} on {}",
        queue.board.project.display()
    );
    said
}

/// The agent starts where the human was when they queued it.
#[test]
fn an_item_starts_in_the_herdr_session_that_it_was_queued_in() {
    let queue = Queue::new(4, ONE);
    let socket = |name: &str| queue.board.temp.path().join(name);
    let (work, play) = (socket("work.sock"), socket("play.sock"));
    let _work = UnixListener::bind(&work).expect("listen");
    let playing = UnixListener::bind(&play).expect("listen");
    let run = |socket: &Path, args: &[&str]| in_session(&queue, socket, queue.board.command(args));
    run(&work, &["item", "start", "S-1", "--queue"]);
    run(&play, &["item", "start", "S-2", "--queue"]);
    run(&work, &["item", "start", "S-3", "--queue"]);
    run(&play, &["item", "start", "S-4", "--queue"]);
    run(&work, &["item", "move", "S-1", "review"]);
    assert_eq!(queue.turns(), Vec::<String>::new(), "S-2 is before S-3");

    let said = run(&play, &["sync"]);
    assert!(said.contains("S-2: its turn to be started"), "{said}");
    in_session(&queue, &play, queue.board.tab());
    assert_eq!(queue.statuses()[1], "in_progress");

    // Nobody comes by in the other session: S-3 has its place, and then goes on.
    run(&play, &["item", "move", "S-2", "review"]);
    run(&play, &["sync"]);
    assert_eq!(queue.turns(), ["S-2"]);
    run(&work, &["sync"]);
    assert_eq!(queue.turns(), ["S-2", "S-3"]);
    in_session(&queue, &work, queue.board.tab());

    // A session that has ended cannot start S-4 any more.
    end_session(playing);
    run(&work, &["item", "move", "S-3", "review"]);
    assert_eq!(queue.turns(), ["S-2", "S-3", "S-4"]);
    in_session(&queue, &work, queue.board.tab());
    assert_eq!(queue.statuses()[3], "in_progress");
}

/// A session in which nothing happens starts nothing.
#[test]
fn an_item_of_another_session_does_not_keep_the_others_waiting_forever() {
    let queue = Queue::new(3, ONE);
    let socket = |name: &str| queue.board.temp.path().join(name);
    let (work, play) = (socket("work.sock"), socket("play.sock"));
    let _playing = UnixListener::bind(&play).expect("listen");
    let run = |socket: &Path, args: &[&str]| in_session(&queue, socket, queue.board.command(args));
    run(&work, &["item", "start", "S-1", "--queue"]);
    run(&play, &["item", "start", "S-2", "--queue"]);
    run(&work, &["item", "start", "S-3", "--queue"]);
    run(&work, &["item", "move", "S-1", "review"]);
    queue.board.age("queued_start", "due_at", 60);
    run(&work, &["sync"]);
    assert_eq!(queue.turns(), Vec::<String>::new());
    queue.board.age("queued_start", "due_at", 90);
    run(&work, &["sync"]);
    assert_eq!(queue.turns(), ["S-3"]);
    assert_eq!(
        queue.show(2)["queued_start"]["agent"],
        "claude",
        "its turn is still to come"
    );
}

/// Herdr tells the event hook that an agent is done, and that makes room.
#[test]
fn the_event_hook_starts_the_next_item() {
    let queue = Queue::new(2, ONE);
    queue.queue(&[1, 2]);
    let pane = queue.show(1)["item"]["pane_id"].clone();
    let event = json!({
        "event": "pane_agent_status_changed",
        "data": { "pane_id": pane, "agent_status": "done" },
    });
    let mut hook = queue.board.command(&["agent-event"]);
    hook.env("HERDR_PLUGIN_EVENT_JSON", event.to_string())
        .env("HERDR_SCRUM_TEST_SETTLE_GRACE_MS", "10");
    let said = succeeded(hook.output().expect("the hook"));
    assert!(said.contains("S-2: its turn to be started"), "{said}");
    assert_eq!(
        (queue.statuses()[0].as_str(), queue.turns()),
        ("review", vec!["S-2".into()])
    );
}

/// A plain start does not keep to the limit, and says once when it goes past it.
#[test]
fn a_plain_start_warns_when_it_goes_past_the_limit() {
    let queue = Queue::new(3, ONE);
    let output = queue.board.run(&["item", "start", "S-1", "S-3"]);
    let said = text(output);
    let warning = "warning: In Progress has 2 item(s); the WIP limit is 1";
    assert_eq!(said.matches(warning).count(), 1, "{said}");
    assert_eq!(queue.statuses()[0], "in_progress");
    assert_eq!(queue.statuses()[2], "in_progress");

    // Within the limit, without one, and for a queue or a dry run: nothing to say.
    let queue = Queue::new(2, TWO);
    let said = text(queue.board.run(&["item", "start", "S-1", "S-2"]));
    assert!(!said.contains("WIP limit"), "{said}");
    let queue = Queue::new(2, ONE);
    let said = text(queue.board.run(&["item", "start", "S-1"]));
    assert!(!said.contains("WIP limit"), "{said}");
    let said = text(queue.board.run(&["item", "start", "S-2", "--queue"]));
    assert!(!said.contains("WIP limit"), "{said}");
    let said = text(queue.board.run(&["item", "start", "S-2", "--dry-run"]));
    assert!(!said.contains("WIP limit"), "{said}");
}

/// Unblocking returns the item to In Progress past the limit, and says so.
#[test]
fn an_unblock_warns_when_it_goes_past_the_limit() {
    let queue = Queue::new(2, ONE);
    queue.moved(1, "in-progress");
    queue.moved(2, "in-progress");
    queue
        .board
        .ok(&["item", "block", "S-2", "--reason", "waiting"]);
    let output = queue.board.run(&["item", "unblock", "S-2"]);
    let said = text(output);
    let warning = "warning: In Progress has 2 item(s); the WIP limit is 1";
    assert_eq!(said.matches(warning).count(), 1, "{said}");
    assert_eq!(queue.statuses()[1], "in_progress");

    // Two may be In Progress, so nothing is said.
    let queue = Queue::new(2, TWO);
    queue.moved(1, "in-progress");
    queue.moved(2, "in-progress");
    queue
        .board
        .ok(&["item", "block", "S-2", "--reason", "waiting"]);
    let said = text(queue.board.run(&["item", "unblock", "S-2"]));
    assert!(!said.contains("WIP limit"), "{said}");
}
