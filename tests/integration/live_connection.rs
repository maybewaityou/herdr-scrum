//! `hub run`: the process that stays connected to the hub, and how `watch` installs it next
//! to the background timer.

use std::fs;
use std::io::Read;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use jiff::{SignedDuration, Timestamp};
use serde_json::Value;

use crate::common::{herdr_scrum, wait_until, write_script};
use crate::screen::Screen;
use crate::test_hub::{Fault, TestHub};
use crate::watch::Home;

/// A process that is stopped at the end of the test, however that ends.
pub struct Process(Child);

impl Process {
    pub fn start(mut command: Command) -> Self {
        let command = command.stdout(Stdio::piped()).stderr(Stdio::piped());
        Self(command.spawn().expect("start"))
    }

    pub fn has_ended(&mut self) -> bool {
        self.0.try_wait().expect("ask").is_some()
    }

    /// What it has printed. It has to have ended, or this waits for that.
    fn output(&mut self) -> String {
        let mut text = String::new();
        let mut out = self.0.stdout.take().expect("stdout");
        out.read_to_string(&mut text).expect("read");
        text
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A computer that is connected to the hub as its first machine.
fn connected(hub: &TestHub) -> Home {
    let home = Home::new();
    home.ok(&["hub", "connect", &hub.first_code("mac")]);
    home
}

fn hub_status(home: &Home) -> Value {
    serde_json::from_str(&home.ok(&["hub", "status", "--json"])).expect("json")
}

fn wait_for_the_connection(home: &Home) {
    wait_until("connected", || {
        hub_status(home)["live_connection"]["state"] == "connected"
    });
}

/// The files that tell the scheduler what to do, with what is in them.
fn units(home: &Home) -> Vec<(PathBuf, String)> {
    let mut units = Vec::new();
    for dir in ["Library/LaunchAgents", ".config/systemd/user"] {
        let files = fs::read_dir(home.path(dir)).into_iter().flatten();
        units.extend(files.map(|file| {
            let path = file.expect("a file").path();
            let content = fs::read_to_string(&path).expect("read");
            (path, content)
        }));
    }
    units.sort();
    units
}

#[test]
fn the_connection_comes_and_goes_with_the_timer() {
    let hub = TestHub::start();
    let mac = Home::new();
    let first = mac.ok(&["watch", "install"]);
    assert!(!first.contains("live connection"), "{first}");
    assert_eq!(mac.status().get("live_connection"), None);
    let timer_only = units(&mac);

    // The timer goes on alone if the connection cannot be installed with it.
    fs::write(mac.path("broken-hub"), "").expect("break the scheduler");
    let output = mac.run(&["hub", "connect", &hub.first_code("mac")]);
    assert!(output.status.success(), "it is connected: {output:?}");
    let warned = String::from_utf8_lossy(&output.stderr).into_owned();
    for part in ["could not be installed", "run `herdr-scrum watch install`"] {
        assert!(warned.contains(part), "{warned}");
    }
    assert_eq!(hub_status(&mac)["problem"], Value::Null);
    assert_eq!(units(&mac), timer_only);
    assert_eq!(mac.status()["problem"], Value::Null, "the timer works");
    fs::remove_file(mac.path("broken-hub")).expect("repair it");
    let status = mac.ok(&["watch", "status"]);
    assert!(
        status.contains("\nlive connection: not installed"),
        "{status}"
    );
    assert_eq!(mac.status()["live_connection"]["installed"], false);
    let doctor = mac.ok(&["doctor"]);
    assert!(
        doctor.contains("hub: WARNING the live connection does not run"),
        "{doctor}"
    );

    let shown = mac.ok(&["watch", "install"]);
    assert!(shown.contains("\ninstalled the live connection"), "{shown}");
    let both = units(&mac);
    assert_eq!(both.len(), timer_only.len() + 1);
    assert!(timer_only.iter().all(|unit| both.contains(unit)));
    let status = mac.status();
    assert_eq!(status["problem"], Value::Null);
    let connection = &status["live_connection"];
    assert_eq!(connection["installed"], true);
    assert_eq!(connection["problem"], Value::Null);
    assert_eq!(connection["running"], false, "nothing runs it in a test");
    assert_ne!(connection["log"], status["log"]);
    assert_eq!(mac.connection_job().command[1..], ["hub", "run"]);
    assert!(mac.path("loaded-hub").exists());
    let shown = mac.ok(&["watch", "status"]);
    assert!(shown.contains("\nlive connection: on ("), "{shown}");
    assert!(!mac.ok(&["doctor"]).contains("WARNING the live connection"));
    let calls = || fs::read_to_string(mac.path("scheduler.log")).expect("calls");
    let is_change = |line: &&str| {
        ["boot", "enable --now", "disable"]
            .iter()
            .any(|it| line.contains(it))
    };
    let changes = || calls().lines().filter(is_change).count();
    let before = changes();
    let shown = mac.ok(&["hub", "connect", &hub.first_code("mac-2")]);
    assert!(!shown.contains("live connection"), "it is there: {shown}");
    assert_eq!(changes(), before, "it goes on as it is");

    // Such as after somebody unloaded it by hand.
    fs::remove_file(mac.path("loaded-hub")).expect("unload");
    let shown = mac.ok(&["watch", "status"]);
    assert!(shown.contains("\nlive connection: WARNING"), "{shown}");
    assert_eq!(mac.status()["problem"], Value::Null, "the timer works");
    mac.ok(&["watch", "install"]);

    mac.ok(&["hub", "disconnect"]);
    assert_eq!(units(&mac), timer_only);
    assert!(!mac.path("loaded-hub").exists() && mac.path("loaded").exists());
    assert_eq!(mac.status()["problem"], Value::Null);
    assert_eq!(mac.status().get("live_connection"), None);

    mac.ok(&["hub", "connect", &hub.first_code("mac-3")]);
    assert_eq!(
        mac.ok(&["watch", "uninstall"]),
        "removed the background timer and the live connection\n"
    );
    assert_eq!(units(&mac), []);
    assert!(!mac.path("loaded-hub").exists() && !mac.path("loaded").exists());
    assert!(!mac.path("state/watch").exists());

    // The second of the two fails, and the first one goes with it.
    fs::write(mac.path("broken-hub"), "").expect("break the scheduler");
    let output = mac.run(&["watch", "install"]);
    assert!(!output.status.success());
    assert_eq!(units(&mac), []);
    assert!(!mac.path("loaded").exists());
    assert_eq!(mac.status()["installed"], false);
}

#[test]
fn hub_connect_installs_it_next_to_a_timer() {
    let hub = TestHub::start();
    // Without a timer, whether there is to be one is up to the human.
    let mac = Home::new();
    let output = mac.run(&["hub", "connect", &hub.first_code("mac")]);
    assert!(output.status.success(), "{output:?}");
    let reminded = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        reminded.contains("run `herdr-scrum watch install`"),
        "{reminded}"
    );
    assert_eq!(units(&mac), []);
    assert!(!mac.path("loaded-hub").exists() && !mac.path("loaded").exists());

    let mac = Home::new();
    mac.ok(&["watch", "install"]);
    let timer_only = units(&mac);
    // It has been there for months. The timer still runs, or it would not work.
    let link = mac.path("state/watch/herdr-scrum");
    let aged = Command::new("touch")
        .args(["-h", "-t", "202601010000"])
        .arg(&link)
        .status();
    assert!(aged.expect("run touch").success());
    assert!(mac.tick().status.success());
    let build = fs::read_link(&link).expect("a link");

    let output = mac.run(&["hub", "connect", &hub.first_code("mac")]);
    assert!(output.status.success(), "{output:?}");
    let shown = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        shown.contains("\ninstalled the live connection: "),
        "{shown}"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(fs::read_link(&link).expect("a link"), build);
    let both = units(&mac);
    assert_eq!(both.len(), timer_only.len() + 1);
    assert!(timer_only.iter().all(|unit| both.contains(unit)));
    assert!(mac.path("loaded-hub").exists() && mac.path("loaded").exists());
    assert_eq!(mac.connection_job().command[1..], ["hub", "run"]);
    let connection = &mac.status()["live_connection"];
    assert_eq!(connection["installed"], true);
    assert_eq!(connection["problem"], Value::Null, "it has only just begun");

    // One that somebody has unloaded by hand comes back.
    fs::remove_file(mac.path("loaded-hub")).expect("unload");
    let shown = mac.ok(&["hub", "connect", &hub.first_code("mac-2")]);
    assert!(
        shown.contains("\ninstalled the live connection: "),
        "{shown}"
    );
    assert!(mac.path("loaded-hub").exists());
    assert_eq!(units(&mac), both);
}

/// Make the time since when a machine is without a live connection longer, as if it had passed.
fn let_pass(home: &Home, minutes: i64) {
    let database = rusqlite::Connection::open(home.path("state/scrum.db")).expect("database");
    let since: Option<String> = database
        .query_row(
            "SELECT without_live_since FROM machine WHERE name = 'mini'",
            [],
            |row| row.get(0),
        )
        .expect("mini");
    let Some(since) = since else { return };
    let since: Timestamp = since.parse().expect("a time");
    let earlier = (since - SignedDuration::from_mins(minutes)).to_string();
    database
        .execute(
            "UPDATE machine SET without_live_since = ?1 WHERE name = 'mini'",
            [earlier],
        )
        .expect("let it pass");
}

#[test]
fn a_machine_without_one_is_shown_as_late() {
    let hub = TestHub::start();
    let mac = connected(&hub);
    let mini = Home::new();
    let code = mac.ok(&["hub", "invite", "mini"]);
    mini.ok(&["hub", "connect", code.trim()]);
    let since = || {
        let machines = hub_status(&mac)["machines"].clone();
        let machines = machines.as_array().expect("machines").clone();
        assert_eq!(machines[1]["state"], "online", "that is no other state");
        let since = |machine: &Value| machine["without_live_connection_since"].clone();
        assert_eq!(since(&machines[0]), Value::Null, "this computer");
        since(&machines[1])
    };
    let says = |args: &[&str]| {
        let shown = mac.ok(args);
        let late = |line: &&str| line.contains("up to a minute late");
        shown.lines().find(late).map(str::to_string)
    };
    let says_nothing = || {
        assert_eq!(since(), Value::Null);
        assert_eq!(says(&["hub", "status"]), None);
        assert_eq!(says(&["doctor"]), None);
    };

    // It may only be restarting after an update.
    says_nothing();
    let_pass(&mac, 1);
    says_nothing();
    let_pass(&mac, 11);
    assert!(since().is_string());
    let what = "no live connection for 12m, so it is up to a minute late; \
                run `herdr-scrum watch install` on mini";
    let listed = says(&["hub", "status"]).expect("a line");
    assert_eq!(listed, format!("          {what}"));
    let found = says(&["doctor"]).expect("a line");
    assert_eq!(found, format!("hub: WARNING mini has had {what}"));
    mac.ok(&["sync"]);
    let sent = mac.notifications();
    assert!(
        !sent.contains("mini"),
        "no reason to disturb anybody: {sent}"
    );

    // An older hub does not know.
    hub.hide_live(true);
    says_nothing();
    let_pass(&mac, 12);
    says_nothing();
    hub.hide_live(false);
    says_nothing();
    let_pass(&mac, 12);
    assert!(since().is_string());

    let process = Process::start(mini.command(&["hub", "run"]));
    wait_until("mini is connected", || since().is_null());
    let_pass(&mac, 12);
    says_nothing();
    drop(process);
    hub.close_streams();
    says_nothing();
}

#[test]
fn it_runs_once_and_says_how_it_is() {
    let hub = TestHub::start();
    let mac = Home::new();
    let refused = mac.run(&["hub", "run"]);
    assert!(!refused.status.success());
    let says = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(says.contains("is not connected"), "{says}");

    mac.ok(&["hub", "connect", &hub.first_code("mac")]);
    mac.ok(&["watch", "install"]);
    let mut process = Process::start(mac.command(&["hub", "run"]));
    wait_for_the_connection(&mac);
    let shown = mac.ok(&["hub", "status"]);
    assert!(shown.contains("\n  live connection: on for "), "{shown}");
    assert!(!shown.contains("last problem"), "{shown}");
    let shown = mac.ok(&["watch", "status"]);
    assert!(shown.contains("; connected for "), "{shown}");
    assert_eq!(mac.status()["live_connection"]["running"], true);

    let second = mac.run(&["hub", "run"]);
    assert!(!second.status.success());
    let says = String::from_utf8_lossy(&second.stderr).into_owned();
    assert!(says.contains("already runs"), "{says}");

    // The timer has nothing to add.
    let is_asked = || hub.times("machines.checkIn").len();
    wait_until("the timer leaves the step to it", || {
        let before = is_asked();
        assert!(mac.tick().status.success());
        is_asked() == before
    });
    assert_eq!(mac.status()["last_run"].get("hub_error"), None);

    hub.fail_streams(Some(Fault::Text(503, "")));
    hub.close_streams();
    wait_until("not connected", || {
        hub_status(&mac)["live_connection"]["state"] == "disconnected"
    });
    let live = &hub_status(&mac)["live_connection"];
    assert!(live["since"].is_string(), "{live}");
    assert!(live["last_problem"]["message"].is_string(), "{live}");
    let shown = mac.ok(&["hub", "status"]);
    assert!(shown.contains("\n  live connection: down for "), "{shown}");
    assert!(shown.contains("\n    last problem, "), "{shown}");
    // It comes back by itself.
    hub.fail_streams(None);
    wait_for_the_connection(&mac);

    mac.ok(&["hub", "disconnect"]);
    wait_until("the end", || process.has_ended());
    let log = process.output();
    for line in [
        " connected to the hub\n",
        " not connected to the hub: the hub ",
        " this computer is not connected to the hub any more\n",
    ] {
        assert!(log.contains(line), "no {line:?} in {log}");
    }
}

#[test]
fn it_ends_when_the_link_leads_to_another_build() {
    let hub = TestHub::start();
    let mac = connected(&hub);
    mac.ok(&["watch", "install"]);
    let job = mac.connection_job();
    let mut process = Process::start(mac.start(&job));
    // By hand, nobody would start another one.
    let link = Path::new(&job.command[0]);
    let build = fs::read_link(link).expect("a link");
    wait_for_the_connection(&mac);

    let update = mac.path("update");
    write_script(&update, "#!/bin/sh\necho \"updated $*\"\n");
    let point_to = |build: &Path| {
        fs::remove_file(link).expect("remove");
        symlink(build, link).expect("link");
    };
    let started = Instant::now();
    point_to(&update);
    wait_until("the end", || process.has_ended());
    assert!(started.elapsed() < Duration::from_secs(60));
    assert!(process.0.wait().expect("wait").success());
    let log = process.output();
    assert!(log.contains("this build was replaced"), "{log}");
    let next = mac.start(&job).output().expect("start");
    assert_eq!(next.stdout, b"updated hub run\n");

    // One that somebody has started goes on.
    let mut process = Process::start(mac.command(&["hub", "run"]));
    wait_for_the_connection(&mac);
    std::thread::sleep(Duration::from_secs(6));
    assert!(!process.has_ended());
    point_to(&build);
}

#[test]
fn an_open_board_shows_within_seconds_who_is_online() {
    let hub = TestHub::start();
    let mut board = Screen::open("");
    let root = board.root().to_path_buf();
    let command = |args: &[&str]| {
        let mut command = herdr_scrum();
        command
            .args(args)
            .current_dir(root.join("project"))
            // Nothing is installed here, and what is installed on this computer is no concern.
            .env("HOME", &root)
            .env("HERDR_PLUGIN_STATE_DIR", root.join("state"))
            .env("HERDR_PLUGIN_CONFIG_DIR", root.join("config"));
        command
    };
    let ok = |args: &[&str]| {
        let output = command(args).output().expect("run herdr-scrum");
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    ok(&["hub", "connect", &hub.first_code("mac")]);
    ok(&["hub", "invite", "mini"]);
    hub.last_seen("mini", SignedDuration::from_mins(12));
    let _process = Process::start(command(&["hub", "run"]));
    ok(&["item", "edit", "S-1", "--machine", "mini"]);
    board.wait_to_see("▣ mini");
    // The details say where the machine is.
    board.send("\r");
    board.wait_to_see("mini · offline 12m");

    // Long before the next minute.
    let seconds = Duration::from_secs(30);
    let started = Instant::now();
    hub.last_seen("mini", SignedDuration::ZERO);
    board.wait_to_see("mini · online");
    assert!(started.elapsed() < seconds, "{:?}", started.elapsed());
    let started = Instant::now();
    hub.last_seen("mini", SignedDuration::from_mins(3));
    board.wait_to_see("mini · offline 3m");
    assert!(started.elapsed() < seconds, "{:?}", started.elapsed());
}
