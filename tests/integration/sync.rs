//! `sync`: applying agent status, notifications and automatic backups.

use std::fs::{self, File};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Output, Stdio};

use rustix::fs::OFlags;
use serde_json::{Value, json};

use crate::common::{
    command_with_fake, fake_herdr, herdr_scrum, keep_settle_grace, link_script, list_agent,
    scrum_json, scrum_json_with_fake, wait_until, write_script,
};

#[test]
fn m2_sync_applies_agent_status() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"per-item\"\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "sync me", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item",
            "link",
            "S-1",
            "--workspace",
            "w1",
            "--pane",
            "w1:p1",
            "--agent",
            "reviewer",
            "--json",
        ],
    );

    let changes = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        Some("working"),
        &["sync", "--json"],
    );
    assert_eq!(changes[0]["key"], "S-1");
    assert_eq!(changes[0]["from"], "ready");
    assert_eq!(changes[0]["to"], "in_progress");

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "in_progress");

    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        Some("blocked"),
        &["sync", "--json"],
    );
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "blocked");
    assert_eq!(shown["item"]["blocked_by"], "agent");

    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        Some("done"),
        &["sync", "--json"],
    );
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "review");
    assert!(shown["item"]["blocked_by"].is_null());

    let log_text = fs::read_to_string(&log).expect("read fake herdr log");
    assert!(
        log_text.contains("workspace report-metadata"),
        "log: {log_text}"
    );
    assert!(log_text.contains("pane report-metadata"), "log: {log_text}");
}

/// Every board has an S-1, and all boards share one Herdr server.
#[test]
fn an_item_does_not_follow_the_agent_of_another_board() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let (herdr, log) = fake_herdr(temp.path());
    let [web, api] = ["web", "api"].map(|name| {
        let project = temp.path().join(name);
        fs::create_dir_all(&project).expect("project dir");
        for args in [
            &["item", "new", "same number", "--json"][..],
            &["item", "move", "S-1", "ready", "--json"],
        ] {
            scrum_json(&state, &config, &project, args);
        }
        let started = scrum_json_with_fake(
            &state,
            &config,
            &project,
            &herdr,
            &log,
            None,
            &["item", "start", "S-1", "--json"],
        );
        let agent = started["agent_name"].as_str().expect("agent").to_string();
        (project, agent)
    });
    assert_ne!(web.1, api.1);

    // The agent of `web` is gone; the one of `api` has finished its turn.
    list_agent(&log, &api.1, "w5:p1", "done");
    // A sync within the settle grace leaves the fresh link of `web` alone.
    let mut sync = command_with_fake(
        &state,
        &config,
        &web.0,
        &herdr,
        &log,
        None,
        &["sync", "--json"],
    );
    keep_settle_grace(&mut sync);
    let output = sync.output().expect("run sync");
    assert!(output.status.success(), "{output:?}");
    let changes: Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(changes, serde_json::json!([]));
}

#[test]
fn rework_is_not_undone_by_the_next_sync() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"per-item\"\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "rework", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );

    // Start the item through the normal path: InProgress plus a link, with
    // awaiting_agent_work = 0. (A manual link + move would set the flag and
    // is exactly the rework state this test is trying to reach later.)
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--agent", "claude", "--json"],
    );

    // The shared fake agent list reports pane w1:p1; point the item there so
    // sync can match it. `item link` does not change the status or the flag.
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item", "link", "S-1", "--pane", "w1:p1", "--agent", "reviewer", "--json",
        ],
    );

    // Agent finishes once.
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        Some("done"),
        &["sync", "--json"],
    );
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "review");

    // Human asks for changes.
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "in-progress", "--json"],
    );

    // The next sync must not bounce it back.
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        Some("done"),
        &["sync", "--json"],
    );
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "in_progress");
}

#[test]
fn m7_sync_runs_the_configured_notification_command() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&config).expect("config dir");
    fs::create_dir_all(&project).expect("project dir");

    let notification_log = temp.path().join("notifications");
    let notifier = temp.path().join("notify.sh");
    write_script(
        &notifier,
        format!(
            "#!/bin/sh\nprintf '%s|%s\\n' \"$1\" \"$2\" >> '{}'\n",
            notification_log.display()
        ),
    );
    fs::write(
        config.join("config.toml"),
        format!(
            "[notifications]\nenabled = true\ncommand = \"{}\"\n",
            notifier.display()
        ),
    )
    .expect("write config");

    let (herdr, log) = fake_herdr(temp.path());
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "notify me", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "in-progress", "--json"],
    );
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item",
            "link",
            "S-1",
            "--workspace",
            "w1",
            "--pane",
            "w1:p1",
            "--agent",
            "reviewer",
            "--json",
        ],
    );

    let changes = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        Some("done"),
        &["sync", "--json", "--capture"],
    );
    assert_eq!(changes[0]["to"], "review");

    let calls = fs::read_to_string(&notification_log).expect("read notification log");
    assert_eq!(
        calls,
        "herdr-scrum · demo-project|S-1 needs you: agent stopped without a Completion Report\n"
    );

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    let events = shown["events"].as_array().expect("events array");
    assert!(
        events.iter().any(|event| {
            event["kind"] == "agent_output" && event["note"] == "recent output for reviewer"
        }),
        "events: {events:?}"
    );
}

#[test]
fn m7_sync_writes_an_automatic_backup() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&config).expect("config dir");
    fs::create_dir_all(&project).expect("project dir");
    fs::write(
        config.join("config.toml"),
        "[backup]\ndir = \"backups\"\ninterval_hours = 1\nkeep = 2\n",
    )
    .expect("config");
    let (herdr, log) = fake_herdr(temp.path());

    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["sync", "--json"],
    );

    let backup_dir = project.join("backups");
    let files: Vec<PathBuf> = fs::read_dir(&backup_dir)
        .expect("backup dir")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
        .collect();
    assert_eq!(files.len(), 1, "one backup should be written");
    let text = fs::read_to_string(&files[0]).expect("read backup");
    let value: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(value["backup_version"], 1);

    // The interval has not elapsed, so a second sync must not add a file.
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["sync", "--json"],
    );
    let count = fs::read_dir(&backup_dir).expect("backup dir").count();
    assert_eq!(count, 1);
}

/// Run `sync --watch` with `more` in a repository whose board is deleted after the first
/// poll. At the next one there is a new board, with the same id, slug and keys, and with an
/// item whose agent waits for an approval. Returns how the watcher ended, and that item
/// before and after the poll.
fn watch_while_the_board_is_replaced(more: &[&str]) -> (Output, Value, Value) {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = |name: &str| temp.path().join(name);
    let (herdr, log) = fake_herdr(temp.path());
    fs::create_dir(path("api")).expect("project dir");
    let run = |args: &[&str]| {
        let args = [args, &["--json"]].concat();
        let (state, config, api) = (path("state"), path("config"), path("api"));
        scrum_json_with_fake(&state, &config, &api, &herdr, &log, None, &args)
    };
    let new_board = || {
        run(&["item", "new", "work"]);
        run(&["item", "move", "S-1", "ready"]);
        run(&["item", "move", "S-1", "in-progress"]);
        run(&["item", "link", "S-1", "--pane", "w1:p7", "--agent", "dev"]);
        let board = &run(&["boards"])[0];
        json!([board["id"], board["slug"]])
    };
    let old = new_board();

    // The watcher reads its configuration when it starts and at the beginning of every later
    // poll. Its first `agent list` puts a pipe there, so the second poll waits at it.
    //
    // It is not there from the start, because the first reading would then need an end as well,
    // and nothing tells when closing the pipe is safe: on macOS 27, a reader that begins to
    // wait for data just as the last writer closes sometimes waits forever, even if it has
    // opened the pipe, or read from it, before.
    fs::create_dir(path("its-config")).expect("config dir");
    let config = path("its-config").join("config.toml");
    let its_herdr = path("herdr-with-a-pipe");
    link_script(
        &its_herdr,
        r#"#!/bin/sh
config="$HERDR_PLUGIN_CONFIG_DIR/config.toml"
if [ "$1 $2" = "agent list" ] && [ ! -p "$config" ]; then mkfifo "$config" || exit 1; fi
exec "${0%/*}/herdr" "$@"
"#,
    );
    let its_log = path("its-herdr.log");
    list_agent(&its_log, "dev", "w1:p7", "working");
    let watcher = herdr_scrum()
        .args(["sync", "--watch", "--interval", "1s", "--polls", "2"])
        .args(more)
        .current_dir(path("api"))
        .env("HERDR_PLUGIN_STATE_DIR", path("state"))
        .env("HERDR_PLUGIN_CONFIG_DIR", path("its-config"))
        .env("HERDR_BIN_PATH", &its_herdr)
        .env("FAKE_HERDR_LOG", &its_log)
        .env_remove("HERDR_PANE_ID")
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("watch");

    // This end stays open during all the commands below. So the watcher has long been waiting
    // for data when it is closed, and then it always notices.
    let mut second_poll = None;
    wait_until("the second poll reads the configuration", || {
        let mut pipe = File::options();
        pipe.write(true);
        pipe.custom_flags(OFlags::NONBLOCK.bits().cast_signed());
        second_poll = pipe.open(&config).ok();
        second_poll.is_some()
    });
    run(&["item", "unlink", "S-1"]);
    run(&["boards", "delete", "api", "--yes"]);
    assert_eq!(new_board(), old);
    list_agent(&its_log, "dev", "w1:p7", "blocked");
    let before = run(&["item", "show", "S-1"]);
    drop(second_poll);
    let output = watcher.wait_with_output().expect("wait");
    (output, before, run(&["item", "show", "S-1"]))
}

#[test]
fn a_watcher_ends_with_its_board_and_leaves_the_next_one_alone() {
    let (output, before, after) = watch_while_the_board_is_replaced(&[]);
    let [stdout, stderr] = [output.stdout, output.stderr].map(|it| String::from_utf8(it).unwrap());
    assert_eq!(output.status.code(), Some(1), "{stdout}{stderr}");
    let reason = "Error: board api has been deleted; there is nothing left to sync\n";
    assert_eq!(stderr, reason);
    assert_eq!(stdout, "watching api every 1s · Ctrl-C to stop\n");
    assert_eq!(after, before);
}

#[test]
fn a_watcher_of_all_boards_goes_on_with_the_next_one() {
    let (output, before, after) = watch_while_the_board_is_replaced(&["--all-boards"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).expect("utf-8");
    let change = "[api] S-1: In Progress -> Blocked (agent blocked)";
    assert!(stdout.contains(change), "{stdout}");
    assert_eq!(before["item"]["status"], "in_progress");
    assert_eq!(after["item"]["status"], "blocked");
}

#[test]
fn the_help_does_not_offer_an_interval_below_the_minimum() {
    let output = herdr_scrum()
        .args(["sync", "--help"])
        .output()
        .expect("run");
    let help = String::from_utf8(output.stdout).expect("utf-8");
    assert!(help.contains("minimum 1s"), "{help}");
    assert!(!help.contains("500ms"), "{help}");
}
