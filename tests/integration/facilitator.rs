//! M12 Facilitator: `sync --watch --all-boards` with the Facilitator step,
//! and the Sprint Review / Retro held times it reads.

use std::fs;
use std::path::Path;

use crate::common::{fake_herdr, scrum, scrum_json, scrum_with_fake, write_config, write_script};

/// A notifier that appends `title|body` lines to `log`.
fn notifier(dir: &Path, log: &Path) -> String {
    let script = dir.join("notify.sh");
    write_script(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s|%s\\n' \"$1\" \"$2\" >> '{}'\n",
            log.display()
        ),
    );
    script.display().to_string()
}

#[test]
fn m12_one_watcher_facilitates_every_board_without_repeating_itself() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let notifications = temp.path().join("notifications");
    let command = notifier(temp.path(), &notifications);
    // "00:00" makes the standup digest due whenever the test runs. The
    // `quiet` board turns the Facilitator off with a board override.
    write_config(
        &config,
        &format!(
            "[notifications]\ncommand = \"{command}\"\n\n\
             [facilitator]\nenabled = true\nstandup_at = \"00:00\"\n\n\
             [boards.quiet.facilitator]\nenabled = false\n"
        ),
    );

    for name in ["alpha", "beta", "quiet"] {
        let project = temp.path().join(name);
        fs::create_dir_all(&project).expect("project dir");
        scrum_json(
            &state,
            &config,
            &project,
            &[
                "sprint", "start", "--name", "s1", "--days", "1", "--goal", "ship", "--json",
            ],
        );
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "new", "goal work", "--goal-item", "--json"],
        );
    }

    let (herdr, log) = fake_herdr(temp.path());
    let output = scrum_with_fake(
        &state,
        &config,
        &temp.path().join("alpha"),
        &herdr,
        &log,
        None,
        &[
            "sync",
            "--watch",
            "--all-boards",
            "--interval",
            "1s",
            "--polls",
            "2",
        ],
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "sync failed: {output:?}\nstderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("watching all boards"), "{stdout}");

    let sent = fs::read_to_string(&notifications).expect("notifications sent");
    let lines: Vec<&str> = sent.lines().collect();
    for board in ["alpha", "beta"] {
        let title = format!("herdr-scrum · {board}|");
        let standups = lines
            .iter()
            .filter(|line| line.starts_with(&title) && line.contains("s1 · ship · goal items 0/"))
            .count();
        assert_eq!(standups, 1, "one standup digest for {board}: {sent}");
        let ending = lines
            .iter()
            .filter(|line| line.starts_with(&title) && line.contains("sprint s1 ends today"))
            .count();
        assert_eq!(ending, 1, "one sprint-ending reminder for {board}: {sent}");
    }
    assert!(
        !sent.contains("herdr-scrum · quiet"),
        "the quiet board opted out: {sent}"
    );
    let sent_count = lines
        .iter()
        .filter(|line| line.starts_with("herdr-scrum · "))
        .count();
    assert_eq!(sent_count, 4, "nothing repeated on the second poll: {sent}");
}

#[test]
fn m12_review_and_retro_record_when_they_were_held() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo");
    fs::create_dir_all(&project).expect("project dir");
    write_config(&config, "");

    scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s1", "--days", "7", "--json"],
    );
    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(current["sprint"]["review_held_at"].is_null());
    assert!(current["sprint"]["retro_held_at"].is_null());

    let held = || {
        let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
        ["review_held_at", "retro_held_at"].map(|field| current["sprint"][field].is_string())
    };
    let review_path = temp.path().join("review.md");
    let review_out = review_path.to_str().unwrap();
    let retro_path = temp.path().join("retro.md");
    let retro_out = retro_path.to_str().unwrap();

    // Neither printing nor finding a document there already holds the event.
    let printed = scrum(&state, &config, &project, &["sprint", "review", "--print"]);
    assert!(printed.status.success(), "{printed:?}");
    assert!(String::from_utf8_lossy(&printed.stdout).contains("# Sprint Review · s1"));
    fs::write(&review_path, "by hand").expect("review");
    fs::write(&retro_path, "by hand").expect("retro");
    let review = ["sprint", "review", "--out", review_out];
    scrum(&state, &config, &project, &review);
    let retro = ["retro", "write", "--out", retro_out];
    assert!(!scrum(&state, &config, &project, &retro).status.success());
    assert_eq!(held(), [false, false]);
    for path in [&review_path, &retro_path] {
        assert_eq!(fs::read_to_string(path).unwrap(), "by hand");
        fs::remove_file(path).expect("remove");
    }

    let output = scrum(&state, &config, &project, &review);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(held(), [true, false]);
    let output = scrum(&state, &config, &project, &retro);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(held(), [true, true]);
}

#[test]
fn m12_doctor_explains_how_to_turn_the_facilitator_on() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo");
    fs::create_dir_all(&project).expect("project dir");

    write_config(&config, "");
    let off = scrum(&state, &config, &project, &["doctor"]);
    let text = String::from_utf8_lossy(&off.stdout);
    assert!(
        text.contains("facilitator: off (set `[facilitator] enabled = true`"),
        "{text}"
    );

    write_config(
        &config,
        "[facilitator]\nenabled = true\nstandup_at = \"25:00\"\n",
    );
    let on = scrum(&state, &config, &project, &["doctor"]);
    let text = String::from_utf8_lossy(&on.stdout);
    assert!(
        text.contains("[facilitator]: WARNING standup_at \"25:00\""),
        "{text}"
    );
    assert!(text.contains("facilitator: on (standup at 09:00"), "{text}");
}

/// The timer, a watcher and a `sync` by hand may all run at once, each in a
/// process of its own.
#[test]
fn a_single_sync_facilitates_and_simultaneous_ones_do_not_repeat_it() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo");
    fs::create_dir_all(&project).expect("project dir");
    let notifications = temp.path().join("notifications");
    let command = notifier(temp.path(), &notifications);
    write_config(
        &config,
        &format!(
            "[notifications]\ncommand = \"{command}\"\n\
             [facilitator]\nenabled = true\nstandup_at = \"00:00\"\n"
        ),
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s1", "--days", "7", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "stuck", "--json"],
    );
    let database = rusqlite::Connection::open(state.join("scrum.db")).expect("database");
    database
        .execute_batch(
            "UPDATE item SET status = 'blocked', blocked_by = 'human',
                             updated_at = '2026-01-01T00:00:00Z'",
        )
        .expect("block the item long ago");

    let (herdr, log) = fake_herdr(temp.path());
    let sync = || {
        let args = ["sync", "--json"];
        scrum_with_fake(&state, &config, &project, &herdr, &log, None, &args)
    };
    let outputs = std::thread::scope(|scope| {
        let syncs: Vec<_> = (0..6).map(|_| scope.spawn(sync)).collect();
        let outputs = syncs.into_iter().map(|sync| sync.join().expect("sync"));
        outputs.collect::<Vec<_>>()
    });

    let mut said = String::new();
    for output in outputs {
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"[]\n", "only JSON goes to stdout");
        said.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    assert_eq!(said.matches("[demo] standup: s1").count(), 1, "{said}");
    assert_eq!(said.matches("[demo] escalation: S-1").count(), 1, "{said}");
    let sent = fs::read_to_string(&notifications).expect("notifications");
    assert_eq!(sent.matches("herdr-scrum · demo|").count(), 2, "{sent}");
}

#[test]
fn a_restarted_watcher_does_not_repeat_that_a_sprint_is_overdue() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo");
    fs::create_dir_all(&project).expect("project dir");
    write_config(&config, "");
    scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s1", "--days", "1", "--json"],
    );
    let database = rusqlite::Connection::open(state.join("scrum.db")).expect("database");
    database
        .execute(
            "UPDATE sprint SET starts_on = '2026-01-01', ends_on = '2026-01-02'",
            [],
        )
        .expect("age the sprint");

    let (herdr, log) = fake_herdr(temp.path());
    let is_reminded = |args: &[&str]| {
        let output = scrum_with_fake(&state, &config, &project, &herdr, &log, None, args);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stderr).contains("sprint s1 ended")
    };
    let watch = ["sync", "--watch", "--polls", "1"];
    assert!(is_reminded(&watch));
    assert!(!is_reminded(&watch));
    assert!(is_reminded(&["sync"]), "who asks gets an answer");

    database
        .execute(
            "UPDATE facilitator_mark SET at = '2026-01-03T00:00:00Z'",
            [],
        )
        .expect("age the reminder");
    assert!(is_reminded(&watch), "an hour has passed");
}

#[test]
fn an_overdue_sprint_is_announced_once_a_day_until_it_is_over() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo");
    fs::create_dir_all(&project).expect("project dir");
    let notifications = temp.path().join("notifications");
    let command = notifier(temp.path(), &notifications);
    let settings = format!(
        "[notifications]\ncommand = \"{command}\"\n\
         [facilitator]\nenabled = true\nstandup_at = \"off\"\n"
    );
    write_config(&config, &settings);
    let start = |name: &str| {
        let args = ["sprint", "start", "--name", name, "--days", "1", "--json"];
        scrum_json(&state, &config, &project, &args);
        let database = rusqlite::Connection::open(state.join("scrum.db")).expect("database");
        database
            .execute_batch(
                "UPDATE sprint SET starts_on = '2026-01-01', ends_on = '2026-01-02'
                 WHERE state = 'active'",
            )
            .expect("age the sprint");
        database
    };
    let database = start("s1");
    let (herdr, log) = fake_herdr(temp.path());
    let sync = || {
        let args = ["sync", "--all-boards"];
        let output = scrum_with_fake(&state, &config, &project, &herdr, &log, None, &args);
        assert!(output.status.success(), "{output:?}");
        let sent = fs::read_to_string(&notifications).unwrap_or_default();
        sent.matches("herdr-scrum · demo|sprint s1 ended ").count()
    };
    let next_day = || {
        database
            .execute(
                "UPDATE facilitator_mark SET value = '2026-12-01' WHERE key = 'sprint_overdue'",
                [],
            )
            .expect("another day");
    };
    assert_eq!([sync(), sync()], [1, 1]);
    next_day();
    std::thread::scope(|scope| {
        let syncs: Vec<_> = (0..4).map(|_| scope.spawn(sync)).collect();
        for sync in syncs {
            sync.join().expect("sync");
        }
    });
    assert_eq!(sync(), 2);

    next_day();
    scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);
    assert_eq!(sync(), 2, "it is over");

    // A sync closes it, so there is nothing to do for the human.
    write_config(&config, &format!("{settings}[sprint]\nauto_close = true\n"));
    start("s2");
    sync();
    let sent = fs::read_to_string(&notifications).expect("notifications");
    assert!(!sent.contains("sprint s2 ended"), "{sent}");
}

/// An item that stays In Progress for longer than `aging_after_hours` is reminded of
/// once, with the alias of its Machine. Later syncs do not repeat it.
#[test]
fn an_item_that_stays_in_progress_too_long_is_reminded_once_with_its_machine_alias() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo");
    fs::create_dir_all(&project).expect("project dir");
    let notifications = temp.path().join("notifications");
    let command = notifier(temp.path(), &notifications);
    write_config(
        &config,
        &format!(
            "[notifications]\ncommand = \"{command}\"\n\
             [facilitator]\nenabled = true\nstandup_at = \"off\"\n\
             [machines.mini]\nalias = \"M6 主机\"\n"
        ),
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s1", "--days", "7", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "stuck work", "--json"],
    );
    let database = rusqlite::Connection::open(state.join("scrum.db")).expect("database");
    database
        .execute_batch(
            "UPDATE item
             SET status = 'in_progress', machine = 'mini',
                 updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-49 hours')",
        )
        .expect("age the item");

    let (herdr, log) = fake_herdr(temp.path());
    let sync = || {
        let args = ["sync", "--json"];
        let output = scrum_with_fake(&state, &config, &project, &herdr, &log, None, &args);
        assert!(output.status.success(), "{output:?}");
    };
    sync();
    let sent = fs::read_to_string(&notifications).expect("notifications");
    let expected = "herdr-scrum · demo|S-1 stuck work has been in progress for 2d 1h \
                    (on M6 主机); check whether it is stuck";
    assert_eq!(sent.lines().collect::<Vec<_>>(), [expected]);
    assert!(!sent.contains("mini"), "the real name stays out: {sent}");

    sync();
    assert_eq!(
        fs::read_to_string(&notifications).expect("notifications"),
        sent,
        "once per visit"
    );
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["item"]["machine"], "mini");
}

#[test]
fn aging_reminders_are_off_with_zero_or_when_the_facilitator_is_off() {
    for settings in [
        "[facilitator]\nenabled = true\nstandup_at = \"off\"\naging_after_hours = 0\n",
        "[facilitator]\nenabled = false\nstandup_at = \"off\"\naging_after_hours = 1\n",
    ] {
        let temp = tempfile::tempdir().expect("tempdir");
        let state = temp.path().join("state");
        let config = temp.path().join("config");
        let project = temp.path().join("demo");
        fs::create_dir_all(&project).expect("project dir");
        let notifications = temp.path().join("notifications");
        let command = notifier(temp.path(), &notifications);
        write_config(
            &config,
            &format!("[notifications]\ncommand = \"{command}\"\n{settings}"),
        );
        scrum_json(
            &state,
            &config,
            &project,
            &["sprint", "start", "--name", "s1", "--days", "7", "--json"],
        );
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "new", "stuck work", "--json"],
        );
        let database = rusqlite::Connection::open(state.join("scrum.db")).expect("database");
        database
            .execute_batch(
                "UPDATE item
                 SET status = 'in_progress',
                     updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-49 hours')",
            )
            .expect("age the item");

        let (herdr, log) = fake_herdr(temp.path());
        let args = ["sync", "--json"];
        let output = scrum_with_fake(&state, &config, &project, &herdr, &log, None, &args);
        assert!(output.status.success(), "{output:?}");
        let sent = fs::read_to_string(&notifications).unwrap_or_default();
        assert!(!sent.contains("has been in progress"), "{settings}: {sent}");
    }
}
