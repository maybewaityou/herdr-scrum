//! The base branch of a shared board on three computers with a clone each, against a stand-in
//! for the hub.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::common::*;
use crate::live_connection::Process;
use crate::test_hub::TestHub;
use crate::watch::Home;

/// A commit is there long before the next minute.
const SECONDS: Duration = Duration::from_secs(30);

/// `mac` shares the board `demo`, which `mini` and `air` have joined.
struct Machines {
    _hub: TestHub,
    mac: Home,
    mini: Home,
    air: Home,
}

impl Machines {
    fn new() -> Self {
        let hub = TestHub::start();
        let mac = Home::new();
        git_init(&mac.path("demo"));
        mac.ok(&["hub", "connect", &hub.first_code("mac")]);
        mac.ok(&["boards", "share"]);
        let [mini, air] = ["mini", "air"].map(|name| {
            let home = Home::new();
            let code = mac.ok(&["hub", "invite", name]);
            home.ok(&["hub", "connect", code.trim()]);
            let from = format!("file://{}", mac.path("demo").display());
            let clone = ["clone", "--quiet", &from, "."];
            git_run(&home.path("demo"), &clone);
            home
        });
        Self {
            _hub: hub,
            mac,
            mini,
            air,
        }
    }

    /// `mac` has to be connected, because this waits for a copy of the board.
    fn join(&self) {
        for home in [&self.mini, &self.air] {
            home.ok(&["boards", "join"]);
        }
    }

    /// All of them stay connected to the hub.
    fn live(&self) -> [Process; 3] {
        [&self.mac, &self.mini, &self.air].map(|home| {
            let process = Process::start(home.command(&["hub", "run"]));
            wait_until("connected", || {
                status(home)["live_connection"]["state"] == "connected"
            });
            process
        })
    }

    /// Wait until `main` is on both others where it is on `mac`, and `mac` knows that.
    fn wait_for_all(&self) {
        let started = Instant::now();
        let new = head(&self.mac);
        wait_until("on all machines", || {
            [&self.mini, &self.air].iter().all(|home| head(home) == new)
        });
        wait_until("the main machine knows", || {
            all_others(&self.mac, |machine| machine["state"] == "up_to_date")
        });
        assert!(started.elapsed() < SECONDS, "{:?}", started.elapsed());
        for home in [&self.mini, &self.air] {
            assert_eq!(git(&home.path("demo"), &["status", "--porcelain"]), "");
        }
    }
}

fn head(home: &Home) -> String {
    git(&home.path("demo"), &["rev-parse", "main"])
}

fn commit(home: &Home, name: &str) {
    let demo = home.path("demo");
    fs::write(demo.join(name), name).expect("write");
    git_run(&demo, &["add", name]);
    git_run(&demo, &["commit", "--quiet", "-m", name]);
}

fn status(home: &Home) -> Value {
    serde_json::from_str(&home.ok(&["hub", "status", "--json"])).expect("json")
}

fn base_elsewhere(mac: &Home) -> Value {
    status(mac)["shared_boards"][0]["base_branch"].clone()
}

/// Whether that is so for both of the others, as `mac` knows them.
fn all_others(mac: &Home, is_so: impl Fn(&Value) -> bool) -> bool {
    let base = base_elsewhere(mac);
    let machines = base["machines"].as_array();
    machines.is_some_and(|machines| machines.len() == 2 && machines.iter().all(is_so))
}

fn base_here(home: &Home) -> Value {
    status(home)["joined_boards"][0]["base_branch"].clone()
}

/// Have the finalizer merge S-1, on which its agent has made one commit.
fn merge_an_item(mac: &Home) {
    let [state, config, demo] = ["state", "config", "demo"].map(|name| mac.path(name));
    let settings = "workspace_mode = \"worktree\"\n[finalize]\nagent = \"claude\"\n";
    write_config(&config, settings);
    let finalizer = mac.path("finalizer");
    fs::create_dir(&finalizer).expect("a directory");
    let (herdr, log) = fake_herdr(&finalizer);
    item_in_review_with_fake(&state, &config, &demo, &herdr, &log);
    let checkout = PathBuf::from(format!("{}.state", log.display())).join("wt-checkout");
    fs::write(checkout.join("work"), "work").expect("write");
    git_run(&checkout, &["add", "work"]);
    git_run(&checkout, &["commit", "--quiet", "-m", "work"]);
    let scrum = |args: &[&str]| {
        scrum_with_fake(&state, &config, &demo, &herdr, &log, None, args);
    };
    scrum(&["item", "move", "S-1", "done"]);

    let calls = fs::read_to_string(&log).expect("the calls of herdr");
    let merge = calls.lines().rfind(|line| line.starts_with("git -C "));
    let merged = Command::new("/bin/sh")
        .args(["-c", merge.expect("a merge command in the brief")])
        .current_dir(&checkout)
        .env("PATH", path_with_git("/usr/bin:/bin"))
        .envs(["GIT_AUTHOR_NAME", "GIT_COMMITTER_NAME"].map(|name| (name, "t")))
        .envs(["GIT_AUTHOR_EMAIL", "GIT_COMMITTER_EMAIL"].map(|name| (name, "t@example.com")))
        .status();
    assert!(merged.expect("run the merge").success());
    let token = finalize_token_from_log(&log);
    // This closes the tab of the finalizer, and with it the command itself.
    scrum(&[
        "item", "finalize", "finish", "S-1", "--note", "merged", "--token", &token,
    ]);
    let item = scrum_json(&state, &config, &demo, &["item", "show", "S-1", "--json"]);
    assert_eq!(item["item"]["status"], "done");
    assert!(demo.join("work").exists(), "it is merged");
}

#[test]
fn a_commit_and_a_merge_are_on_every_machine_within_seconds() {
    let machines = Machines::new();
    let _live = machines.live();
    machines.join();
    let before = head(&machines.mac);
    commit(&machines.mac, "by hand");
    assert_ne!(head(&machines.mac), before);
    machines.wait_for_all();

    merge_an_item(&machines.mac);
    machines.wait_for_all();
    assert!(machines.air.path("demo/work").exists());

    let shown = machines.mac.ok(&["hub", "status"]);
    for name in ["air", "mini"] {
        let line = format!("          main on {name}: up to date\n");
        assert!(shown.contains(&line), "{shown}");
    }
    let machine = |name: &str| json!({ "machine": name, "state": "up_to_date", "behind": 0, "has_arrived": true });
    let expected = json!({
        "branch": "main",
        "commit": head(&machines.mac),
        "machines": [machine("air"), machine("mini")],
        "problem": null,
    });
    assert_eq!(base_elsewhere(&machines.mac), expected);
    let shown = machines.mini.ok(&["hub", "status"]);
    assert!(shown.contains("          main is up to date\n"), "{shown}");
}

/// Without a live connection, the background timer does it as well.
#[test]
fn a_machine_that_was_off_catches_up_with_the_background_timer() {
    let machines = Machines::new();
    let live = machines.live();
    machines.join();
    machines.wait_for_all();
    drop(live);
    let Machines { mac, mini, .. } = &machines;
    let tick = |home: &Home| {
        home.run(&["watch", "run"]);
    };
    for name in ["one", "two", "three"] {
        commit(mac, name);
        tick(mac);
    }
    let on_mini = |base: &Value| base["machines"][1].clone();
    let behind = json!({ "machine": "mini", "state": "behind", "behind": 3, "has_arrived": false });
    assert_eq!(on_mini(&base_elsewhere(mac)), behind);
    let shown = mac.ok(&["hub", "status"]);
    assert!(
        shown.contains("          main on mini: 3 commits behind\n"),
        "{shown}"
    );

    tick(mini);
    wait_until("it has followed", || head(mini) == head(mac));
    wait_until("the main machine knows", || {
        tick(mini);
        tick(mac);
        on_mini(&base_elsewhere(mac))["state"] == "up_to_date"
    });
}

#[test]
fn the_status_says_why_a_branch_stays_as_it_is() {
    let machines = Machines::new();
    let _live = machines.live();
    machines.join();
    let Machines { mac, mini, air, .. } = &machines;
    commit(mac, "file");
    machines.wait_for_all();
    let before = head(mac);

    let changed = mini.path("demo/file");
    fs::write(&changed, "not committed").expect("write");
    commit(air, "own");
    let own = head(air);
    commit(mac, "new");
    let new = head(mac);
    wait_until("all has arrived", || {
        all_others(mac, |machine| machine["has_arrived"] == true)
    });
    for home in [mini, air] {
        let arrived = git(&home.path("demo"), &["rev-parse", "refs/remotes/hub/main"]);
        assert_eq!(arrived, new);
    }
    assert_eq!([head(mini), head(air)], [&*before, &*own]);
    assert_eq!(fs::read_to_string(&changed).expect("read"), "not committed");

    let shown = mac.ok(&["hub", "status"]);
    for line in [
        "main on air: stays as it is, because it has commits of its own; all from here have \
         arrived",
        "main on mini: 1 commit behind; what it lacks has arrived, but the branch stays as it \
         is, and `herdr-scrum hub status` on mini says why",
    ] {
        assert!(shown.contains(&format!("          {line}\n")), "{shown}");
    }
    let states = base_elsewhere(mac)["machines"].clone();
    assert_eq!(
        [&states[0]["state"], &states[0]["behind"]],
        [&json!("own_commits"), &Value::Null]
    );
    assert_eq!(
        [&states[1]["state"], &states[1]["behind"]],
        [&json!("behind"), &json!(1)]
    );

    let checkout = mini.path("demo").canonicalize().expect("the clone");
    let reason = format!("{} has uncommitted changes", checkout.display());
    let expected = json!({
        "branch": "main",
        "commit": new,
        "state": "behind",
        "behind": 1,
        "reason": reason,
        "problem": null,
    });
    assert_eq!(base_here(mini), expected);
    let text = format!(
        "main is 1 commit behind and stays as it is: {reason}; what has arrived is at hub/main"
    );
    let shown = mini.ok(&["hub", "status"]);
    assert!(shown.contains(&format!("          {text}\n")), "{shown}");
    assert_eq!(base_here(air)["state"], "own_commits");

    // The human need not wait for the next attempt.
    let follow = &["hub", "follow"];
    assert_eq!(mini.ok(follow), format!("demo: {text}\n"));
    git_run(&mini.path("demo"), &["checkout", "--quiet", "file"]);
    assert_eq!(mini.ok(follow), "demo: main got 1 commit\n");
    assert_eq!(
        mini.ok(&["hub", "follow", "demo"]),
        "demo: main is up to date\n"
    );
    assert_eq!(head(mini), new);

    // Nobody goes along with another history by themselves.
    git_run(&mac.path("demo"), &["reset", "--quiet", "--hard", &before]);
    commit(mac, "instead");
    wait_until("the main machine knows", || {
        base_elsewhere(mac)["machines"][1]["has_arrived"] == true
    });
    assert_eq!([head(mini), head(air)], [&*new, &*own]);
    let shown = mac.ok(&["hub", "status"]);
    let line = "main on mini: stays as it is, because the history of main was rewritten here; it \
                is 1 commit behind\n";
    assert!(shown.contains(line), "{shown}");
    let base = base_here(mini);
    assert_eq!(base["state"], "rewritten");
    let reason = base["reason"].as_str().expect("a reason");
    assert!(reason.starts_with("the history was rewritten"), "{reason}");
}

/// Neither for one that is only here, nor for one that is shared but that nobody has joined.
#[test]
fn a_board_that_no_other_machine_has_is_not_read_at_all() {
    let machines = Machines::new();
    let Machines { mac, mini, .. } = &machines;
    let real = with_git("sh").args(["-c", "command -v git"]).output();
    let real = String::from_utf8(real.expect("run sh").stdout).expect("utf-8");
    for home in [mac, mini] {
        let git = home.path("bin/git");
        let calls = home.path("git-calls");
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
            calls.display(),
            real.trim()
        );
        fs::write(&git, script).expect("write");
        fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).expect("make it run");
        let nothing = home.ok(&["hub", "status"]);
        assert!(
            !nothing.contains("main on") && !nothing.contains("main is"),
            "{nothing}"
        );
        assert!(!calls.exists(), "`hub status` reads nothing either");
    }
    let base = status(mac)["shared_boards"][0]["base_branch"].clone();
    assert_eq!(base, Value::Null);

    let _live = machines.live();
    commit(mini, "only here");
    commit(mac, "for nobody");
    // More than the time between two looks at the branches.
    sleep(Duration::from_secs(7));
    for home in [mac, mini] {
        let calls = fs::read_to_string(home.path("git-calls")).unwrap_or_default();
        assert_eq!(calls, "");
    }
    let shown = mini.ok(&["hub", "follow"]);
    assert_eq!(
        shown,
        "this computer has not joined a board of another machine\n"
    );
    let refused = mini.run(&["hub", "follow", "demo"]);
    assert!(!refused.status.success());
}
