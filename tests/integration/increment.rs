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
fn sprint_review_without_a_tag_reports_tag_as_null() {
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

    let review = scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "review", "--print", "--json"],
    );
    assert!(
        review.as_object().expect("object").contains_key("tag"),
        "tag is always present: {review}"
    );
    assert!(review["tag"].is_null(), "{review}");
}

#[test]
fn the_increment_tag_lands_on_the_boards_base_branch() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    git_init(&project);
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

/// A regular document whose name leaves no room for the temporary file beside it, so that
/// writing it fails before it is replaced.
fn old_document_without_room(temp: &tempfile::TempDir, contents: &[u8]) -> PathBuf {
    let path = temp.path().join(format!("{}.md", "a".repeat(246)));
    fs::write(&path, contents).expect("old document");
    path
}

fn sprint_column(state: &std::path::Path, column: &str) -> Option<String> {
    let database = rusqlite::Connection::open(state.join("scrum.db")).expect("database");
    database
        .query_row(
            &format!("SELECT {column} FROM sprint WHERE name = 's1'"),
            [],
            |row| row.get(0),
        )
        .expect("sprint column")
}

#[test]
fn a_failed_retro_write_changes_neither_the_board_nor_the_document() {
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
    scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);
    let notes = temp.path().join("notes.md");
    fs::write(
        &notes,
        "## What went well\n\n- calm\n\n## What to improve\n\n- slow\n\n\
         ## Action items\n\n- [x] Write more tests\n",
    )
    .expect("notes");

    let old = old_document_without_room(&temp, b"old retrospective\n");
    let failed = scrum(
        &state,
        &config,
        &project,
        &[
            "retro",
            "write",
            "--sprint",
            "s1",
            "--from",
            notes.to_str().unwrap(),
            "--out",
            old.to_str().unwrap(),
            "--force",
        ],
    );
    assert!(!failed.status.success(), "{failed:?}");
    assert_eq!(
        fs::read(&old).expect("old document"),
        b"old retrospective\n",
        "the old document stays byte for byte"
    );
    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    assert!(items.as_array().unwrap().is_empty(), "{items}");
    assert_eq!(sprint_column(&state, "retro_held_at"), None);

    // Retrying writes the action once, and writing again does not add it twice.
    let path = project.join("retro.md");
    let args = [
        "retro",
        "write",
        "--sprint",
        "s1",
        "--from",
        notes.to_str().unwrap(),
        "--out",
        path.to_str().unwrap(),
        "--force",
        "--json",
    ];
    let written = scrum_json(&state, &config, &project, &args);
    assert_eq!(written["actions"].as_array().unwrap().len(), 1, "{written}");
    let again = scrum_json(&state, &config, &project, &args);
    assert!(again["actions"].as_array().unwrap().is_empty(), "{again}");
    let actions = scrum_json(&state, &config, &project, &["retro", "actions", "--json"]);
    assert_eq!(actions.as_array().unwrap().len(), 1, "{actions}");
    assert_eq!(actions[0]["key"], "S-1");
    assert_eq!(actions[0]["title"], "Write more tests");
    let document = fs::read_to_string(&path).expect("retro document");
    assert!(
        document.contains("- [ ] S-1 Write more tests — Backlog"),
        "{document}"
    );
    assert!(sprint_column(&state, "retro_held_at").is_some());
}

#[test]
fn a_failed_review_write_changes_neither_the_board_nor_the_document() {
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

    let old = old_document_without_room(&temp, b"old review\n");
    let failed = scrum(
        &state,
        &config,
        &project,
        &[
            "sprint",
            "review",
            "--sprint",
            "s1",
            "--feedback",
            "Better search",
            "--out",
            old.to_str().unwrap(),
            "--force",
        ],
    );
    assert!(!failed.status.success(), "{failed:?}");
    assert_eq!(
        fs::read(&old).expect("old document"),
        b"old review\n",
        "the old document stays byte for byte"
    );
    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    assert!(items.as_array().unwrap().is_empty(), "{items}");
    assert_eq!(sprint_column(&state, "review_held_at"), None);

    // Retrying writes the feedback once, and writing again does not add it twice.
    let path = project.join("review.md");
    let args = [
        "sprint",
        "review",
        "--sprint",
        "s1",
        "--feedback",
        "Better search",
        "--out",
        path.to_str().unwrap(),
        "--force",
        "--json",
    ];
    let written = scrum_json(&state, &config, &project, &args);
    assert_eq!(
        written["created_feedback"].as_array().unwrap().len(),
        1,
        "{written}"
    );
    let again = scrum_json(&state, &config, &project, &args);
    assert!(
        again["created_feedback"].as_array().unwrap().is_empty(),
        "{again}"
    );
    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    let feedback: Vec<&Value> = items
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["external_ref"] == "review:s1")
        .collect();
    assert_eq!(feedback.len(), 1, "{items}");
    assert_eq!(feedback[0]["key"], "S-1");
    assert_eq!(feedback[0]["title"], "Better search");
    let document = fs::read_to_string(&path).expect("review document");
    assert!(document.contains("Better search"), "{document}");
    assert!(sprint_column(&state, "review_held_at").is_some());
}

#[test]
fn retro_write_leaves_no_document_when_the_board_cannot_be_written() {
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
    scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);
    let notes = temp.path().join("notes.md");
    fs::write(
        &notes,
        "## What went well\n\n- calm\n\n## What to improve\n\n- slow\n\n\
         ## Action items\n\n- [x] Write more tests\n",
    )
    .expect("notes");

    let database = rusqlite::Connection::open(state.join("scrum.db")).expect("database");
    database
        .execute_batch(
            "CREATE TRIGGER refuse_action BEFORE INSERT ON item
             WHEN NEW.title = 'Write more tests'
             BEGIN SELECT RAISE(ABORT, 'action refused'); END",
        )
        .expect("trigger");
    let new = temp.path().join("new-retro.md");
    let failed = scrum(
        &state,
        &config,
        &project,
        &[
            "retro",
            "write",
            "--sprint",
            "s1",
            "--from",
            notes.to_str().unwrap(),
            "--out",
            new.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(!failed.status.success(), "{failed:?}");
    assert!(!new.exists(), "the new document is not left behind");
    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    assert!(items.as_array().unwrap().is_empty(), "{items}");
    assert_eq!(sprint_column(&state, "retro_held_at"), None);

    // The event itself is refused as well, after the item was written in its transaction.
    database
        .execute_batch(
            "DROP TRIGGER refuse_action;
             CREATE TRIGGER refuse_held BEFORE UPDATE OF retro_held_at ON sprint
             BEGIN SELECT RAISE(ABORT, 'held refused'); END",
        )
        .expect("trigger");
    let old = project.join("docs/retro/s1.md");
    fs::create_dir_all(old.parent().unwrap()).expect("docs");
    fs::write(&old, b"old retrospective\n").expect("old document");
    let failed = scrum(
        &state,
        &config,
        &project,
        &[
            "retro",
            "write",
            "--sprint",
            "s1",
            "--from",
            notes.to_str().unwrap(),
            "--force",
            "--json",
        ],
    );
    assert!(!failed.status.success(), "{failed:?}");
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains("held refused"), "stderr: {stderr}");
    assert_eq!(
        fs::read(&old).expect("old document"),
        b"old retrospective\n",
        "the old document stays byte for byte"
    );
    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    assert!(items.as_array().unwrap().is_empty(), "{items}");
    assert_eq!(sprint_column(&state, "retro_held_at"), None);
}

#[test]
fn sprint_review_leaves_no_document_when_the_board_cannot_be_written() {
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

    let database = rusqlite::Connection::open(state.join("scrum.db")).expect("database");
    database
        .execute_batch(
            "CREATE TRIGGER refuse_feedback BEFORE INSERT ON item
             WHEN NEW.external_ref LIKE 'review:%'
             BEGIN SELECT RAISE(ABORT, 'feedback refused'); END",
        )
        .expect("trigger");
    let new = temp.path().join("new-review.md");
    let failed = scrum(
        &state,
        &config,
        &project,
        &[
            "sprint",
            "review",
            "--sprint",
            "s1",
            "--feedback",
            "Better search",
            "--out",
            new.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(!failed.status.success(), "{failed:?}");
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains("feedback refused"), "stderr: {stderr}");
    assert!(!new.exists(), "the new document is not left behind");
    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    assert!(items.as_array().unwrap().is_empty(), "{items}");
    assert_eq!(sprint_column(&state, "review_held_at"), None);

    // The event itself is refused as well, after the feedback was written in its transaction.
    database
        .execute_batch(
            "DROP TRIGGER refuse_feedback;
             CREATE TRIGGER refuse_held BEFORE UPDATE OF review_held_at ON sprint
             BEGIN SELECT RAISE(ABORT, 'held refused'); END",
        )
        .expect("trigger");
    let old = project.join("docs/review/s1.md");
    fs::create_dir_all(old.parent().unwrap()).expect("docs");
    fs::write(&old, b"old review\n").expect("old document");
    let failed = scrum(
        &state,
        &config,
        &project,
        &[
            "sprint",
            "review",
            "--sprint",
            "s1",
            "--feedback",
            "Better search",
            "--force",
            "--json",
        ],
    );
    assert!(!failed.status.success(), "{failed:?}");
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains("held refused"), "stderr: {stderr}");
    assert_eq!(
        fs::read(&old).expect("old document"),
        b"old review\n",
        "the old document stays byte for byte"
    );
    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    assert!(items.as_array().unwrap().is_empty(), "{items}");
    assert_eq!(sprint_column(&state, "review_held_at"), None);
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
    write_config(&config, &planner);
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

/// Acceptance criteria are usually written as a Markdown list, so they start with a dash.
#[test]
fn a_retrospective_action_takes_criteria_that_start_with_a_dash() {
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
        &[
            "retro",
            "add-action",
            "Write smaller PRs",
            "--accept",
            "- a pull request stays under 300 lines",
            "--json",
        ],
    );
    assert_eq!(action["kind"], "improvement");
    assert_eq!(
        action["acceptance"],
        "- a pull request stays under 300 lines"
    );
}

#[test]
fn a_failed_retro_document_write_does_not_need_to_undo_the_board() {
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
    scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);
    let notes = temp.path().join("notes.md");
    fs::write(
        &notes,
        "## What went well\n\n- calm\n\n## Action items\n\n- [x] Write more tests\n",
    )
    .expect("notes");
    let old = old_document_without_room(&temp, b"old retrospective\n");
    // Any attempt to take back what a failed write recorded would fail as well.
    rusqlite::Connection::open(state.join("scrum.db"))
        .expect("database")
        .execute_batch(
            "CREATE TRIGGER refuse_undo BEFORE DELETE ON item
             BEGIN SELECT RAISE(ABORT, 'undo refused'); END",
        )
        .expect("trigger");

    let failed = scrum(
        &state,
        &config,
        &project,
        &[
            "retro",
            "write",
            "--sprint",
            "s1",
            "--from",
            notes.to_str().unwrap(),
            "--out",
            old.to_str().unwrap(),
            "--force",
        ],
    );
    assert!(!failed.status.success(), "{failed:?}");
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(
        !stderr.contains("undo refused"),
        "undoing was not needed: {stderr}"
    );
    assert_eq!(
        fs::read(&old).expect("old document"),
        b"old retrospective\n"
    );
    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    assert!(items.as_array().unwrap().is_empty(), "{items}");
    assert_eq!(sprint_column(&state, "retro_held_at"), None);
}

#[test]
fn a_failed_undo_of_a_retro_write_reports_both_reasons_and_what_stays() {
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
    scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);
    let notes = temp.path().join("notes.md");
    fs::write(&notes, "## Action items\n\n- [x] Write more tests\n").expect("notes");
    // Writing the document fails after the board was changed, and taking that back fails too.
    let path = temp.path().join("retro-dir");
    fs::create_dir(&path).expect("directory");
    rusqlite::Connection::open(state.join("scrum.db"))
        .expect("database")
        .execute_batch(
            "CREATE TRIGGER refuse_undo BEFORE DELETE ON item
             WHEN OLD.external_ref LIKE 'retro:%'
             BEGIN SELECT RAISE(ABORT, 'undo refused'); END",
        )
        .expect("trigger");

    let failed = scrum(
        &state,
        &config,
        &project,
        &[
            "retro",
            "write",
            "--sprint",
            "s1",
            "--from",
            notes.to_str().unwrap(),
            "--out",
            path.to_str().unwrap(),
            "--force",
        ],
    );
    assert!(!failed.status.success(), "{failed:?}");
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains("write"), "stderr: {stderr}");
    assert!(stderr.contains("os error"), "the write failed: {stderr}");
    assert!(stderr.contains("undo refused"), "stderr: {stderr}");
    assert!(stderr.contains("S-1"), "leftover item key: {stderr}");
    assert!(
        stderr.contains("Write more tests"),
        "leftover item title: {stderr}"
    );
    assert!(
        stderr.contains("Retrospective of sprint s1"),
        "leftover held record: {stderr}"
    );
    assert!(stderr.contains("recorded as held"), "stderr: {stderr}");
    assert!(stderr.contains("Product Backlog"), "stderr: {stderr}");

    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    let items = items.as_array().unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["key"], "S-1");
    assert_eq!(items[0]["title"], "Write more tests");
    assert!(sprint_column(&state, "retro_held_at").is_some());
    assert!(path.is_dir());
}

#[test]
fn a_failed_undo_of_a_sprint_review_write_reports_both_reasons_and_what_stays() {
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
    let path = temp.path().join("review-dir");
    fs::create_dir(&path).expect("directory");
    rusqlite::Connection::open(state.join("scrum.db"))
        .expect("database")
        .execute_batch(
            "CREATE TRIGGER refuse_undo BEFORE DELETE ON item
             WHEN OLD.external_ref LIKE 'review:%'
             BEGIN SELECT RAISE(ABORT, 'undo refused'); END",
        )
        .expect("trigger");

    let failed = scrum(
        &state,
        &config,
        &project,
        &[
            "sprint",
            "review",
            "--sprint",
            "s1",
            "--feedback",
            "Better search",
            "--out",
            path.to_str().unwrap(),
            "--force",
        ],
    );
    assert!(!failed.status.success(), "{failed:?}");
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains("write"), "stderr: {stderr}");
    assert!(stderr.contains("os error"), "the write failed: {stderr}");
    assert!(stderr.contains("undo refused"), "stderr: {stderr}");
    assert!(stderr.contains("S-1"), "leftover item key: {stderr}");
    assert!(
        stderr.contains("Better search"),
        "leftover item title: {stderr}"
    );
    assert!(
        stderr.contains("Sprint Review of sprint s1"),
        "leftover held record: {stderr}"
    );
    assert!(stderr.contains("recorded as held"), "stderr: {stderr}");
    assert!(stderr.contains("Product Backlog"), "stderr: {stderr}");

    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    let items = items.as_array().unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["key"], "S-1");
    assert_eq!(items[0]["title"], "Better search");
    assert_eq!(items[0]["external_ref"], "review:s1");
    assert!(sprint_column(&state, "review_held_at").is_some());
    assert!(path.is_dir());
}
