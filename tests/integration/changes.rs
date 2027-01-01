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
        "#!/bin/sh\ncase \" $* \" in *' --numstat '*)\n  \
         while [ -e '{}' ] && {test_runs}; do\n    \
         echo >> '{}'; sleep 0.1\n  done;;\nesac\nPATH='{real}' exec git \"$@\"\n",
        slow.display(),
        counting.display(),
        test_runs = while_test_runs(root.path()),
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

/// While no branch moves, a refresh takes the same two processes for all items in Review: S-1
/// and S-2 with changes, S-3 with a history of its own, and S-4 without a branch.
#[test]
fn a_refresh_asks_git_once_for_all_items() {
    let root = tempfile::tempdir().expect("tempdir");
    let path = |name: &str| root.path().join(name);
    let (state, config, project) = (path("state"), path("config"), path("project"));
    fs::create_dir(&project).expect("project");
    git_init(&project);
    write_config(
        &config,
        "workspace_mode = \"worktree\"\n[ui]\nrefresh_secs = 1\n",
    );
    let commit = |key: &str, file: &str, lines: usize| {
        fs::write(path(key).join(file), "line\n".repeat(lines)).expect("write");
        git(&path(key), &["add", "."]);
        git(&path(key), &["commit", "-q", "-m", file]);
    };
    for (key, lines) in [("s-1", 41), ("s-2", 52), ("s-3", 63)] {
        let (work, branch) = (path(key), format!("scrum/project/{key}"));
        let work = work.to_str().expect("UTF-8");
        if key == "s-3" {
            git(&project, &["worktree", "add", "-q", "--detach", work]);
            git(&path(key), &["checkout", "-q", "--orphan", &branch]);
        } else {
            git(&project, &["worktree", "add", "-q", "-b", &branch, work]);
        }
        commit(key, "one.txt", lines);
    }
    for key in ["S-1", "S-2", "S-3", "S-4"] {
        scrum_json(&state, &config, &project, &["item", "new", key, "--json"]);
        walk_to_review(&state, &config, &project, key);
    }

    // Stands in for Git, and writes down each call.
    let (bin, log) = (path("bin"), path("log"));
    fs::create_dir(&bin).expect("bin");
    let real = path_with_git(&std::env::var("PATH").expect("PATH"));
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> '{}'\nPATH='{real}' exec git \"$@\"\n",
        log.display()
    );
    write_script(bin.join("git"), script);
    let calls = || -> Vec<String> {
        let log = fs::read_to_string(&log).unwrap_or_default();
        log.lines().map(str::to_string).collect()
    };
    let with = |calls: &[String], text: &str| {
        let calls = calls.iter().filter(|call| call.contains(text));
        calls.count()
    };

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
    let board = Screen::show(command, root.path());
    board.wait_to_see("+41 -0");
    board.wait_to_see("+52 -0");

    // From the end of one refresh to that of the second one after it.
    let begun = calls().len();
    wait_until("three more refreshes", || {
        with(&calls()[begun..], "cat-file") >= 3
    });
    let calls_since = calls().split_off(begun);
    let refreshes: Vec<&[String]> = calls_since
        .split_inclusive(|call| call.contains("cat-file"))
        .collect();
    for refresh in &refreshes[1..3] {
        // Beside it, each refresh also looks at what is not pushed: a list of the worktrees, then
        // the settings for the Base Branch. That can be between the two when this part begins or
        // ends, so there is one list more or less. One for each item would be three more.
        let (lists, looks) = (with(refresh, "worktree list"), with(refresh, "%(push:"));
        assert_eq!(refresh.len(), lists + looks + 1, "{refresh:?}");
        assert!(lists >= 1, "{refresh:?}");
        assert!((looks..=looks + 2).contains(&lists), "{refresh:?}");
    }

    let begun = calls().len();
    commit("s-2", "two.txt", 2);
    board.wait_to_see("+54 -0");
    let calls = calls().split_off(begun);
    assert_eq!(with(&calls, "--numstat"), 1, "only S-2: {calls:?}");
}
