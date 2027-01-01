//! The plugin's event hook: an agent's status reaches the board while neither
//! the TUI nor `sync --watch` runs.

use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::Value;

use crate::common::{
    fake_herdr, git_init, herdr_scrum, list_agent, list_agents, output_within, scrum_json,
    scrum_json_with_fake, wait_until, while_test_runs, write_config, write_script,
};

const AGENT: &str = "dev";
const PANE: &str = "w1:p1";

/// The commands that hand S-1 back to its agent, each after the one that takes
/// the item out of In Progress.
const HAND_BACKS: [[&[&str]; 2]; 4] = [
    [
        &["item", "move", "S-1", "review", "--summary", "x"],
        &["item", "move", "S-1", "in-progress"],
    ],
    [
        &["item", "move", "S-1", "review", "--summary", "x"],
        &["item", "move", "--to", "in-progress", "--key", "S-1"],
    ],
    [
        &["item", "block", "S-1", "--reason", "which key?"],
        &["item", "unblock", "S-1"],
    ],
    [
        &["item", "move", "S-1", "review", "--summary", "x"],
        &["item", "rework", "S-1", "no tests"],
    ],
];

/// A board with S-1 in progress, whose agent `dev` works in pane `w1:p1`.
struct Board {
    temp: tempfile::TempDir,
    state: PathBuf,
    config: PathBuf,
    project: PathBuf,
    herdr: PathBuf,
    log: PathBuf,
}

impl Board {
    fn new() -> Self {
        let board = Self::empty();
        for args in [
            &["item", "new", "retry uploads", "--json"][..],
            &["item", "move", "S-1", "ready", "--json"],
            &["item", "move", "S-1", "in-progress", "--json"],
            &[
                "item", "link", "S-1", "--pane", PANE, "--agent", AGENT, "--json",
            ],
        ] {
            board.json(args);
        }
        board.age_item(60);
        board
    }

    /// Everything but the database.
    fn empty() -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let state = temp.path().join("state");
        let config = temp.path().join("config");
        let project = temp.path().join("demo");
        for dir in [&state, &project] {
            fs::create_dir_all(dir).expect("dir");
        }
        write_config(&config, "");
        let (herdr, log) = fake_herdr(temp.path());
        Self {
            temp,
            state,
            config,
            project,
            herdr,
            log,
        }
    }

    fn json(&self, args: &[&str]) -> Value {
        scrum_json_with_fake(
            &self.state,
            &self.config,
            &self.project,
            &self.herdr,
            &self.log,
            None,
            args,
        )
    }

    fn database(&self) -> Connection {
        Connection::open(self.state.join("scrum.db")).expect("open database")
    }

    /// Pretend that the last change of S-1 is `secs` seconds ago.
    fn age_item(&self, secs: u32) {
        self.database()
            .execute(
                "UPDATE item SET updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', ?1)",
                [format!("-{secs} seconds")],
            )
            .expect("age the item");
    }

    fn command(&self, args: &[String]) -> Command {
        let mut command = herdr_scrum();
        command
            .args(args)
            .current_dir(&self.project)
            .env("HERDR_PLUGIN_STATE_DIR", &self.state)
            .env("HERDR_PLUGIN_CONFIG_DIR", &self.config)
            .env("HERDR_BIN_PATH", &self.herdr)
            .env("FAKE_HERDR_LOG", &self.log)
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
            // A human runs the commands, not the agent in its own pane.
            .env_remove("HERDR_PANE_ID")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// Run a command as a human does, and return what it warns about.
    fn run(&self, args: &[&str]) -> String {
        let args: Vec<String> = args.iter().map(ToString::to_string).collect();
        let output = self.command(&args).output().expect("run herdr-scrum");
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stderr).expect("utf-8")
    }

    /// Start `command`, whose call of `herdr {call}` gets its answer only after
    /// [`PausedCommand::finish`], although the answer is from before.
    fn pause_at(&self, call: &str, command: &mut Command) -> PausedCommand {
        let [script, answered, go] =
            ["pausing-herdr", "answered", "go"].map(|name| self.temp.path().join(name));
        write_script(
            &script,
            format!(
                "#!/bin/sh\nreply=$('{}' \"$@\") || exit 1\n\
                 if [ \"$1 $2\" = '{call}' ]; then\n\
                 touch '{}'\nwhile [ ! -e '{}' ] && {test_runs}; do sleep 0.05; done\nfi\n\
                 printf '%s\\n' \"$reply\"\n",
                self.herdr.display(),
                answered.display(),
                go.display(),
                test_runs = while_test_runs(self.temp.path()),
            ),
        );
        let child = command
            .env("HERDR_BIN_PATH", &script)
            .spawn()
            .expect("start herdr-scrum");
        wait_until(call, || answered.exists());
        PausedCommand { child, go }
    }

    /// The hook as Herdr starts it for an event from `pane`.
    fn hook(&self, pane: &str) -> Command {
        let mut command = self.command(&hook_args());
        command.env(
            "HERDR_PLUGIN_EVENT_JSON",
            serde_json::json!({
                "event": "pane_agent_status_changed",
                "data": {
                    "type": "pane_agent_status_changed",
                    "pane_id": pane,
                    "workspace_id": "w1",
                    "agent_status": "working",
                    "agent": "claude",
                },
            })
            .to_string(),
        );
        command
    }

    /// Start the hook while a paused command keeps the others from reading the agents, and
    /// return when it waits for that command.
    fn start_too_early(&self) -> Child {
        let lock = self.state.join("scrum.sync.lock");
        let lock = lock.canonicalize().expect("the lock of the paused command");
        let held = File::open(&lock).expect("open the lock").try_lock();
        assert!(
            matches!(held, Err(TryLockError::WouldBlock)),
            "the paused command does not hold the lock: {held:?}"
        );

        let mut hook = self.hook(PANE).spawn().expect("start the hook");
        wait_until("the hook opens the lock", || {
            let ended = hook.try_wait().expect("ask for its end");
            assert!(ended.is_none(), "the hook did not wait for the lock");
            has_open(hook.id(), &lock)
        });
        hook
    }

    /// Let the agent of S-1 change to `status`, and wait for the hook.
    fn agent_changes_to(&self, status: &str) -> String {
        list_agent(&self.log, AGENT, PANE, status);
        stdout(self.hook(PANE).output().expect("run the hook"))
    }

    /// Run the hook for `pane`, which has to end within `patience`. A hook that keeps
    /// looking at once would otherwise spin until the test's patience runs out.
    fn hook_within(&self, pane: &str, patience: Duration, what: &str) -> Output {
        let mut command = self.hook(pane);
        command.stdin(Stdio::null());
        let mut child = command.spawn().expect("start the hook");
        let begun = Instant::now();
        loop {
            if child.try_wait().expect("ask for its end").is_some() {
                return child.wait_with_output().expect("the hook's output");
            }
            if begun.elapsed() >= patience {
                let _ = child.kill();
                let _ = child.wait();
                panic!("{what} did not end within {patience:?}");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn item(&self) -> Value {
        scrum_json(
            &self.state,
            &self.config,
            &self.project,
            &["item", "show", "S-1", "--json"],
        )
    }

    fn status(&self) -> String {
        self.item()["item"]["status"]
            .as_str()
            .expect("status")
            .to_string()
    }

    /// The changes that agent states caused, as `from -> to`.
    fn agent_moves(&self) -> Vec<String> {
        let shown = self.item();
        let events = shown["events"].as_array().expect("events");
        events
            .iter()
            .filter(|event| event["kind"] == "agent_sync")
            .map(|event| {
                let status = |field: &str| event[field].as_str().expect("status").to_string();
                format!("{} -> {}", status("from_status"), status("to_status"))
            })
            .collect()
    }

    /// Notifications are appended to the returned file, one per line.
    fn log_notifications(&self, enabled: bool) -> PathBuf {
        let calls = self.temp.path().join("notifications");
        let script = self.temp.path().join("notify.sh");
        write_script(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s|%s\\n' \"$1\" \"$2\" >> '{}'\n",
                calls.display()
            ),
        );
        write_config(
            &self.config,
            &format!(
                "[notifications]\nenabled = {enabled}\ncommand = \"{}\"\n",
                script.display()
            ),
        );
        calls
    }
}

/// A command that waits for the fake herdr, see [`Board::pause_at`].
struct PausedCommand {
    child: Child,
    go: PathBuf,
}

impl PausedCommand {
    /// Returns what it prints.
    fn finish(self) -> String {
        fs::write(&self.go, "").expect("let herdr answer");
        stdout(self.child.wait_with_output().expect("wait for the command"))
    }
}

/// Whether the process has opened `file`, whose path must not contain links.
fn has_open(pid: u32, file: &Path) -> bool {
    if cfg!(target_os = "linux") {
        // There are none if the process has ended.
        let files = fs::read_dir(format!("/proc/{pid}/fd"));
        let mut files = files.into_iter().flatten().flatten();
        return files.any(|open| fs::read_link(open.path()).is_ok_and(|path| path == file));
    }
    let lsof = Command::new("/usr/sbin/lsof")
        .args(["-w", "-Fn", "-p", &pid.to_string()])
        .output()
        .expect("run lsof");
    let name = format!("n{}", file.display());
    String::from_utf8_lossy(&lsof.stdout)
        .lines()
        .any(|line| line == name)
}

/// The arguments of the hook in the plugin manifest.
pub fn hook_args() -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("herdr-plugin.toml");
    let manifest: toml::Table = fs::read_to_string(path)
        .expect("read manifest")
        .parse()
        .expect("parse manifest");
    let hook = manifest["events"]
        .as_array()
        .expect("event hooks")
        .iter()
        .find(|hook| hook["on"].as_str() == Some("pane.agent_status_changed"))
        .expect("a hook for agent status changes");
    let command: Vec<String> = hook["command"].clone().try_into().expect("command");
    assert_eq!(command[0], "./target/release/herdr-scrum");
    command[1..].to_vec()
}

fn stdout(output: Output) -> String {
    assert!(output.status.success(), "command failed: {output:?}");
    String::from_utf8(output.stdout).expect("utf-8")
}

#[test]
fn the_board_follows_an_agent_while_it_is_closed() {
    let board = Board::new();
    let notifications = board.log_notifications(true);

    let output = board.agent_changes_to("blocked");
    assert_eq!(
        output,
        "[demo] S-1: In Progress -> Blocked (agent blocked)\n"
    );
    assert_eq!(board.item()["item"]["blocked_by"], "agent");
    board.agent_changes_to("working");
    assert_eq!(board.status(), "in_progress");
    board.agent_changes_to("done");
    assert_eq!(board.status(), "review");
    assert_eq!(board.item()["completion_report"]["state"], "missing");

    assert_eq!(
        fs::read_to_string(&notifications).expect("notifications"),
        "herdr-scrum · demo|S-1 needs you: its agent is Waiting for Approval\n\
         herdr-scrum · demo|S-1 needs you: agent stopped without a Completion Report\n"
    );
    let calls = fs::read_to_string(&board.log).expect("log");
    assert!(
        calls.contains("scrum_status=review"),
        "the badge follows too: {calls}"
    );
}

/// The pane gets a new id when it moves to another workspace.
#[test]
fn an_agent_is_recognised_by_name_in_another_pane() {
    let board = Board::new();
    list_agent(&board.log, AGENT, "w7:p3", "done");
    stdout(board.hook("w7:p3").output().expect("run the hook"));
    assert_eq!(board.status(), "review");
}

#[test]
fn an_agent_without_a_board_writes_nothing() {
    let board = Board::new();
    let database = board.database();
    let version = || -> i64 {
        // Changes as soon as another connection has written something.
        database
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .expect("data version")
    };
    let before = version();
    for name in ["someone-else", ""] {
        list_agent(&board.log, name, "w5:p1", "done");
        let output = board.hook("w5:p1").output().expect("run the hook");
        assert_eq!(stdout(output), "");
    }
    assert_eq!(version(), before);
    assert_eq!(board.status(), "in_progress");

    // The same hook does write for the agent of S-1.
    board.agent_changes_to("done");
    assert_ne!(version(), before);
}

/// Every Herdr session numbers its panes from `w1:p1`, and all sessions share
/// the plugin with its database.
#[test]
fn an_agent_of_another_herdr_session_is_not_mistaken_for_the_linked_one() {
    let board = Board::new();
    let link = ["item", "link", "S-1", "--pane", PANE].map(String::from);
    stdout(
        board
            .command(&link)
            .env("HERDR_SOCKET_PATH", "/sessions/work/herdr.sock")
            .output()
            .expect("link"),
    );
    list_agent(&board.log, "", PANE, "done");
    let hook_in = |socket: &str| {
        let output = board
            .hook(PANE)
            .env("HERDR_SOCKET_PATH", socket)
            .output()
            .expect("run the hook");
        stdout(output);
        board.status()
    };

    assert_eq!(hook_in("/sessions/play/herdr.sock"), "in_progress");
    assert_eq!(hook_in("/sessions/work/herdr.sock"), "review");
}

/// The agent that a Rework starts takes over the link, so the session has to be
/// recorded for it as well.
#[test]
fn an_agent_started_for_a_rework_is_known_by_its_herdr_session() {
    let board = Board::new();
    board.json(&["item", "move", "S-1", "review", "--json"]);
    let rework = ["item", "rework", "S-1", "no tests"].map(String::from);
    stdout(
        board
            .command(&rework)
            .env("HERDR_SOCKET_PATH", "/sessions/work/herdr.sock")
            .output()
            .expect("rework"),
    );
    board.age_item(60);
    let shown = board.item();
    let pane = shown["item"]["pane_id"].as_str().expect("pane");
    assert_ne!(
        shown["item"]["agent_name"], AGENT,
        "a new agent has the link"
    );
    list_agent(&board.log, "", pane, "done");
    let hook_in = |socket: &str| {
        let output = board
            .hook(pane)
            .env("HERDR_SOCKET_PATH", socket)
            .output()
            .expect("run the hook");
        stdout(output);
        board.status()
    };

    assert_eq!(hook_in("/sessions/play/herdr.sock"), "in_progress");
    assert_eq!(hook_in("/sessions/work/herdr.sock"), "review");
}

#[test]
fn an_agent_without_a_board_neither_creates_nor_upgrades_the_database() {
    let board = Board::empty();
    list_agent(&board.log, "someone-else", "w5:p1", "done");
    let run = || stdout(board.hook("w5:p1").output().expect("run the hook"));

    run();
    let files: Vec<_> = fs::read_dir(&board.state).expect("state dir").collect();
    assert!(files.is_empty(), "{files:?}");

    board.json(&["item", "new", "unrelated", "--json"]);
    let database = board.database();
    database
        .pragma_update(None, "user_version", 20)
        .expect("pretend to be older");
    run();
    let version: i64 = database
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("version");
    assert_eq!(version, 20);
}

#[test]
fn simultaneous_events_apply_a_change_once() {
    let board = Board::new();
    let notifications = board.log_notifications(true);
    list_agent(&board.log, AGENT, PANE, "done");

    let hooks: Vec<Child> = (0..8)
        .map(|_| board.hook(PANE).spawn().expect("start the hook"))
        .collect();
    let reports: Vec<String> = hooks
        .into_iter()
        .map(|hook| stdout(hook.wait_with_output().expect("wait for the hook")))
        .filter(|output| !output.is_empty())
        .collect();

    assert_eq!(reports.len(), 1, "{reports:?}");
    assert_eq!(board.agent_moves(), ["in_progress -> review"]);
    let sent = fs::read_to_string(&notifications).expect("notifications");
    assert_eq!(sent.lines().count(), 1, "{sent}");
}

/// The hook for `blocked` has read the agents when the agent goes on working.
/// The hook for `working` must not finish before it.
#[test]
fn a_slow_hook_does_not_bring_back_an_outdated_status() {
    let board = Board::new();
    list_agent(&board.log, AGENT, PANE, "blocked");
    let first = board.pause_at("agent list", &mut board.hook(PANE));
    list_agent(&board.log, AGENT, PANE, "working");
    let second = board.start_too_early();
    first.finish();
    stdout(second.wait_with_output().expect("wait for the second hook"));

    assert_eq!(board.status(), "in_progress");
    assert_eq!(
        board.agent_moves(),
        ["in_progress -> blocked", "blocked -> in_progress"]
    );
}

/// `idle` does not count within the settle grace of the item's last change, and no
/// other event follows.
#[test]
fn an_agent_that_stops_soon_after_a_change_reaches_review_later() {
    let board = Board::new();
    // With an hour's grace, a change just now keeps the item where it is.
    board.age_item(0);
    list_agent(&board.log, AGENT, PANE, "idle");
    let grace = "3600000";
    let mut sync = board.command(&["sync".to_string()]);
    sync.env("HERDR_SCRUM_TEST_SETTLE_GRACE_MS", grace);
    stdout(sync.output().expect("run sync"));
    assert_eq!(board.status(), "in_progress");

    // With an hour's grace and a change 3599 seconds ago there is a second left to wait,
    // while a program that waited the whole grace from now would take an hour.
    board.age_item(3599);
    let mut hook = board.hook(PANE);
    hook.env("HERDR_SCRUM_TEST_SETTLE_GRACE_MS", grace);
    let said = stdout(output_within(hook, "the hook after the settle grace"));
    assert!(said.contains("In Progress -> Review"), "{said}");
    assert_eq!(board.status(), "review");
}

/// Two agents match the Finalizer of a round: the first one has its name and is at work, the
/// other has stopped in its pane, which the event is about. The one in the pane counts, so the
/// hook records the stop at once. It neither leaves that to the next sync nor looks again and
/// again.
#[test]
fn a_hook_records_the_stop_of_a_finalizer_whose_name_another_agent_has() {
    let board = Board::new();
    git_init(&board.project);
    write_config(&board.config, "[finalize]\nagent = \"claude\"\n");
    board.run(&["item", "move", "S-1", "review", "--summary", "x"]);
    board.run(&["item", "move", "S-1", "done"]);
    let shown = board.json(&["item", "finalize", "show", "S-1", "--json"]);
    let round = &shown["current"];
    assert_eq!(round["state"], "pending", "{round}");
    let pane = round["pane_id"].as_str().expect("a pane").to_string();
    let name = round["agent"].as_str().expect("a name").to_string();
    // Its grace is over, so there is nothing to wait for.
    board
        .database()
        .execute(
            "UPDATE item_finalize
             SET briefed_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-60 seconds')",
            [],
        )
        .expect("age the finalizer");
    // The first matches by its name and is at work; the second matches by the pane and has
    // stopped there.
    list_agents(
        &board.log,
        &[
            (name.as_str(), "w9:p9", "working"),
            ("other", pane.as_str(), "done"),
        ],
    );

    let output = board.hook_within(&pane, Duration::from_secs(5), "the hook after the stop");
    let said = stdout(output);
    assert!(
        said.contains(&format!("{name} stopped without a result")),
        "{said}"
    );
    assert_eq!(board.status(), "review");
    let shown = board.item();
    let events = shown["events"].as_array().expect("events");
    let stops = events
        .iter()
        .filter(|event| event["kind"] == "finalize_stopped");
    assert_eq!(stops.count(), 1, "{events:?}");
    let round = &board.json(&["item", "finalize", "show", "S-1", "--json"])["current"];
    assert_eq!(round["state"], "pending", "{round}");
    assert!(round["stopped_at"].is_string(), "{round}");
}

/// The hook is first to see almost every change, but `--notify` and `--json`
/// belong to the watcher.
#[test]
fn a_watcher_reports_what_the_hook_changed() {
    let board = Board::new();
    let notifications = board.log_notifications(false);
    list_agent(&board.log, AGENT, PANE, "working");
    let args = [
        "sync",
        "--watch",
        "--notify",
        "--capture",
        "--json",
        "--interval",
        "1s",
        "--polls",
        "2",
    ];
    // It has read the agents and shows them now. The next poll is after the hook.
    let mut watcher = board.command(&args.map(String::from));
    let watcher = board.pause_at("pane report-metadata", &mut watcher);
    let hook = board.agent_changes_to("done");
    assert_eq!(
        hook,
        "[demo] S-1: In Progress -> Review (agent done) · no Completion Report\n"
    );
    assert!(
        !notifications.exists(),
        "notifications are off for the hook"
    );

    let output = watcher.finish();
    let changes: Value = serde_json::from_str(&output).expect("one line of JSON");
    assert_eq!(
        changes,
        serde_json::json!([{
            "key": "S-1", "from": "in_progress", "to": "review", "agent_status": "done",
        }])
    );
    assert_eq!(
        fs::read_to_string(&notifications).expect("notifications"),
        "herdr-scrum · demo|S-1 needs you: agent stopped without a Completion Report\n"
    );
    let shown = board.item();
    let events = shown["events"].as_array().expect("events");
    assert!(events.iter().any(|event| event["kind"] == "agent_output"));
}

#[test]
fn the_hook_explains_that_only_herdr_runs_it() {
    let board = Board::empty();
    let output = board.command(&hook_args()).output().expect("run");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("only Herdr runs this command"), "{stderr}");
}

/// Herdr reports a status only when it changes, so nothing says again that the
/// agent is at work.
#[test]
fn an_item_handed_back_to_a_working_agent_reaches_review_when_it_stops() {
    for [before, hand_back] in HAND_BACKS {
        let board = Board::new();
        board.agent_changes_to("working");
        board.run(before);
        assert_eq!(board.run(hand_back), "", "{hand_back:?}");
        assert_eq!(board.status(), "in_progress", "{hand_back:?}");

        board.agent_changes_to("done");
        assert_eq!(board.status(), "review", "{hand_back:?}");
        assert_eq!(board.item()["completion_report"]["state"], "missing");
    }
}

#[test]
fn an_item_handed_back_to_a_stopped_agent_waits_for_it_to_start() {
    for [before, hand_back] in HAND_BACKS {
        let board = Board::new();
        board.run(before);
        board.agent_changes_to("done");
        assert_eq!(board.run(hand_back), "", "{hand_back:?}");
        board.age_item(60);

        // The human looks at the finished turn.
        board.agent_changes_to("idle");
        assert_eq!(board.status(), "in_progress", "{hand_back:?}");

        board.agent_changes_to("working");
        board.agent_changes_to("done");
        assert_eq!(board.status(), "review", "{hand_back:?}");
    }
}

/// A Rework is refused while its agent waits, see `rework.rs`.
#[test]
fn an_item_handed_back_to_an_agent_waiting_for_approval_is_blocked() {
    for [before, hand_back] in &HAND_BACKS[..3] {
        let board = Board::new();
        board.run(before);
        board.agent_changes_to("blocked");
        assert_eq!(
            board.run(hand_back),
            "warning: S-1 is Blocked: its agent is Waiting for Approval\n",
            "{hand_back:?}"
        );
        let shown = board.item();
        assert_eq!(shown["item"]["status"], "blocked", "{hand_back:?}");
        assert_eq!(shown["item"]["blocked_by"], "agent", "{hand_back:?}");

        board.agent_changes_to("working");
        assert_eq!(board.status(), "in_progress", "{hand_back:?}");
        board.agent_changes_to("done");
        assert_eq!(board.status(), "review", "{hand_back:?}");
    }
}

/// `herdr agent prompt` returns when the agent has already started, and the hook
/// for that found the item still in Review.
#[test]
fn a_rework_notices_an_agent_that_starts_before_the_prompt_returns() {
    for (started_as, status) in [("working", "in_progress"), ("blocked", "blocked")] {
        let board = Board::new();
        board.agent_changes_to("done");
        assert_eq!(board.status(), "review");

        let rework = ["item", "rework", "S-1", "no tests"].map(String::from);
        let rework = board.pause_at("agent prompt", &mut board.command(&rework));
        board.agent_changes_to(started_as);
        // It is not back in progress yet, but an agent that waits is shown at once.
        let shown = if started_as == "blocked" {
            "blocked"
        } else {
            "review"
        };
        assert_eq!(board.status(), shown);
        rework.finish();
        assert_eq!(board.status(), status);

        board.agent_changes_to("done");
        assert_eq!(board.status(), "review");
    }
}

/// The agent is at work when the command looks, and has stopped before the item
/// is back in progress. The hook for that must not come too early.
#[test]
fn an_agent_that_stops_while_its_item_is_handed_back_is_not_missed() {
    let board = Board::new();
    board.agent_changes_to("working");
    board.run(&["item", "move", "S-1", "review", "--summary", "x"]);

    let hand_back = ["item", "move", "S-1", "in-progress"].map(String::from);
    let hand_back = board.pause_at("agent list", &mut board.command(&hand_back));
    list_agent(&board.log, AGENT, PANE, "done");
    let hook = board.start_too_early();
    hand_back.finish();
    stdout(hook.wait_with_output().expect("wait for the hook"));

    assert_eq!(board.status(), "review");
}

/// Only a sync reports what an agent did, so a command that hands back one item
/// must not apply the states of other agents on the way.
#[test]
fn handing_back_an_item_leaves_the_news_about_others_to_their_hook() {
    const OTHER_PANE: &str = "w1:p2";
    let board = Board::new();
    let notifications = board.log_notifications(true);
    for args in [
        &["item", "new", "resume uploads"][..],
        &["item", "move", "S-2", "ready"],
        &["item", "move", "S-2", "in-progress"],
        &[
            "item", "link", "S-2", "--pane", OTHER_PANE, "--agent", "ops",
        ],
        &["item", "move", "S-1", "review", "--summary", "x"],
    ] {
        board.run(args);
    }
    // S-2 stops, and its hook has yet to run.
    list_agents(
        &board.log,
        &[(AGENT, PANE, "working"), ("ops", OTHER_PANE, "done")],
    );
    board.run(&["item", "move", "S-1", "in-progress"]);

    let hook = board.hook(OTHER_PANE).output().expect("run the hook");
    assert_eq!(
        stdout(hook),
        "[demo] S-2: In Progress -> Review (agent done) · no Completion Report\n"
    );
    assert_eq!(
        fs::read_to_string(&notifications).expect("notifications"),
        "herdr-scrum · demo|S-2 needs you: agent stopped without a Completion Report\n"
    );
}

#[test]
fn an_item_can_be_handed_back_without_herdr() {
    let board = Board::new();
    board.run(&["item", "move", "S-1", "review", "--summary", "x"]);
    let hand_back = ["item", "move", "S-1", "in-progress"].map(String::from);
    let output = board
        .command(&hand_back)
        .env("HERDR_BIN_PATH", board.temp.path().join("no-herdr"))
        .output()
        .expect("run herdr-scrum");
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(stdout(output), "S-1 moved to In Progress\n");
    assert!(
        stderr.contains("cannot tell whether the agent of S-1 is working"),
        "{stderr}"
    );
    assert_eq!(board.status(), "in_progress");
}
