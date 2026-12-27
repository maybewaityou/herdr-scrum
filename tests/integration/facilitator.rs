//! M12 Facilitator: `sync --watch --all-boards` with the Facilitator step,
//! and the Sprint Review / Retro held times it reads.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::common::{fake_herdr, scrum, scrum_json, scrum_with_fake, write_config};

/// A notifier that appends `title|body` lines to `log`.
fn notifier(dir: &Path, log: &Path) -> String {
    let script = dir.join("notify.sh");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s|%s\\n' \"$1\" \"$2\" >> '{}'\n",
            log.display()
        ),
    )
    .expect("write notifier");
    let mut permissions = fs::metadata(&script).expect("stat").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).expect("chmod");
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
