//! Programs that tests start, `hub run`, `watch run`, the board and stand-ins, end when the test
//! process is killed.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread::sleep;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process, test_kill_process};

use crate::common::{in_terminal, open_terminal, start, wait_until, without_own_steps};
use crate::live_connection::Process;
use crate::test_hub::TestHub;
use crate::watch::Home;

/// Where the test process writes what it has started.
const PROBE: &str = "HERDR_SCRUM_TEST_PROBE";
/// The test process tells its programs which process of the tests has started them.
const TEST_PID: &str = "HERDR_SCRUM_TEST_PID";
/// How long after the test process is killed its programs have to end.
const LIMIT: Duration = Duration::from_secs(10);

/// The inner test: it starts the programs and sleeps until the outer test kills it.
#[cfg(debug_assertions)]
#[test]
#[ignore = "another test starts it to kill it"]
fn a_test_process_that_starts_programs_and_is_killed() {
    let Some(probe) = std::env::var_os(PROBE) else {
        return;
    };
    let probe = PathBuf::from(probe);
    let record = |name: &str, text: String| {
        let new = probe.join(format!("{name}.new"));
        fs::write(&new, text).expect("write");
        fs::rename(&new, probe.join(name)).expect("rename");
    };
    let outer = std::env::var(TEST_PID).expect("the test that has started this one");

    let hub = TestHub::start();
    let home = Home::new();
    record("home", home.temp.path().to_string_lossy().into_owned());
    home.ok(&["hub", "connect", &hub.first_code("mac")]);

    // `hub run` stays connected until it is killed.
    let mut command = home.command(&["hub", "run"]);
    without_own_steps(&mut command);
    let mut live = Process::start(command);
    wait_until("connected", || {
        let shown = home.ok(&["hub", "status", "--json"]);
        let shown: serde_json::Value = serde_json::from_str(&shown).expect("json");
        shown["live_connection"]["state"] == "connected"
    });
    record("live", live.id().to_string());

    // The board draws in a terminal that a keeper keeps open after this process is gone.
    let (user, terminal) = open_terminal();
    let mut board_command = in_terminal(home.command(&["board"]), &terminal);
    let mut board = board_command.spawn().expect("the board");
    let keeper_master = user.try_clone().expect("clone the terminal");
    let mut keeper_command = start(std::env::current_exe().expect("the tests"));
    keeper_command
        .args(["--ignored", "--exact", "leftovers::stay"])
        .env("HERDR_SCRUM_TEST_DIRECTORY", &probe)
        .env(TEST_PID, &outer)
        .stdin(Stdio::from(keeper_master))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut keeper = keeper_command.spawn().expect("keep the terminal open");
    record("board", board.id().to_string());
    record("keeper", keeper.id().to_string());

    // `watch run` waits for a configuration that nobody writes.
    let config = home.path("config/config.toml");
    fs::remove_file(&config).expect("remove the config");
    let made = start("mkfifo").arg(&config).status().expect("mkfifo");
    assert!(made.success(), "{made}");
    let mut watch = Process::start(home.command(&["watch", "run"]));
    record("watch", watch.id().to_string());

    // The stand-in of an item's check goes on while its directory is there.
    let mut stay_command = start(std::env::current_exe().expect("the tests"));
    stay_command
        .args(["--ignored", "--exact", "leftovers::stay"])
        .env("HERDR_SCRUM_TEST_DIRECTORY", home.temp.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut stay = stay_command.spawn().expect("a stand-in");
    record("stay", stay.id().to_string());

    // The fake Herdr waits for a prompt that does not end.
    let log = home.path("herdr.log");
    let state = PathBuf::from(format!("{}.state", log.display()));
    fs::create_dir_all(&state).expect("the state of the fake herdr");
    fs::write(state.join("prompt_slow"), "").expect("wait for a prompt");
    let mut fake = start(home.path("bin/herdr"));
    fake.args(["agent", "prompt", "dev", "--pane", "w1:p1"])
        .env("FAKE_HERDR_LOG", &log)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut fake = fake.spawn().expect("the fake herdr");
    record("herdr", fake.id().to_string());

    sleep(Duration::from_millis(300));
    assert!(!live.has_ended(), "hub run ended before the test");
    assert!(!watch.has_ended(), "watch run ended before the test");
    for (what, child) in [
        ("the board", &mut board),
        ("the keeper", &mut keeper),
        ("the stand-in", &mut stay),
        ("the fake herdr", &mut fake),
    ] {
        assert!(
            child.try_wait().expect("ask").is_none(),
            "{what} ended before the test"
        );
    }
    record("ready", String::new());
    loop {
        sleep(Duration::from_secs(60));
    }
}

/// Starts a test process that starts long-running programs in it, kills it with SIGKILL, and
/// checks that they end within ten seconds. A process of another test goes on.
///
/// It waits up to ten seconds for the programs to end, as the item asks; usually they end in
/// about a second.
#[cfg(debug_assertions)]
#[test]
fn a_killed_test_process_takes_its_long_running_programs_along() {
    let probe = tempfile::tempdir().expect("the probe directory");
    let log = |name: &str| fs::File::create(probe.path().join(name)).expect("a log");
    let mut test = start(std::env::current_exe().expect("the tests"))
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "test_process::a_test_process_that_starts_programs_and_is_killed",
        ])
        .env(PROBE, probe.path())
        .stdin(Stdio::null())
        .stdout(log("stdout"))
        .stderr(log("stderr"))
        .spawn()
        .expect("start the test process");

    let ready = probe.path().join("ready");
    let began = Instant::now();
    while !ready.exists() {
        if let Some(status) = test.try_wait().expect("ask") {
            panic!(
                "the test process ended before it was ready: {status}\n{}",
                logs(probe.path())
            );
        }
        assert!(
            began.elapsed() < Duration::from_secs(60),
            "the test process did not get ready:\n{}",
            logs(probe.path())
        );
        sleep(Duration::from_millis(20));
    }

    let read = |name: &str| -> u32 {
        let text = fs::read_to_string(probe.path().join(name)).expect("a recorded value");
        text.trim().parse().expect("a process id")
    };
    let home = fs::read_to_string(probe.path().join("home")).expect("the home");
    let programs = [
        "hub run",
        "watch run",
        "the board",
        "a stand-in",
        "the fake herdr",
    ];
    let pids = ["live", "watch", "board", "stay", "herdr"].map(read);
    let keeper = read("keeper");
    for (what, pid) in programs.iter().zip(pids) {
        assert!(is_running(pid), "{what} ({pid}) is not running");
    }
    assert!(is_running(keeper), "the keeper is not running");

    kill_process(pid(test.id()), Signal::KILL).expect("kill the test process");
    let _ = test.wait();

    let began = Instant::now();
    loop {
        let running: Vec<_> = programs
            .iter()
            .zip(pids)
            .filter(|(_, pid)| is_running(*pid))
            .collect();
        if running.is_empty() {
            break;
        }
        assert!(
            began.elapsed() < LIMIT,
            "{running:?} are still running {LIMIT:?} after the test process was killed"
        );
        sleep(Duration::from_millis(20));
    }
    assert!(is_running(keeper), "a process of another test was stopped");
    kill_process(pid(keeper), Signal::KILL).expect("kill the keeper");
    fs::remove_dir_all(&home).expect("remove the directory of the killed test");
}

fn logs(parent: &Path) -> String {
    ["stdout", "stderr"]
        .map(|name| fs::read_to_string(parent.join(name)).unwrap_or_default())
        .join("\n")
}

fn pid(pid: u32) -> Pid {
    Pid::from_raw(pid.cast_signed()).expect("a process id")
}

fn is_running(pid: u32) -> bool {
    test_kill_process(self::pid(pid)).is_ok()
}
