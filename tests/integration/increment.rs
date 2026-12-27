//! Sprint Review, the Increment and the retrospective loop.

use std::fs;
use std::path::PathBuf;

use serde_json::Value;

use crate::common::{fake_planner, git, git_init, scrum, scrum_json, walk_to_review, write_config};

#[test]
fn m7_retro_write_generates_a_template() {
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
            "retro",
            "--days",
            "7",
            "--capacity",
            "20",
            "--json",
        ],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "done-work", "--points", "5", "--json"],
    );
    for status in ["ready", "in-progress", "review", "done"] {
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "move", "S-1", status, "--json"],
        );
    }
    scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);

    let written = scrum_json(
        &state,
        &config,
        &project,
        &["retro", "write", "--sprint", "retro", "--json"],
    );
    let path = PathBuf::from(written["path"].as_str().expect("path"));
    assert!(
        path.is_file(),
        "retro file should exist: {}",
        path.display()
    );
    let content = fs::read_to_string(&path).expect("read retro");
    assert!(content.contains("# Retrospective · retro"));
    assert!(content.contains("- Capacity: 20 points"));
    assert!(content.contains("- Velocity: 5 points"));
    assert!(content.contains("S-1 done-work (5 pts)"));
    assert!(content.contains("## What went well"));
    assert!(content.contains("## Action items"));

    let again = scrum(
        &state,
        &config,
        &project,
        &["retro", "write", "--sprint", "retro"],
    );
    assert!(
        !again.status.success(),
        "existing file must not be overwritten"
    );
    let stderr = String::from_utf8_lossy(&again.stderr);
    assert!(stderr.contains("already exists"), "stderr: {stderr}");

    let forced = scrum_json(
        &state,
        &config,
        &project,
        &["retro", "write", "--sprint", "retro", "--force", "--json"],
    );
    assert_eq!(forced["sprint"]["name"], "retro");

    let custom = scrum_json(
        &state,
        &config,
        &project,
        &[
            "retro",
            "write",
            "--sprint",
            "retro",
            "--out",
            "custom-retro.md",
            "--json",
        ],
    );
    let custom_path = PathBuf::from(custom["path"].as_str().expect("path"));
    let custom_path = if custom_path.is_absolute() {
        custom_path
    } else {
        project.join(custom_path)
    };
    assert!(custom_path.is_file(), "custom retro should exist");
}

#[test]
fn sprint_review_writes_the_increment_and_turns_feedback_into_backlog_items() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    write_config(
        &config,
        "[dod]\nitems = [{ text = \"built\", check = \"test -f built\" }]\n",
    );
    scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint", "start", "--name", "s1", "--goal", "ship it", "--json",
        ],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "shipped", "--points", "3", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "broken", "--points", "2", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "open", "--json"],
    );
    walk_to_review(&state, &config, &project, "S-1");
    walk_to_review(&state, &config, &project, "S-2");
    fs::write(project.join("built"), "").expect("marker");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "done", "--json"],
    );
    fs::remove_file(project.join("built")).expect("rm");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-2", "done", "--json"],
    );

    let review = scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint",
            "review",
            "--feedback",
            "Export to CSV",
            "--feedback",
            "Faster search",
            "--json",
        ],
    );
    assert_eq!(review["increment"].as_array().unwrap().len(), 1);
    assert_eq!(review["increment"][0]["key"], "S-1");
    assert_eq!(review["increment_points"], 3);
    assert_eq!(review["excluded"][0]["key"], "S-2");
    assert_eq!(review["unfinished"][0]["key"], "S-3");
    assert_eq!(review["feedback"].as_array().unwrap().len(), 2);
    let path = review["path"].as_str().expect("path");
    assert!(path.ends_with("docs/review/s1.md"), "{path}");
    let doc = fs::read_to_string(path).expect("review doc");
    assert!(doc.contains("## Increment"), "{doc}");
    assert!(doc.contains("## Not in the Increment"), "{doc}");
    assert!(doc.contains("Export to CSV"), "{doc}");

    let backlog = scrum_json(
        &state,
        &config,
        &project,
        &["item", "list", "--sprint", "backlog", "--json"],
    );
    let feedback: Vec<&Value> = backlog
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["external_ref"] == "review:s1")
        .collect();
    assert_eq!(feedback.len(), 2);

    // A second run does not overwrite the document without --force.
    let again = scrum(&state, &config, &project, &["sprint", "review"]);
    assert!(String::from_utf8_lossy(&again.stdout).contains("--force"));
}

#[test]
fn closing_a_sprint_can_tag_the_increment() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    git_init(&project);
    // herdr-scrum makes the tag itself, so the repository needs an identity:
    // CI machines have none configured, and git refuses to tag without one.
    git(&project, &["config", "user.name", "t"]);
    git(&project, &["config", "user.email", "t@example.com"]);
    fs::write(project.join("README"), "hi").expect("file");
    git(&project, &["add", "README"]);
    git(&project, &["commit", "-q", "-m", "init"]);
    write_config(&config, "[sprint_review]\ntag = true\n");

    scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint", "start", "--name", "s 1", "--goal", "tag me", "--json",
        ],
    );
    let closed = scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);
    assert_eq!(closed["tag"], "sprint/s-1");
    let tags = git(&project, &["tag", "--list"]);
    assert!(tags.contains("sprint/s-1"), "{tags}");

    let review = scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "review", "--print", "--json"],
    );
    assert_eq!(review["tag"], "sprint/s-1");
}

#[test]
fn the_increment_tag_lands_on_the_boards_base_branch() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    git_init(&project);
    git(&project, &["config", "user.name", "t"]);
    git(&project, &["config", "user.email", "t@example.com"]);
    git(
        &project,
        &["commit", "-q", "--allow-empty", "-m", "released"],
    );
    git(&project, &["branch", "develop"]);
    git(
        &project,
        &["commit", "-q", "--allow-empty", "-m", "not released"],
    );
    write_config(
        &config,
        "[sprint_review]\ntag = true\n[boards.demo-project.worktree]\nbase_branch = \"develop\"\n",
    );

    scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s1", "--json"],
    );
    scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);

    assert_eq!(
        git(&project, &["rev-parse", "sprint/s1^{commit}"]),
        git(&project, &["rev-parse", "develop"])
    );
}

#[test]
fn retro_actions_become_improvements_and_carry_into_the_next_retro() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s1", "--json"],
    );
    let action = scrum_json(
        &state,
        &config,
        &project,
        &["retro", "add-action", "Write smaller PRs", "--json"],
    );
    assert_eq!(action["kind"], "improvement");
    assert_eq!(action["external_ref"], "retro:s1");
    assert!(action["sprint_id"].is_null());
    scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);

    let open = scrum_json(&state, &config, &project, &["retro", "actions", "--json"]);
    assert_eq!(open.as_array().unwrap().len(), 1);

    scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s2", "--json"],
    );
    let retro_path = temp.path().join("s2.md");
    let output = scrum(
        &state,
        &config,
        &project,
        &["retro", "write", "--out", retro_path.to_str().unwrap()],
    );
    assert!(output.status.success(), "{output:?}");
    let retro = fs::read_to_string(&retro_path).expect("retro");
    assert!(
        retro.contains("Open action items from earlier retrospectives"),
        "{retro}"
    );
    assert!(
        retro.contains("Write smaller PRs — Backlog (from s1)"),
        "{retro}"
    );

    // Finishing the improvement closes the loop.
    let key = action["key"].as_str().unwrap();
    for status in ["ready", "in-progress", "review", "done"] {
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "move", key, status, "--json"],
        );
    }
    let open = scrum_json(&state, &config, &project, &["retro", "actions", "--json"]);
    assert!(open.as_array().unwrap().is_empty());
    let all = scrum_json(
        &state,
        &config,
        &project,
        &["retro", "actions", "--all", "--json"],
    );
    assert_eq!(all.as_array().unwrap().len(), 1);
}

#[test]
fn a_drafted_retro_is_written_only_after_the_human_edited_it() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo");
    fs::create_dir_all(&project).expect("project dir");
    git_init(&project);
    let planner = fake_planner(
        temp.path(),
        r#"Here it is: {"went_well": ["S-1 shipped"], "to_improve": ["Slow reviews"],
            "actions": ["Smaller items", "Review daily"]}"#,
    );
    write_config(
        &config,
        &format!(
            "[sprint_planner]\ncommand = \"{}\"\nargs = [\"--fake\"]\n",
            planner.display()
        ),
    );
    let run = |args: &[&str]| scrum(&state, &config, &project, args);
    let json = |args: &[&str]| scrum_json(&state, &config, &project, args);
    let document = project.join("docs/retro/s1.md");
    json(&["sprint", "start", "--name", "s1", "--days", "7", "--json"]);

    // Without a terminal the draft is only printed.
    let drafted = json(&["retro", "write", "--draft", "--json"]);
    assert_eq!(drafted["written"], false);
    assert_eq!(drafted["draft"]["went_well"], "- S-1 shipped");
    assert_eq!(drafted["draft"]["actions"][0]["selected"], false);
    let printed = run(&["retro", "write", "--draft"]);
    assert!(printed.status.success(), "{printed:?}");
    let draft = String::from_utf8(printed.stdout).expect("utf-8");
    assert_eq!(drafted["markdown"], draft.as_str());
    assert!(!document.exists());
    let current = json(&["sprint", "current", "--json"]);
    assert!(current["sprint"]["retro_held_at"].is_null(), "{current}");
    let actions = json(&["retro", "actions", "--json"]);
    assert_eq!(actions.as_array().unwrap().len(), 0, "{actions}");

    // The human picks one action and rewords an observation.
    let notes = draft
        .replace("- [ ] Review daily", "- [x] Review daily")
        .replace("Slow reviews", "Reviews waited two days");
    let notes_file = temp.path().join("notes.md");
    fs::write(&notes_file, notes).expect("notes");
    let from = ["retro", "write", "--from", notes_file.to_str().unwrap()];
    let written = json(&[&from[..], &["--json"]].concat());
    assert_eq!(written["written"], true);
    assert_eq!(written["actions"].as_array().unwrap().len(), 1);
    let actions = json(&["retro", "actions", "--json"]);
    assert_eq!(actions.as_array().unwrap().len(), 1, "{actions}");
    assert_eq!(actions[0]["title"], "Review daily");
    assert_eq!(actions[0]["external_ref"], "retro:s1");
    let text = fs::read_to_string(&document).expect("document");
    assert!(text.contains("- Reviews waited two days\n"), "{text}");
    assert!(text.contains("Review daily — Backlog\n"), "{text}");
    assert!(text.contains("\n- Smaller items\n"), "{text}");
    let current = json(&["sprint", "current", "--json"]);
    assert!(current["sprint"]["retro_held_at"].is_string(), "{current}");

    // A second time nothing changes, neither the document nor the backlog.
    let again = run(&from);
    assert!(!again.status.success(), "{again:?}");
    assert!(String::from_utf8_lossy(&again.stderr).contains("already exists"));
    assert_eq!(fs::read_to_string(&document).unwrap(), text);
    let actions = json(&["retro", "actions", "--json"]);
    assert_eq!(actions.as_array().unwrap().len(), 1, "{actions}");
}
