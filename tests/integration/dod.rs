//! The Definition of Done and the Sprint Goal.

use std::fs;

use crate::common::{
    fake_herdr, review_token_from_log, scrum, scrum_json, scrum_json_with_fake, scrum_with_fake,
    walk_to_review, write_config,
};

#[test]
fn dod_block_rejects_done_until_checks_pass_and_force_is_recorded() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    write_config(
        &config,
        r#"
[dod]
items = [
  { text = "unit tests pass", check = "test -f tests-ok" },
  { text = "CHANGELOG updated" },
]
enforce = "block"
"#,
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "gated", "--json"],
    );
    walk_to_review(&state, &config, &project, "S-1");

    let rejected = scrum(&state, &config, &project, &["item", "move", "S-1", "done"]);
    assert!(!rejected.status.success(), "{rejected:?}");
    let stderr = String::from_utf8_lossy(&rejected.stderr);
    assert!(stderr.contains("unit tests pass"), "stderr: {stderr}");
    assert!(stderr.contains("--force"), "stderr: {stderr}");

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "review");
    assert_eq!(shown["dod"]["entries"][0]["check_passed"], false);
    assert!(shown["dod"]["entries"][1]["check_passed"].is_null());
    let events = shown["events"].as_array().expect("events");
    assert!(events.iter().any(|event| event["kind"] == "dod_checked"));

    let forced = scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "done", "--force", "--json"],
    );
    assert_eq!(forced["status"], "done");
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    let events = shown["events"].as_array().expect("events");
    assert!(events.iter().any(|event| event["kind"] == "dod_bypassed"));

    // Passing checks let the next item through without --force.
    fs::write(project.join("tests-ok"), "").expect("marker");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "clean", "--json"],
    );
    walk_to_review(&state, &config, &project, "S-2");
    let done = scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-2", "done", "--json"],
    );
    assert_eq!(done["status"], "done");
}

#[test]
fn dod_warn_moves_and_prints_the_failure() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    write_config(
        &config,
        "[dod]\nitems = [{ text = \"lint clean\", check = \"exit 1\" }]\n",
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "warned", "--json"],
    );
    walk_to_review(&state, &config, &project, "S-1");
    let output = scrum(&state, &config, &project, &["item", "move", "S-1", "done"]);
    assert!(output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("lint clean"), "stderr: {stderr}");
}

#[test]
fn briefs_carry_the_definition_of_done_and_reviews_record_it() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    write_config(
        &config,
        r#"
workspace_mode = "per-item"
[dod]
items = [{ text = "Tests pass" }, { text = "Docs updated" }]
enforce = "block"
"#,
    );
    let (herdr, log) = fake_herdr(temp.path());

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "briefed", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );
    let dry = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--dry-run", "--json"],
    );
    let prompt = dry["prompt"].as_str().expect("prompt");
    assert!(prompt.contains("Definition of Done"), "prompt: {prompt}");
    assert!(prompt.contains("- [ ] Docs updated"), "prompt: {prompt}");

    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--agent", "claude", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "review", "--json"],
    );
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item", "review", "start", "S-1", "--agent", "codex", "--json",
        ],
    );
    let brief = fs::read_to_string(&log).expect("log");
    assert!(brief.contains("--dod-json"), "review brief: {brief}");
    let token = review_token_from_log(&log);

    // Under `block`, an approval must cover every entry.
    let partial = scrum(
        &state,
        &config,
        &project,
        &[
            "item",
            "review",
            "finish",
            "S-1",
            "--verdict",
            "approved",
            "--dod-json",
            r#"[{"text":"Tests pass","met":true}]"#,
            "--token",
            &token,
        ],
    );
    assert!(!partial.status.success(), "{partial:?}");
    assert!(String::from_utf8_lossy(&partial.stderr).contains("Docs updated"));

    let finished = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "review",
            "finish",
            "S-1",
            "--verdict",
            "rejected",
            "--dod-json",
            r#"[{"text":"tests pass","met":true},{"index":2,"met":false,"note":"README untouched"}]"#,
            "--token",
            &token,
            "--json",
        ],
    );
    assert_eq!(finished["review"]["dod"][1]["met"], false);

    // The reviewer's unmet entry blocks the human accept as well.
    let blocked = scrum(&state, &config, &project, &["item", "move", "S-1", "done"]);
    assert!(!blocked.status.success(), "{blocked:?}");
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("README untouched"));

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["dod"]["entries"][0]["review"], true);
    assert_eq!(shown["dod"]["entries"][1]["review"], false);
}

#[test]
fn sprint_goal_items_feed_standup_close_velocity_and_retro() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint",
            "start",
            "--name",
            "s1",
            "--goal",
            "ship login",
            "--json",
        ],
    );
    let goal = scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "login form", "--goal-item", "--json"],
    );
    assert_eq!(goal["goal_item"], true);
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "session store", "--json"],
    );
    let edited = scrum_json(
        &state,
        &config,
        &project,
        &["item", "edit", "S-2", "--goal-item", "--json"],
    );
    assert_eq!(edited["goal_item"], true);
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "chore", "--json"],
    );
    walk_to_review(&state, &config, &project, "S-1");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "done", "--json"],
    );

    let standup = scrum_json(&state, &config, &project, &["standup", "--json"]);
    assert_eq!(standup["sprint_goal"]["goal"], "ship login");
    assert_eq!(standup["sprint_goal"]["done"], 1);
    assert_eq!(standup["sprint_goal"]["total"], 2);
    assert_eq!(standup["sprint_goal"]["open"][0]["key"], "S-2");
    let markdown = scrum(&state, &config, &project, &["standup"]);
    assert!(String::from_utf8_lossy(&markdown.stdout).contains("Sprint Goal progress"));

    let closed = scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint",
            "close",
            "--goal-met",
            "partial",
            "--goal-note",
            "session store slipped",
            "--json",
        ],
    );
    assert_eq!(closed["sprint"]["goal_met"], "partial");
    assert_eq!(closed["sprint"]["goal_note"], "session store slipped");
    assert_eq!(closed["goal_progress"]["done"], 1);

    let velocity = scrum(&state, &config, &project, &["report", "velocity"]);
    let velocity = String::from_utf8_lossy(&velocity.stdout);
    assert!(velocity.contains("| Goal |"), "{velocity}");
    assert!(velocity.contains("partially met"), "{velocity}");

    let retro_path = temp.path().join("retro.md");
    scrum(
        &state,
        &config,
        &project,
        &[
            "retro",
            "write",
            "--sprint",
            "s1",
            "--out",
            retro_path.to_str().unwrap(),
        ],
    );
    let retro = fs::read_to_string(&retro_path).expect("retro");
    assert!(
        retro.contains("Goal outcome: partially met — session store slipped"),
        "{retro}"
    );
    assert!(retro.contains("Goal items done: 1/2"), "{retro}");
}

#[test]
fn doctor_validates_the_definition_of_done() {
    let temp = tempfile::tempdir().expect("tempdir");
    let config = temp.path().join("config");
    let state = temp.path().join("state");
    write_config(
        &config,
        "[dod]\nitems = [{ text = \"\" }]\nenforce = \"block\"\n",
    );
    let (herdr, log) = fake_herdr(temp.path());
    let output = scrum_with_fake(
        &state,
        &config,
        temp.path(),
        &herdr,
        &log,
        None,
        &["doctor"],
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("[dod]: WARNING"), "stdout: {stdout}");
    assert!(stdout.contains("empty text"), "stdout: {stdout}");
}

#[test]
fn doctor_reports_block_without_a_check_even_without_items() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    write_config(&config, "[dod]\nenforce = \"block\"\n");
    let output = scrum(&state, &config, temp.path(), &["doctor"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(
            "[dod]: WARNING enforce = \"block\" has no effect without at least one item with a \
             check"
        ),
        "{stdout}"
    );
    assert!(
        !stdout.contains("definition of done: not configured"),
        "{stdout}"
    );
}
