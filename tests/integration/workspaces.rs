//! Which Herdr workspaces are open while items are worked on: one for each item with a worktree,
//! next to that of the repository. The fake `herdr` opens and closes them like the real one.

use std::fs;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::Value;

use crate::auto_review::{Board, succeeded};
use crate::common::{
    add_pane, by_hand, command_by_hand, finalize_token_from_log, git, list_agents, open_workspace,
    review_token_from_log, track_workspaces,
};
use crate::reports_from_machines::{Machines, database, ran, run_last_tab, run_tab, status};

const FINALIZE: &str = "[finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n";
/// What the board calls the workspace that it opens for the repository.
const SHARED: &str = "demo · scrum";

/// A board with items in Ready, and a Herdr without a workspace.
pub struct Desk(pub Board);

impl Desk {
    pub fn new(mode: &str, items: usize) -> Self {
        let mode = format!("[boards.demo]\nworkspace_mode = \"{mode}\"\n");
        let board = Board::with_an_item(&format!("{FINALIZE}{mode}"));
        track_workspaces(&board.log);
        for at in 2..=items {
            board.ok(&["item", "new", &format!("item {at}")]);
            board.ok(&["item", "move", &format!("S-{at}"), "ready"]);
        }
        Self(board)
    }

    pub fn herdr(&self, args: &[&str]) -> Value {
        by_hand(&self.0.herdr, &self.0.log, args)
    }

    /// The user opens a workspace.
    pub fn open(&self, directory: &Path, label: &str) -> String {
        open_workspace(&self.0.herdr, &self.0.log, directory, label)
    }

    /// The user opens a tab.
    pub fn open_tab(&self, workspace: &str, directory: &Path) {
        let directory = directory.to_str().expect("UTF-8");
        let create = [
            "tab",
            "create",
            "--workspace",
            workspace,
            "--cwd",
            directory,
        ];
        self.herdr(&create);
    }

    /// The user is in a workspace that is not in the repository, which is in its second tab.
    fn open_tools(&self) -> String {
        let tools = self.open(self.0.temp.path(), "tools");
        self.open_tab(&tools, &self.0.project);
        tools
    }

    pub fn list(&self) -> Vec<Value> {
        let listed = self.herdr(&["workspace", "list"]);
        listed["workspaces"].as_array().expect("a list").clone()
    }

    /// The names of all that are open, oldest first.
    pub fn workspaces(&self) -> Vec<String> {
        names(&self.list())
    }

    /// What the tabs of a workspace are called.
    pub fn tabs(&self, workspace: &str) -> Vec<String> {
        let listed = self.herdr(&["tab", "list", "--workspace", workspace]);
        let tabs = listed["tabs"].as_array().expect("tabs").iter();
        tabs.map(|tab| tab["label"].as_str().expect("a label").to_string())
            .collect()
    }

    /// Herdr starts again. It has forgotten what it knew about directories that are gone.
    fn restart(&self) {
        for id in self.list() {
            let id = id["workspace_id"].as_str().expect("an id")[1..].to_string();
            let state = format!("{}.state/workspaces/{id}/began", self.0.log.display());
            fs::remove_file(state).expect("forget");
        }
    }

    /// The shared workspace of the board, which it has opened in this directory.
    fn open_shared(&self, directory: &Path) -> String {
        let shared = self.open(directory, SHARED);
        let bind = "INSERT INTO board_workspace (board_id, herdr_socket, workspace_id)
                    SELECT id, '', ?1 FROM board";
        self.change_board(bind, &shared);
        shared
    }

    fn change_board(&self, change: &str, value: &str) {
        let database = self.0.temp.path().join("state/scrum.db");
        let database = rusqlite::Connection::open(database).expect("open");
        let changed = database.execute(change, [value]).expect("change");
        assert_eq!(changed, 1, "{change}");
    }

    /// A worktree that no item of the board has any more, or that the user has made.
    fn add_worktree(&self, name: &str) -> PathBuf {
        let path = self.0.temp.path().join(name);
        let at = path.to_str().expect("UTF-8");
        let add = ["worktree", "add", "--quiet", "-b", name, at];
        git(&self.0.project, &add);
        fs::canonicalize(path).expect("a worktree")
    }

    fn remove_worktree(&self, path: &Path) {
        let path = path.to_str().expect("UTF-8");
        git(&self.0.project, &["worktree", "remove", path]);
    }

    /// Where the agent of an item was started.
    fn directory_of(&self, at: usize) -> PathBuf {
        let pane = self.item(at)["pane_id"].clone();
        let panes = self.herdr(&["pane", "list"]);
        let mut panes = panes["panes"].as_array().expect("panes").iter();
        let pane = panes.find(|it| it["pane_id"] == pane).expect("a pane");
        fs::canonicalize(pane["cwd"].as_str().expect("a directory")).expect("a directory")
    }

    /// How often a workspace was opened and closed so far, other than by the user.
    fn opened_and_closed(&self) -> (usize, usize) {
        counted(&self.log())
    }

    pub fn log(&self) -> String {
        fs::read_to_string(&self.0.log).unwrap_or_default()
    }

    pub fn start(&self, at: usize) {
        self.0.ok(&["item", "start", &format!("S-{at}")]);
        self.everybody_is_idle();
    }

    /// The agents of all items are known to Herdr and wait.
    fn everybody_is_idle(&self) {
        let items = self.json(&["item", "list", "--json"]);
        let items = items.as_array().expect("items").iter();
        let agents: Vec<_> = items
            .filter_map(|item| Some((item["agent_name"].as_str()?, item["pane_id"].as_str()?)))
            .map(|(name, pane)| (name, pane, "idle"))
            .collect();
        list_agents(&self.0.log, &agents);
    }

    pub fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.0.ok(args)).expect("json")
    }

    pub fn item(&self, at: usize) -> Value {
        self.json(&["item", "show", &format!("S-{at}"), "--json"])["item"].clone()
    }

    /// Where the branch of an item is checked out.
    pub fn worktree(&self, at: usize) -> PathBuf {
        let list = git(&self.0.project, &["worktree", "list", "--porcelain"]);
        let branch = format!("branch refs/heads/scrum/demo/s-{at}");
        let found = list.split("\n\n").find(|entry| entry.ends_with(&branch));
        let first = found.and_then(|entry| entry.lines().next());
        let path = first.and_then(|line| line.strip_prefix("worktree "));
        PathBuf::from(path.unwrap_or_else(|| panic!("{branch}: {list}")))
    }

    pub fn commit_and_report(&self, at: usize, file: &str) {
        let worktree = self.worktree(at);
        fs::write(worktree.join(file), "").expect("write");
        git(&worktree, &["add", "."]);
        git(&worktree, &["commit", "--quiet", "-m", file]);
        let key = format!("S-{at}");
        self.0
            .ok(&["item", "move", &key, "review", "--summary", "it works"]);
    }

    /// A Reviewer looks at S-1.
    pub fn review(&self, verdict: &str) {
        self.0.ok(&["item", "review", "start", "S-1"]);
        succeeded(self.0.verdict(verdict, "said").output().expect("finish"));
    }

    /// The human accepts an item, and its Finalizer merges it. That dies with its tab.
    pub fn accept(&self, at: usize) {
        let key = format!("S-{at}");
        self.0.ok(&["item", "move", &key, "done"]);
        let brief = self.0.prompts(&format!("finalize-demo-s-{at}")).pop();
        let brief = brief.expect("a brief");
        let (_, token) = brief.rsplit_once(" --token ").expect("token");
        let token = token.split_whitespace().next().expect("token");
        let shown = self.json(&["item", "finalize", "show", &key, "--json"]);
        let rounds = shown["finalizes"].as_array().expect("rounds");
        let pane = rounds.last().expect("a round")["pane_id"].clone();
        let finish = ["item", "finalize", "finish", &key, "--token", token];
        let mut finish = self.0.command(&finish);
        finish.env("HERDR_PANE_ID", pane.as_str().expect("a pane"));
        let finished = finish.output().expect("finish");
        let is_killed = finished.status.signal() == Some(9);
        assert!(finished.status.success() || is_killed, "{finished:?}");
        assert_eq!(self.item(at)["status"], "done");
    }

    /// The tabs of finished rounds close a moment later.
    pub fn tidy_up(&self) {
        for table in ["item_review", "item_finalize"] {
            self.0.age(table, "finished_at", 60);
        }
        for _ in 0..2 {
            self.0.ok(&["sync"]);
        }
    }
}

fn names(open: &[Value]) -> Vec<String> {
    let label = |it: &Value| it["label"].as_str().expect("a label").to_string();
    open.iter().map(label).collect()
}

fn counted(log: &str) -> (usize, usize) {
    let opens = ["workspace create ", "worktree create ", "worktree open "];
    let calls = |starts: &[&str]| {
        let calls = log.lines();
        calls
            .filter(|call| starts.iter().any(|start| call.starts_with(start)))
            .count()
    };
    (calls(&opens), calls(&["workspace close "]))
}

const OWN: &str = "[S-1] retry uploads";

/// Several syncs at once are normal, and the real Herdr answers one after the other. If the fake
/// did not, tests that have nothing to do with it would fail now and then.
#[test]
fn the_fake_herdr_can_be_used_by_several_processes_at_once() {
    let desk = Desk::new("worktree", 1);
    desk.open(&desk.0.project, "mine");
    desk.open_tab("w1", &desk.0.project);
    let project = desk.0.project.to_str().expect("UTF-8");
    let tokens: Vec<_> = (0..5).map(|at| format!("token_{at}=x")).collect();
    let create = ["tab", "create", "--workspace", "w1", "--cwd", project];
    let mut calls = Vec::new();
    for token in &tokens {
        let report = ["pane", "report-metadata", "w1:p1", "--token", token];
        for args in [&report[..], &["tab", "close", "w1:t2"], &create] {
            let mut command = command_by_hand(&desk.0.herdr, &desk.0.log, args);
            command.stdout(Stdio::null()).stderr(Stdio::null());
            calls.push((
                args[1].to_string(),
                command.spawn().expect("run fake herdr"),
            ));
        }
    }
    let mut worked = Vec::new();
    for (what, mut call) in calls {
        if call.wait().expect("wait").success() {
            worked.push(what);
        }
    }

    let times = |what: &str| worked.iter().filter(|it| *it == what).count();
    let all = ["report-metadata", "close", "create"].map(times);
    assert_eq!(all, [5, 1, 5]);
    // The tab that was closed is not one of these, and each of the new ones has its own number.
    assert_eq!(desk.tabs("w1"), ["1", "3", "4", "5", "6", "7"]);
    let panes = desk.herdr(&["pane", "list"]);
    let panes = panes["panes"].as_array().expect("panes");
    let first = panes.iter().find(|pane| pane["pane_id"] == "w1:p1");
    let reported = first.expect("a pane")["tokens"].as_object();
    assert_eq!(reported.expect("tokens").len(), 5);
}

#[test]
fn an_item_has_one_workspace_from_its_start_until_it_is_merged() {
    let desk = Desk::new("worktree", 1);
    desk.open(&desk.0.project, "mine");
    let has_one = || {
        assert_eq!(desk.workspaces(), ["mine", OWN]);
        assert_eq!(desk.opened_and_closed(), (1, 0), "{}", desk.log());
    };

    desk.start(1);
    has_one();
    // Herdr groups it with that of the repository.
    assert_eq!(desk.list()[1]["worktree"]["is_linked_worktree"], true);
    assert_eq!(desk.list()[0]["worktree"]["is_linked_worktree"], false);
    desk.commit_and_report(1, "first");
    desk.review("rejected");
    has_one();
    // The agent has exited, and its tab with it.
    list_agents(&desk.0.log, &[]);
    desk.herdr(&[
        "tab",
        "close",
        desk.item(1)["tab_id"].as_str().expect("a tab"),
    ]);
    desk.tidy_up();
    // Nothing goes on in there at the moment.
    assert_eq!(desk.tabs("w2"), ["shell"]);
    has_one();

    if desk.item(1)["status"] == "review" {
        desk.0.ok(&["item", "rework", "S-1", "no tests"]);
    }
    desk.everybody_is_idle();
    has_one();
    desk.commit_and_report(1, "second");
    desk.review("approved");
    desk.tidy_up();
    has_one();

    desk.accept(1);
    assert_eq!(desk.workspaces(), ["mine"]);
    desk.tidy_up();
    assert_eq!(desk.workspaces(), ["mine"]);
    assert_eq!(desk.opened_and_closed(), (1, 1), "{}", desk.log());
    assert_eq!(desk.tabs("w1"), ["1"]);
}

/// Herdr keeps the workspaces when it starts again, but no agent and nothing that they run in.
#[test]
fn after_a_restart_of_herdr_the_item_goes_on_in_its_workspace() {
    let desk = Desk::new("worktree", 1);
    desk.open(&desk.0.project, "mine");
    desk.start(1);
    desk.commit_and_report(1, "first");
    list_agents(&desk.0.log, &[]);
    desk.tidy_up();

    desk.0.ok(&["item", "rework", "S-1", "no tests"]);

    assert_eq!(desk.workspaces(), ["mine", OWN]);
    assert_eq!(desk.opened_and_closed(), (1, 0), "{}", desk.log());
    // The tab that its agent was in is gone, now that there is a new one.
    assert_eq!(desk.tabs("w2"), [OWN]);
    assert_eq!(desk.item(1)["workspace_id"], "w2");
}

#[test]
fn of_several_workspaces_the_one_that_the_human_works_in_gets_the_worktrees() {
    let desk = Desk::new("worktree", 3);
    desk.open(desk.0.temp.path(), "tools");
    desk.open(&desk.0.project, "older");
    desk.open(&desk.0.project, "newer");
    let start = |at: usize, pane: &str| {
        let key = format!("S-{at}");
        let mut start = desk.0.command(&["item", "start", &key]);
        succeeded(start.env("HERDR_PANE_ID", pane).output().expect("start"));
        let log = desk.log();
        let mut created = log.lines().filter(|it| it.starts_with("worktree create "));
        created.next_back().expect("a worktree").to_string()
    };

    assert!(start(1, "w3:p1").contains(" --workspace w3 "));
    // It is somewhere else, so the oldest one is it.
    assert!(!start(2, "w1:p1").contains(" --workspace "));
    // What an agent starts belongs next to its own.
    assert!(!start(3, "w4:p1").contains(" --workspace "));

    let open = desk.workspaces();
    assert_eq!(open[..3], ["tools", "older", "newer"]);
    assert_eq!(open[3..], [OWN, "[S-2] item 2", "[S-3] item 3"]);
}

/// Before there is a worktree, what works on an item has its tab next to those of the human.
#[test]
fn an_item_without_a_worktree_has_its_tab_in_the_workspace_of_the_repository() {
    let desk = Desk::new("worktree", 2);
    desk.open(desk.0.temp.path(), "tools");
    desk.open(&desk.0.project, "mine");
    desk.0.ok(&["item", "depend", "S-2", "--on", "S-1"]);
    desk.0.ok(&["item", "start", "S-1", "S-2", "--queue"]);
    desk.everybody_is_idle();
    desk.commit_and_report(1, "first");
    desk.accept(1);
    desk.tidy_up();

    // The tab that starts S-2 is open, and S-2 has nothing else yet.
    assert_eq!(desk.workspaces(), ["tools", "mine"]);
    assert_eq!(desk.tabs("w2").len(), 2, "{:?}", desk.tabs("w2"));
    succeeded(desk.0.run_tab());
    desk.everybody_is_idle();
    desk.tidy_up();

    assert_eq!(desk.workspaces(), ["tools", "mine", "[S-2] item 2"]);
    assert_eq!(desk.tabs("w2"), ["1"]);
}

/// Herdr would open one without saying why, for each worktree if that one is closed again.
#[test]
fn a_repository_that_is_only_in_a_later_tab_gets_one_workspace_for_as_long_as_it_is_needed() {
    let desk = Desk::new("worktree", 2);
    desk.open_tools();

    desk.start(1);
    desk.start(2);
    let all = ["tools", SHARED, OWN, "[S-2] item 2"];
    assert_eq!(desk.workspaces(), all);
    for at in [1, 2] {
        desk.commit_and_report(at, &format!("work-{at}"));
    }
    desk.accept(1);
    desk.tidy_up();
    assert_eq!(desk.workspaces(), ["tools", SHARED, "[S-2] item 2"]);
    git(
        &desk.worktree(2),
        &["merge", "--quiet", "--no-edit", "main"],
    );
    desk.accept(2);
    desk.tidy_up();

    assert_eq!(desk.workspaces(), ["tools"]);
    assert_eq!(desk.tabs("w1").len(), 2);
    assert_eq!(desk.opened_and_closed(), (3, 3), "{}", desk.log());
}

#[test]
fn a_workspace_that_the_human_uses_stays_whoever_has_opened_it() {
    type Use = fn(&Desk);
    let uses: [(&str, Use); 6] = [
        ("another tab", |desk| desk.open_tab("w2", &desk.0.project)),
        ("another pane", |desk| {
            add_pane(&desk.0.log, "w2:p9", "w2:t1", "");
        }),
        ("a command that has run", |desk| {
            desk.herdr(&["pane", "run", "w2:p1", "ls"]);
        }),
        ("a command that runs", |desk| {
            let state = format!("{}.state/busy", desk.0.log.display());
            fs::write(state, "w2:p1\n").expect("write");
        }),
        ("a name", |desk| {
            desk.herdr(&["workspace", "rename", "w2", "mine now"]);
        }),
        ("a look at it", |desk| {
            desk.herdr(&["workspace", "focus", "w2"]);
        }),
    ];
    for (what, use_it) in uses {
        let desk = Desk::new("worktree", 1);
        desk.open_tools();
        desk.start(1);
        desk.commit_and_report(1, "work");
        use_it(&desk);

        desk.accept(1);
        desk.tidy_up();

        assert_eq!(desk.list().len(), 2, "{what}: {:?}", desk.workspaces());
        assert_eq!(desk.list()[1]["workspace_id"], "w2", "{what}");
        assert_eq!(desk.opened_and_closed(), (2, 1), "{what}");
    }
}

#[test]
fn a_cancelled_item_leaves_no_workspace_and_loses_nothing() {
    for has_own_tab in [false, true] {
        let desk = Desk::new("worktree", 2);
        desk.open_tools();
        desk.start(1);
        desk.start(2);
        let draft = desk.worktree(1).join("draft");
        fs::write(&draft, "half done").expect("write");
        if has_own_tab {
            desk.open_tab("w3", &desk.worktree(1));
        }

        desk.0.ok(&["item", "move", "S-1", "cancelled"]);
        desk.tidy_up();

        let mut left = vec!["tools", SHARED, "[S-2] item 2"];
        if has_own_tab {
            left.insert(2, OWN);
            assert_eq!(desk.tabs("w3").len(), 1, "{:?}", desk.tabs("w3"));
        }
        assert_eq!(desk.workspaces(), left);
        assert!(draft.exists());

        // It can be taken up again.
        for status in ["backlog", "ready"] {
            desk.0.ok(&["item", "move", "S-1", status]);
        }
        desk.start(1);
        assert_eq!(desk.list().len(), 4);
        assert!(draft.exists());
        assert_eq!(desk.worktree(1).join("draft"), draft);
    }
}

/// An older version has opened the shared workspace in the worktree of S-1. Herdr takes it for
/// that of S-1, and the tabs of S-2 were in there as well.
#[test]
fn a_shared_workspace_in_a_worktree_is_neither_used_nor_closed() {
    let desk = Desk::new("worktree", 2);
    desk.open(&desk.0.project, "mine");
    desk.start(1);
    desk.start(2);
    for at in [1, 2] {
        desk.commit_and_report(at, &format!("work-{at}"));
    }
    desk.herdr(&["workspace", "close", "w2"]);
    assert_eq!(desk.open_shared(&desk.worktree(1)), "w4");

    desk.review("approved");
    let tabs = |workspace: &str| desk.tabs(workspace).len();
    // Herdr opens no other one for this worktree, so S-1 is next to the human for now.
    assert_eq!((tabs("w1"), tabs("w4")), (2, 1), "{}", desk.log());
    desk.0.ok(&["item", "review", "start", "S-2"]);
    assert_eq!((tabs("w1"), tabs("w3"), tabs("w4")), (2, 2, 1));

    desk.accept(1);
    desk.tidy_up();
    assert_eq!(desk.workspaces(), ["mine", "[S-2] item 2", SHARED]);
}

/// How an older version may have left the shared workspace of the board in a worktree.
type Left = (&'static str, fn(&Desk, &Path));

/// What an older version has left can be seen in several ways, depending on what has happened
/// since. The board opens another one in the repository every time, once, and closes nothing.
#[test]
fn a_shared_workspace_from_a_worktree_is_not_used_in_shared_mode_either() {
    let cases: [Left; 8] = [
        ("the worktree is there", |desk, worktree| {
            desk.open_shared(worktree);
        }),
        ("the worktree is open twice", |desk, worktree| {
            // Herdr only names the older one as that of the worktree.
            desk.open(worktree, "its own");
            desk.open_shared(worktree);
        }),
        ("the worktree is gone", |desk, worktree| {
            desk.open_shared(worktree);
            desk.remove_worktree(worktree);
        }),
        ("Herdr has grouped it since", |desk, worktree| {
            desk.open_shared(worktree);
            let path = worktree.to_str().expect("UTF-8");
            let repository = desk.0.project.to_str().expect("UTF-8");
            let open = ["worktree", "open", "--cwd", repository, "--path", path];
            desk.herdr(&[&open[..], &["--label", SHARED]].concat());
            desk.remove_worktree(worktree);
            desk.restart();
        }),
        ("the board has forgotten it", |desk, worktree| {
            // It still has the name.
            desk.open(worktree, SHARED);
            desk.remove_worktree(worktree);
        }),
        ("Herdr has started again since", |desk, worktree| {
            desk.open_shared(worktree);
            desk.remove_worktree(worktree);
            desk.restart();
        }),
        ("only a tab in the repository is left", |desk, worktree| {
            desk.open_shared(worktree);
            desk.open_tab("w1", &desk.0.project);
            desk.remove_worktree(worktree);
            desk.herdr(&["tab", "close", "w1:t1"]);
        }),
        (
            "only a tab in another worktree is left",
            |desk, worktree| {
                desk.open_shared(worktree);
                let other = desk.add_worktree("other");
                desk.open_tab("w1", &other);
                desk.herdr(&["tab", "close", "w1:t1"]);
                desk.remove_worktree(worktree);
                desk.remove_worktree(&other);
                desk.restart();
            },
        ),
    ];
    for (case, happens) in cases {
        let desk = Desk::new("shared", 2);
        let worktree = desk.add_worktree("old");
        happens(&desk, &worktree);
        let before = desk.workspaces();

        desk.start(1);
        desk.start(2);

        assert_eq!(
            desk.workspaces(),
            [&before[..], &[SHARED.into()]].concat(),
            "{case}"
        );
        assert_eq!(desk.opened_and_closed(), (1, 0), "{case}: {}", desk.log());
        let new = desk.list().pop().expect("a workspace")["workspace_id"].clone();
        let project = fs::canonicalize(&desk.0.project).expect("the repository");
        for at in [1, 2] {
            assert_eq!(desk.item(at)["workspace_id"], new, "{case}");
            assert_eq!(desk.directory_of(at), project, "{case}");
        }
    }
}

/// What may have happened to the shared workspace of the board.
type Used = (&'static str, fn(&Desk));

/// A shared workspace in the repository stays the one of the board, whatever happens in there.
#[test]
fn the_shared_workspace_in_the_repository_goes_on_being_used() {
    let cases: [Used; 4] = [
        ("nothing has happened", |desk| {
            desk.open_shared(&desk.0.project);
        }),
        ("Herdr has started again", |desk| {
            desk.open_shared(&desk.0.project);
            desk.restart();
        }),
        ("the human has gone somewhere else in it", |desk| {
            desk.open_shared(desk.0.temp.path());
        }),
        ("its first tab was closed", |desk| {
            desk.open_shared(&desk.0.project);
            desk.open_tab("w1", &desk.0.project);
            desk.herdr(&["tab", "close", "w1:t1"]);
        }),
    ];
    for (case, happens) in cases {
        let desk = Desk::new("shared", 2);
        happens(&desk);

        desk.start(1);
        desk.start(2);

        assert_eq!(desk.workspaces(), [SHARED], "{case}");
        assert_eq!(desk.opened_and_closed(), (0, 0), "{case}");
    }
}

/// The repository of a board can be a worktree itself, or a directory in one.
#[test]
fn a_board_in_a_worktree_has_its_shared_workspace_there() {
    for inside in ["", "web"] {
        let desk = Desk::new("shared", 2);
        let place = desk.add_worktree("place").join(inside);
        fs::create_dir_all(&place).expect("a directory");
        let place = fs::canonicalize(&place).expect("a directory");
        let at = place.to_str().expect("UTF-8");
        desk.change_board("UPDATE board SET repo_root = ?1", at);
        // The board is not found by the directory any more.
        let start = |key: &str| desk.0.ok(&["--board", "demo", "item", "start", key]);

        start("S-1");
        desk.restart();
        start("S-2");

        assert_eq!(desk.workspaces(), [SHARED], "{inside:?}");
        assert_eq!(desk.opened_and_closed(), (1, 0), "{inside:?}");
        let panes = desk.herdr(&["pane", "list"]);
        for pane in panes["panes"].as_array().expect("panes") {
            assert_eq!(pane["cwd"], at, "{inside:?}");
        }
    }
}

/// Herdr takes such a workspace for the one of the repository if only tabs in there are left, but
/// does not group worktrees with it.
#[test]
fn worktrees_are_not_grouped_with_a_shared_workspace_from_a_worktree() {
    let desk = Desk::new("worktree", 2);
    let worktree = desk.add_worktree("old");
    let old = desk.open_shared(&worktree);
    desk.open_tab(&old, &desk.0.project);
    desk.remove_worktree(&worktree);
    desk.herdr(&["tab", "close", "w1:t1"]);

    desk.start(1);
    desk.start(2);

    // There is none that Herdr has opened by itself and named after the repository.
    assert_eq!(desk.workspaces(), [SHARED, SHARED, OWN, "[S-2] item 2"]);
    assert_eq!(desk.opened_and_closed(), (3, 0), "{}", desk.log());
    for at in [1, 2] {
        git(&desk.worktree(at), &["merge", "--quiet", "main"]);
        desk.commit_and_report(at, &format!("work-{at}"));
        desk.accept(at);
    }
    desk.tidy_up();
    assert_eq!(desk.workspaces(), [SHARED]);
    assert_eq!(desk.list()[0]["workspace_id"], old.as_str());
}

/// In `shared` mode the tabs of all items are in one workspace, and that is in the repository.
#[test]
fn the_shared_workspace_is_in_the_repository_whatever_a_tab_is_for() {
    let desk = Desk::new("shared", 2);
    desk.open(&desk.0.project, "mine");
    let database = desk.0.temp.path().join("state/scrum.db");
    let database = rusqlite::Connection::open(database).expect("open");
    // As what another Machine hands over.
    let mark = "UPDATE item SET always_worktree = 1 WHERE key = 'S-1'";
    assert_eq!(database.execute(mark, []).expect("mark"), 1);

    desk.start(1);
    desk.commit_and_report(1, "work");
    desk.review("approved");
    assert_eq!(desk.workspaces(), ["mine", OWN]);
    desk.start(2);
    assert_eq!(desk.workspaces(), ["mine", OWN, SHARED]);
    let shared = desk.list()[2].clone();
    let panes = desk.herdr(&["pane", "list"]);
    let mut panes = panes["panes"].as_array().expect("panes").iter();
    let pane = panes.find(|pane| pane["workspace_id"] == shared["workspace_id"]);
    let is_in = pane.expect("a pane")["cwd"].as_str().expect("a directory");
    assert_eq!(
        fs::canonicalize(is_in).expect("a directory"),
        fs::canonicalize(&desk.0.project).expect("a directory")
    );

    desk.accept(1);
    desk.tidy_up();
    assert_eq!(desk.workspaces(), ["mine", SHARED]);
    assert_eq!(desk.item(2)["workspace_id"], shared["workspace_id"]);
}

/// What is left of the two computers' workspaces once an item is done.
fn open_on(machines: &Machines) -> [Vec<String>; 2] {
    [&machines.mac, &machines.mini].map(|home| {
        let log = home.path("herdr.log");
        let listed = by_hand(&home.path("bin/herdr"), &log, &["workspace", "list"]);
        names(listed["workspaces"].as_array().expect("a list"))
    })
}

const AUTOMATIC: &str = "[boards.demo]\nworkspace_mode = \"worktree\"\n\
                         [review]\nauto = true\nauto_done = true\n";

/// Another machine has done the work. It is taken in, checked, reviewed and merged here.
#[test]
fn an_item_from_another_machine_goes_through_one_workspace() {
    for is_open in [true, false] {
        let machines = Machines::new(1, &format!("{AUTOMATIC}{FINALIZE}"));
        let mac = &machines.mac;
        if is_open {
            mac.has_workspace_in(&mac.path("demo"));
        }
        let repository = if is_open { "by hand" } else { SHARED };
        let commit = machines.commit(1, "work");
        succeeded(machines.report(1));
        machines.pass_on();
        assert_eq!(open_on(&machines)[0], [repository]);

        let said = run_tab(mac, &machines.take_ins()[0]);
        assert!(said.contains("S-1 is in Review"), "{said}");
        let own = [repository, "[S-1] work"];
        assert_eq!(open_on(&machines)[0], own);
        // `mini` has not run the checks, so they run here, before a Reviewer looks at it.
        run_last_tab(mac);
        assert_eq!(ran(mac), "tests lint");
        let token = review_token_from_log(&mac.path("herdr.log"));
        let docs = r#"[{"text": "docs are up to date", "met": true}]"#;
        let finish = ["item", "review", "finish", "S-1", "--token", &token];
        let verdict = ["--verdict", "approved", "--dod-json", docs];
        mac.ok(&[&finish[..], &verdict].concat());
        run_last_tab(mac);
        let token = finalize_token_from_log(&mac.path("herdr.log"));
        mac.ok(&["item", "finalize", "finish", "S-1", "--token", &token]);
        assert_eq!(status(mac, 1), "done");
        let repo = mac.path("demo");
        git(&repo, &["merge-base", "--is-ancestor", &commit, "main"]);

        let log = fs::read_to_string(mac.path("herdr.log")).expect("the log");
        let opened = if is_open { 1 } else { 2 };
        assert_eq!(counted(&log).0, opened, "{log}");
        // Every tab was in one of the two.
        let tabs = log.lines().filter(|it| it.starts_with("tab create "));
        let tabs: Vec<_> = tabs.collect();
        let first = "tab create --workspace w1 ";
        let elsewhere = tabs.iter().filter(|tab| tab.starts_with(first)).count();
        assert_eq!(elsewhere, usize::from(is_open), "{tabs:#?}");
        assert!(tabs.len() >= 3, "{tabs:#?}");

        let left: &[&str] = if is_open { &[repository] } else { &[] };
        for table in ["item_review", "item_finalize"] {
            let age = format!("UPDATE {table} SET finished_at = '2026-12-01T00:00:00Z'");
            database(mac).execute(&age, []).expect("age");
        }
        mac.ok(&["sync"]);
        mac.ok(&["sync"]);
        assert_eq!(open_on(&machines)[0], left, "{log}");
    }
}
