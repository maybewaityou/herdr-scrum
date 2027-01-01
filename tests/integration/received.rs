//! What another machine has dispatched to this computer: how its agents get started, and what
//! they do there. The hub is a stand-in, and so is what the main machine sends, except in the
//! tests at the end, where both computers do their part.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

use ring::digest;
use serde_json::{Value, json};

use crate::auto_review::succeeded;
use crate::common::{
    by_hand, for_at_most, git, git_run, list_agent, list_agents, record_worktree, track_workspaces,
    wait_until, while_test_runs, with_git, write_config,
};
use crate::dispatches::{database, item};
use crate::joined_boards::{LiveConnection, Machines, problem_until_confirmed};
use crate::messages::signed;
use crate::reports_from_machines::{
    CHECKS, commit_of_item, keep_herdr_log, ran, review_and_merge, run_tab, tab, tab_commands,
};
use crate::test_dispatch::{TestDispatch, dispatched};
use crate::test_hub::{Message, TestHub};
use crate::watch::Home;

/// The computer `mini`, which has joined the board `demo` of `mac` and only does something when
/// a test says so.
struct Mini {
    machines: Machines,
    /// Its clone.
    repo: PathBuf,
    log: PathBuf,
}

/// A `start` message that has yet to be sent.
struct Start {
    id: String,
    payload: Value,
    /// The commits that the Bundle leaves out, or `None` for a message without one.
    without: Option<String>,
}

impl Mini {
    fn new(config: &str) -> Self {
        Self::with_clone_in("demo", config)
    }

    fn with_clone_in(dir: &str, config: &str) -> Self {
        let machines = Machines::new();
        let mini = &machines.mini;
        let repo = mini.path(dir);
        fs::create_dir_all(&repo).expect("a directory");
        drop(machines.join_in(&repo));
        mini.configure(config);
        mini.ok(&["watch", "install"]);
        let log = mini.path("herdr.log");
        let this = Self {
            machines,
            repo,
            log,
        };
        this.home().has_workspace_in(&this.repo);
        this
    }

    fn hub(&self) -> &TestHub {
        &self.machines.hub
    }

    fn home(&self) -> &Home {
        &self.machines.mini
    }

    /// What the fake `herdr` knows.
    fn herdr(&self) -> PathBuf {
        PathBuf::from(format!("{}.state", self.log.display()))
    }

    /// Commit a file with this name on the Base Branch of the main machine.
    fn commit_on_mac(&self, file: &str) -> String {
        let repo = self.machines.mac.path("demo");
        fs::write(repo.join(file), "").expect("write");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "--quiet", "-m", file]);
        git(&repo, &["rev-parse", "HEAD"])
    }

    /// Dispatch number `number`, of the item `key`, from where the main machine is now.
    fn start(&self, number: usize, key: &str) -> Start {
        let dispatch = TestDispatch {
            id: format!("0b0e5c1a-0000-4000-8000-{number:012}"),
            key: key.to_string(),
            ..TestDispatch::default()
        };
        let mut payload = dispatch.start();
        let head = git(&self.machines.mac.path("demo"), &["rev-parse", "HEAD"]);
        payload["base"]["commit"] = json!(head);
        Start {
            id: dispatch.id,
            payload,
            without: None,
        }
    }

    fn send(&self, start: &Start) {
        let file = start.without.as_ref().map(|without| {
            let mac = self.machines.mac.path("demo");
            let bundle = self.machines.mac.path("bundle");
            let to = bundle.to_str().expect("UTF-8");
            git_run(&mac, &["bundle", "create", "--quiet", to, "main", without]);
            let bundle = fs::read(&bundle).expect("the bundle");
            let name = digest::digest(&digest::SHA256, &bundle);
            let name = name.as_ref().iter().map(|byte| format!("{byte:02x}"));
            let name: String = name.collect();
            self.hub().set_file("demo", &name, Some(&bundle));
            name
        });
        self.hub().put_message(signed(
            self.hub(),
            &self.machines.mac,
            ("mac", "mini"),
            &start.id,
            "start",
            &start.payload,
            file.as_deref(),
        ));
    }

    /// What the background timer does once a minute.
    fn step(&self) {
        succeeded(self.job().output().expect("run the job"));
        self.has_no_problem();
    }

    fn job(&self) -> Command {
        let mut job = self.home().start(&self.home().job());
        job.env("FAKE_HERDR_LOG", &self.log);
        job
    }

    /// Every message has been handled and sent.
    fn has_no_problem(&self) {
        let status = self.home().ok(&["hub", "status", "--json"]);
        let status: Value = serde_json::from_str(&status).expect("json");
        assert_eq!(status["messages"]["last_problem"], Value::Null, "{status}");
    }

    /// What `mini` has said so far, except for how the agents are that it has started and how far
    /// they have come. When it looks for the latter does not depend on the steps here.
    fn said(&self) -> impl Iterator<Item = Message> {
        let apart = ["agent", "progress"];
        let own = self.hub().machine_id("mini");
        let messages = self.hub().messages().into_iter();
        messages
            .filter(move |message| message.from == own && !apart.contains(&message.kind.as_str()))
    }

    /// That about the Dispatches, as `kind number`.
    fn answers(&self) -> Vec<String> {
        let answers = self.said().filter_map(|message| {
            let payload: Value = serde_json::from_str(&message.payload).expect("json");
            let number = payload["dispatch"].as_str()?.rsplit('-').next()?;
            Some(format!(
                "{} {}",
                message.kind,
                number.trim_start_matches('0')
            ))
        });
        answers.collect()
    }

    /// What the last message of `mini` contains.
    fn answer(&self) -> Value {
        let last = self.said().last().expect("a message");
        serde_json::from_str(&last.payload).expect("json")
    }

    fn calls(&self, start: &str) -> Vec<String> {
        let log = fs::read_to_string(&self.log).unwrap_or_default();
        let calls = log.lines().filter_map(|line| line.strip_prefix(start));
        calls.map(str::to_string).collect()
    }

    /// The commands of all tabs so far that start an agent.
    fn tabs(&self) -> Vec<String> {
        let commands = self.calls("pane run ").into_iter();
        let commands = commands.map(|call| call.split_once(' ').expect("a command").1.to_string());
        commands.collect()
    }

    /// The shell of such a tab, which does not know where the board is.
    fn shell(&self, command: &str) -> Command {
        let mut shell = with_git("sh");
        let path = std::env::var("PATH").unwrap_or_default();
        let bin = self.home().path("bin");
        shell
            .args(["-c", &format!("exec {command}")])
            .current_dir(&self.repo)
            .env("HOME", self.home().temp.path())
            .env("PATH", format!("{}:{path}", bin.display()))
            .env("HERDR_SOCKET_PATH", "/sessions/work/herdr.sock")
            .env("HERDR_BIN_PATH", bin.join("herdr"))
            .env("FAKE_HERDR_LOG", &self.log)
            .env_remove("HERDR_PLUGIN_STATE_DIR")
            .env_remove("HERDR_PLUGIN_CONFIG_DIR")
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
            .env_remove("HERDR_PANE_ID")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        shell
    }

    /// Have the newest tab start its agent.
    fn run_tab(&self) -> String {
        let command = self.tabs().pop().expect("a tab");
        let said = succeeded(self.shell(&command).output().expect("run the tab"));
        self.agents_are("working");
        said
    }

    /// Have Herdr know the agents that are linked to an item, with this status, and no others.
    fn agents_are(&self, status: &str) {
        let database = rusqlite::Connection::open(self.home().path("state/scrum.db"));
        let database = database.expect("open");
        let mut linked = database
            .prepare("SELECT agent_name, pane_id FROM item WHERE agent_name IS NOT NULL")
            .expect("prepare");
        let linked = linked.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
        let linked: Vec<(String, String)> = linked
            .and_then(Iterator::collect)
            .expect("the linked agents");
        let agents: Vec<_> = linked
            .iter()
            .map(|(name, pane)| (name.as_str(), pane.as_str(), status))
            .collect();
        list_agents(&self.log, &agents);
    }

    /// The names of the agents that were started so far.
    fn agents(&self) -> Vec<String> {
        let started = self.calls("agent start ").into_iter();
        let names = started.map(|call| call.split(' ').next().unwrap_or_default().to_string());
        names.collect()
    }

    /// What the agent with this name was told.
    fn brief(&self, name: &str) -> String {
        let log = fs::read_to_string(&self.log).unwrap_or_default();
        let start = format!("agent prompt {name} ");
        let (_, brief) = log.split_once(&start).expect("a brief");
        brief.to_string()
    }

    /// Where the branch of an item is checked out.
    fn worktree(&self, branch: &str) -> PathBuf {
        let list = git(&self.repo, &["worktree", "list", "--porcelain"]);
        let branch = format!("branch refs/heads/{branch}");
        let found = list
            .split("\n\n")
            .find(|it| it.trim_end().ends_with(&branch));
        let found = found.unwrap_or_else(|| panic!("{branch}: {list}"));
        let path = found.lines().next().expect("a line");
        PathBuf::from(path.strip_prefix("worktree ").expect("a path"))
    }

    /// Run a command as an agent does that works in `dir`.
    fn at(&self, dir: &Path, args: &[&str]) -> Output {
        let mut command = self.home().command(args);
        command.current_dir(dir).env("FAKE_HERDR_LOG", &self.log);
        command.output().expect("run herdr-scrum")
    }

    fn json_at(&self, dir: &Path, args: &[&str]) -> Value {
        let output = succeeded(self.at(dir, args));
        serde_json::from_str(&output).expect("json")
    }

    /// The item as the database of `mini` has it.
    fn own(&self, key: &str, column: &str) -> Value {
        let database = self.home().path("state/scrum.db");
        let database = rusqlite::Connection::open(database).expect("open");
        let select = format!("SELECT json_array({column}) FROM item WHERE key = ?1");
        let found = database.query_row(&select, [key], |row| row.get::<_, String>(0));
        let found: Value = serde_json::from_str(&found.expect("the item")).expect("json");
        found[0].clone()
    }
}

const BRANCH: &str = "scrum/demo/s-1";

/// What a computer starts for another one is up to the settings of that main machine.
#[test]
fn a_computer_that_starts_nothing_itself_works_for_others() {
    let mini = Mini::new("[machines.mini]\nassign = false\n");
    mini.send(&mini.start(1, "S-1"));
    mini.step();
    let said = mini.run_tab();
    assert!(said.contains(" works on S-1"), "{said}");
    mini.step();
    assert_eq!(mini.answers(), ["started 1"]);
}

/// While `config.toml` cannot be read, a start that has arrived waits in the queue of this
/// computer. The step still records it and stays online; once the file is readable again, the
/// next step opens the tab that starts its agent.
#[test]
fn an_unreadable_config_pauses_a_start_that_arrived() {
    let mini = Mini::new("");
    mini.send(&mini.start(1, "S-1"));
    let steps = mini.hub().times("machines.checkIn").len();
    write_config(&mini.home().path("config"), "broken = [");
    let output = mini.job().output().expect("run the job");
    assert!(
        !output.status.success(),
        "the sync reports the broken config: {output:?}"
    );
    assert!(
        mini.tabs().is_empty(),
        "no tab starts the agent: {:?}",
        mini.tabs()
    );
    assert!(
        mini.hub().times("machines.checkIn").len() > steps,
        "this computer stays online"
    );
    assert_eq!(mini.own("S-1", "status"), "ready");
    assert!(mini.own("S-1", "agent_name").is_null());

    mini.home().configure("");
    mini.step();
    assert_eq!(mini.tabs().len(), 1, "the next step starts the agent");
    let said = mini.run_tab();
    assert!(said.contains(" works on S-1"), "{said}");
    mini.step();
    assert_eq!(mini.answers(), ["started 1"]);
}

/// The tab that starts the agent is not in the worktree yet, and its workspace is the only one.
#[test]
fn a_dispatched_item_has_one_workspace_and_the_repository_none_that_nobody_uses() {
    for is_open in [true, false] {
        let mini = Mini::new("");
        if !is_open {
            let close = ["workspace", "close", "w1"];
            by_hand(&mini.home().path("bin/herdr"), &mini.log, &close);
        }
        mini.send(&mini.start(1, "S-1"));
        mini.step();
        mini.run_tab();
        for _ in 0..2 {
            mini.step();
        }
        assert_eq!(mini.answers(), ["started 1"]);

        assert_eq!(mini.calls("worktree create ").len(), 1);
        assert_eq!(mini.calls("worktree open "), [""; 0]);
        let opened = usize::from(!is_open);
        assert_eq!(mini.calls("workspace create ").len(), opened);
        assert_eq!(mini.calls("workspace close "), [""; 0]);
        assert_eq!(mini.own("S-1", "workspace_id"), "w2");
        let list = ["workspace", "list"];
        let open = by_hand(&mini.home().path("bin/herdr"), &mini.log, &list);
        let open = open["workspaces"].as_array().expect("a list").iter();
        let is_linked = open.map(|it| it["worktree"]["is_linked_worktree"].clone());
        assert_eq!(is_linked.collect::<Vec<_>>(), [false, true]);
    }
}

/// `mini` has a board `demo` of its own, so this one is `demo-2` there.
#[test]
fn an_agent_starts_where_the_main_machine_says_and_works_with_the_data_of_this_computer() {
    let mini = Mini::with_clone_in(
        "clone",
        "[agent_args]\nclaude = [\"--yes\"]\n[worktree]\nsetup = \"touch setup-of-mini\"\n\
         [dod]\nitems = [{ text = \"only here\" }]\n",
    );
    let repo = &mini.repo;
    let old = git(repo, &["rev-parse", "main"]);
    let new = mini.commit_on_mac("new");

    let mut start = mini.start(1, "S-1");
    let ran = mini.home().path("ran");
    let check = format!("pwd -P >> {}; test -f new", ran.display());
    let extra = json!({
        "language": "zh",
        "setup": "touch setup-of-mac",
        "definition_of_done": [{ "text": "it is new", "check": check }],
    });
    for (name, value) in extra.as_object().expect("an object") {
        start.payload[name] = value.clone();
    }
    start.payload["item"]["description"] = json!("the text of the main machine");
    start.without = Some(format!("^{old}"));
    mini.send(&start);
    mini.step();
    assert_eq!(mini.answers(), [""; 0], "the agent has yet to be started");
    let said = mini.run_tab();
    assert!(said.contains(" works on S-1"), "{said}");
    mini.step();
    assert_eq!(mini.answers(), ["started 1"]);
    let agent = mini.agents().pop().expect("an agent");
    assert_eq!(mini.answer()["agent_name"], agent);
    assert_eq!(mini.answer()["key"], "S-1");

    let worktree = mini.worktree(BRANCH);
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), new);
    assert_eq!(git(repo, &["rev-parse", "main"]), old);
    assert_eq!(git(repo, &["rev-parse", "hub/main"]), new);
    assert!(worktree.join("setup-of-mac").exists());
    assert!(!worktree.join("setup-of-mini").exists());
    let started = mini.calls("agent start ").pop().expect("an agent");
    assert!(
        started.contains("--kind claude") && started.ends_with("-- --yes"),
        "{started}"
    );
    let brief = mini.brief(&agent);
    for part in [
        "完成定义",
        "it is new",
        "git merge hub/main",
        "the text of the main machine",
    ] {
        assert!(brief.contains(part), "{part}: {brief}");
    }
    assert!(!brief.contains("only here"), "{brief}");
    let steps = "item steps S-1 0/N\n";
    assert_eq!(brief.matches(steps).count(), 1, "{brief}");

    // The agent has all of it from here, and everybody else sees the board of `mac`.
    let show = ["item", "show", "S-1", "--json"];
    let shown = mini.json_at(&worktree, &show);
    assert_eq!(shown["item"]["description"], "the text of the main machine");
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["item"]["agent_name"], agent);
    assert_eq!(shown["dod"]["entries"][0]["text"], "it is new", "{shown}");
    let by_others = mini.json_at(repo, &show);
    assert_eq!(by_others["item"]["title"], "first on mac");
    assert_eq!(by_others["item"]["status"], "backlog");
    let pane = shown["item"]["pane_id"].as_str().expect("a pane");
    let mut elsewhere = mini.home().command(&show);
    elsewhere.current_dir(repo).env("HERDR_PANE_ID", pane);
    let elsewhere = elsewhere.output();
    let elsewhere = succeeded(elsewhere.expect("run"));
    assert!(
        elsewhere.contains("the text of the main machine"),
        "{elsewhere}"
    );

    let before = mini.machines.mac.ok(&["export"]);
    succeeded(mini.at(
        &worktree,
        &["item", "block", "S-1", "--reason", "which one?"],
    ));
    assert_eq!(mini.own("S-1", "status"), "blocked");
    succeeded(mini.at(&worktree, &["item", "unblock", "S-1"]));
    // The criteria that its work is judged by are those on the main machine.
    let edited = mini.at(&worktree, &["item", "edit", "S-1", "--accept", "none"]);
    let why = crate::reports_from_machines::refused(edited);
    assert!(
        why.contains("can only be changed on its main machine mac"),
        "{why}"
    );
    assert_eq!(mini.own("S-1", "status"), "in_progress");
    // The main machine only gets what is committed.
    git(&worktree, &["add", "."]);
    git(&worktree, &["commit", "--quiet", "-m", "work"]);
    let work = git(&worktree, &["rev-parse", "HEAD"]);
    let checked = mini.json_at(&worktree, &["item", "check", "S-1", "--json"]);
    assert_eq!(checked["passed"], true, "{checked}");
    let real = fs::canonicalize(&worktree).expect("a directory");
    let ran = fs::read_to_string(ran).expect("it ran");
    assert_eq!(ran.trim_end(), real.to_str().expect("UTF-8"));
    let elsewhere = mini.at(&worktree, &["item", "move", "S-1", "done"]);
    let refused = String::from_utf8(elsewhere.stderr).expect("UTF-8");
    assert!(refused.contains("on its main machine mac"), "{refused}");
    let report = ["item", "move", "S-1", "review", "--summary", "it works"];
    succeeded(mini.at(&worktree, &report));
    assert_eq!(mini.own("S-1", "status"), "review");
    let shown = mini.json_at(&worktree, &show);
    assert_eq!(shown["completion_report"]["summary"], "it works", "{shown}");
    mini.step();
    assert_eq!(
        mini.answers(),
        ["started 1", "blocked 1", "unblocked 1", "report 1"]
    );
    let report = mini.answer();
    assert_eq!(report["commit"], work, "{report}");
    assert_eq!(report["checks"][0]["passed"], true, "{report}");
    assert_eq!(mini.machines.mac.ok(&["export"]), before);
}

/// From the directory of the clone, everybody sees the board of the main machine. So what they
/// change must not be the item that is hidden behind it, which only its agent works on.
#[test]
fn nobody_but_the_agent_changes_an_item_that_was_dispatched_to_this_computer() {
    let mini = Mini::new("");
    mini.send(&mini.start(1, "S-1"));
    mini.step();
    mini.run_tab();
    let worktree = mini.worktree(BRANCH);
    let pane = mini.own("S-1", "pane_id");
    let pane = pane.as_str().expect("a pane").to_string();
    let history = || {
        mini.own(
            "S-1",
            "(SELECT count(*) FROM item_event WHERE item_id = item.id)",
        )
    };
    let before = history();
    let block = ["item", "block", "S-1", "--reason", "which one?"];
    for args in [
        &block[..],
        &["item", "unblock", "S-1"],
        &["item", "check", "S-1"],
        &["item", "steps", "S-1", "1/3"],
        &["item", "move", "S-1", "review", "--summary", "it works"],
        &["item", "move", "S-1", "review"],
    ] {
        let why = crate::reports_from_machines::refused(mini.at(&mini.repo, args));
        for part in [
            "can only be changed on its main machine mac",
            "only the agent of S-1",
            "its pane or its worktree",
        ] {
            assert!(why.contains(part), "{args:?}: no {part:?} in {why}");
        }
    }
    assert_eq!(mini.own("S-1", "status"), "in_progress");
    assert_eq!(history(), before);
    // It is not about an item that is not here.
    let why = crate::reports_from_machines::refused(mini.at(&mini.repo, &["item", "block", "S-2"]));
    assert!(!why.contains("only the agent"), "{why}");

    // Its agent can be in any directory, and others that work for it have only the worktree.
    let mut from_pane = mini.home().command(&block);
    from_pane.current_dir(&mini.repo).env("HERDR_PANE_ID", pane);
    succeeded(from_pane.output().expect("run"));
    assert_eq!(mini.own("S-1", "status"), "blocked");
    succeeded(mini.at(&worktree, &["item", "unblock", "S-1"]));
    assert_eq!(mini.own("S-1", "status"), "in_progress");
}

/// Another Herdr session numbers its panes from 1 as well. A pane with the id of the item's
/// agent in another session is somebody else's, and cannot change the item.
#[test]
fn only_the_herdr_session_of_the_item_changes_it_from_the_pane() {
    let mini = Mini::new("");
    mini.send(&mini.start(1, "S-1"));
    mini.step();
    mini.run_tab();
    let pane = mini.own("S-1", "pane_id");
    let pane = pane.as_str().expect("a pane").to_string();
    let history = || {
        mini.own(
            "S-1",
            "(SELECT count(*) FROM item_event WHERE item_id = item.id)",
        )
    };
    let before = history();
    let block = ["item", "block", "S-1", "--reason", "which one?"];
    for args in [
        &block[..],
        &["item", "unblock", "S-1"],
        &["item", "check", "S-1"],
        &["item", "steps", "S-1", "1/3"],
    ] {
        let mut from_another = mini.home().command(args);
        from_another
            .current_dir(&mini.repo)
            .env("HERDR_PANE_ID", &pane)
            .env("HERDR_SOCKET_PATH", "/sessions/play/herdr.sock");
        let refused =
            crate::reports_from_machines::refused(from_another.output().expect("run herdr-scrum"));
        for part in ["only the agent of S-1", "its pane or its worktree"] {
            assert!(refused.contains(part), "{args:?}: no {part:?} in {refused}");
        }
    }
    assert_eq!(mini.own("S-1", "status"), "in_progress");
    assert_eq!(history(), before);

    // In the session of the item, the same pane is its agent.
    let mut from_pane = mini.home().command(&block);
    from_pane
        .current_dir(&mini.repo)
        .env("HERDR_PANE_ID", &pane);
    succeeded(from_pane.output().expect("run"));
    assert_eq!(mini.own("S-1", "status"), "blocked");
}

/// The setup of S-1 takes long, and that of S-2 fails.
#[test]
fn items_that_come_together_are_started_together_and_do_not_wait_for_each_other() {
    let mini = Mini::new("");
    let goes_on = mini.home().path("goes-on");
    let slow = format!(
        "while [ ! -e '{}' ] && {test_runs}; do sleep 0.05; done",
        goes_on.display(),
        test_runs = while_test_runs(&mini.home().path("")),
    );
    for (at, setup) in [slow.as_str(), "echo no disk; exit 3", "", ""]
        .iter()
        .enumerate()
    {
        let mut start = mini.start(at + 1, &format!("S-{}", at + 1));
        start.payload["branch"] = json!(format!("scrum/demo/s-{}", at + 1));
        start.payload["setup"] = json!(Some(setup).filter(|it| !it.is_empty()));
        mini.send(&start);
    }
    mini.step();
    let tabs = mini.tabs();
    assert_eq!(tabs.len(), 4, "{tabs:?}");
    let run = |command: &String| mini.shell(command).spawn().expect("run the tab");
    let mut running: Vec<Child> = tabs.iter().map(run).collect();
    for tab in running.drain(1..) {
        succeeded(tab.wait_with_output().expect("wait"));
    }
    mini.agents_are("working");
    mini.step();
    let mut answers = mini.answers();
    answers.sort_unstable();
    assert_eq!(answers, ["not_started 2", "started 3", "started 4"]);
    let failed = mini.hub().messages().into_iter();
    let failed = failed.filter(|message| message.kind == "not_started");
    let failed: Vec<String> = failed.map(|message| message.payload).collect();
    assert!(failed[0].contains("no disk"), "{failed:?}");
    assert_eq!(mini.own("S-1", "status"), "ready");
    // Its process is alive, so nobody takes it for interrupted.
    fs::write(&goes_on, "").expect("write");
    for tab in running {
        succeeded(tab.wait_with_output().expect("wait"));
    }
    mini.agents_are("working");
    mini.step();
    assert_eq!(mini.answers().pop().as_deref(), Some("started 1"));

    let mut agents = mini.agents();
    agents.sort_unstable();
    assert_eq!(
        agents,
        ["scrum-demo-s-1", "scrum-demo-s-3", "scrum-demo-s-4"]
    );
    let worktrees = [1, 3, 4].map(|at| mini.worktree(&format!("scrum/demo/s-{at}")));
    assert!(worktrees[0] != worktrees[1] && worktrees[1] != worktrees[2]);
    // No tab stays open that has done its work.
    let closed = fs::read_to_string(mini.herdr().join("closed")).expect("closed tabs");
    assert!(closed.lines().count() >= 4, "{closed}");
    mini.step();
    assert_eq!((mini.tabs().len(), mini.answers().len()), (4, 4));
}

#[test]
fn without_a_herdr_session_the_main_machine_hears_that_at_once() {
    let mini = Mini::new("");
    mini.send(&mini.start(1, "S-1"));
    let mut job = mini.job();
    job.env("HERDR_BIN_PATH", "/nonexistent/herdr");
    let failed = String::from_utf8(job.output().expect("run the job").stderr);
    let failed = failed.expect("UTF-8");
    assert!(failed.contains("read herdr agents"), "{failed}");
    mini.has_no_problem();
    assert_eq!(mini.answers(), ["not_started 1"]);
    let reason = mini.answer()["reason"].to_string();
    assert!(
        reason.contains("cannot open a tab in the Herdr session work"),
        "{reason}"
    );

    // It is dispatched again, once Herdr is open.
    mini.send(&mini.start(2, "S-1"));
    mini.step();
    mini.run_tab();
    mini.step();
    assert_eq!(mini.answers(), ["not_started 1", "started 2"]);
}

#[test]
fn missing_commits_are_asked_for_and_the_next_dispatch_brings_them() {
    let mini = Mini::new("");
    let old = git(&mini.repo, &["rev-parse", "main"]);
    let unknown = mini.commit_on_mac("one");
    let new = mini.commit_on_mac("two");
    let mut start = mini.start(1, "S-1");
    start.without = Some(format!("^{unknown}"));
    mini.send(&start);
    mini.step();
    let said = mini.run_tab();
    assert!(said.contains(&unknown), "{said}");
    mini.step();
    assert_eq!(mini.answers(), ["has 1"]);
    assert_eq!(mini.answer()["commits"], json!([old]));
    assert_eq!(mini.agents(), [""; 0]);

    let mut start = mini.start(2, "S-1");
    start.without = Some(format!("^{old}"));
    mini.send(&start);
    mini.step();
    mini.run_tab();
    mini.step();
    assert_eq!(mini.answers(), ["has 1", "started 2"]);
    let worktree = mini.worktree(BRANCH);
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), new);
}

/// The second one comes while the first one is still being prepared.
#[test]
fn a_dispatch_starts_one_agent_and_a_new_one_takes_its_place() {
    let mini = Mini::new("");
    let goes_on = mini.home().path("goes-on");
    let mut start = mini.start(1, "S-1");
    let slow = format!(
        "while [ ! -e '{}' ] && {test_runs}; do sleep 0.05; done",
        goes_on.display(),
        test_runs = while_test_runs(&mini.home().path("")),
    );
    start.payload["setup"] = json!(slow);
    mini.send(&start);
    mini.send(&start);
    mini.step();
    mini.send(&start);
    mini.step();
    let tabs = mini.tabs();
    assert_eq!(tabs.len(), 1, "{tabs:?}");
    let first = mini.shell(&tabs[0]).spawn().expect("run the tab");
    wait_until("a worktree", || !mini.calls("worktree create").is_empty());

    mini.send(&mini.start(2, "S-1"));
    mini.step();
    assert_eq!(
        mini.tabs().len(),
        1,
        "the first one is still in the worktree"
    );
    fs::write(&goes_on, "").expect("write");
    let said = succeeded(first.wait_with_output().expect("wait"));
    assert!(said.contains("was cancelled"), "{said}");
    mini.step();
    assert_eq!(mini.tabs().len(), 2);
    mini.run_tab();
    mini.step();
    assert_eq!(mini.answers(), ["started 2"]);
    assert_eq!(mini.agents(), ["scrum-demo-s-1"]);

    // The agent of an earlier Dispatch does not go on next to a new one.
    let pane = mini.own("S-1", "pane_id");
    let pane = pane.as_str().expect("a pane");
    crate::common::add_pane(&mini.log, pane, "w2:t1", "");
    fs::write(mini.worktree(BRANCH).join("draft"), "").expect("write");
    mini.send(&mini.start(3, "S-1"));
    mini.step();
    mini.run_tab();
    assert_eq!(mini.calls("pane close "), [pane]);
    mini.step();
    assert_eq!(mini.answers(), ["started 2", "started 3"]);
    assert!(mini.worktree(BRANCH).join("draft").exists());
}

/// The Main Machine hears of its agent, and does everything else.
#[test]
fn a_sync_follows_the_agent_of_an_item_that_came_from_another_machine() {
    let mini = Mini::new(
        "[facilitator]\nenabled = true\napproval_after_mins = 0\n[review]\nauto = true\n\
         [[boards.demo.dod.items]]\ntext = \"never\"\ncheck = \"false\"\n",
    );
    mini.send(&mini.start(1, "S-1"));
    mini.step();
    mini.run_tab();
    mini.step();
    let has = |status: &str| assert_eq!(mini.own("S-1", "status"), status);
    has("in_progress");
    mini.agents_are("blocked");
    mini.step();
    has("blocked");
    mini.agents_are("working");
    let mut sync = mini.home().command(&["sync", "--all-boards"]);
    let synced = succeeded(sync.env("FAKE_HERDR_LOG", &mini.log).output().expect("run"));
    assert!(
        synced.starts_with("[demo] S-1: Blocked -> In Progress"),
        "{synced}"
    );
    has("in_progress");

    let worktree = mini.worktree(BRANCH);
    let report = ["item", "move", "S-1", "review", "--summary", "it works"];
    succeeded(mini.at(&worktree, &report));
    mini.agents_are("idle");
    let tabs = mini.tabs();
    mini.step();
    has("review");
    assert_eq!(mini.tabs(), tabs, "nobody reviews it here");
    assert_eq!(mini.home().notifications(), "");
    assert!(!mini.home().path("state/backups").exists());
}

/// From the `start` message to the board of the main machine, with only the timers of both.
#[test]
fn the_main_machine_hears_how_an_agent_is_that_was_started_here() {
    let mini = Mini::new("");
    let mac = &mini.machines.mac;
    let own = database(mini.home());
    let old = "UPDATE sprint SET starts_on = '2020-01-01', ends_on = '2020-01-08'";
    own.execute(old, []).expect("an old sprint");
    let backups = mini.home().path("backups");
    mini.home().configure(&format!(
        "[sprint]\nauto_close = true\n[backup]\ndir = {backups:?}"
    ));
    mac.configure("enabled = true");
    mac.ok(&["item", "move", "S-1", "ready"]);
    let there = dispatched(&database(mac), "S-1", "mini");
    let start = mini.start(1, "S-1");
    assert_eq!(start.id, there.id);
    mini.send(&start);
    // Without what `step` checks: this `mac` does not know the message `started` yet.
    let step = || succeeded(mini.job().output().expect("run the job"));
    let on_mac = || {
        step();
        mac.ok(&["watch", "run"]);
        item(mac, "S-1")
    };
    step();
    mini.run_tab();
    assert_eq!(on_mac()["status"], "in_progress");
    let standup = mac.ok(&["standup"]);
    assert!(standup.contains("scrum-demo-s-1:working"), "{standup}");
    assert!(standup.contains("In Progress (on mini)"), "{standup}");
    let report: serde_json::Value =
        serde_json::from_str(&mac.ok(&["standup", "--json"])).expect("json");
    assert_eq!(report["today"][0]["key"], "S-1", "{report}");
    assert_eq!(report["today"][0]["machine"], "mini", "{report}");

    mini.agents_are("blocked");
    let shown = on_mac();
    assert_eq!(
        [&shown["status"], &shown["blocked_by"]],
        ["blocked", "agent"]
    );
    let told = mac.notifications();
    let waits = "S-1 needs you: its agent on mini is Waiting for Approval";
    assert!(told.contains(waits), "{told}");

    // The event hook is there before the timer.
    mini.agents_are("working");
    let event = json!({
        "event": "pane_agent_status_changed",
        "data": {
            "type": "pane_agent_status_changed", "pane_id": mini.own("S-1", "pane_id"),
            "workspace_id": "w1", "agent_status": "working", "agent": "claude",
        },
    });
    let mut hook = mini.home().command(&["agent-event"]);
    hook.env("FAKE_HERDR_LOG", &mini.log);
    hook.env("HERDR_PLUGIN_EVENT_JSON", event.to_string());
    let said = succeeded(hook.output().expect("run the hook"));
    assert!(said.contains("S-1: Blocked -> In Progress"), "{said}");
    assert_eq!(on_mac()["status"], "in_progress");

    let worktree = mini.worktree(BRANCH);
    let block = ["item", "block", "S-1", "--reason", "which one?"];
    succeeded(mini.at(&worktree, &block));
    let shown = on_mac();
    assert_eq!(
        [&shown["status"], &shown["blocked_by"]],
        ["blocked", "human"]
    );
    let told = mac.notifications();
    assert!(
        told.contains("S-1 needs you: blocked (on mini) · which one?"),
        "{told}"
    );
    succeeded(mini.at(&worktree, &["item", "unblock", "S-1"]));
    assert_eq!(on_mac()["status"], "in_progress");

    // It exits. In the first seconds that could only seem so.
    let age = "UPDATE item SET updated_at = '2026-12-01T00:00:00Z'";
    own.execute(age, []).expect("age");
    list_agents(&mini.log, &[]);
    assert_eq!(on_mac()["status"], "review");

    // `mac` does everything else for its board.
    assert!(!mini.home().notifications().contains("S-1 needs you"));
    assert!(!backups.exists());
    let closed = "SELECT count(*) FROM sprint WHERE state <> 'active'";
    let closed = own.query_row(closed, [], |row| row.get::<_, i64>(0));
    assert_eq!(closed.expect("read"), 0);
}

/// Whoever starts an agent is killed: while it prepares the worktree, and right after the agent
/// has started.
#[test]
fn an_interrupted_start_is_told_and_leaves_no_agent_behind() {
    let mini = Mini::new("");
    let mut start = mini.start(1, "S-1");
    let setup = format!("touch began; {}", for_at_most(600, &mini.home().path("")));
    start.payload["setup"] = json!(setup);
    mini.send(&start);
    mini.step();
    let mut tab = mini.shell(&mini.tabs()[0]).spawn().expect("run the tab");
    wait_until("the setup", || mini.herdr().join("wt/1/began").exists());
    tab.kill().expect("kill");
    tab.wait().expect("wait");
    mini.step();
    assert_eq!(mini.answers(), ["not_started 1"]);
    let reason = mini.answer()["reason"].clone();
    assert_eq!(reason, "starting its agent was interrupted");

    mini.send(&mini.start(2, "S-1"));
    mini.step();
    let slow = mini.herdr().join("prompt_slow");
    fs::write(&slow, "").expect("write");
    let mut tab = mini.shell(&mini.tabs()[1]).spawn().expect("run the tab");
    wait_until("a brief", || !mini.calls("agent prompt ").is_empty());
    tab.kill().expect("kill");
    tab.wait().expect("wait");
    fs::remove_file(&slow).expect("remove");
    list_agent(&mini.log, "scrum-demo-s-1", "w2:p1", "idle");
    crate::common::add_pane(&mini.log, "w2:p1", "w2:t1", "");
    mini.step();
    assert_eq!(mini.answers(), ["not_started 1", "not_started 2"]);
    assert_eq!(mini.calls("pane close "), ["w2:p1"]);
    assert_eq!(mini.own("S-1", "agent_name"), Value::Null);

    fs::remove_file(mini.herdr().join("agents.json")).expect("remove");
    mini.send(&mini.start(3, "S-1"));
    mini.step();
    mini.run_tab();
    mini.step();
    assert_eq!(mini.answers().pop().as_deref(), Some("started 3"));
}

/// Dispatch S-1 from `mac` to `mini`, kill its tab while the setup runs, and have the entry in
/// the Start Queue name the Herdr session `old`, as an earlier `watch install` session would.
fn interrupted_start_in_old_session(mini: &Mini) {
    let mac = &mini.machines.mac;
    let wait = for_at_most(600, &mini.home().path(""));
    let config = format!("[boards.demo.worktree]\nsetup = \"touch began; {wait}\"\n");
    mini.home().configure(&config);
    mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    mini.step();
    let mut tab = mini.shell(&mini.tabs()[0]).spawn().expect("run the tab");
    wait_until("the setup", || mini.herdr().join("wt/1/began").exists());
    tab.kill().expect("kill");
    tab.wait().expect("wait");
    let old = "/sessions/old/herdr.sock";
    let move_start = "UPDATE queued_start SET herdr_socket = ?1 WHERE state = 'queued'";
    database(mini.home())
        .execute(move_start, [old])
        .expect("move the start to the old session");
}

/// The earlier agent's Herdr session never answers. The Main Machine hears why after a while, and
/// the agent that may still be at work is left alone.
#[test]
fn an_interrupted_start_is_told_when_the_old_session_never_answers() {
    let mini = Mini::with_mac("enabled = true");
    let mac = &mini.machines.mac;
    interrupted_start_in_old_session(&mini);
    fs::write(mini.herdr().join("silent_sessions"), "old\n").expect("silence the old session");

    mini.step();
    assert_eq!(mini.answers(), [""; 0]);
    let shown = mini.shown_on_mac();
    assert_eq!(shown["item"]["status"], "ready");
    assert_eq!(shown["dispatch"]["machine"], "mini", "{shown}");

    let age = "UPDATE queued_start SET stop_failed_at = '2026-01-01T00:00:00Z'";
    database(mini.home())
        .execute(age, [])
        .expect("age the failure");
    mini.step();
    mini.step_of_mac();
    mini.has_answered(&["not_started"]);
    let reason = mini.answer()["reason"]
        .as_str()
        .expect("a reason")
        .to_string();
    for part in [
        "starting its agent was interrupted",
        "earlier agent",
        "within 10 minutes",
        "in the Herdr session old",
    ] {
        assert!(reason.contains(part), "no {part:?} in {reason}");
    }
    let shown = mini.shown_on_mac();
    assert_eq!(shown["item"]["status"], "ready");
    assert_eq!(shown["dispatch"], Value::Null, "{shown}");
    let history = mini.history_on_mac(1);
    assert_eq!(history[0].0, "dispatch_failed");
    assert_eq!(history[0].1, format!("on mini: {reason}"));
    let told = mac.notifications();
    assert!(
        told.contains("S-1") && told.contains("earlier agent"),
        "{told}"
    );
    assert_eq!(mini.calls("pane close "), [""; 0]);
    let queued = "SELECT COUNT(*) FROM queued_start WHERE state = 'queued'";
    let queued: i64 = database(mini.home())
        .query_row(queued, [], |row| row.get(0))
        .expect("count");
    assert_eq!(queued, 0);
}

/// The old session answers slowly. The interrupted start then ends as usual.
#[test]
fn a_slow_old_session_still_finishes_an_interrupted_start() {
    let mini = Mini::with_mac("enabled = true");
    interrupted_start_in_old_session(&mini);
    fs::write(mini.herdr().join("slow_sessions"), "old\n").expect("slow the old session");
    mini.step();
    mini.step_of_mac();
    mini.has_answered(&["not_started"]);
    assert_eq!(
        mini.answer()["reason"],
        "starting its agent was interrupted"
    );
    let shown = mini.shown_on_mac();
    assert_eq!(shown["item"]["status"], "ready");
    assert_eq!(shown["dispatch"], Value::Null, "{shown}");
}

/// A start goes on as usual while an earlier agent's session answers slowly.
#[test]
fn a_start_goes_on_while_an_earlier_agents_session_answers_slowly() {
    let mini = Mini::new("");
    start_in_an_old_session(&mini);
    fs::write(mini.herdr().join("slow_sessions"), "old\n").expect("slow the old session");

    mini.send(&mini.start(2, "S-1"));
    mini.step();
    let said = mini.run_tab();
    assert!(said.contains(" works on S-1"), "{said}");
    mini.step();
    assert_eq!(mini.answers(), ["started 1", "started 2"]);
}

/// Start S-1 once, and have the link and the Start Queue entry name the Herdr session `old`, as
/// an earlier `watch install` session would.
fn start_in_an_old_session(mini: &Mini) {
    mini.send(&mini.start(1, "S-1"));
    mini.step();
    mini.run_tab();
    mini.step();
    assert_eq!(mini.answers(), ["started 1"]);
    let old = "/sessions/old/herdr.sock";
    let database = database(mini.home());
    let link_is_old = "UPDATE item_event
        SET payload_json = json_set(payload_json, '$.herdr_socket', ?1)
        WHERE item_id = (SELECT id FROM item WHERE key = 'S-1')
          AND kind IN ('started', 'linked')";
    database.execute(link_is_old, [old]).expect("move the link");
    let start_was_old = "UPDATE queued_start SET herdr_socket = ?1";
    database
        .execute(start_was_old, [old])
        .expect("move the start");
}

/// The old session is busy at first and answers on a later step. The start waits without
/// starting another agent, and then goes on as usual.
#[test]
fn a_start_goes_on_after_an_old_session_that_was_busy_at_first_answers() {
    let mini = Mini::new("");
    start_in_an_old_session(&mini);
    fs::write(mini.herdr().join("silent_sessions"), "old\n").expect("silence the old session");

    mini.send(&mini.start(2, "S-1"));
    mini.step();
    assert_eq!(mini.answers(), ["started 1"]);
    assert_eq!(mini.agents().len(), 1, "no other agent while waiting");
    assert_eq!(mini.tabs().len(), 1, "no tab to start another agent yet");

    fs::remove_file(mini.herdr().join("silent_sessions")).expect("let the old session answer");
    mini.step();
    let said = mini.run_tab();
    assert!(said.contains(" works on S-1"), "{said}");
    mini.step();
    assert_eq!(mini.answers(), ["started 1", "started 2"]);
    assert_eq!(mini.agents().len(), 2);
}

/// The old session never answers. The Main Machine hears why after the same time as for an
/// interrupted start, and no other agent starts meanwhile.
#[test]
fn a_start_is_told_when_the_old_session_never_answers() {
    let mini = Mini::new("");
    start_in_an_old_session(&mini);
    fs::write(mini.herdr().join("silent_sessions"), "old\n").expect("silence the old session");

    mini.send(&mini.start(2, "S-1"));
    mini.step();
    assert_eq!(mini.answers(), ["started 1"]);
    assert_eq!(mini.agents().len(), 1, "no other agent while waiting");
    assert_eq!(mini.tabs().len(), 1, "no tab to start another agent yet");

    let age = "UPDATE queued_start SET stop_failed_at = '2026-01-01T00:00:00Z'";
    database(mini.home())
        .execute(age, [])
        .expect("age the failure");
    mini.step();
    let answers = mini.answers();
    assert_eq!(answers.len(), 2, "{answers:?}");
    assert_eq!(answers[0], "started 1");
    assert!(answers[1].starts_with("not_started 2"), "{answers:?}");
    let reason = mini.answer()["reason"]
        .as_str()
        .expect("a reason")
        .to_string();
    for part in [
        "earlier agent",
        "within 10 minutes",
        "in the Herdr session old",
        "try again",
    ] {
        assert!(reason.contains(part), "no {part:?} in {reason}");
    }
    assert_eq!(mini.agents().len(), 1, "no other agent");
    assert!(!mini.own("S-1", "agent_name").is_null(), "its link stays");
    let queued = "SELECT COUNT(*) FROM queued_start WHERE state = 'queued'";
    let queued: i64 = database(mini.home())
        .query_row(queued, [], |row| row.get(0))
        .expect("count");
    assert_eq!(queued, 0);
}

/// `mac` with the item S-1, which is Ready, and what it does itself.
impl Mini {
    fn with_mac(config: &str) -> Self {
        let mini = Self::new("[agent_args]\nclaude = [\"--yes\"]\n");
        let mac = &mini.machines.mac;
        mac.configure(config);
        mac.ok(&["watch", "install"]);
        mac.ok(&["item", "move", "S-1", "ready"]);
        // It hears which commits `mini` has. The live connection may have ended before it sent
        // that.
        mini.step();
        mini.step_of_mac();
        mini
    }

    fn step_of_mac(&self) {
        succeeded(self.machines.mac.tick());
        let status = self.machines.mac.ok(&["hub", "status", "--json"]);
        let status: Value = serde_json::from_str(&status).expect("json");
        assert_eq!(status["messages"]["last_problem"], Value::Null, "{status}");
    }

    /// The kinds of the answers so far.
    fn kinds(&self) -> Vec<String> {
        let answers = self.answers().into_iter();
        let kinds = answers.map(|it| it.split(' ').next().unwrap_or_default().to_string());
        kinds.collect()
    }

    /// The step only starts a process for the Base Branch that has arrived. Wait until that is
    /// done with it, and would not touch another clone any more.
    #[track_caller]
    fn wait_for_the_base_branch(&self) {
        let database = rusqlite::Connection::open(self.home().path("state/scrum.db"));
        let database = database.expect("open");
        let is_done = "SELECT EXISTS (SELECT 1 FROM received_base WHERE told IS NOT NULL)";
        wait_until("the base branch has arrived", || {
            let is_done = database.query_row(is_done, [], |row| row.get(0));
            is_done.expect("read")
        });
    }

    /// The answers so far are of these kinds. If not, the last one says why.
    #[track_caller]
    fn has_answered(&self, kinds: &[&str]) {
        assert_eq!(self.kinds(), kinds, "{}", self.answer());
    }

    fn shown_on_mac(&self) -> Value {
        let shown = self.machines.mac.ok(&["item", "show", "S-1", "--json"]);
        serde_json::from_str(&shown).expect("json")
    }

    /// The kinds and notes of the last events of S-1 on `mac`, the newest last.
    fn history_on_mac(&self, count: usize) -> Vec<(String, String)> {
        let shown = self.shown_on_mac();
        let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
        let events = shown["events"].as_array().expect("events").iter();
        let mut events: Vec<_> = events
            .map(|event| (text(&event["kind"]), text(&event["note"])))
            .collect();
        events.split_off(events.len().saturating_sub(count))
    }
}

/// First the setup fails on `mini`, and the human starts the item once more.
#[test]
fn a_start_on_the_main_machine_starts_an_agent_on_the_other_one() {
    let setup = |command: &str| {
        format!(
            "enabled = true\n[boards.demo.worktree]\nsetup = \"{command}\"\n\
             [[boards.demo.dod.items]]\ntext = \"it is new\"\ncheck = \"test -f new\"\n"
        )
    };
    let mini = Mini::with_mac(&setup("echo no disk; exit 3"));
    let mac = &mini.machines.mac;
    let new = mini.commit_on_mac("new");
    mac.ok(&["item", "edit", "S-1", "--description", "why it matters"]);

    mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    let shown = mini.shown_on_mac();
    assert_eq!(shown["item"]["status"], "ready");
    assert_eq!(shown["dispatch"]["machine"], "mini", "{shown}");
    mini.step();
    let said = mini.run_tab();
    assert!(said.contains("no disk"), "{said}");
    mini.step();
    mini.step_of_mac();
    let shown = mini.shown_on_mac();
    assert_eq!(shown["item"]["status"], "ready");
    assert_eq!(shown["dispatch"], Value::Null, "{shown}");
    let told = mac.notifications();
    assert_eq!(told.lines().count(), 1, "{told}");
    assert!(told.contains("S-1") && told.contains("no disk"), "{told}");
    assert_eq!(mini.agents(), [""; 0]);

    mac.configure(&setup("touch setup-of-mac"));
    mac.ok(&["item", "start", "S-1"]);
    mini.step();
    mini.run_tab();
    assert_eq!(mini.shown_on_mac()["item"]["status"], "ready");
    mini.step();
    mini.step_of_mac();
    mini.has_answered(&["not_started", "started"]);
    let shown = mini.shown_on_mac();
    let agent = mini.agents().pop().expect("an agent");
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["item"]["machine"], "mini");
    assert_eq!(shown["item"]["agent_name"], agent);
    let history = mini.history_on_mac(2);
    assert_eq!(history[1], ("started".into(), format!("{agent} on mini")));

    let worktree = mini.worktree(BRANCH);
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), new);
    assert!(worktree.join("setup-of-mac").exists());
    let brief = mini.brief(&agent);
    for part in ["it is new", "why it matters", "git merge hub/main"] {
        assert!(brief.contains(part), "{part}: {brief}");
    }
    assert_eq!(mac.notifications(), told);
}

/// Arguments for each difficulty that say which computer they belong to.
fn extra_args(computer: &str) -> String {
    let of = |name: &str| format!("{name} = [\"--{computer}-{name}\"]\n");
    let of_each = ["easy", "medium", "hard"].map(of).concat();
    format!("[agent_args]\nclaude = [\"--yes\"]\n[extra_agent_args.claude]\n{of_each}")
}

/// Have `mini` get the board as it is on `mac` now. On a busy computer, the start of an agent
/// does not wait for that long enough.
fn get_newest_copy(mini: &Mini) {
    let is_right = |output: &Output| output.status.success();
    let problem = problem_until_confirmed(mini.home(), &["item", "list"], is_right);
    assert_eq!(problem, None);
}

/// `mini` starts S-1, which has become hard on `mac` since it was dispatched. If `is_live`, `mac`
/// answers when `mini` asks for a new copy of the board. Returns the arguments of the agent.
fn args_of_an_item_that_has_become_hard(is_live: bool) -> String {
    let mini = Mini::with_mac(&extra_args("mac"));
    mini.home().configure(&extra_args("mini"));
    let mac = &mini.machines.mac;
    mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    mac.ok(&["item", "edit", "S-1", "--difficulty", "hard"]);
    mini.step();
    let _live = is_live.then(|| {
        let live = LiveConnection::of(mac);
        get_newest_copy(&mini);
        live
    });
    let asked = || mini.hub().times("boards.getCopy").len();
    let before = asked();
    mini.run_tab();
    assert!(asked() > before);
    let started = mini.calls("agent start ").pop().expect("an agent");
    let (_, args) = started.split_once(" -- ").expect("arguments");
    args.to_string()
}

/// The Dispatch does not say how hard the item is. The newest copy of the board does.
#[test]
fn an_agent_gets_the_arguments_of_its_own_computer_for_the_difficulty_over_there() {
    let args = args_of_an_item_that_has_become_hard(true);
    assert_eq!(args, "--yes --mini-hard");
}

/// The copy on `mini` is from before somebody has said how hard the item is.
#[test]
fn an_agent_starts_with_what_is_known_if_the_main_machine_does_not_answer() {
    let args = args_of_an_item_that_has_become_hard(false);
    assert_eq!(args, "--yes --mini-medium");
}

/// The human finds the item easier than they thought, and its agent has exited.
#[test]
fn a_new_agent_after_a_rework_there_gets_the_arguments_for_the_difficulty_of_now() {
    let mini = Mini::with_mac("");
    let mac = &mini.machines.mac;
    keep_herdr_log(mac);
    mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    mini.step();
    mini.run_tab();
    mini.step();
    mini.step_of_mac();

    let worktree = mini.worktree(BRANCH);
    git(
        &worktree,
        &["commit", "--quiet", "--allow-empty", "-m", "work"],
    );
    let report = ["item", "move", "S-1", "review", "--summary", "it works"];
    succeeded(mini.at(&worktree, &report));
    mini.step();
    mini.step_of_mac();
    run_tab(mac, &tab_commands(mac).pop().expect("a tab"));
    mac.ok(&["item", "edit", "S-1", "--difficulty", "easy"]);
    mac.ok(&["item", "rework", "S-1", "no tests"]);
    mini.step_of_mac();

    list_agents(&mini.log, &[]);
    mini.home().configure(&extra_args("mini"));
    let _live = LiveConnection::of(mac);
    get_newest_copy(&mini);
    mini.step();
    let started = || mini.calls("agent start ");
    wait_until("another agent has started", || started().len() == 2);
    let last = started().pop().expect("an agent");
    assert!(last.ends_with(" -- --yes --mini-easy"), "{last}");
}

/// All of it: the human starts the item on `mac`, its agent works on `mini`, and the result is
/// reviewed and merged on `mac`, although the board there works in the main checkout.
#[test]
fn an_item_that_is_started_on_another_machine_gets_through_to_done() {
    let mini = Mini::with_mac(&format!(
        "enabled = true\n[boards.demo]\nworkspace_mode = \"shared\"\n\
         [review]\nauto = true\nauto_done = true\n\
         [finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n{CHECKS}"
    ));
    let mac = &mini.machines.mac;
    keep_herdr_log(mac);

    mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    mini.step();
    mini.run_tab();
    mini.step();
    mini.step_of_mac();
    let shown = mini.shown_on_mac();
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["dispatch"]["machine"], "mini", "{shown}");

    let worktree = mini.worktree(BRANCH);
    fs::write(worktree.join("work"), "done\n").expect("write");
    git(&worktree, &["add", "work"]);
    git(&worktree, &["commit", "--quiet", "-m", "work"]);
    let commit = git(&worktree, &["rev-parse", "HEAD"]);
    succeeded(mini.at(&worktree, &["item", "check", "S-1"]));
    let report = ["item", "move", "S-1", "review", "--summary", "it works"];
    let follow_up = ["--follow-up", "it is slow"];
    succeeded(mini.at(&worktree, &[&report[..], &follow_up].concat()));
    mini.step();
    assert_eq!(mini.answers().len(), 2, "{:?}", mini.answers());
    // The agent exits before the report is taken in. An item without one would be in Review now.
    let age = "UPDATE item SET updated_at = '2026-12-01T00:00:00Z'";
    database(mini.home()).execute(age, []).expect("age");
    list_agents(&mini.log, &[]);
    mini.step();
    let last = mini.hub().messages().pop().expect("a message");
    assert_eq!(last.kind, "agent");
    assert!(last.payload.contains("gone"), "{}", last.payload);
    mini.step_of_mac();
    let shown = mini.shown_on_mac();
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["arrived_report"]["machine"], "mini", "{shown}");
    let take_in = tab_commands(mac).pop().expect("a tab");
    let said = run_tab(mac, &take_in);
    assert!(said.contains("S-1 is in Review"), "{said}");
    mini.step_of_mac();
    let shown = mini.shown_on_mac();
    assert_eq!(shown["item"]["status"], "review");
    assert_eq!(shown["completion_report"]["summary"], "it works");
    assert_eq!(shown["follow_ups"][0]["text"], "it is slow");
    assert_eq!(commit_of_item(mac, 1), commit);
    assert_eq!(ran(mini.home()), "tests lint");

    review_and_merge(mac, &commit);
}

/// `mini` has said that it has a commit, and then its clone was replaced by an older one.
#[test]
fn a_clone_that_has_lost_commits_gets_them_without_the_human() {
    let mini = Mini::with_mac("");
    let mac = &mini.machines.mac;
    let from = mac.path("demo");
    git(&from, &["branch", "old"]);
    mini.commit_on_mac("one");
    // It arrives with the Base Branch.
    mini.step_of_mac();
    mini.step();
    mini.wait_for_the_base_branch();
    mini.step();
    mini.step_of_mac();
    let old = git(&from, &["rev-parse", "old"]);
    assert_ne!(git(&mini.repo, &["rev-parse", "main"]), old);
    fs::remove_dir_all(&mini.repo).expect("remove the clone");
    fs::create_dir(&mini.repo).expect("a directory");
    let from = format!("file://{}", from.display());
    let clone = ["clone", "-q", "-b", "old", "--single-branch", &from, "."];
    git_run(&mini.repo, &clone);
    git(&mini.repo, &["branch", "-m", "main"]);
    let new = mini.commit_on_mac("two");

    mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    mini.step();
    mini.run_tab();
    mini.step();
    mini.has_answered(&["has"]);
    mini.step_of_mac();
    let shown = mini.shown_on_mac();
    assert_eq!(shown["item"]["status"], "ready");
    assert_eq!(shown["dispatch"]["machine"], "mini", "{shown}");
    mini.step();
    mini.run_tab();
    mini.step();
    mini.step_of_mac();
    mini.has_answered(&["has", "started"]);
    assert_eq!(mini.shown_on_mac()["item"]["status"], "in_progress");
    let worktree = mini.worktree(BRANCH);
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), new);
    assert_eq!(mac.notifications(), "");
}

/// `mini` hears of all of it at once.
#[test]
fn an_item_that_is_taken_back_before_it_starts_can_be_dispatched_again() {
    let mini = Mini::with_mac("");
    let mac = &mini.machines.mac;
    mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    mac.ok(&["item", "take-back", "S-1"]);
    mini.step_of_mac();
    let shown = mini.shown_on_mac();
    assert_eq!(shown["item"]["status"], "ready");
    assert_eq!(shown["item"]["machine"], Value::Null);
    assert_eq!(shown["dispatch"], Value::Null, "{shown}");
    mini.step();
    assert_eq!(mini.tabs(), [""; 0]);

    mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    mini.step();
    mini.run_tab();
    mini.step();
    mini.step_of_mac();
    mini.has_answered(&["started"]);
    assert_eq!(mini.shown_on_mac()["item"]["status"], "in_progress");
    assert_eq!(mini.agents().len(), 1);
    assert_eq!(mac.notifications(), "");
}

/// The hub keeps files for a limited time, and `mini` was off for longer.
#[test]
fn a_start_whose_commits_the_hub_has_lost_is_up_to_the_human() {
    let mini = Mini::with_mac("enabled = true\n");
    let mac = &mini.machines.mac;
    mini.commit_on_mac("new");
    mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    let sent = mini.hub().messages().into_iter();
    let start = { sent }.find(|message| message.kind == "start");
    let file = start.and_then(|start| start.file).expect("a bundle");
    mini.hub().set_file("demo", &file, None);

    // The first step has something to complain about, and the second one sends the answer.
    for _ in 0..2 {
        succeeded(mini.job().output().expect("run the job"));
    }
    mini.step_of_mac();
    mini.has_answered(&["not_started"]);
    assert_eq!(mini.tabs(), [""; 0]);
    let shown = mini.shown_on_mac();
    assert_eq!(shown["item"]["status"], "ready");
    assert_eq!(shown["dispatch"], Value::Null, "{shown}");
    let why = "on mini: the hub has lost the file with the commits";
    let failed = ("dispatch_failed".to_string(), why.to_string());
    assert_eq!(mini.history_on_mac(1), [failed]);
    let told = mac.notifications();
    assert!(told.contains("S-1") && told.contains(why), "{told}");
}

/// The agent had made a commit that the main machine has never seen, and that one has gone on.
#[test]
fn an_item_that_comes_back_to_a_machine_goes_on_with_what_is_there() {
    let mini = Mini::with_mac("");
    let mac = &mini.machines.mac;
    let start = || {
        mac.ok(&["item", "start", "S-1", "--on", "mini"]);
        mini.step();
        mini.run_tab();
        mini.step();
        mini.step_of_mac();
        let shown = mini.shown_on_mac();
        assert_eq!(
            shown["item"]["status"],
            "in_progress",
            "{:?}",
            mini.answer()
        );
    };
    let commit = |file: &str| {
        let worktree = mini.worktree(BRANCH);
        fs::write(worktree.join(file), "").expect("write");
        git(&worktree, &["add", "."]);
        git(&worktree, &["commit", "--quiet", "-m", file]);
        git(&worktree, &["rev-parse", "HEAD"])
    };
    start();
    let first = commit("one");
    let worktree = mini.worktree(BRANCH);
    fs::write(worktree.join("draft"), "half").expect("write");
    mac.ok(&["item", "take-back", "S-1"]);
    mini.step_of_mac();
    mini.step();
    assert_eq!(mini.own("S-1", "agent_name"), Value::Null);
    mini.agents_are("gone");

    let newer = mini.commit_on_mac("newer");
    start();
    assert_eq!(mini.agents().len(), 2);
    assert_eq!(mini.worktree(BRANCH), worktree);
    let draft = fs::read_to_string(worktree.join("draft"));
    assert_eq!(draft.expect("read"), "half");
    assert_eq!(git(&mini.repo, &["rev-parse", "hub/main"]), newer);

    let second = commit("two");
    let report = ["item", "move", "S-1", "review", "--summary", "it works"];
    succeeded(mini.at(&worktree, &report));
    mini.step();
    mini.step_of_mac();
    // In the tab that was opened for it.
    let attempt = "SELECT 'item take-in S-1 --attempt ' || id FROM report_attempt";
    let take_in = database(mac).query_row(attempt, [], |row| row.get::<_, String>(0));
    let take_in = take_in.expect("an attempt");
    let mut take_in = mac.command(&take_in.split(' ').collect::<Vec<_>>());
    let log = mac.path("herdr.log");
    track_workspaces(&log);
    succeeded(take_in.env("FAKE_HERDR_LOG", log).output().expect("run"));
    assert_eq!(mini.shown_on_mac()["item"]["status"], "review");
    let repo = mac.path("demo");
    assert_eq!(git(&repo, &["rev-parse", BRANCH]), second);
    let commits = git(&repo, &["rev-list", BRANCH]);
    assert!(commits.contains(&first), "{commits}");
}

/// An item that somebody has begun on `mac`, in a worktree of its own there.
impl Mini {
    fn begun_on_mac(&self) -> PathBuf {
        let repo = self.machines.mac.path("demo");
        fs::write(repo.join("code"), "as it was\n").expect("write");
        fs::write(repo.join("old"), "").expect("write");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "--quiet", "-m", "code"]);
        let worktree = self.machines.mac.path("worktree");
        let to = worktree.to_str().expect("UTF-8");
        git_run(&repo, &["worktree", "add", "--quiet", "-B", BRANCH, to]);
        let board = self.machines.mac.path("state/scrum.db");
        record_worktree(&board, "demo", "S-1", &worktree);
        fs::write(worktree.join("one"), "").expect("write");
        git(&worktree, &["add", "."]);
        git(&worktree, &["commit", "--quiet", "-m", "one"]);
        fs::write(worktree.join("code"), "half done\n").expect("write");
        fs::write(worktree.join("new"), "new\n").expect("write");
        fs::remove_file(worktree.join("old")).expect("remove");
        worktree
    }

    /// Start S-1 on `mini`, up to the answer.
    fn start_from_mac(&self) -> String {
        let mac = &self.machines.mac;
        mac.ok(&["item", "start", "S-1", "--on", "mini"]);
        self.step();
        let said = self.run_tab();
        self.step();
        self.step_of_mac();
        let status = &self.shown_on_mac()["item"]["status"];
        assert_eq!(status, "in_progress", "{:?}", self.answer());
        said
    }

    fn brief_of_last_agent(&self) -> String {
        let log = fs::read_to_string(&self.log).unwrap_or_default();
        let (_, brief) = log.rsplit_once("agent prompt ").expect("a brief");
        brief.to_string()
    }
}

const AS_BEGUN: &str = "M code\n D old\n?? new";

fn status(worktree: &Path) -> String {
    git(worktree, &["status", "--porcelain"])
}

fn read(worktree: &Path, name: &str) -> String {
    fs::read_to_string(worktree.join(name)).expect("read")
}

/// Whatever was done on `mac` is there on `mini`, and `mac` can take in what becomes of it.
#[test]
fn work_that_was_begun_on_the_main_machine_goes_on_at_another_one() {
    let mini = Mini::with_mac("");
    let mac = &mini.machines.mac;
    write_config(&mac.path("config"), "agent_language = \"zh\"\n");
    let from = mini.begun_on_mac();
    let repo = mac.path("demo");
    let one = git(&from, &["rev-parse", "HEAD"]);
    // A human has returned it before.
    let returned = "INSERT INTO item_event (item_id, at, kind, note)
                    SELECT id, '2026-12-28T10:00:00Z', 'rework_requested', '重试没有测试'
                    FROM item WHERE key = 'S-1'";
    database(mac).execute(returned, []).expect("return");
    // `mini` has the newest commit of the Base Branch, which the work does not contain.
    let newer = mini.commit_on_mac("newer");
    let fetch = [
        "fetch",
        "--quiet",
        repo.to_str().expect("UTF-8"),
        "main:refs/remotes/hub/main",
    ];
    git_run(&mini.repo, &fetch);

    let said = mini.start_from_mac();
    assert!(said.contains("goes on with the commits"), "{said}");
    let worktree = mini.worktree(BRANCH);
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), one);
    assert_eq!(status(&worktree), AS_BEGUN);
    assert_eq!(read(&worktree, "code"), "half done\n");
    assert_eq!(read(&worktree, "new"), "new\n");
    assert_eq!(git(&mini.repo, &["rev-parse", "hub/main"]), newer);
    assert_eq!(
        (status(&from), read(&from, "code")),
        (AS_BEGUN.into(), "half done\n".into())
    );

    let brief = mini.brief_of_last_agent();
    for part in [
        "在机器 `mac` 上已经做过一部分",
        "`git log hub/main..HEAD`",
        "不要从头来",
        "已从 Review 退回 1 次",
    ] {
        assert!(brief.contains(part), "{part}: {brief}");
    }
    assert_eq!(brief.matches("重试没有测试").count(), 1, "{brief}");

    // The agent commits all of it. On `mac`, the same changes are still in the worktree.
    fs::write(worktree.join("code"), "done\n").expect("write");
    git(&worktree, &["add", "--all"]);
    git(&worktree, &["commit", "--quiet", "-m", "two"]);
    let two = git(&worktree, &["rev-parse", "HEAD"]);
    let report = ["item", "move", "S-1", "review", "--summary", "it works"];
    succeeded(mini.at(&worktree, &report));
    mini.step();
    keep_herdr_log(mac);
    mini.step_of_mac();
    let take_in = tab_commands(mac).pop().expect("a tab");
    let taken_in = tab(mac, &take_in).output().expect("run the tab");
    let warned = String::from_utf8_lossy(&taken_in.stderr).into_owned();
    succeeded(taken_in);
    let place = "kept at refs/scrum/outgoing/s-1";
    assert!(warned.contains(place), "{warned}");
    assert_eq!(mini.shown_on_mac()["item"]["status"], "review");
    assert_eq!(git(&from, &["rev-parse", "HEAD"]), two);
    assert_eq!(
        (status(&from), read(&from, "code")),
        (String::new(), "done\n".into())
    );
    let sent = git(&repo, &["show", "refs/scrum/outgoing/s-1:code"]);
    assert_eq!(sent, "half done");
}

/// The agent on `mini` had got further than `mac` knows, and then somebody has begun it there.
#[test]
fn what_only_the_other_machine_has_is_kept_when_other_work_comes() {
    let mini = Mini::with_mac("");
    let mac = &mini.machines.mac;
    mini.start_from_mac();
    let worktree = mini.worktree(BRANCH);
    fs::write(worktree.join("own"), "").expect("write");
    git(&worktree, &["add", "."]);
    git(&worktree, &["commit", "--quiet", "-m", "own"]);
    let own = git(&worktree, &["rev-parse", "HEAD"]);
    fs::write(worktree.join("draft"), "half\n").expect("write");
    mac.ok(&["item", "take-back", "S-1"]);
    mini.step_of_mac();
    mini.step();
    mini.agents_are("gone");

    let from = mini.begun_on_mac();
    let said = mini.start_from_mac();
    assert_eq!(mini.worktree(BRANCH), worktree);
    let one = git(&from, &["rev-parse", "HEAD"]);
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), one);
    assert_eq!(status(&worktree), AS_BEGUN);
    assert!(!worktree.join("draft").exists());

    let shown = mini.json_at(&worktree, &["item", "show", "S-1", "--json"]);
    let events = shown["events"].as_array().expect("events").iter();
    let mut kept = events.filter(|event| event["kind"] == "own_work_kept");
    let note = kept.next().expect("it is kept")["note"].as_str();
    assert!(kept.next().is_none());
    let place = "what was only on this computer is kept at ";
    let kept = note.and_then(|note| note.strip_prefix(place));
    let kept = kept.expect("a place");
    assert_eq!(git(&mini.repo, &["show", &format!("{kept}:draft")]), "half");
    assert_eq!(git(&mini.repo, &["rev-parse", &format!("{kept}^")]), own);
    assert!(said.contains(kept), "{said}");
    let brief = mini.brief_of_last_agent();
    assert!(brief.contains("on the machine `mini`"), "{brief}");
    assert!(
        brief.contains(&format!("`git diff HEAD {kept}`")),
        "{brief}"
    );
}

/// The hub does not get a file that nobody needs. Without the commits it is of no use.
#[test]
fn earlier_work_that_is_there_already_needs_no_file() {
    let mini = Mini::with_mac("");
    let from = mini.begun_on_mac();
    let one = git(&from, &["rev-parse", "HEAD"]);
    let mut start = mini.start(1, "S-1");
    start.payload["format"] = json!(2);
    start.payload["continue"] = json!({ "from": "mac", "commit": one, "changes": null });
    mini.send(&start);
    mini.step();
    mini.run_tab();
    mini.step();
    assert_eq!(mini.answers(), ["has 1"]);
    assert_eq!(mini.agents(), [""; 0]);

    let mac = mini.machines.mac.path("demo");
    let mac = mac.to_str().expect("UTF-8");
    let fetch = ["fetch", "--quiet", mac, &format!("{BRANCH}:refs/fetched")];
    git_run(&mini.repo, &fetch);
    let again = mini.start(2, "S-1");
    start.id = again.id;
    mini.send(&start);
    mini.step();
    mini.run_tab();
    mini.step();
    assert_eq!(mini.answers(), ["has 1", "started 2"]);
    let worktree = mini.worktree(BRANCH);
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), one);
    assert_eq!(status(&worktree), "");
}

/// The main machine has a message for the agent, which only this computer can find.
#[test]
fn a_message_from_the_main_machine_gets_to_the_agent_that_was_started_here() {
    let mini = Mini::new("");
    let start = mini.start(1, "S-1");
    mini.send(&start);
    mini.step();
    mini.run_tab();
    let agent = mini.agents().pop().expect("an agent");
    for (number, text) in ["commit first", "then go on"].iter().enumerate() {
        let payload = json!({
            "format": 1, "key": "S-1", "dispatch": start.id, "text": text,
        });
        mini.hub().put_message(signed(
            mini.hub(),
            &mini.machines.mac,
            ("mac", "mini"),
            &format!("0b0e5c1a-0000-4000-9000-{number:012}"),
            "prompt",
            &payload,
            None,
        ));
    }
    mini.step();
    let start = format!("agent prompt {agent} ");
    let got = || {
        let calls = mini.calls(&start).into_iter();
        calls.skip_while(|text| text != "commit first").collect()
    };
    wait_until("the agent has both", || {
        let got: Vec<String> = got();
        got.len() == 2
    });
    let got: Vec<String> = got();
    assert_eq!(got, ["commit first", "then go on"]);
    mini.step();
    assert_eq!(mini.answers(), ["started 1"], "nothing else to say");
}

/// The main machine keeps the count of a dispatched item, so the limit here does not warn
/// when its agent unblocks it.
#[test]
fn an_unblock_at_another_machine_warns_nothing_past_the_limit_there() {
    let mini = Mini::new("[wip_limits]\nin_progress = 0\n");
    let start = mini.start(1, "S-1");
    mini.send(&start);
    mini.step();
    let said = mini.run_tab();
    assert!(said.contains(" works on S-1"), "{said}");
    mini.step();
    let worktree = mini.worktree(BRANCH);
    let block = ["item", "block", "S-1", "--reason", "which one?"];
    succeeded(mini.at(&worktree, &block));
    let output = mini.at(&worktree, &["item", "unblock", "S-1"]);
    assert!(output.status.success(), "{output:?}");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8");
    assert!(!stderr.contains("WIP limit"), "{stderr}");
    assert_eq!(mini.own("S-1", "status"), "in_progress");
}
