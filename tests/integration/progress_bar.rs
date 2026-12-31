//! The bar that says how far an item has come, on its card on a real board, and what the
//! details and `item show` say about that.

use std::collections::BTreeSet;
use std::fs;

use serde_json::{Value, json};

use crate::common::*;
use crate::screen::{Screen, complete_frames};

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
        String::from_utf8(output.stdout).expect("UTF-8")
    };
    // The line and the field of `item show` about the stages in Review.
    let told = || {
        let text = run(&["item", "show", "S-1"]);
        let line = text.lines().find_map(|it| it.strip_prefix("  stage:"));
        let shown = run(&["item", "show", "S-1", "--json"]);
        let shown: Value = serde_json::from_str(&shown).expect("JSON");
        let line = line.map(|it| it.trim().to_string());
        (line, shown.get("stages").cloned())
    };
    let stages = |done: u32, next: &str, label: &str| {
        let line = format!("{done}/2 · next: {label}");
        let field = json!({ "done": done, "total": 2, "next": next });
        (Some(line), Some(field))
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
    let mut board = Screen::show(command, root.path());
    // As far to the right as the title. The borders of the columns have the same character.
    let empty = format!("    {}", "─".repeat(8));
    board.wait_until("an empty bar", |shown| shown.contains(&empty));
    run(&["item", "steps", "S-1", "3/5"]);
    board.wait_to_see("─ 3/5");
    assert_eq!(told(), (None, None));

    run(&["item", "move", "S-1", "review"]);
    board.wait_to_see("─ 0/2");
    assert_eq!(told(), stages(0, "checks", "checks"));
    run(&["item", "check", "S-1"]);
    board.wait_to_see("─ 1/2");
    assert_eq!(told(), stages(1, "acceptance", "acceptance and merge"));
    commit("two.txt");
    board.wait_to_see("─ 0/2");
    assert_eq!(told(), stages(0, "checks", "checks"));
    // The details have the same line. From the Backlog, Review is the fourth column to the right.
    board.send("llll\r");
    board.wait_to_see("0/2 · next: checks");

    run(&["item", "move", "S-1", "in-progress"]);
    assert_eq!(told(), (None, None));
}

/// The colours that `output` has for `symbol`, such as `38;5;215` for one of the terminal's palette
/// and `38;2;255;166;87` for one that is given as RGB. The cells of a frame that have the same
/// colour as the one before do not name it again.
pub fn colors_of(symbol: char, output: &str) -> BTreeSet<String> {
    let mut color = String::new();
    let mut colors = BTreeSet::new();
    // What comes before the first sequence is the rest of another one.
    for sequence in output.split("\x1b[").skip(1) {
        let Some(end) = sequence.find(|it: char| it.is_ascii_alphabetic()) else {
            continue;
        };
        let (numbers, text) = sequence.split_at(end);
        if text.starts_with('m') {
            let length = match numbers.get(..5) {
                Some("38;2;") => 5,
                Some("38;5;") => 3,
                _ => 0,
            };
            if length > 0 {
                let numbers: Vec<_> = numbers.split(';').take(length).collect();
                color = numbers.join(";");
            } else if matches!(numbers, "0" | "39") {
                color.clear();
            }
        }
        if text.contains(symbol) {
            colors.insert(color.clone());
        }
    }
    colors
}

/// GNU Screen passes on the `COLORTERM` of the terminal around it, but does not understand colours
/// that are given as RGB. There the light has to do with those of the palette.
#[test]
fn the_light_has_colours_that_the_terminal_understands() {
    let root = tempfile::tempdir().expect("tempdir");
    let path = |name: &str| root.path().join(name);
    let (state, project) = (path("state"), path("project"));
    let (herdr, log) = fake_herdr(root.path());
    fs::create_dir(&project).expect("project");
    let config_of = |theme: &str| path(&format!("config-{theme}"));
    for theme in ["dark", "light"] {
        write_config(&config_of(theme), &format!("[ui]\ntheme = \"{theme}\"\n"));
    }
    for args in [
        &["item", "new", "a", "--priority", "2"][..],
        &["item", "move", "S-1", "ready"],
        &["item", "move", "S-1", "in-progress"],
        &["item", "link", "S-1", "--pane", "w1:p5", "--agent", "dev"],
        &["item", "steps", "S-1", "3/6"],
    ] {
        let config = config_of("dark");
        let output = scrum_with_fake(&state, &config, &project, &herdr, &log, None, args);
        assert!(output.status.success(), "{args:?}: {output:?}");
    }
    list_agent(&log, "dev", "w1:p5", "working");

    let truecolor = ("COLORTERM", "truecolor");
    let screen = ("TERM", "screen.xterm-256color");
    let around = [truecolor, ("TERM", "xterm-256color")];
    let inside = [truecolor, screen, ("STY", "4711.ttys001.mac")];
    let cases = [
        ("dark", &around[..], "38;2;"),
        ("dark", &inside, "38;5;"),
        ("light", &inside, "38;5;"),
    ];
    // All of them at the same time, as each has to be watched for a while.
    let boards = cases.map(|(theme, variables, expected)| {
        let mut command = herdr_scrum();
        command
            .arg("board")
            .current_dir(&project)
            .env("HERDR_PLUGIN_STATE_DIR", &state)
            .env("HERDR_PLUGIN_CONFIG_DIR", config_of(theme))
            .env("HERDR_BIN_PATH", &herdr)
            .env("FAKE_HERDR_LOG", &log);
        // Those of whoever runs the tests.
        for name in ["NO_COLOR", "STY", "TMUX", "HERDR_PANE_ID"] {
            command.env_remove(name);
        }
        command.env_remove("HERDR_PLUGIN_CONTEXT_JSON");
        command.envs(variables.iter().copied());
        let what = format!("{theme}, {variables:?}");
        (what, Screen::show(command, root.path()), expected)
    });
    for (what, board, expected) in &boards {
        board.wait_to_see("─ 3/6");
        board.wait_to_see("working");
        // From here on, only the light changes the bar. The borders have the same character, but
        // are not drawn again.
        let before = complete_frames(&board.output()).len();
        let colors = || ['━', '─'].map(|it| colors_of(it, &board.output()[before..]));
        // The bar without the light, and at least two steps of that.
        let is_lit = || colors().iter().all(|it| it.len() >= 3);
        wait_until(&format!("the light, {what}"), is_lit);
        let colors = colors();
        let is_expected = |color: &String| color.starts_with(expected);
        let is_right = colors.iter().flatten().all(is_expected);
        assert!(is_right, "{what}: {colors:?}");
    }
}
