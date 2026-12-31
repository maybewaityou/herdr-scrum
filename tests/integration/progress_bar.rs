//! The bar that says how far an item has come, on its card on a real board.

use std::fs;

use crate::common::*;
use crate::screen::Screen;

/// From the first step that the agent reports to a new commit in Review, which nobody tells the
/// board about.
#[test]
fn a_card_follows_an_item_from_its_first_step_through_review() {
    let root = tempfile::tempdir().expect("tempdir");
    let path = |name: &str| root.path().join(name);
    let (state, config, project) = (path("state"), path("config"), path("project"));
    fs::create_dir(&project).expect("project");
    git_init(&project);
    let work = path("work");
    let name = work.to_str().expect("UTF-8");
    git(
        &project,
        &["worktree", "add", "-q", "-b", "scrum/project/s-1", name],
    );
    let commit = |file: &str| {
        fs::write(work.join(file), "line\n").expect("write");
        git(&work, &["add", "."]);
        git(&work, &["commit", "-q", "-m", file]);
    };
    commit("one.txt");
    write_config(
        &config,
        "workspace_mode = \"worktree\"\n[ui]\nrefresh_secs = 1\n\
         [dod]\nitems = [{ text = \"it is there\", check = \"test -f one.txt\" }]\n",
    );
    let run = |args: &[&str]| {
        let output = scrum(&state, &config, &project, args);
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    run(&["item", "new", "a", "--points", "1"]);
    run(&["item", "move", "S-1", "ready"]);
    run(&["item", "move", "S-1", "in-progress"]);

    let mut command = herdr_scrum();
    command
        .arg("board")
        .current_dir(&project)
        .env("HERDR_PLUGIN_STATE_DIR", &state)
        .env("HERDR_PLUGIN_CONFIG_DIR", &config)
        .env("HERDR_BIN_PATH", "/nonexistent/herdr")
        .env_remove("HERDR_PANE_ID")
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON");
    let board = Screen::show(command, root.path());
    // As far to the right as the title. The borders of the columns have the same character.
    let empty = format!("    {}", "─".repeat(8));
    board.wait_until("an empty bar", |shown| shown.contains(&empty));
    run(&["item", "steps", "S-1", "3/5"]);
    board.wait_to_see("─ 3/5");

    run(&["item", "move", "S-1", "review"]);
    board.wait_to_see("─ 0/2");
    run(&["item", "check", "S-1"]);
    board.wait_to_see("─ 1/2");
    commit("two.txt");
    board.wait_to_see("─ 0/2");
}
