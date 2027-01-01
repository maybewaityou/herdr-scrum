//! `watch`: the background timer, with a stand-in for launchd or systemd.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use jiff::Timestamp;
use rusqlite::Connection;
use serde_json::Value;

use crate::common::{
    fake_herdr, herdr_scrum, keep_settle_grace, open_workspace, path_with_git, shorten_fixed_times,
    start, track_workspaces, wait_until, write_config, write_script,
};

/// Stands in for `launchctl` and `systemctl`: remembers whether the timer (`loaded`) and
/// the live connection (`loaded-hub`) are loaded, and refuses what the real ones refuse.
const FAKE_SCHEDULER: &str = r#"#!/bin/sh
echo "$(basename "$0") $*" >> "$HOME/scheduler.log"
for unit; do :; done
case "$(basename "$unit")" in
  *.scrum.hub*) loaded="$HOME/loaded-hub"; broken="$HOME/broken-hub" ;;
  *) loaded="$HOME/loaded"; broken="$HOME/broken" ;;
esac
case "$*" in
  "print "*|*is-active*|*is-enabled*) [ -e "$loaded" ] || exit 1 ;;
  bootstrap*|*"enable --now"*)
    if [ -e "$broken" ]; then echo "no session" >&2; exit 5; fi
    [ -e "$loaded" ] && { echo "already loaded" >&2; exit 5; }
    touch "$loaded" ;;
  bootout*) rm "$loaded" ;;
  # systemd does not mind if the unit was stopped before.
  *"disable --now"*) rm -f "$loaded" ;;
esac
"#;

/// A home directory with one board, `demo`, that has the Facilitator on.
pub struct Home {
    pub temp: tempfile::TempDir,
}

/// How the scheduler would start the job.
pub struct Job {
    pub command: Vec<String>,
    pub env: BTreeMap<String, String>,
}

impl Home {
    pub fn new() -> Self {
        let home = Self {
            temp: tempfile::tempdir().expect("tempdir"),
        };
        let bin = home.path("bin");
        for dir in [&bin, &home.path("demo"), &home.path("state")] {
            fs::create_dir_all(dir).expect("dir");
        }
        for name in ["launchctl", "systemctl"] {
            write_script(bin.join(name), FAKE_SCHEDULER);
        }
        fake_herdr(&bin);
        write_script(
            bin.join("notifier"),
            "#!/bin/sh\necho \"$1|$2\" >> \"$(dirname \"$0\")/../notifications\"\n",
        );
        home.configure("[facilitator]\nenabled = true\nstandup_at = \"00:00\"");
        home.ok(&[
            "sprint", "start", "--name", "s1", "--days", "7", "--goal", "ship",
        ]);
        home
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.temp.path().join(name)
    }

    /// The fake `herdr` opens and closes workspaces like the real one, and the user has one open
    /// in `directory`. Returns its id.
    pub fn has_workspace_in(&self, directory: &Path) -> String {
        let log = self.path("herdr.log");
        track_workspaces(&log);
        open_workspace(&self.path("bin/herdr"), &log, directory, "by hand")
    }

    /// The notifier is on PATH, but only on that of the user.
    pub fn configure(&self, config: &str) {
        let notifications = "[notifications]\ncommand = \"notifier\"\n";
        write_config(&self.path("config"), &format!("{notifications}{config}\n"));
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = herdr_scrum();
        command
            .args(args)
            .current_dir(self.path("demo"))
            .env_clear()
            .env("HOME", self.temp.path())
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.path("bin").display(),
                    path_with_git("/usr/bin:/bin")
                ),
            )
            .env("HERDR_PLUGIN_STATE_DIR", self.path("state"))
            .env("HERDR_PLUGIN_CONFIG_DIR", self.path("config"))
            .env("HERDR_SOCKET_PATH", "/sessions/work/herdr.sock")
            .env("HERDR_SCRUM_TEST_PID", std::process::id().to_string());
        shorten_fixed_times(&mut command);
        keep_settle_grace(&mut command);
        command
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run herdr-scrum")
    }

    pub fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).expect("utf-8")
    }

    /// Wait until the hub may get another copy of the board `demo`. That takes longer if this
    /// computer was slow with the last one.
    pub fn wait_until_a_copy_may_follow(&self) {
        let store = Connection::open(self.path("state/scrum.db")).expect("open");
        let next: Option<String> = store
            .query_row(
                "SELECT s.next_copy_at FROM shared_board s
                 JOIN board b ON b.id = s.board_id WHERE b.slug = 'demo'",
                [],
                |row| row.get(0),
            )
            .expect("a copy");
        // Before the first copy is recorded, one may follow at once.
        let Some(next) = next else { return };
        let next: Timestamp = next.parse().expect("a time");
        let left = Duration::try_from(next.duration_since(Timestamp::now()));
        std::thread::sleep(left.unwrap_or_default());
    }

    pub fn status(&self) -> Value {
        serde_json::from_str(&self.ok(&["watch", "status", "--json"])).expect("json")
    }

    /// What the installed files tell the scheduler to run.
    pub fn job(&self) -> Job {
        let unit = PathBuf::from(self.status()["unit"].as_str().expect("unit"));
        assert!(unit.starts_with(self.temp.path()), "{unit:?}");
        read_job(&unit, false)
    }

    /// The same for the live connection, which always runs.
    pub fn connection_job(&self) -> Job {
        let status = self.status();
        let unit = status["live_connection"]["unit"].as_str().expect("unit");
        assert!(Path::new(unit).starts_with(self.temp.path()), "{unit}");
        read_job(Path::new(unit), true)
    }

    /// Start a job as the scheduler does.
    pub fn start(&self, job: &Job) -> Command {
        let mut command = start(&job.command[0]);
        command
            .args(&job.command[1..])
            .current_dir("/")
            .env_clear()
            .env("HOME", self.temp.path())
            .env("HERDR_SCRUM_TEST_PID", std::process::id().to_string())
            .envs(&job.env);
        shorten_fixed_times(&mut command);
        keep_settle_grace(&mut command);
        command
    }

    /// Do what the scheduler does every minute.
    pub fn tick(&self) -> Output {
        self.start(&self.job()).output().expect("run the job")
    }

    pub fn notifications(&self) -> String {
        fs::read_to_string(self.path("notifications")).unwrap_or_default()
    }
}

#[cfg(target_os = "macos")]
fn read_job(unit: &Path, always: bool) -> Job {
    let output = start("plutil")
        .args(["-convert", "json", "-o", "-"])
        .arg(unit)
        .output()
        .expect("run plutil");
    assert!(output.status.success(), "not a plist: {output:?}");
    let plist: Value = serde_json::from_slice(&output.stdout).expect("json");
    if always {
        assert_eq!(plist["KeepAlive"], true);
        assert_eq!(plist["ThrottleInterval"], 10);
        assert_eq!(plist.get("StartInterval"), None);
    } else {
        assert_eq!(plist["StartInterval"], 60);
        assert_eq!(plist.get("KeepAlive"), None);
    }
    Job {
        command: serde_json::from_value(plist["ProgramArguments"].clone()).expect("command"),
        env: serde_json::from_value(plist["EnvironmentVariables"].clone()).expect("env"),
    }
}

#[cfg(not(target_os = "macos"))]
fn read_job(unit: &Path, always: bool) -> Job {
    let service = if always {
        let service = fs::read_to_string(unit).expect("service");
        for line in ["\nRestart=always\n", "\nRestartSec=10\n"] {
            assert!(service.contains(line), "{service}");
        }
        service
    } else {
        let timer = fs::read_to_string(unit).expect("timer");
        assert!(timer.contains("OnCalendar=minutely"), "{timer}");
        fs::read_to_string(unit.with_extension("service")).expect("service")
    };
    let values = |key: &str| -> Vec<String> {
        let lines = service.lines().filter_map(|line| line.strip_prefix(key));
        lines.map(|value| value.replace('"', "")).collect()
    };
    Job {
        command: values("ExecStart=")[0]
            .split(' ')
            .map(String::from)
            .collect(),
        env: values("Environment=")
            .iter()
            .map(|value| value.split_once('=').expect("variable"))
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
    }
}

#[test]
fn the_timer_runs_the_facilitator_without_the_users_environment() {
    let home = Home::new();
    assert_eq!(home.status()["installed"], false);

    let output = home.ok(&["watch", "install"]);
    assert!(output.starts_with("installed the background timer"));
    assert!(!output.contains("the Facilitator is off"), "{output}");
    assert_eq!(home.status()["problem"], Value::Null);
    assert_eq!(home.status()["last_run"], Value::Null);
    let env = home.job().env;
    assert_eq!(env["HERDR_SOCKET_PATH"], "/sessions/work/herdr.sock");
    assert!(!env.contains_key("HERDR_BIN_PATH"), "it is on PATH");

    let first = home.tick();
    assert!(first.status.success(), "{first:?}");
    let first = String::from_utf8(first.stdout).expect("utf-8");
    assert!(first.starts_with("[demo] standup: s1 · ship"), "{first}");
    assert!(
        home.notifications()
            .starts_with("herdr-scrum · demo|s1 · ship")
    );
    assert_eq!(home.status()["last_run"]["result"], "ok");

    // Another process remembers what this one has said, and has nothing to say.
    let sent = home.notifications();
    let second = home.tick();
    assert!(second.status.success() && second.stdout.is_empty() && second.stderr.is_empty());
    assert_eq!(home.notifications(), sent);

    // Installing it again replaces it.
    home.ok(&["watch", "install"]);
    assert_eq!(home.status()["problem"], Value::Null);

    let unit = home.status()["unit"].as_str().map(PathBuf::from).unwrap();
    assert_eq!(
        home.ok(&["watch", "uninstall"]),
        "removed the background timer\n"
    );
    assert!(!home.path("loaded").exists());
    assert!(!unit.exists());
    assert!(!home.path("state/watch").exists());
    assert_eq!(
        home.ok(&["watch", "uninstall"]),
        "the background timer is not installed\n"
    );
}

#[test]
fn an_update_changes_what_the_installed_timer_runs() {
    let home = Home::new();
    home.ok(&["watch", "install"]);
    let program = PathBuf::from(&home.job().command[0]);

    // What `scripts/refresh-cli-link.sh` does; the old build is deleted later.
    let update = home.path("update");
    write_script(&update, "#!/bin/sh\necho \"updated $*\"\n");
    fs::remove_file(&program).expect("the timer runs a link");
    std::os::unix::fs::symlink(&update, &program).expect("link");
    assert_eq!(home.tick().stdout, b"updated watch run\n");

    fs::remove_file(&update).expect("remove");
    let status = home.ok(&["watch", "status"]);
    assert!(
        status.contains("WARNING the build it runs is gone"),
        "{status}"
    );
}

#[test]
fn a_failed_installation_leaves_nothing_behind() {
    let home = Home::new();
    fs::write(home.path("broken"), "").expect("break the scheduler");
    let output = home.run(&["watch", "install"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no session"), "{stderr}");
    assert!(stderr.contains("sync --watch --all-boards"), "{stderr}");
    assert_eq!(home.status()["installed"], false);
    assert!(!home.path("state/watch").exists());

    home.configure("no_such_key = 1");
    fs::remove_file(home.path("broken")).expect("repair");
    let output = home.run(&["watch", "install"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no_such_key"), "{stderr}");
    assert_eq!(home.status()["installed"], false);
}

#[test]
fn a_run_that_fails_is_reported_once_and_shown_by_the_status() {
    let home = Home::new();
    home.ok(&["watch", "install"]);

    // Closing Herdr is not a failure.
    let herdr = home.path("bin/herdr");
    let refuse = |code: &str| {
        let script = format!(
            "#!/bin/sh\necho '{{\"error\":{{\"code\":\"{code}\",\"message\":\"why\"}}}}' >&2\nexit 1\n"
        );
        write_script(&herdr, script);
    };
    refuse("server_not_running");
    let output = home.tick();
    assert!(output.status.success() && output.stderr.is_empty());
    assert_eq!(home.status()["last_run"]["result"], "herdr_not_running");
    let status = home.ok(&["watch", "status"]);
    assert!(status.contains("but Herdr was not running"), "{status}");

    refuse("protocol_mismatch");
    let output = home.tick();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("protocol_mismatch: why"), "{stderr}");
    let output = home.tick();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty(), "the log would only repeat it");
    let status = home.ok(&["watch", "status"]);
    assert!(status.contains("WARNING its last run failed"), "{status}");
    assert!(status.contains("protocol_mismatch: why"), "{status}");
}

#[test]
fn a_broken_config_is_shown_by_watch_status_with_what_is_paused() {
    let home = Home::new();
    home.ok(&["watch", "install"]);
    write_config(&home.path("config"), "broken = [");
    let output = home.tick();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let status = home.ok(&["watch", "status"]);
    assert!(status.contains("WARNING its last run failed"), "{status}");
    assert!(status.contains("parse "), "{status}");
    assert!(
        status.contains(
            "dispatch, queued starts and Base Branch reporting are paused until config.toml is \
             corrected"
        ),
        "{status}"
    );
}

#[test]
fn doctor_warns_when_nothing_runs_the_facilitator() {
    let home = Home::new();
    let warning = "[facilitator]: WARNING it is on for demo, but nothing runs it";
    let doctor = || home.ok(&["doctor"]);
    let text = doctor();
    assert!(text.contains("background timer: not installed"), "{text}");
    assert!(text.contains(warning), "{text}");

    // One `sync` runs it once, which does not keep it running.
    home.ok(&["sync"]);
    assert!(doctor().contains(warning));

    let mut watcher = home
        .command(&["sync", "--watch"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("watch");
    wait_until("doctor sees the watcher", || !doctor().contains(warning));
    watcher.kill().expect("stop the watcher");
    watcher.wait().expect("wait");
    assert!(doctor().contains(warning), "the watcher is gone");

    home.ok(&["watch", "install"]);
    let text = doctor();
    assert!(text.contains("background timer: on ("), "{text}");
    assert!(!text.contains(warning), "{text}");

    // For example after somebody unloaded it by hand.
    fs::remove_file(home.path("loaded")).expect("unload");
    let text = doctor();
    assert!(text.contains("background timer: WARNING"), "{text}");
    assert!(text.contains(warning), "{text}");

    home.configure("");
    assert!(!doctor().contains(warning), "the Facilitator is off");
}

/// Every Herdr session numbers its tabs and panes from 1, and the timer asks
/// only one of them.
#[test]
fn a_sync_leaves_the_agents_of_other_herdr_sessions_alone() {
    let home = Home::new();
    home.ok(&["item", "new", "elsewhere"]);
    home.ok(&["item", "move", "S-1", "ready"]);
    home.ok(&["item", "move", "S-1", "in-progress"]);
    home.ok(&["item", "link", "S-1", "--pane", "w1:p1", "--agent", "dev"]);
    let database = rusqlite::Connection::open(home.path("state/scrum.db")).expect("database");
    database
        .execute("UPDATE item SET updated_at = '2026-01-01T00:00:00Z'", [])
        .expect("age the item");
    let sync_in = |socket: &str| {
        let output = home
            .command(&["sync"])
            .env("HERDR_SOCKET_PATH", socket)
            .output()
            .expect("sync");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("utf-8")
    };

    let output = sync_in("/sessions/play/herdr.sock");
    assert!(output.contains("no agent-driven status changes"));
    let outside = home
        .command(&["sync"])
        .env_remove("HERDR_SOCKET_PATH")
        .output();
    let output = String::from_utf8(outside.expect("sync").stdout).expect("utf-8");
    assert!(
        output.contains("no agent-driven status changes"),
        "{output}"
    );
    let output = sync_in("/sessions/work/herdr.sock");
    assert!(output.contains("S-1: In Progress -> Review"), "{output}");
}
