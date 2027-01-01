//! The base branch of a shared board on three computers with a clone each, against a stand-in
//! for the hub.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::thread::sleep;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use rusqlite::Connection;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use serde_json::{Value, json};

use crate::common::*;
use crate::live_connection::Process;
use crate::messages::signed;
use crate::test_hub::TestHub;
use crate::watch::Home;

/// `mac` shares the board `demo`, which `mini` and `air` have joined.
struct Machines {
    hub: TestHub,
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
            hub,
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

    /// All of them stay connected to the hub. The live connections do not wait for the next
    /// minute: it is an hour away here.
    fn live(&self) -> [Process; 3] {
        [&self.mac, &self.mini, &self.air].map(|home| {
            let mut command = home.command(&["hub", "run"]);
            without_own_steps(&mut command);
            let process = Process::start(command);
            wait_until("connected", || {
                status(home)["live_connection"]["state"] == "connected"
            });
            process
        })
    }

    /// Wait until `main` is on both others where it is on `mac`, and `mac` knows that.
    fn wait_for_all(&self) {
        let new = head(&self.mac);
        wait_until("on all machines", || {
            [&self.mini, &self.air].iter().all(|home| head(home) == new)
        });
        wait_until("the main machine knows", || {
            all_others(&self.mac, |machine| machine["state"] == "up_to_date")
        });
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

/// What `mac` knows about `mini`. Null if that has not told anything yet.
fn mini_elsewhere(mac: &Home) -> Value {
    let base = base_elsewhere(mac);
    let machines = base["machines"].as_array();
    let mini = machines.and_then(|machines| machines.iter().find(|it| it["machine"] == "mini"));
    mini.cloned().unwrap_or_default()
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
    let scrum = |args: &[&str]| scrum_with_fake(&state, &config, &demo, &herdr, &log, None, args);
    let started = scrum(&["item", "move", "S-1", "done"]);
    assert!(started.status.success(), "{started:?}");

    let calls = fs::read_to_string(&log).expect("the calls of herdr");
    let merge = calls.lines().rfind(|line| line.starts_with("git -C "));
    let merged = with_git("/bin/sh")
        .args(["-c", merge.expect("a merge command in the brief")])
        .current_dir(&checkout)
        .status();
    assert!(merged.expect("run the merge").success());
    let token = finalize_token_from_log(&log);
    // This closes the tab of the finalizer, and with it the command itself.
    let finished = scrum(&[
        "item", "finalize", "finish", "S-1", "--note", "merged", "--token", &token,
    ]);
    let item = scrum_json(&state, &config, &demo, &["item", "show", "S-1", "--json"]);
    assert_eq!(item["item"]["status"], "done", "{finished:?}");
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
    let machine = |name: &str| {
        json!({
            "machine": name,
            "state": "up_to_date",
            "behind": 0,
            "has_arrived": true,
            "not_followed": null,
        })
    };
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
    let behind = json!({
        "machine": "mini",
        "state": "behind",
        "behind": 3,
        "has_arrived": false,
        "not_followed": null,
    });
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
fn commits_over_the_file_limit_are_not_sent_and_hub_status_says_what_to_do() {
    let machines = Machines::new();
    let live = machines.live();
    machines.join();
    machines.wait_for_all();
    drop(live);

    let tick = |home: &Home, limit: &str| {
        let mut command = home.command(&["watch", "run"]);
        command.env("HERDR_SCRUM_TEST_BASE_BUNDLE_BYTES", limit);
        command.output().expect("run the timer")
    };
    let first = tick(&machines.mac, "1048576");
    assert!(first.status.success(), "{first:?}");
    let messages = machines.hub.messages().len();

    // Data that Git cannot squeeze under the limit.
    let mut bytes = vec![0u8; 1_500_000];
    let mut state: u64 = 1;
    for byte in &mut bytes {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *byte = (state >> 33) as u8;
    }
    let repo = machines.mac.path("demo");
    fs::write(repo.join("big"), &bytes).expect("write");
    git_run(&repo, &["add", "big"]);
    git_run(&repo, &["commit", "--quiet", "-m", "big"]);

    let output = tick(&machines.mac, "1048576");
    assert!(output.status.success(), "{output:?}");
    let shown = machines.mac.ok(&["hub", "status"]);
    let warning = shown
        .lines()
        .find(|line| line.contains("main on mini: WARNING the message `base` to mini"))
        .unwrap_or_else(|| panic!("{shown}"));
    for part in ["are 2 MB", "takes 1 MB at most", "Git", "boards join"] {
        assert!(warning.contains(part), "{part}: {warning}");
    }
    let json = status(&machines.mac);
    let machines_json = json["shared_boards"][0]["base_branch"]["machines"]
        .as_array()
        .expect("machines");
    let mini = machines_json
        .iter()
        .find(|machine| machine["machine"] == "mini")
        .expect("mini");
    let problem = mini["problem"].as_str().expect("a problem");
    assert!(problem.contains("boards join"), "{problem}");
    assert_eq!(machines.hub.messages().len(), messages, "nothing was sent");

    // It is not packed and tried again while nothing has changed.
    let before = machines.hub.requests().len();
    let again = tick(&machines.mac, "1048576");
    assert!(again.status.success(), "{again:?}");
    let requests = &machines.hub.requests()[before..];
    assert!(
        !requests.iter().any(|name| name == "blobs.begin"),
        "{requests:?}"
    );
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
    let checkout = mini.path("demo").canonicalize().expect("the clone");
    let reason = format!("{} has uncommitted changes", checkout.display());
    for line in [
        "main on air: not behind, with commits of its own; the branch has commits of its own that \
         the main machine does not have: commits on it that the Main Machine does not have: 1; \
         merge or reset them on air if you want it to follow"
            .to_string(),
        format!(
            "main on mini: 1 commit behind; the checkout has uncommitted changes: {reason}; \
             commit, stash or undo them on mini"
        ),
    ] {
        assert!(shown.contains(&format!("          {line}\n")), "{shown}");
    }
    let states = base_elsewhere(mac)["machines"].clone();
    assert_eq!(
        [&states[0]["state"], &states[0]["behind"]],
        [&json!("own_commits"), &json!(0)]
    );
    assert_eq!(states[0]["not_followed"]["branch"], "main");
    assert_eq!(states[0]["not_followed"]["code"], "own_commits");
    assert_eq!(
        states[0]["not_followed"]["advice"],
        "merge or reset them on air if you want it to follow"
    );
    assert_eq!(
        [&states[1]["state"], &states[1]["behind"]],
        [&json!("behind"), &json!(1)]
    );
    assert_eq!(states[1]["not_followed"]["branch"], "main");
    assert_eq!(states[1]["not_followed"]["code"], "uncommitted_changes");
    assert_eq!(states[1]["not_followed"]["reason"], reason);
    assert_eq!(
        states[1]["not_followed"]["advice"],
        "commit, stash or undo them on mini"
    );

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
    wait_until("the main machine knows it followed", || {
        let base = base_elsewhere(mac);
        base["machines"][1]["state"] == "up_to_date"
            && base["machines"][1]["not_followed"].is_null()
    });
    let shown = mac.ok(&["hub", "status"]);
    assert!(
        shown.contains("          main on mini: up to date\n"),
        "{shown}"
    );

    // Nobody goes along with another history by themselves.
    git_run(&mac.path("demo"), &["reset", "--quiet", "--hard", &before]);
    commit(mac, "instead");
    wait_until("the main machine knows", || {
        base_elsewhere(mac)["machines"][1]["has_arrived"] == true
    });
    wait_until("the reason is there", || {
        base_elsewhere(mac)["machines"][1]["not_followed"]["code"] == "rewritten"
    });
    assert_eq!([head(mini), head(air)], [&*new, &*own]);
    let shown = mac.ok(&["hub", "status"]);
    let line = "main on mini: 1 commit behind; the history was rewritten on the main machine: \
                the history was rewritten on the Main Machine; commits here that it never had: \
                0; on mini run `git reset --keep hub/main` if you need none of the old commits\n";
    assert!(shown.contains(line), "{shown}");
    let base = base_here(mini);
    assert_eq!(base["state"], "rewritten");
    let reason = base["reason"].as_str().expect("a reason");
    assert!(reason.starts_with("the history was rewritten"), "{reason}");
}

#[test]
fn a_git_that_is_too_old_is_sent_as_the_reason() {
    let behind = Behind::new();
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'git version 2.29.9'; exit 0; fi\n\
         exec '{}' \"$@\"\n",
        real_git()
    );
    write_script(behind.mini().path("bin/git"), &script);
    behind.send("one");
    behind.get();
    // Try again by hand, so that the reason is there before this goes on.
    let by_hand = behind.mini().run(&["hub", "follow"]);
    assert!(!by_hand.status.success());
    let said = String::from_utf8_lossy(&by_hand.stderr);
    let reason = "git version 2.29.9 is too old; Git 2.30.0 or newer is needed";
    let expected = format!("demo: main could not follow: {reason}\n");
    assert!(said.contains(&expected), "{said}");
    let mac = &behind.machines.mac;
    // `air` may not have told anything before it was stopped, and then `mac` only knows of `mini`.
    wait_until("the main machine knows", || {
        behind.mini().ok(&["watch", "run"]);
        mac.ok(&["watch", "run"]);
        mini_elsewhere(mac)["not_followed"]["code"] == "git_too_old"
    });
    let shown = mac.ok(&["hub", "status"]);
    let line = "main on mini: 1 commit behind; Git is too old there: git version 2.29.9 is too \
                old; Git 2.30.0 or newer is needed; update Git on mini\n";
    assert!(shown.contains(line), "{shown}");
}

/// An older Machine does not say why its branch stays behind, so the old hint stays.
#[test]
fn an_old_machine_that_does_not_say_why_keeps_the_old_hint() {
    let machines = Machines::new();
    let live = machines.live();
    machines.join();
    machines.wait_for_all();
    drop(live);
    let Machines { hub, mac, mini, .. } = &machines;
    let old = head(mac);
    commit(mac, "one");
    let new = head(mac);
    // A `has` as an older version sends it: no `not_followed`, but the commits are there.
    let payload = json!({
        "format": 1,
        "commits": [old, new],
        "dispatch": null,
    });
    let id = "6f1f7c1e-0000-4000-8000-00000000b001";
    let message = signed(hub, mini, ("mini", "mac"), id, "has", &payload, None);
    hub.put_message(message);
    mac.ok(&["watch", "run"]);
    wait_until("the main machine knows", || {
        base_elsewhere(mac)["machines"][1]["has_arrived"] == true
    });
    let shown = mac.ok(&["hub", "status"]);
    let line = "main on mini: 1 commit behind; what it lacks has arrived, but the branch stays as \
                it is, and `herdr-scrum hub status` on mini says why\n";
    assert!(shown.contains(line), "{shown}");
    let base = base_elsewhere(mac);
    assert_eq!(base["machines"][1]["not_followed"], Value::Null);
    assert_eq!(base["machines"][1]["behind"], 1);
}

/// A Base Branch that is a remote-tracking branch or a tag cannot be followed by the other
/// Machines. `hub status` says what to set instead, in the words of dispatch.
#[test]
fn hub_status_says_how_to_set_a_base_branch_that_is_not_local() {
    for (base, reference) in [
        ("origin/main", "refs/remotes/origin/main"),
        ("v1", "refs/tags/v1"),
    ] {
        let machines = Machines::new();
        let live = machines.live();
        machines.join();
        machines.wait_for_all();
        drop(live);
        let mac = &machines.mac;
        let repo = mac.path("demo");
        let main = git(&repo, &["rev-parse", "main"]);
        git(&repo, &["update-ref", reference, &main]);
        mac.configure(&format!(
            "enabled = true\n[worktree]\nbase_branch = \"{base}\"\n"
        ));

        let shown = mac.ok(&["hub", "status"]);
        let line = shown
            .lines()
            .find(|line| line.contains("WARNING no base branch to send:"))
            .unwrap_or_else(|| panic!("{base}: {shown}"));
        let expected =
            format!("WARNING no base branch to send: base branch {base} is not a local branch in ");
        assert!(line.contains(&expected), "{base}: {line}");
        assert!(
            line.ends_with(
                "so another machine cannot follow it; set [worktree] base_branch to the local \
                 branch to follow"
            ),
            "{base}: {line}"
        );
        let problem = base_elsewhere(mac)["problem"]
            .as_str()
            .expect("a problem")
            .to_string();
        let problem_starts = format!("base branch {base} is not a local branch in ");
        assert!(problem.contains(&problem_starts), "{base}: {problem}");
        assert!(
            problem.ends_with(
                "so another machine cannot follow it; set [worktree] base_branch to the local \
                 branch to follow"
            ),
            "{base}: {problem}"
        );
    }
}

/// A reason with several lines is shown on one line in `hub status` and `--json`.
#[test]
fn a_reason_of_several_lines_is_shown_on_one_line() {
    let machines = Machines::new();
    let live = machines.live();
    machines.join();
    machines.wait_for_all();
    drop(live);
    let Machines { hub, mac, mini, .. } = &machines;
    let old = head(mac);
    commit(mac, "one");
    let new = head(mac);
    let reason = "error: external filter failed\nfatal: smudge filter failed\n\terror: last line";
    let payload = json!({
        "format": 1,
        "commits": [old, new],
        "dispatch": null,
        "not_followed": {
            "branch": "main",
            "code": "write_failed",
            "reason": reason,
        },
    });
    let id = "6f1f7c1e-0000-4000-8000-00000000b002";
    let message = signed(hub, mini, ("mini", "mac"), id, "has", &payload, None);
    hub.put_message(message);
    mac.ok(&["watch", "run"]);
    wait_until("the reason is there", || {
        base_elsewhere(mac)["machines"][1]["not_followed"]["code"] == "write_failed"
    });
    let one_line = "error: external filter failed fatal: smudge filter failed error: last line";
    let shown = mac.ok(&["hub", "status"]);
    let line = format!(
        "main on mini: 1 commit behind; writing files failed: {one_line}; check disk space or \
         Git LFS on mini; it tries again by itself\n"
    );
    assert!(shown.contains(&format!("          {line}")), "{shown}");
    let base = base_elsewhere(mac);
    assert_eq!(base["machines"][1]["not_followed"]["reason"], one_line);
}

/// A Git error on the joined machine is shown on one line in its `hub status`, also in `--json`.
#[test]
fn a_local_error_of_several_lines_is_shown_on_one_line() {
    let behind = Behind::new();
    let real = real_git();
    let script = format!(
        "#!/bin/sh\n\
         case \" $* \" in\n\
           *\" for-each-ref \"*)\n\
             printf 'fatal: first line\\nerror: second line\\n' >&2\n\
             exit 128\n\
             ;;\n\
         esac\n\
         exec '{real}' \"$@\"\n"
    );
    write_script(behind.mini().path("bin/git"), &script);

    let shown = behind.mini().ok(&["hub", "status"]);
    let line = shown
        .lines()
        .find(|line| line.contains("WARNING the base branch:"))
        .unwrap_or_else(|| panic!("no warning in {shown}"));
    assert!(
        line.contains("failed: fatal: first line error: second line"),
        "{shown}"
    );
    assert!(
        !shown
            .lines()
            .any(|line| line.trim_start().starts_with("error: second line")),
        "{shown}"
    );
    let base = base_here(behind.mini());
    let problem = base["problem"].as_str().expect("a problem");
    assert!(
        problem.contains("failed: fatal: first line error: second line"),
        "{problem}"
    );
    assert!(!problem.contains('\n'), "{problem}");

    // `hub follow` shows the error on one line as well.
    let by_hand = behind.mini().run(&["hub", "follow"]);
    assert!(!by_hand.status.success());
    let said = String::from_utf8_lossy(&by_hand.stderr);
    let line = said
        .lines()
        .find(|line| line.starts_with("demo: main could not follow: "))
        .unwrap_or_else(|| panic!("no error in {said}"));
    assert!(
        line.contains("failed: fatal: first line error: second line"),
        "{said}"
    );
    assert!(
        !said
            .lines()
            .any(|line| line.trim_start().starts_with("error: second line")),
        "{said}"
    );
}

/// An untracked file name with a line break is written the same way, on one line, in `hub
/// status`, its `--json` and `hub follow`; spaces within the name stay as they are.
#[test]
fn an_untracked_file_name_with_a_line_break_is_shown_on_one_line() {
    let behind = Behind::new();
    let demo = behind.mini().path("demo");
    let name = "one\ntwo  three";
    fs::write(demo.join(name), "mine").expect("write");
    behind.send(name);
    behind.get();
    let checkout = demo.canonicalize().expect("the clone");
    let reason = format!(
        "untracked files in {} would be overwritten: one two  three",
        checkout.display()
    );
    wait_until("the reason is there", || {
        base_here(behind.mini())["reason"].as_str() == Some(reason.as_str())
    });
    let text = format!(
        "main is 1 commit behind and stays as it is: {reason}; what has arrived is at hub/main"
    );
    assert_eq!(behind.line(), text);
    let shown = behind.mini().ok(&["hub", "status"]);
    assert!(shown.lines().any(|line| line.trim() == text), "{shown}");
    assert_eq!(
        behind.mini().ok(&["hub", "follow"]),
        format!("demo: {text}\n")
    );
    assert_eq!(
        base_here(behind.mini())["reason"].as_str(),
        Some(reason.as_str())
    );
}

/// The path of Git, for a script that stands in for it.
fn real_git() -> String {
    let real = with_git("sh").args(["-c", "command -v git"]).output();
    let real = String::from_utf8(real.expect("run sh").stdout).expect("utf-8");
    real.trim().to_string()
}

/// Neither for one that is only here, nor for one that is shared but that nobody has joined.
#[test]
fn a_board_that_no_other_machine_has_is_not_read_at_all() {
    let machines = Machines::new();
    let Machines { mac, mini, .. } = &machines;
    let real = real_git();
    for home in [mac, mini] {
        let git = home.path("bin/git");
        let calls = home.path("git-calls");
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
            calls.display(),
            real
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

/// `mini` has all of `mac`, and gets what is new there only with [`Behind::get`].
struct Behind {
    machines: Machines,
}

impl Behind {
    fn new() -> Self {
        let machines = Machines::new();
        let live = machines.live();
        machines.join();
        let behind = Self { machines };
        wait_until("it has heard of `main`", || {
            behind.line() == "main is up to date"
        });
        drop(live);
        // Nobody else is at it any more after this.
        behind.mini().ok(&["hub", "follow"]);
        behind
    }

    fn mini(&self) -> &Home {
        &self.machines.mini
    }

    /// Have `mini` hold branches with a Git that keeps its answers to itself until its input
    /// ends, as it was before version 2.34. As long as there is the file `stuck`, it gets the
    /// locks and then does nothing more.
    fn use_an_old_git(&self) {
        let script = format!(
            r#"#!/bin/sh
case " $* " in
  *" update-ref "*" --stdin "*) ;;
  *) exec '{git}' "$@" ;;
esac
if [ -e '{stuck}' ]; then
  exec 3<&0
  {{ head -n 3 <&3; while {test_runs}; do sleep 0.05; done; }} | '{git}' "$@" >/dev/null &
  wait
fi
answers=$('{git}' "$@")
code=$?
[ -z "$answers" ] || echo "$answers"
exit $code
"#,
            git = real_git(),
            stuck = self.stuck().display(),
            test_runs = while_test_runs(&self.mini().path("")),
        );
        write_script(self.mini().path("bin/git"), script);
    }

    fn stuck(&self) -> PathBuf {
        self.mini().path("stuck")
    }

    /// Run it on `mini`, which does not wait long for Git. Only for a Git that is stuck: any
    /// other may take that long on a busy computer.
    fn run_impatiently(&self, args: &[&str]) -> Output {
        let mut command = self.mini().command(args);
        command.env("HERDR_SCRUM_TEST_GIT_LIMIT_MS", "1000");
        command.output().expect("run herdr-scrum")
    }

    /// Commit a file on `mac`, which sends it. Returns where `main` was.
    fn send(&self, name: &str) -> String {
        let before = head(&self.machines.mac);
        commit(&self.machines.mac, name);
        self.machines.mac.run(&["watch", "run"]);
        before
    }

    /// Have `mini` get what is new, and begin to follow.
    fn get(&self) {
        self.mini().run(&["watch", "run"]);
    }

    /// The line of `hub status` about `main`. It is empty if there is none.
    fn line(&self) -> String {
        let shown = self.mini().ok(&["hub", "status"]);
        let line = shown.lines().map(str::trim);
        let mut line = line.filter(|line| line.starts_with("main "));
        line.next().unwrap_or_default().to_string()
    }

    fn locks(&self) -> [bool; 2] {
        let git = self.mini().path("demo/.git");
        ["HEAD.lock", "refs/heads/main.lock"].map(|lock| git.join(lock).exists())
    }

    /// The file that says which process follows now.
    fn follow_lock(&self) -> PathBuf {
        let files = fs::read_dir(self.mini().path("state")).expect("the state");
        let files = files.map(|file| file.expect("a file").path());
        let is_lock = |file: &PathBuf| file.to_string_lossy().contains(".hub-follow-");
        files.into_iter().find(is_lock).expect("it has followed")
    }

    fn assert_follows(&self) {
        wait_until("it has followed", || self.line() == "main is up to date");
        assert_eq!(head(self.mini()), head(&self.machines.mac));
        let demo = self.mini().path("demo");
        assert_eq!(git(&demo, &["status", "--porcelain"]), "");
        assert_eq!(self.locks(), [false; 2]);
    }
}

#[test]
fn a_git_that_is_stuck_is_given_up_until_it_works_again() {
    let behind = Behind::new();
    behind.use_an_old_git();
    behind.send("one");
    behind.get();
    behind.assert_follows();

    fs::write(behind.stuck(), "").expect("write");
    let before = behind.send("two");
    behind.run_impatiently(&["watch", "run"]);
    let problem = "`git update-ref` did not answer within 1s";
    wait_until("it has given up", || {
        base_here(behind.mini())["problem"] == problem
    });
    let line = format!(
        "main is 1 commit behind and follows within a minute; the last attempt failed: {problem}"
    );
    assert_eq!(behind.line(), line);
    assert_eq!(behind.locks(), [false; 2]);
    let by_hand = behind.run_impatiently(&["hub", "follow"]);
    assert!(!by_hand.status.success());
    let said = String::from_utf8_lossy(&by_hand.stderr);
    let expected = format!("demo: main could not follow: {problem}\n");
    assert!(said.contains(&expected), "{said}");
    assert_eq!(behind.locks(), [false; 2]);
    assert_eq!(head(behind.mini()), before);

    // The next attempt comes by itself, a minute later.
    fs::remove_file(behind.stuck()).expect("remove");
    let store = Connection::open(behind.mini().path("state/scrum.db")).expect("open");
    let due = "UPDATE received_base SET try_at = '2020-01-01T00:00:00Z' WHERE try_at IS NOT NULL";
    assert_eq!(store.execute(due, []).expect("write"), 1);
    behind.get();
    behind.assert_follows();
}

/// Whoever has locked the branch gives it up when nobody is there any more to tell it more, and the
/// next attempt puts back what was written.
#[test]
fn a_process_that_is_killed_while_it_writes_the_files_makes_no_difference() {
    for is_old in [false, true] {
        let behind = Behind::new();
        let demo = behind.mini().path("demo");
        if is_old {
            behind.use_an_old_git();
        }
        // The first time, it stands still while Git writes the file in the checkout.
        let writes = behind.mini().path("writes");
        let filter = behind.mini().path("bin/filter");
        let script = format!(
            "#!/bin/sh\n[ \"$(pwd -P)\" = '{}' ] && [ ! -e '{writes}' ] || exec cat\n\
             echo $$ >'{writes}'\nwhile {test_runs}; do sleep 0.05; done\nexit 1\n",
            demo.canonicalize().expect("the clone").display(),
            writes = writes.display(),
            test_runs = while_test_runs(&behind.mini().path("")),
        );
        write_script(&filter, script);
        let filter = filter.display().to_string();
        git_run(&demo, &["config", "filter.wait.smudge", &filter]);
        fs::write(demo.join(".git/info/attributes"), "one filter=wait\n").expect("write");
        fs::write(demo.join("notes"), "mine").expect("write");
        let before = behind.send("one");
        behind.get();
        let number = |text: &str| Pid::from_raw(text.trim().parse().ok()?);
        wait_until("it writes the files", || {
            fs::read_to_string(&writes).is_ok_and(|text| number(&text).is_some())
        });
        assert_eq!(behind.locks(), [true; 2]);

        let follows = fs::read_to_string(behind.follow_lock()).expect("read");
        let (process, _) = follows.split_once(' ').expect("a process");
        kill_process(number(process).expect("a process"), Signal::KILL).expect("kill it");

        wait_until("the locks are gone", || behind.locks() == [false; 2]);
        assert_eq!(head(behind.mini()), before);
        let line = "main is 1 commit behind and follows within a minute";
        assert_eq!(behind.line(), line);
        let said = behind.mini().ok(&["hub", "follow"]);
        assert_eq!(said, "demo: main got 1 commit\n");
        fs::remove_file(demo.join("notes")).expect("nobody has touched it");
        behind.assert_follows();
        for name in ["scrum-follow", "index.lock"] {
            assert!(!demo.join(".git").join(name).exists(), "{name}");
        }
        // Git would have gone on, but nobody was there any more to do what comes after that.
        let filter = fs::read_to_string(&writes).expect("read");
        let filter = number(&filter).expect("a process");
        wait_until("nothing goes on", || test_kill_process(filter).is_err());
    }
}

/// Have another process be at it for this long: this one.
fn hold(lock: &Path, minutes: i64) -> fs::File {
    let file = fs::File::create(lock).expect("open");
    file.lock().expect("lock");
    let since = Timestamp::now() - SignedDuration::from_mins(minutes);
    fs::write(lock, format!("4711 {since}\n")).expect("write");
    file
}

/// Wait until nobody holds the lock any more. A program that another thread of the tests has
/// just started keeps a copy of the file until it runs its program, and with it the lock.
fn wait_until_unlocked(lock: &Path) {
    wait_until("the lock is free", || {
        fs::File::open(lock).is_ok_and(|file| file.try_lock().is_ok())
    });
}

#[test]
fn the_status_says_when_a_process_has_been_at_it_for_minutes() {
    let behind = Behind::new();
    let lock = behind.follow_lock();
    let held = hold(&lock, 1);
    assert_eq!(behind.line(), "main is up to date");
    assert_eq!(base_here(behind.mini())["problem"], Value::Null);
    drop(held);

    // Half an hour later it would still be the same text.
    let held = hold(&lock, 51 * 60);
    behind.send("one");
    behind.get();
    let stuck = "process 4711 has been at it for 2d 3h, and the branch does not follow until it \
                 ends; it may be waiting for a merge in this repository, and if it is stuck, \
                 `kill 4711` ends it";
    let line = "main is behind; the commits of mac are not here yet";
    assert_eq!(behind.line(), format!("{line}; {stuck}"));
    assert_eq!(base_here(behind.mini())["problem"], stuck);
    let by_hand = behind.mini().run(&["hub", "follow"]);
    assert!(!by_hand.status.success());
    let said = String::from_utf8_lossy(&by_hand.stderr);
    assert!(said.contains(&format!("demo: {stuck}\n")), "{said}");

    drop(held);
    wait_until_unlocked(&lock);
    assert_eq!(
        behind.mini().ok(&["hub", "follow"]),
        "demo: main got 1 commit\n"
    );
    behind.assert_follows();
}
