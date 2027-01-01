//! `boards share`: a board that other machines can see, against a stand-in for the hub.

use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

use crate::common::*;
use crate::screen::Screen;
use crate::test_hub::{Fault, TestHub};
use crate::watch::Home;

/// Make `dir` a repository with one commit, and return its id.
fn repository(dir: &Path) -> String {
    git_init(dir);
    git(dir, &["rev-list", "--max-parents=0", "HEAD"])
}

fn json_of(home: &Home, args: &[&str]) -> Value {
    serde_json::from_str(&home.ok(args)).expect("json")
}

fn refused(home: &Home, args: &[&str]) -> String {
    let output = home.run(args);
    assert!(!output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stderr).expect("utf-8")
}

#[test]
fn the_human_shares_a_board_and_ends_that() {
    let hub = TestHub::start();
    let mac = Home::new();
    let says = refused(&mac, &["boards", "share"]);
    assert!(says.contains("not connected to a hub"), "{says}");
    mac.ok(&["hub", "connect", &hub.first_code("mac")]);
    let root = repository(&mac.path("demo"));
    fs::create_dir(mac.path("secret")).expect("a directory");
    let elsewhere = mac
        .command(&["item", "new", "hidden"])
        .current_dir(mac.path("secret"))
        .output();
    assert!(elsewhere.expect("run").status.success());

    let output = mac.run(&["boards", "share"]);
    assert!(output.status.success(), "{output:?}");
    let shown = String::from_utf8(output.stdout).expect("utf-8");
    assert!(shown.starts_with("board demo is shared with"), "{shown}");
    assert!(shown.contains("boards unshare demo"), "{shown}");
    let warned = String::from_utf8(output.stderr).expect("utf-8");
    assert!(warned.contains("herdr-scrum watch install"), "{warned}");
    assert_eq!(hub.boards(), ["demo"]);
    assert_eq!(hub.board("demo")[2], root);

    mac.ok(&["watch", "install"]);
    let listed = mac.ok(&["boards"]);
    let lines: Vec<&str> = listed.lines().map(str::trim).collect();
    assert!(lines[2].ends_with(" · shared"), "{listed}");
    assert!(!lines[4].contains("shared"), "{listed}");
    let listed = json_of(&mac, &["boards", "--json"]);
    let new = json!({ "board": "demo", "last_copy_at": null, "problem": null });
    assert_eq!(
        [&listed[0]["shared"], &listed[1]["shared"]],
        [&new, &Value::Null]
    );
    let status = mac.ok(&["hub", "status"]);
    assert!(
        status.ends_with("  shared boards:\n    demo  no copy yet\n"),
        "{status}"
    );

    // Nobody looks, and then somebody does.
    mac.tick();
    assert_eq!(hub.copies("demo"), []);
    hub.watch("demo", true);
    let output = mac.tick();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(hub.copies("demo").len(), 1);
    let status = json_of(&mac, &["hub", "status", "--json"]);
    let shared = &status["shared_boards"][0];
    assert!(shared["last_copy_at"].is_string(), "{shared}");
    assert_eq!(shared["problem"], Value::Null);

    // A copy that does not get through does not make the timer fail.
    mac.ok(&["item", "new", "news"]);
    let full = Fault::Message("the disk is full".to_string());
    hub.fail_after(0, "blobs.begin", Some(full));
    mac.wait_until_a_copy_may_follow();
    let output = mac.tick();
    assert!(output.status.success(), "{output:?}");
    let status = mac.ok(&["hub", "status"]);
    let failed = status.lines().last().expect("a line");
    assert!(failed.trim_start().starts_with("WARNING "), "{status}");
    assert!(failed.contains(" ago: the hub refused: the disk is full (BAD_REQUEST)"));
    assert!(failed.contains("check the address in the connection code"));
    assert!(status.contains("    demo  last copy "), "{status}");
    let listed = mac.ok(&["boards"]);
    assert!(
        listed.contains(" · shared, WARNING: see `hub status`"),
        "{listed}"
    );

    let says = refused(&mac, &["boards", "delete", "demo", "--yes"]);
    assert!(says.contains("run `boards unshare demo` first"), "{says}");
    let ended = mac.ok(&["boards", "unshare", "demo"]);
    assert!(ended.contains("the hub has deleted its copy"), "{ended}");
    assert_eq!(hub.boards(), [""; 0]);
    assert_eq!(mac.ok(&["boards", "unshare"]), "board demo is not shared\n");
    assert!(!mac.ok(&["boards"]).contains("shared"));
    assert!(!mac.ok(&["hub", "status"]).contains("shared"));

    mac.ok(&["boards", "share", "demo", "--json"]);
    let ended = mac.ok(&["hub", "disconnect"]);
    assert!(
        ended.contains("no board is shared from here any more (demo)"),
        "{ended}"
    );
    assert!(!mac.ok(&["boards"]).contains("shared"));
}

/// The aliases and colours that a copy says.
type CopiedNames = (Vec<(String, String)>, Vec<(String, String)>);

/// The aliases and colours in the newest copy of `slug`, as the other Machines see them.
fn names_in_newest_copy(hub: &TestHub, slug: &str) -> CopiedNames {
    let copy = hub.copies(slug).pop().expect("a copy");
    let file = hub.file(slug, &copy.file);
    let database = miniz_oxide::inflate::decompress_to_vec_zlib(&file).expect("zlib");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("copy.db");
    fs::write(&path, database).expect("write");
    let database = rusqlite::Connection::open(&path).expect("open");
    let rows = |sql: &str| -> Vec<(String, String)> {
        let mut statement = database.prepare(sql).expect("prepare");
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("query");
        rows.map(Result::unwrap).collect()
    };
    (
        rows("SELECT name, alias FROM machine_alias ORDER BY name"),
        rows("SELECT name, color FROM machine_color ORDER BY name"),
    )
}

/// A broken `config.toml` on the main machine makes neither the timer nor a live connection
/// that starts send another copy or drop the names that the copies have. Once the file is
/// readable again, a change gets there as before.
#[test]
fn a_broken_config_on_the_main_machine_keeps_the_names_in_the_copies() {
    let hub = TestHub::start();
    let mac = Home::new();
    mac.ok(&["hub", "connect", &hub.first_code("mac")]);
    let _root = repository(&mac.path("demo"));
    mac.ok(&["boards", "share"]);
    hub.watch("demo", true);
    mac.ok(&["watch", "install"]);
    let configure = |alias: &str, color: &str| {
        let config = format!("[machines.mini]\nalias = \"{alias}\"\ncolor = \"{color}\"");
        mac.configure(&config);
    };
    let expected = |alias: &str, color: &str| {
        (
            vec![("mini".to_string(), alias.to_string())],
            vec![("mini".to_string(), color.to_string())],
        )
    };

    configure("M6 主机", "violet");
    let output = mac.tick();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(hub.copies("demo").len(), 1);
    assert_eq!(
        names_in_newest_copy(&hub, "demo"),
        expected("M6 主机", "violet")
    );

    // The timer cannot read the file now: no copy, and the names stay.
    fs::write(mac.path("config/config.toml"), "[machines.mini\nbroken = ").expect("break");
    mac.wait_until_a_copy_may_follow();
    let output = mac.tick();
    assert!(
        !output.status.success(),
        "the sync reports the mistake: {output:?}"
    );
    assert_eq!(hub.copies("demo").len(), 1);
    assert_eq!(
        names_in_newest_copy(&hub, "demo"),
        expected("M6 主机", "violet")
    );

    // Fixed, the new names get there with the next copy.
    configure("M4", "#a98bfb");
    mac.wait_until_a_copy_may_follow();
    let output = mac.tick();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(hub.copies("demo").len(), 2);
    assert_eq!(
        names_in_newest_copy(&hub, "demo"),
        expected("M4", "#a98bfb")
    );

    // A live connection that starts while the file is broken keeps what the copies say too.
    fs::write(mac.path("config/config.toml"), "[machines.mini\nbroken = ").expect("break");
    let mut command = mac.command(&["hub", "run"]);
    command.env("HERDR_SCRUM_TEST_MINUTE_MS", "100");
    let mut live = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start hub run");
    let steps = || hub.times("machines.checkIn").len();
    let before = steps();
    wait_until("two steps of the live connection", || steps() >= before + 2);
    assert_eq!(hub.copies("demo").len(), 2);
    assert_eq!(
        names_in_newest_copy(&hub, "demo"),
        expected("M4", "#a98bfb")
    );

    configure("New", "sky");
    wait_until("the newest copy", || hub.copies("demo").len() == 3);
    assert_eq!(names_in_newest_copy(&hub, "demo"), expected("New", "sky"));
    let _ = live.kill();
    let _ = live.wait();
}

/// A foreground command that does a Hub step without the live connection, here a dispatch,
/// still warns about a broken `config.toml` and goes on as before. The copy that it sends keeps
/// the aliases and colours that the copies have; once the file is readable again, a change
/// arrives with the next copy.
#[test]
fn a_broken_config_keeps_the_names_in_the_copies_when_a_command_does_the_step() {
    let machines = crate::dispatching::Machines::new();
    let (hub, mac) = (&machines.hub, &machines.mac);
    hub.watch("demo", true);
    let configure = |alias: &str, color: &str| {
        let config = format!("[machines.mini]\nalias = \"{alias}\"\ncolor = \"{color}\"");
        mac.configure(&config);
    };
    let expected = |alias: &str, color: &str| {
        (
            vec![("mini".to_string(), alias.to_string())],
            vec![("mini".to_string(), color.to_string())],
        )
    };
    configure("M6 主机", "violet");
    machines.tick();
    assert_eq!(hub.copies("demo").len(), 1);
    assert_eq!(
        names_in_newest_copy(hub, "demo"),
        expected("M6 主机", "violet")
    );

    // The command cannot read the file now: it warns and goes on, and the copy that the
    // dispatch causes keeps the names.
    fs::write(mac.path("config/config.toml"), "[machines.mini\nbroken = ").expect("break");
    mac.wait_until_a_copy_may_follow();
    let output = mac.run(&["item", "start", "S-1", "--on", "mini"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).expect("utf-8");
    let says = "dispatched S-1 to mini; it stays Ready until its agent has started there\n";
    assert!(stdout.starts_with(says), "{stdout}");
    let stderr = String::from_utf8(output.stderr).expect("utf-8");
    assert!(stderr.contains("warning: parse "), "{stderr}");
    assert!(
        stderr.contains("continuing with built-in defaults"),
        "{stderr}"
    );
    assert_eq!(hub.copies("demo").len(), 2);
    assert_eq!(
        names_in_newest_copy(hub, "demo"),
        expected("M6 主机", "violet")
    );

    // Fixed, the next dispatch sends the new names as before.
    configure("M4", "#a98bfb");
    mac.wait_until_a_copy_may_follow();
    let output = mac.run(&["item", "start", "S-2", "--on", "mini"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).expect("utf-8");
    let says = "dispatched S-2 to mini; it stays Ready until its agent has started there\n";
    assert!(stdout.starts_with(says), "{stdout}");
    assert_eq!(hub.copies("demo").len(), 3);
    assert_eq!(names_in_newest_copy(hub, "demo"), expected("M4", "#a98bfb"));
}

/// Run the CLI next to the board that is open, with a stand-in for launchd and systemd.
fn next_to(board: &Screen, args: &[&str]) -> Command {
    let path = |name: &str| board.root().join(name);
    let bin = path("bin");
    if !bin.exists() {
        fs::create_dir(&bin).expect("a directory");
        for name in ["launchctl", "systemctl"] {
            write_script(bin.join(name), "#!/bin/sh\nexit 1\n");
        }
    }
    let mut command = herdr_scrum();
    command
        .args(args)
        .current_dir(path("project"))
        .env("HOME", board.root())
        .env(
            "PATH",
            format!("{}:{}", bin.display(), path_with_git("/usr/bin:/bin")),
        )
        .env("HERDR_PLUGIN_STATE_DIR", path("state"))
        .env("HERDR_PLUGIN_CONFIG_DIR", path("config"))
        .env("HERDR_BIN_PATH", path("herdr"))
        .env("FAKE_HERDR_LOG", board.herdr_log());
    command
}

fn done(mut command: Command) -> Output {
    let output = command.output().expect("run herdr-scrum");
    assert!(output.status.success(), "{output:?}");
    output
}

/// They would wait if the step that gives the hub a copy kept the database for itself while
/// it waits, or if one of them asked the hub.
#[test]
fn a_hub_that_does_not_answer_holds_up_neither_the_board_nor_a_command() {
    let hub = TestHub::start();
    let mut board = Screen::open("");
    board.wait_to_see("first");
    repository(&board.root().join("project"));
    done(next_to(&board, &["hub", "connect", &hub.first_code("mac")]));
    assert!(!board.shown().contains("shared"));
    done(next_to(&board, &["boards", "share"]));
    board.wait_to_see("project · shared");

    hub.watch("project", true);
    hub.fail_after(0, "blobs.begin", Some(Fault::Silence));
    let mut step = next_to(&board, &["watch", "run"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("run the step");
    wait_until("a step waits for the hub", || {
        hub.requests().iter().any(|name| name == "blobs.begin")
    });
    let requests = hub.requests().len();

    board.scrum(&["item", "new", "second", "--json"]);
    board.wait_to_see("second");
    board.scrum(&["item", "move", "S-2", "ready", "--json"]);
    board.scrum(&["item", "list", "--json"]);
    done(next_to(&board, &["boards"]));
    board.wait_to_see("Ready (1)");
    // The human as well: they move the first item.
    board.send("m");
    board.wait_to_see("Move S-1");
    board.send("\r");
    board.wait_to_see("Ready (2)");
    let running = step.try_wait().expect("look at the step");
    assert_eq!(running, None, "nobody has waited for the step");
    assert_eq!(hub.requests().len(), requests, "nobody has asked the hub");

    drop(hub);
    assert!(step.wait().expect("wait for the step").success());
    board.wait_to_see("project · shared, copy failed");
}
