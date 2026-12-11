//! Finalize rounds that merge reviewed work before Done.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use crate::common::{
    fake_herdr, finalize_token_from_log, git_run, item_in_review_with_fake, review_token_from_log,
    scrum_json, scrum_json_with_fake,
};

#[test]
fn done_starts_the_configured_finalizer_instead_of_moving_immediately() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"per-item\"\n[finalize]\nagent = \"claude\"\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    let moved = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "move", &key, "done", "--json"],
    );
    assert_eq!(moved["status"], "review");
    assert!(
        fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("agent start finalize-s-1"),
        "finalizer was not started"
    );

    let token = finalize_token_from_log(&log);
    let finished = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item", "finalize", "finish", &key, "--note", "merged", "--token", &token, "--json",
        ],
    );
    assert_eq!(finished["finalize"]["state"], "completed");
    assert_eq!(finished["item"]["status"], "done");
    assert!(finished["item"]["workspace_id"].is_null());
    assert!(finished["item"]["agent_name"].is_null());
}

#[test]
fn force_bypasses_the_finalize_gate() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"per-item\"\n[finalize]\nagent = \"claude\"\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    let moved = scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", &key, "done", "--force", "--json"],
    );
    assert_eq!(moved["status"], "done");

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "finalize", "show", &key, "--json"],
    );
    assert_eq!(shown["finalizes"].as_array().unwrap().len(), 0);
    assert!(
        !fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("agent start finalize-s-1"),
        "force must not start a finalizer"
    );
}

#[test]
fn auto_done_review_starts_finalize_before_done() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"per-item\"\n[review]\nauto_done = true\n[finalize]\nagent = \"claude\"\n",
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
    let review_token = review_token_from_log(&log);
    let approved = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item",
            "review",
            "finish",
            &key,
            "--verdict",
            "approved",
            "--token",
            &review_token,
            "--json",
        ],
    );
    assert_eq!(approved["item"]["status"], "review");
    assert_eq!(approved["finalize_started"], true);

    let finalize_token = finalize_token_from_log(&log);
    let finished = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item",
            "finalize",
            "finish",
            &key,
            "--token",
            &finalize_token,
            "--json",
        ],
    );
    assert_eq!(finished["item"]["status"], "done");
}

#[test]
fn finalize_removes_the_git_worktree_when_herdr_leaves_it_behind() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"worktree\"\n[finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n",
    )
    .expect("write config");
    git_run(&project, &["init", "--quiet", "-b", "main"]);
    fs::write(project.join("README.md"), "base\n").expect("write readme");
    git_run(&project, &["add", "README.md"]);
    git_run(&project, &["commit", "--quiet", "-m", "base"]);

    let (herdr, log) = fake_herdr(temp.path());
    // The fake herdr keeps its script state next to the log: <log>.state.
    let herdr_state = PathBuf::from(format!("{}.state", log.display()));
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "worktree item", "--json"],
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
        &["item", "start", "S-1", "--agent", "claude", "--json"],
    );

    // The fake Herdr records the deterministic branch/path but does not create
    // a checkout, so create a real one for the cleanup path.
    let branch = "scrum/demo-project/s-1";
    let worktree = herdr_state.join("wt-checkout");
    git_run(
        &project,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            branch,
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    fs::write(worktree.join("work.txt"), "change\n").expect("write change");
    git_run(&worktree, &["add", "work.txt"]);
    git_run(&worktree, &["commit", "--quiet", "-m", "feature"]);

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
        &["item", "move", "S-1", "done", "--json"],
    );
    let token = finalize_token_from_log(&log);

    // The finalizer agent would do this merge; the test performs it directly.
    git_run(
        &project,
        &["merge", "--quiet", "--no-ff", branch, "-m", "merge"],
    );

    let finished = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item", "finalize", "finish", "S-1", "--token", &token, "--json",
        ],
    );
    assert_eq!(finished["item"]["status"], "done");
    assert!(!worktree.exists(), "git worktree was not removed");
    let listed = Command::new("git")
        .arg("-C")
        .arg(&project)
        .args(["worktree", "list", "--porcelain"])
        .output()
        .expect("git worktree list");
    assert!(
        !String::from_utf8_lossy(&listed.stdout).contains(worktree.to_str().unwrap()),
        "worktree still registered:\n{}",
        String::from_utf8_lossy(&listed.stdout)
    );
}
