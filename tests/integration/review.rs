//! Agent review rounds.

use std::fs;

use crate::common::{
    fake_herdr, git_init, item_in_review_with_fake, review_token_from_log, scrum, scrum_json,
    scrum_json_with_fake, write_config,
};

#[test]
fn agent_review_keeps_review_until_a_human_accepts() {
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
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    let started = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item", "review", "start", &key, "--agent", "claude", "--json",
        ],
    );
    assert_eq!(started["agent_name"], "review-demo-project-s-1");
    assert!(
        started["prompt"].as_str().unwrap().is_empty(),
        "token leaked"
    );

    let token = review_token_from_log(&log);
    let finished = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "review",
            "finish",
            &key,
            "--verdict",
            "approved",
            "--note",
            "tests pass",
            "--token",
            &token,
            "--json",
        ],
    );
    assert_eq!(finished["review"]["state"], "approved");
    assert_eq!(finished["item"]["status"], "review");

    // The human gate is unchanged.
    let done = scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", &key, "done", "--json"],
    );
    assert_eq!(done["status"], "done");
}

#[test]
fn review_auto_done_moves_an_approval_to_done() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"per-item\"\n[review]\nauto_done = true\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "review", "start", &key, "--json"],
    );
    let token = review_token_from_log(&log);
    let finished = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "review",
            "finish",
            &key,
            "--verdict",
            "approved",
            "--token",
            &token,
            "--json",
        ],
    );
    assert_eq!(finished["review"]["state"], "approved");
    assert_eq!(finished["item"]["status"], "done");
}

#[test]
fn a_board_overrides_single_review_settings() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    write_config(
        &config,
        "[review]\nagent = \"codex\"\n\
         [boards.demo-project]\nworkspace_mode = \"per-item\"\n\
         [boards.demo-project.review]\nauto_done = true\n",
    );
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    let started = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "review", "start", &key, "--json"],
    );
    assert_eq!(started["workspace_mode"], "per-item");
    let calls = fs::read_to_string(&log).expect("read fake herdr log");
    assert!(
        calls.contains("agent start review-demo-project-s-1 --kind codex"),
        "the reviewer comes from the global section: {calls}"
    );

    let token = review_token_from_log(&log);
    let finished = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "review",
            "finish",
            &key,
            "--verdict",
            "approved",
            "--token",
            &token,
            "--json",
        ],
    );
    assert_eq!(finished["item"]["status"], "done");
}

#[test]
fn review_finish_rejects_a_wrong_token_and_keeps_the_round_pending() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "review", "start", &key, "--json"],
    );

    let output = scrum(
        &state,
        &config,
        &project,
        &[
            "item",
            "review",
            "finish",
            &key,
            "--verdict",
            "approved",
            "--token",
            "forged",
            "--json",
        ],
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("token"),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "review", "show", &key, "--json"],
    );
    assert_eq!(shown["current"]["state"], "pending");
}

#[test]
fn review_start_requires_the_review_status() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "not reviewed", "--json"],
    );

    let output = scrum(
        &state,
        &config,
        &project,
        &["item", "review", "start", "S-1", "--dry-run"],
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("Review"),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn the_reviewer_is_told_to_diff_against_the_base_branch() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    git_init(&project);
    write_config(&config, "workspace_mode = \"worktree\"\n");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);
    // Has no say any more: the item started from `main`.
    write_config(
        &config,
        "workspace_mode = \"worktree\"\n[worktree]\nbase_branch = \"develop\"\n",
    );

    let run =
        |args: &[&str]| scrum_json_with_fake(&state, &config, &project, &herdr, &log, None, args);
    run(&["item", "review", "start", &key, "--json"]);

    let calls = fs::read_to_string(&log).expect("read fake herdr log");
    assert!(
        calls.contains("`git diff main...scrum/demo-project/s-1`"),
        "{calls}"
    );
    let shown = run(&["item", "review", "show", &key, "--json"]);
    assert_eq!(shown["reviews"][0]["base_ref"], "main", "{shown}");
}
