//! How much an item in Review changes, on its card on a real board.

use std::fs;

use crate::common::*;
use crate::screen::Screen;

/// Each of the commits adds a file. The board looks at the branch without anybody touching it,
/// and does not wait for a Git that takes its time.
#[test]
fn a_card_follows_the_branch_of_its_item_and_a_slow_git_holds_nothing_up() {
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
    let commit = |file: &str, lines: usize| {
        fs::write(work.join(file), "line\n".repeat(lines)).expect("write");
        git(&work, &["add", "."]);
        git(&work, &["commit", "-q", "-m", file]);
    };
    commit("one.txt", 41);
    write_config(&config, "[ui]\nrefresh_secs = 1\n");
    scrum_json(&state, &config, &project, &["item", "new", "a", "--json"]);
    walk_to_review(&state, &config, &project, "S-1");

    // Stands in for Git. While `slow` exists, counting does not come to an end.
    let bin = path("bin");
    fs::create_dir(&bin).expect("bin");
    let (slow, counting) = (path("slow"), path("counting"));
    let real = path_with_git(&std::env::var("PATH").expect("PATH"));
    let script = format!(
        "#!/bin/sh\ncase \" $* \" in *' --numstat '*)\n  while [ -e '{}' ]; do\n    \
         echo >> '{}'; sleep 0.1\n  done;;\nesac\nPATH='{real}' exec git \"$@\"\n",
        slow.display(),
        counting.display()
    );
    write_script(bin.join("git"), script);

    let mut command = herdr_scrum();
    command
        .arg("board")
        .current_dir(&project)
        .env("HERDR_PLUGIN_STATE_DIR", &state)
        .env("HERDR_PLUGIN_CONFIG_DIR", &config)
        .env("HERDR_BIN_PATH", "/nonexistent/herdr")
        .env("PATH", format!("{}:{real}", bin.display()))
        .env_remove("HERDR_PANE_ID")
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON");
    let mut board = Screen::show(command, root.path());
    board.wait_to_see("+41 -0");

    fs::write(&slow, "").expect("switch it on");
    commit("two.txt", 2);
    wait_until("it counts", || counting.exists());
    // Keys work, and so does a refresh.
    board.send("?");
    board.wait_until("the help", |shown| !shown.contains("+41 -0"));
    board.send("\x1b");
    scrum_json(&state, &config, &project, &["item", "new", "b", "--json"]);
    board.wait_to_see("S-2");
    assert!(slow.exists());

    fs::remove_file(&slow).expect("switch it off");
    board.wait_to_see("+43 -0");
}
