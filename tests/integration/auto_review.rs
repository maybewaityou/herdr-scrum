//! Automatic Review: an explicit move to Review starts the Definition of Done
//! checks in a tab. What follows from them is in `auto_rework.rs`.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::Value;

use crate::common::{
    PATIENCE, fake_herdr, for_at_most, git, git_init, herdr_scrum, keep_settle_grace, link_script,
    list_agent, path_with_git, scrum, with_git, write_config,
};

pub const AUTO: &str = "[review]\nauto = true\n";
pub const PANE: &str = "w1:p1";

/// The first check always passes, the second one once `ok` exists. Both leave a
/// line in `ran`, outside of the repository.
pub const CHECKS: &str = r#"
[dod]
items = [
  { text = "lint clean", check = "echo lint >> ../ran" },
  { text = "tests pass", check = "echo test >> ../ran; echo 'the cause' >&2; test -f ok" },
  { text = "docs updated" },
]
"#;

/// A command that goes on while `hold` exists, and leaves a line in `ran` when it begins and
/// ends. It also ends when the tests are gone, which may have been killed.
pub fn slow() -> String {
    let tests = std::process::id();
    format!(
        "echo begin >> ../ran; while test -f ../hold && kill -0 {tests} 2>/dev/null; \
         do sleep 0.02; done; echo end >> ../ran"
    )
}

/// Writes a line next to the path that it is called by.
const NOTIFY: &str = r#"#!/bin/sh
printf '%s|%s\n' "$1" "$2" >> "${0%/*}/notifications"
"#;

/// A Git repository whose board has S-1 in progress, done by the agent `dev`.
///
/// Its commands keep the settle grace long, because the tests of Automatic Review rely on a
/// freshly started Reviewer or Finalizer not being taken for stopped while they run; a test that
/// wants a stop ages the time by a minute or more.
pub struct Board {
    pub temp: tempfile::TempDir,
    pub project: PathBuf,
    pub herdr: PathBuf,
    pub log: PathBuf,
}

impl Board {
    pub fn new(config: &str) -> Self {
        let board = Self::with_an_item(config);
        for args in [
            &["item", "move", "S-1", "in-progress"][..],
            &["item", "link", "S-1", "--pane", PANE, "--agent", "dev"],
        ] {
            board.ok(args);
        }
        board
    }

    /// The same with S-1 in Ready.
    pub fn with_an_item(config: &str) -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let project = temp.path().join("demo");
        fs::create_dir_all(&project).expect("project dir");
        git_init(&project);
        let (herdr, log) = fake_herdr(temp.path());
        let board = Self {
            temp,
            project,
            herdr,
            log,
        };
        board.configure(config);
        for args in [
            &["item", "new", "retry uploads"][..],
            &["item", "move", "S-1", "ready"],
        ] {
            board.ok(args);
        }
        board
    }

    /// Notifications are appended to a file; see [`Board::notifications`].
    pub fn configure(&self, config: &str) {
        let script = self.temp.path().join("notify.sh");
        if !script.exists() {
            link_script(&script, NOTIFY);
        }
        let notifications = format!(
            "[notifications]\nenabled = true\ncommand = \"{}\"\n",
            script.display()
        );
        write_config(&self.temp.path().join("config"), &(notifications + config));
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = herdr_scrum();
        command
            .args(args)
            .current_dir(&self.project)
            .env("HERDR_PLUGIN_STATE_DIR", self.temp.path().join("state"))
            .env("HERDR_PLUGIN_CONFIG_DIR", self.temp.path().join("config"))
            .env("PATH", self.path())
            .env("HERDR_SOCKET_PATH", self.socket())
            .env("HERDR_BIN_PATH", &self.herdr)
            .env("FAKE_HERDR_LOG", &self.log)
            .env_remove("HERDR_PANE_ID")
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON");
        keep_settle_grace(&mut command);
        command
    }

    /// Where stand-ins for other programs go. They come before all others.
    pub fn bin(&self) -> PathBuf {
        self.temp.path().join("bin")
    }

    fn path(&self) -> String {
        let path = path_with_git(&std::env::var("PATH").unwrap_or_default());
        format!("{}:{path}", self.bin().display())
    }

    /// The one Herdr server that the commands and the tabs belong to, wherever the tests
    /// run.
    fn socket(&self) -> PathBuf {
        self.temp.path().join("herdr.sock")
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run herdr-scrum")
    }

    /// What a command that succeeds prints.
    pub fn ok(&self, args: &[&str]) -> String {
        succeeded(self.run(args))
    }

    pub fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    pub fn report(&self) -> String {
        self.ok(&["item", "move", "S-1", "review", "--summary", "it works"])
    }

    pub fn show(&self) -> Value {
        let shown = self.ok(&["item", "show", "S-1", "--json"]);
        serde_json::from_str(&shown).expect("valid json")
    }

    pub fn round(&self) -> Value {
        self.show()["check_round"].clone()
    }

    /// How far Automatic Review has come; empty when there is none.
    pub fn step(&self) -> String {
        let step = &self.show()["auto_review"]["step"];
        step.as_str().unwrap_or_default().to_string()
    }

    /// The current review round, as `item review show` prints it.
    pub fn review(&self) -> Value {
        let shown = self.ok(&["item", "review", "show", "S-1", "--json"]);
        serde_json::from_str::<Value>(&shown).expect("valid json")["current"].clone()
    }

    /// What the agent `name` was told so far.
    pub fn prompts(&self, name: &str) -> Vec<String> {
        let log = fs::read_to_string(&self.log).unwrap_or_default();
        let start = format!("agent prompt {name} ");
        let mut prompts = Vec::new();
        for (at, _) in log.match_indices(&start) {
            let prompt = &log[at + start.len()..];
            // The next command begins with one of these.
            let end = ["\nagent ", "\ntab ", "\npane ", "\nworkspace "]
                .iter()
                .filter_map(|next| prompt.find(next))
                .min();
            prompts.push(prompt[..end.unwrap_or(prompt.len())].to_string());
        }
        prompts
    }

    /// The verdict of the Reviewer that was started last.
    pub fn verdict(&self, verdict: &str, note: &str) -> Command {
        let reviewer = self.review()["reviewer_agent"].clone();
        let brief = self.prompts(reviewer.as_str().expect("a Reviewer")).pop();
        let brief = brief.expect("a brief");
        let (_, token) = brief.rsplit_once(" --token ").expect("token");
        let token = token.split_whitespace().next().expect("token");
        self.command(&[
            "item",
            "review",
            "finish",
            "S-1",
            "--verdict",
            verdict,
            "--note",
            note,
            "--token",
            token,
        ])
    }

    pub fn events(&self, kind: &str) -> usize {
        let shown = self.show();
        let events = shown["events"].as_array().expect("events");
        events.iter().filter(|event| event["kind"] == kind).count()
    }

    /// The commands that tabs were told to run, oldest first.
    pub fn tab_commands(&self) -> Vec<String> {
        let log = fs::read_to_string(&self.log).unwrap_or_default();
        log.lines()
            .filter_map(|line| line.strip_prefix("pane run "))
            .map(|line| line.split_once(' ').expect("a command").1.to_string())
            .collect()
    }

    /// The shell of the newest tab.
    pub fn tab(&self) -> Command {
        self.shell(self.tab_commands().last().expect("a tab"))
    }

    /// A tab that was told to run `command`. It does not have the environment of the
    /// process that opened it.
    pub fn shell(&self, command: &str) -> Command {
        // `exec` lets a test kill the command without a shell around it.
        let command = format!("exec {command}");
        let mut shell = with_git("sh");
        shell
            .args(["-c", &command])
            .current_dir(&self.project)
            .env("HOME", self.temp.path())
            .env("PATH", self.path())
            .env("HERDR_SOCKET_PATH", self.socket())
            .env("HERDR_BIN_PATH", &self.herdr)
            .env("FAKE_HERDR_LOG", &self.log)
            .env_remove("HERDR_PLUGIN_STATE_DIR")
            .env_remove("HERDR_PLUGIN_CONFIG_DIR")
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON");
        shell
    }

    pub fn run_tab(&self) -> Output {
        self.tab().output().expect("run the tab's command")
    }

    pub fn commit(&self, file: &str) -> String {
        fs::write(self.project.join(file), "").expect("write");
        git(&self.project, &["add", "."]);
        git(&self.project, &["commit", "--quiet", "-m", file]);
        git(&self.project, &["rev-parse", "HEAD"])
    }

    /// Which checks ran so far.
    pub fn ran(&self) -> String {
        let ran = fs::read_to_string(self.temp.path().join("ran")).unwrap_or_default();
        ran.lines().collect::<Vec<_>>().join(" ")
    }

    pub fn notifications(&self) -> String {
        fs::read_to_string(self.temp.path().join("notifications")).unwrap_or_default()
    }

    /// Pretend that a point in time stored in `column` is `secs` seconds older.
    pub fn age(&self, table: &str, column: &str, secs: u32) {
        Connection::open(self.temp.path().join("state/scrum.db"))
            .expect("open database")
            .execute(
                &format!(
                    "UPDATE {table} SET {column} = strftime('%Y-%m-%dT%H:%M:%SZ', {column}, ?1)"
                ),
                [format!("-{secs} seconds")],
            )
            .expect("age");
    }

    pub fn wait_for_round(&self, state: &str) {
        let deadline = Instant::now() + PATIENCE;
        while self.round()["state"] != state {
            assert!(Instant::now() < deadline, "{}", self.round());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn wait_until_ran(&self, checks: &str) {
        let deadline = Instant::now() + PATIENCE;
        while self.ran() != checks {
            assert!(Instant::now() < deadline, "ran: {:?}", self.ran());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn closed(&self) -> String {
        let closed = PathBuf::from(format!("{}.state", self.log.display())).join("closed");
        fs::read_to_string(closed).unwrap_or_default()
    }
}

pub fn succeeded(output: Output) -> String {
    assert!(output.status.success(), "command failed: {output:?}");
    String::from_utf8(output.stdout).expect("UTF-8")
}

/// The tab for S-1 was opened just before `config.toml` became unreadable. It starts no
/// Reviewer with the default settings, says why and gives the step back; once the file is
/// readable again, the next sync starts the Reviewer.
#[test]
fn a_review_tab_with_an_unreadable_config_gives_the_step_back_until_it_is_fixed() {
    let board = Board::new(AUTO);
    let output = board.report();
    assert!(output.contains("starting a Reviewer from tab"), "{output}");
    let command = board.tab_commands().pop().expect("a tab");
    assert!(
        command.contains(" item review continue S-1 --id "),
        "{command}"
    );

    let config = board.temp.path().join("config/config.toml");
    let saved = fs::read_to_string(&config).expect("config");
    write_config(&board.temp.path().join("config"), "broken = [");
    let transcript = succeeded(board.run_tab());
    assert!(
        transcript.contains("config.toml cannot be read"),
        "{transcript}"
    );
    let database = Connection::open(board.temp.path().join("state/scrum.db")).expect("open");
    let (step, opened): (String, Option<String>) = database
        .query_row(
            "SELECT step, opened_at FROM auto_review ORDER BY id DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("auto review");
    assert_eq!(step, "asking");
    assert!(opened.is_none(), "the step is given back");
    assert!(
        board.review().is_null(),
        "no Reviewer starts with default settings"
    );
    assert!(board.prompts("review-demo-s-1").is_empty());

    write_config(&board.temp.path().join("config"), &saved);
    board.ok(&["sync"]);
    assert_eq!(
        board.tab_commands().len(),
        2,
        "the next sync takes the step up again"
    );
    succeeded(board.run_tab());
    assert_eq!(board.step(), "reviewing");
    assert!(!board.prompts("review-demo-s-1").is_empty());
}

/// The tab for the checks of S-1 was opened just before `config.toml` became unreadable. It
/// runs no checks with the default settings, says why and gives the round back, without a
/// place in the Check Queue; once the file is readable again, the next sync runs them.
#[test]
fn a_check_tab_with_an_unreadable_config_gives_the_round_back_until_it_is_fixed() {
    let board = Board::new(&format!("{AUTO}{CHECKS}"));
    let output = board.report();
    assert!(output.contains("running the DoD checks in tab"), "{output}");
    let command = board.tab_commands().pop().expect("a tab");
    assert!(command.contains(" item check S-1 --round "), "{command}");

    let config = board.temp.path().join("config/config.toml");
    let saved = fs::read_to_string(&config).expect("config");
    write_config(&board.temp.path().join("config"), "broken = [");
    let transcript = succeeded(board.run_tab());
    assert!(
        transcript.contains("config.toml cannot be read"),
        "{transcript}"
    );
    assert_eq!(board.ran(), "", "no check runs with default settings");
    assert_eq!(board.round()["state"], "pending");
    assert!(
        board.round()["opened_at"].is_null(),
        "the round is given back"
    );
    let database = Connection::open(board.temp.path().join("state/scrum.db")).expect("open");
    let step: String = database
        .query_row(
            "SELECT step FROM auto_review ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .expect("auto review");
    assert_eq!(step, "checking");
    let queue = board.temp.path().join("state/scrum.db.check-queue");
    assert!(
        !queue.exists() || fs::read_dir(&queue).expect("dir").next().is_none(),
        "no place in the Check Queue is kept"
    );

    write_config(&board.temp.path().join("config"), &saved);
    board.ok(&["sync"]);
    assert_eq!(
        board.tab_commands().len(),
        2,
        "the next sync runs the checks again"
    );
    succeeded(board.run_tab());
    assert!(board.ran().contains("lint"), "{}", board.ran());
    assert_eq!(board.round()["state"], "failed");
}

#[test]
fn a_reported_item_is_checked_in_a_tab() {
    let board = Board::new(&format!("{AUTO}{CHECKS}"));
    let first = git(&board.project, &["rev-parse", "HEAD"]);

    let output = board.report();
    assert!(
        output.contains("S-1: running the DoD checks in tab w9:t1"),
        "{output}"
    );
    assert_eq!(board.round()["state"], "pending");
    assert_eq!(board.ran(), "", "the move does not wait for them");

    let transcript = succeeded(board.run_tab());
    assert!(transcript.contains("[1/2] lint clean"), "{transcript}");
    assert!(transcript.contains("the cause\n✗ failed"), "{transcript}");
    assert!(transcript.contains("1/2 DoD checks passed"), "{transcript}");

    let shown = board.show();
    assert_eq!(shown["item"]["status"], "review");
    assert_eq!(shown["check_round"]["state"], "failed");
    assert_eq!(shown["check_round"]["commit"], first);
    assert_eq!(shown["dod"]["checked_commit"], first);
    let failure = &shown["dod"]["entries"][1]["check_failure"];
    assert_eq!(failure["exit_code"], 1);
    assert_eq!(failure["output"], "the cause");
    let text = board.ok(&["item", "show", "S-1"]);
    let on = format!("(commit {})", &first[..7]);
    assert!(
        text.contains(&format!("dod checks:  failed {on}")),
        "{text}"
    );
    assert!(
        text.contains("test -f ok` exit 1\n        | the cause"),
        "{text}"
    );
    assert_eq!(board.notifications(), "", "the Reviewer deals with it");

    // The agent goes on and reports again: that is another commit.
    let second = board.commit("ok");
    board.report();
    let transcript = succeeded(board.run_tab());
    assert!(transcript.contains("2/2 DoD checks passed"), "{transcript}");
    assert_eq!(board.round()["state"], "passed");
    assert_eq!(board.round()["commit"], second);
    assert_eq!(board.show()["item"]["status"], "review");
    assert_eq!(board.ran(), "lint test lint test");

    // Nobody needs the tabs any more: one round was replaced, one has passed,
    // and the first Reviewer was to judge something else.
    board.age("item_check", "finished_at", 10);
    board.age("item_review", "finished_at", 10);
    board.ok(&["sync"]);
    let mut closed: Vec<_> = board.closed().lines().map(str::to_string).collect();
    closed.sort();
    assert_eq!(closed, ["w9:t1", "w9:t2", "w9:t3"]);
}

#[test]
fn it_is_off_by_default_and_every_board_can_decide() {
    for (config, checks) in [
        ("", false),
        (AUTO, true),
        ("[boards.demo.review]\nauto = true\n", true),
        (
            "[review]\nauto = true\n[boards.demo.review]\nauto = false\n",
            false,
        ),
        // It does not matter who accepts the item then.
        ("[review]\nauto = true\nauto_done = true\n", true),
        ("[review]\nauto_done = true\n", false),
    ] {
        let board = Board::new(&format!("{config}{CHECKS}"));
        board.report();
        assert_eq!(!board.tab_commands().is_empty(), checks, "{config}");
        assert_eq!(!board.round().is_null(), checks, "{config}");
    }
}

#[test]
fn moves_by_a_human_are_checked_and_moves_by_the_sync_are_not() {
    let board = Board::new(&format!("{AUTO}{CHECKS}"));
    board.age("item", "updated_at", 60);
    list_agent(&board.log, "dev", PANE, "done");
    board.ok(&["sync"]);
    assert_eq!(board.show()["item"]["status"], "review");
    assert!(board.round().is_null(), "the agent has not reported");

    board.ok(&["item", "move", "S-1", "in-progress"]);
    board.ok(&["item", "move", "S-1", "review"]);
    assert_eq!(board.tab_commands().len(), 1);

    board.ok(&["item", "move", "S-1", "in-progress"]);
    assert!(board.round().is_null(), "that round is over");
    let many = ["item", "move", "--to", "review", "--key", "S-1"];
    let output = board.ok(&many);
    assert!(output.contains("running the DoD checks"), "{output}");
    assert_eq!(board.tab_commands().len(), 2);
}

#[test]
fn what_a_sandbox_cannot_start_the_next_sync_does() {
    let report = ["item", "move", "S-1", "review", "--summary", "it works"];
    let hook_event = serde_json::json!({
        "event": "pane_agent_status_changed",
        "data": { "pane_id": PANE, "agent_status": "done" },
    });

    for hook in [false, true] {
        let board = Board::new(&format!("{AUTO}{CHECKS}"));
        // The sandbox does not let the agent reach the Herdr socket.
        let output = succeeded(
            board
                .command(&report)
                .env("HERDR_BIN_PATH", "/usr/bin/false")
                .output()
                .expect("run herdr-scrum"),
        );
        assert!(
            output.contains("S-1: the next sync starts the DoD checks"),
            "{output}"
        );
        assert!(board.tab_commands().is_empty());
        let text = board.ok(&["item", "show", "S-1"]);
        assert!(
            text.contains("checking (the next sync starts them)"),
            "{text}"
        );

        list_agent(&board.log, "dev", PANE, "done");
        let output = if hook {
            let mut command = board.command(&["agent-event"]);
            command.env("HERDR_PLUGIN_EVENT_JSON", hook_event.to_string());
            succeeded(command.output().expect("run the hook"))
        } else {
            board.ok(&["sync"])
        };
        assert!(output.contains("running the DoD checks in tab"), "{output}");
        board.ok(&["sync"]);
        assert_eq!(board.tab_commands().len(), 1, "one tab is enough");
        succeeded(board.run_tab());
        assert_eq!(board.round()["state"], "failed");
    }
}

#[test]
fn what_has_passed_on_a_commit_does_not_run_on_it_again() {
    let block = CHECKS.replace("[dod]", "[dod]\nenforce = \"block\"");
    let board = Board::new(&format!("{AUTO}{block}"));
    let commit = board.commit("ok");
    board.report();
    succeeded(board.run_tab());
    assert_eq!(board.ran(), "lint test");

    board.ok(&["item", "move", "S-1", "in-progress"]);
    let output = board.report();
    let expected = format!("already passed on commit {}", &commit[..7]);
    assert!(output.contains(&expected), "{output}");
    assert!(output.contains("starting a Reviewer"), "{output}");
    assert_eq!(board.round()["state"], "passed");

    // With something uncommitted, the checkout is not that commit.
    fs::write(board.project.join("draft"), "").expect("write");
    let output = board.report();
    assert!(output.contains("running the DoD checks"), "{output}");
    succeeded(board.run_tab());
    assert_eq!(board.ran(), "lint test lint test");
    assert!(board.round()["commit"].is_null());

    // The Done gate goes by the same results.
    fs::remove_file(board.project.join("draft")).expect("remove");
    let output = board.ok(&["item", "move", "S-1", "done"]);
    assert!(output.contains("2/2 DoD checks passed"), "{output}");
    assert_eq!(board.ran(), "lint test lint test");
}

#[test]
fn a_run_that_was_stopped_is_reported_once() {
    let slow = format!(
        r#"
        [dod]
        items = [{{ text = "tests pass", check = "echo test >> ../ran; {}" }}]
    "#,
        for_at_most(60, std::path::Path::new(".")),
    );
    let board = Board::new(&format!("{AUTO}{slow}"));
    board.report();
    let mut tab = board
        .tab()
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("run the tab's command");
    board.wait_for_round("running");

    let refused = board.fails(&["item", "move", "S-1", "done"]);
    assert!(refused.contains("are running in tab w9:t1"), "{refused}");
    let refused = board.fails(&["item", "check", "S-1"]);
    assert!(
        refused.contains("already running in tab w9:t1"),
        "{refused}"
    );
    board.ok(&["sync"]);
    assert_eq!(board.round()["state"], "running", "it is alive");

    tab.kill().expect("kill");
    tab.wait().expect("wait");
    let output = board.ok(&["sync"]);
    assert!(
        output.contains("they were stopped before the end"),
        "{output}"
    );
    let text = board.ok(&["item", "show", "S-1"]);
    assert!(text.contains("dod checks:  interrupted"), "{text}");
    assert!(!board.ok(&["sync"]).contains("DoD checks"));
    assert_eq!(board.notifications().lines().count(), 1);
    assert_eq!(board.tab_commands().len(), 1, "it is up to the user now");
}

#[test]
fn nothing_goes_on_for_an_item_that_left_review() {
    let tests = std::process::id();
    let slow = format!(
        r#"
        [dod]
        items = [
          {{ text = "first", check = "echo first >> ../ran; while test -f ../hold && kill -0 {tests} 2>/dev/null; do sleep 0.02; done" }},
          {{ text = "second", check = "echo second >> ../ran" }},
        ]
    "#
    );
    let board = Board::new(&format!("{AUTO}{slow}"));
    let hold = board.temp.path().join("hold");
    fs::write(&hold, "").expect("write");
    board.report();
    let tab = board.tab().stdout(Stdio::piped()).spawn().expect("run");
    // A round is running a moment before its first command is.
    board.wait_until_ran("first");
    board.ok(&["item", "move", "S-1", "in-progress"]);
    fs::remove_file(&hold).expect("let the check finish");

    let output = tab.wait_with_output().expect("wait");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(board.ran(), "first");
    let shown = board.show();
    assert!(shown["check_round"].is_null());
    assert_eq!(shown["item"]["status"], "in_progress");
    let events = shown["events"].as_array().expect("events");
    assert!(events.iter().all(|event| event["kind"] != "dod_checked"));

    board.age("item_check", "finished_at", 10);
    board.ok(&["sync"]);
    assert_eq!(board.closed(), "w9:t1\n");
    let state = fs::read_dir(board.temp.path().join("state")).expect("state");
    let left = state.filter_map(|file| file.ok()?.file_name().into_string().ok());
    assert_eq!(left.filter(|name| name.contains("check-")).count(), 0);
}

#[test]
fn a_tab_that_never_ran_the_checks_does_not_block_the_item() {
    let board = Board::new(&format!("{AUTO}{CHECKS}"));
    board.report();
    board.ok(&["sync"]);
    assert_eq!(board.round()["state"], "pending", "the shell is starting");
    board.age("item_check", "opened_at", 180);
    let output = board.ok(&["sync"]);
    assert!(output.contains("their tab never ran them"), "{output}");
    assert_eq!(board.round()["state"], "cancelled");

    // It does so after all, but nobody waits for it any more.
    let late = board.run_tab();
    assert!(late.status.success(), "{late:?}");
    assert_eq!(board.ran(), "");
}

#[test]
fn a_run_that_cannot_begin_is_announced() {
    let board = Board::new(&format!("{AUTO}{CHECKS}"));
    board.report();
    board.configure(AUTO);
    succeeded(board.run_tab());
    assert_eq!(board.round()["state"], "cancelled");
    let notifications = board.notifications();
    assert_eq!(notifications.lines().count(), 1);
    assert!(
        notifications.contains(
            "|S-1 needs you: the DoD checks have no result: \
             the Definition of Done has no checks any more"
        ),
        "{notifications}"
    );
}

#[test]
fn a_human_can_run_the_checks_at_any_time_in_review() {
    let board = Board::new(CHECKS);
    board.report();
    let output = board.run(&["item", "check", "S-1", "--json"]);
    assert!(!output.status.success());
    let result: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    assert_eq!(result["passed"], false);
    assert_eq!(result["results"][1]["output"], "the cause");
    assert_eq!(board.round()["state"], "failed");
    assert_eq!(board.notifications(), "", "they are looking at it");

    board.commit("ok");
    let output = board.ok(&["item", "check", "S-1"]);
    assert!(output.contains("2/2 DoD checks passed"), "{output}");
    assert!(board.tab_commands().is_empty());

    board.configure("");
    let refused = board.fails(&["item", "check", "S-1"]);
    assert!(refused.contains("has a `check`"), "{refused}");
}

#[test]
fn doctor_tells_what_happens_without_a_human() {
    let doctor = |config: &str| {
        let board = Board::new(config);
        let output = board.ok(&["doctor"]);
        let lines = output.lines().filter(|line| line.contains("review]"));
        lines.map(str::to_string).collect::<Vec<_>>().join("\n")
    };
    assert_eq!(doctor(CHECKS), "");
    assert_eq!(
        doctor(&format!("{AUTO}{CHECKS}")),
        "[review]: OK (auto = true, max_rework = 2)"
    );
    assert_eq!(
        doctor(&format!("{AUTO}max_rework = 1\n")),
        "[review]: OK (auto = true, max_rework = 1, \
         no DoD checks to run before the Reviewer for demo)"
    );
    let accepts = "auto_done = true: approved items are accepted";
    assert_eq!(
        doctor(&format!(
            "{AUTO}auto_done = true\n{CHECKS}[finalize]\nagent = \"claude\"\n\
             [boards.demo.review]\nauto = false\n\
             [boards.other.review]\nauto_done = false\n"
        )),
        format!(
            "[review]: OK (auto = true, max_rework = 2, {accepts} and merged without a human)\n\
             [boards.demo.review]: OK ({accepts} and merged without a human)\n\
             [boards.other.review]: OK (auto = true, max_rework = 2)"
        )
    );
    assert_eq!(
        doctor("[review]\nauto_done = true\n"),
        format!("[review]: OK ({accepts} without a human)")
    );
}

#[test]
fn doctor_names_the_boards_without_dod_checks() {
    let board = Board::new(&format!(
        "{AUTO}{CHECKS}[boards.other.dod]\nitems = []\n[boards.third.dod]\nitems = []\n"
    ));
    for name in ["other", "third"] {
        let repo = board.temp.path().join(name);
        fs::create_dir_all(&repo).expect("repo dir");
        git_init(&repo);
        let mut command = board.command(&["item", "new", "second"]);
        command.current_dir(&repo);
        succeeded(command.output().expect("run herdr-scrum"));
    }
    let reviews = || {
        let output = board.ok(&["doctor"]);
        let lines = output.lines().filter(|line| line.contains("review]"));
        lines.map(str::to_string).collect::<Vec<_>>().join("\n")
    };
    assert_eq!(
        reviews(),
        "[review]: OK (auto = true, max_rework = 2, \
         no DoD checks to run before the Reviewer for other, third)"
    );

    // An archived board does not count.
    board.ok(&["boards", "archive", "other"]);
    assert_eq!(
        reviews(),
        "[review]: OK (auto = true, max_rework = 2, \
         no DoD checks to run before the Reviewer for third)"
    );

    // Neither does a board joined from another Machine.
    Connection::open(board.temp.path().join("state/scrum.db"))
        .expect("open database")
        .execute(
            "INSERT INTO joined_board (board_id, hub_board_id, slug, main_machine_id, \
             main_machine, is_new) \
             SELECT id, 'hub-third', slug, 'main-1', 'mac', 0 FROM board WHERE slug = 'third'",
            [],
        )
        .expect("join");
    assert_eq!(reviews(), "[review]: OK (auto = true, max_rework = 2)");

    // A database without any board yet: nothing to warn about.
    let empty = tempfile::tempdir().expect("tempdir");
    let state = empty.path().join("state");
    let config = empty.path().join("config");
    fs::create_dir_all(&state).expect("state dir");
    write_config(&config, &format!("{AUTO}max_rework = 1\n"));
    let output = scrum(&state, &config, empty.path(), &["doctor"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8");
    let review: Vec<&str> = stdout
        .lines()
        .filter(|line| line.contains("review]"))
        .collect();
    assert_eq!(
        review,
        ["[review]: OK (auto = true, max_rework = 1)"],
        "{stdout}"
    );
}

#[test]
fn doctor_names_only_real_boards_when_a_board_override_turns_automatic_review_on() {
    let board = Board::new(
        "[boards.demo.review]\nauto = true\n\
         [boards.other.review]\nauto = true\n\
         [boards.third.review]\nauto = true\n",
    );
    for name in ["other", "third"] {
        let repo = board.temp.path().join(name);
        fs::create_dir_all(&repo).expect("repo dir");
        git_init(&repo);
        let mut command = board.command(&["item", "new", "second"]);
        command.current_dir(&repo);
        succeeded(command.output().expect("run herdr-scrum"));
    }
    let reviews = || {
        let output = board.ok(&["doctor"]);
        let lines = output.lines().filter(|line| line.contains("review]"));
        lines.map(str::to_string).collect::<Vec<_>>().join("\n")
    };
    assert_eq!(
        reviews(),
        "[boards.demo.review]: OK (auto = true, max_rework = 2, \
         no DoD checks to run before the Reviewer)\n\
         [boards.other.review]: OK (auto = true, max_rework = 2, \
         no DoD checks to run before the Reviewer)\n\
         [boards.third.review]: OK (auto = true, max_rework = 2, \
         no DoD checks to run before the Reviewer)"
    );

    // An archived board does not count, also when its own section turns it on.
    board.ok(&["boards", "archive", "other"]);
    // Nor does a board joined from another Machine.
    Connection::open(board.temp.path().join("state/scrum.db"))
        .expect("open database")
        .execute(
            "INSERT INTO joined_board (board_id, hub_board_id, slug, main_machine_id, \
             main_machine, is_new) \
             SELECT id, 'hub-third', slug, 'main-1', 'mac', 0 FROM board WHERE slug = 'third'",
            [],
        )
        .expect("join");
    assert_eq!(
        reviews(),
        "[boards.demo.review]: OK (auto = true, max_rework = 2, \
         no DoD checks to run before the Reviewer)\n\
         [boards.other.review]: OK (auto = true, max_rework = 2)\n\
         [boards.third.review]: OK (auto = true, max_rework = 2)"
    );
}
