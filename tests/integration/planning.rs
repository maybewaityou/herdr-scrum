//! `plan` and `requirements`: sprint plans from JSON and requirements documents.

use std::fs;

use serde_json::Value;

use crate::common::{scrum, scrum_json, scrum_with_stdin};

const PLAN_JSON: &str = r#"{
  "goal": "ship the plan command",
  "days": 7,
  "items": [
    {
      "title": "add plan command",
      "kind": "story",
      "priority": 1,
      "points": 3,
      "labels": ["cli"],
      "description": "agent-friendly planning",
      "acceptance": "herdr-scrum plan --from works"
    },
    {
      "title": "document the workflow",
      "kind": "task",
      "priority": 2,
      "points": 2
    }
  ]
}"#;

#[test]
fn plan_previews_then_creates_a_sprint_with_items_and_requirements() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("plan-project");
    fs::create_dir_all(&project).expect("project dir");

    let plan_path = project.join("plan.json");
    fs::write(&plan_path, PLAN_JSON).expect("write plan");
    let doc_path = project.join("requirements.md");
    fs::write(&doc_path, "# Requirements\n\nAgents can plan sprints.\n").expect("write doc");
    let plan_arg = plan_path.to_str().expect("path");
    let doc_arg = doc_path.to_str().expect("path");

    let preview = scrum_json(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            plan_arg,
            "--doc",
            doc_arg,
            "--name",
            "sprint-plan",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["sprint"]["name"], "sprint-plan");
    assert_eq!(preview["sprint"]["days"], 7);
    assert_eq!(preview["sprint"]["item_count"], 2);
    assert_eq!(preview["sprint"]["total_points"], 5);
    assert_eq!(
        preview["requirements_path"],
        "docs/requirements/sprint-plan.md"
    );
    assert!(!project.join("docs/requirements/sprint-plan.md").exists());

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(current["sprint"].is_null());

    let applied = scrum_json(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            plan_arg,
            "--doc",
            doc_arg,
            "--name",
            "sprint-plan",
            "--json",
        ],
    );
    assert_eq!(applied["sprint"]["name"], "sprint-plan");
    assert_eq!(applied["items"].as_array().expect("items").len(), 2);
    assert_eq!(applied["items"][0]["key"], "S-1");
    assert_eq!(applied["items"][1]["key"], "S-2");
    assert_eq!(
        applied["requirements_path"],
        "docs/requirements/sprint-plan.md"
    );

    let document =
        fs::read_to_string(project.join("docs/requirements/sprint-plan.md")).expect("read doc");
    assert!(document.contains("Agents can plan sprints."), "{document}");

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert_eq!(current["sprint"]["name"], "sprint-plan");
    assert_eq!(current["items"].as_array().expect("items").len(), 2);

    let again = scrum(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            plan_arg,
            "--name",
            "sprint-second",
            "--dry-run",
            "--json",
        ],
    );
    assert!(!again.status.success(), "active sprint should be rejected");
    assert!(
        String::from_utf8_lossy(&again.stderr).contains("is active"),
        "stderr={}",
        String::from_utf8_lossy(&again.stderr)
    );
}

#[test]
fn plan_reads_from_stdin_and_rejects_ambiguous_documents() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("stdin-project");
    fs::create_dir_all(&project).expect("project dir");

    let output = scrum_with_stdin(
        &state,
        &config,
        &project,
        &["plan", "--from", "-", "--dry-run", "--json"],
        r#"{"items":[{"title":"stdin item","points":1}]}"#,
    );
    assert!(
        output.status.success(),
        "stdin plan failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let preview: Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["items"][0]["title"], "stdin item");

    let plan_with_doc = project.join("inline.json");
    fs::write(
        &plan_with_doc,
        r##"{"requirements":"# Inline","items":[{"title":"one"}]}"##,
    )
    .expect("write plan");
    let doc_path = project.join("extra.md");
    fs::write(&doc_path, "# Extra\n").expect("write doc");

    let output = scrum(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            plan_with_doc.to_str().expect("path"),
            "--doc",
            doc_path.to_str().expect("path"),
            "--dry-run",
        ],
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("already contains"),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn requirements_lists_and_shows_saved_documents() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    let requirements = project.join("docs/requirements");
    fs::create_dir_all(&requirements).expect("requirements dir");
    fs::write(requirements.join("sprint-2026-12-10.md"), "# Spec A\n").expect("spec a");
    fs::write(requirements.join("sprint-2026-12-11.md"), "# Spec B\n").expect("spec b");
    fs::write(requirements.join("notes.txt"), "ignored\n").expect("txt");
    fs::create_dir_all(requirements.join("subdir")).expect("subdir");

    let listed = scrum_json(
        &state,
        &config,
        &project,
        &["requirements", "list", "--json"],
    );
    let names: Vec<&str> = listed["requirements"]
        .as_array()
        .expect("array")
        .iter()
        .map(|doc| doc["name"].as_str().expect("name"))
        .collect();
    assert_eq!(names, vec!["sprint-2026-12-10", "sprint-2026-12-11"]);

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["requirements", "show", "sprint-2026-12-10", "--json"],
    );
    assert_eq!(shown["content"], "# Spec A\n");

    // Traversal and unknown names fail.
    let missing = scrum(
        &state,
        &config,
        &project,
        &["requirements", "show", "../secret"],
    );
    assert!(!missing.status.success());
}

#[test]
fn m7_plan_links_the_requirements_document_to_the_sprint() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::write(project.join("plan.json"), PLAN_JSON).expect("plan file");
    fs::write(project.join("spec.md"), "# Spec\n\n- do it\n").expect("spec file");

    let planned = scrum_json(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            "plan.json",
            "--doc",
            "spec.md",
            "--name",
            "spec-sprint",
            "--json",
        ],
    );
    assert_eq!(
        planned["sprint"]["requirements_path"],
        "docs/requirements/spec-sprint.md"
    );
    assert_eq!(
        planned["requirements_path"],
        "docs/requirements/spec-sprint.md"
    );
    assert!(
        project.join("docs/requirements/spec-sprint.md").is_file(),
        "requirements document should be written"
    );

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert_eq!(
        current["sprint"]["requirements_path"],
        "docs/requirements/spec-sprint.md"
    );

    let listed = scrum_json(
        &state,
        &config,
        &project,
        &["requirements", "list", "--json"],
    );
    let docs = listed["requirements"]
        .as_array()
        .expect("requirements array");
    let linked = docs
        .iter()
        .find(|doc| doc["name"] == "spec-sprint")
        .expect("linked document");
    assert_eq!(linked["linked"], true);
    assert_eq!(linked["sprint"], "spec-sprint");

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["requirements", "show", "spec-sprint", "--json"],
    );
    assert_eq!(shown["content"], "# Spec\n\n- do it\n");
    assert_eq!(shown["linked"], true);
    assert_eq!(shown["sprint"], "spec-sprint");
}

/// Adding items to a sprint changes neither what it is for nor when it ends, and the preview does
/// not say otherwise.
#[test]
fn a_plan_that_is_appended_leaves_the_goal_and_the_dates_as_they_are() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let run = |args: &[&str]| scrum_json(&state, &config, &project, args);
    run(&[
        "sprint", "start", "--goal", "ship it", "--days", "5", "--json",
    ]);
    let plan = r#"{"goal":"another one","days":9,"items":[{"title":"work"}]}"#;
    fs::write(project.join("plan.json"), plan).expect("plan");

    let append = ["plan", "--from", "plan.json", "--mode", "append", "--json"];
    let preview = run(&[&append[..], &["--dry-run"]].concat());
    assert_eq!(preview["sprint"]["goal"], "ship it");
    assert_eq!(preview["sprint"]["days"], 5);
    let applied = run(&append);
    assert_eq!(applied["sprint"]["goal"], "ship it");
}

#[test]
fn m7_plan_appends_and_reuses_backlog_items() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "orphan work", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint", "start", "--name", "active", "--days", "7", "--json",
        ],
    );
    fs::write(
        project.join("append.json"),
        r#"{"goal":"append","days":7,"items":[
            {"title":"reuse it","existing_key":"S-1"},
            {"title":"new work","kind":"task","points":2}
        ]}"#,
    )
    .expect("plan");

    let preview = scrum_json(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            "append.json",
            "--mode",
            "append",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(preview["mode"], "append");
    assert_eq!(preview["items"][0]["existing_key"], "S-1");
    assert_eq!(preview["sprint"]["name"], "active");

    let result = scrum_json(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            "append.json",
            "--mode",
            "append",
            "--json",
        ],
    );
    assert_eq!(result["mode"], "append");
    assert_eq!(result["sprint"]["name"], "active");
    assert_eq!(result["items"].as_array().expect("new items").len(), 1);
    assert_eq!(result["reused"][0]["key"], "S-1");
    assert_eq!(result["reused"][0]["sprint_id"], result["sprint"]["id"]);

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert_eq!(current["sprint"]["name"], "active");
    let keys: Vec<&str> = current["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["key"].as_str().expect("key"))
        .collect();
    assert!(keys.contains(&"S-1"), "items: {keys:?}");
    assert_eq!(keys.len(), 2);

    let mixed = scrum(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            "append.json",
            "--mode",
            "append",
            "--name",
            "other",
        ],
    );
    assert!(!mixed.status.success(), "append must reject --name");
}

#[test]
fn m7_plan_rejects_unknown_reuse_keys() {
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
            "sprint", "start", "--name", "active", "--days", "7", "--json",
        ],
    );
    fs::write(
        project.join("bad.json"),
        r#"{"items":[{"title":"ghost","existing_key":"S-99"}]}"#,
    )
    .expect("plan");

    let output = scrum(
        &state,
        &config,
        &project,
        &["plan", "--from", "bad.json", "--mode", "append", "--json"],
    );
    assert!(!output.status.success(), "unknown key must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not found"), "stderr: {stderr}");

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(
        current["items"].as_array().expect("items").is_empty(),
        "failed plan must not add items"
    );
}

#[test]
fn m7_plan_new_sprint_reuses_backlog_items() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "orphan work", "--json"],
    );
    fs::write(
        project.join("plan.json"),
        r#"{"goal":"reuse","items":[{"title":"reuse it","existing_key":"S-1"}]}"#,
    )
    .expect("plan");

    let result = scrum_json(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            "plan.json",
            "--name",
            "new-sprint",
            "--json",
        ],
    );
    assert_eq!(result["mode"], "new");
    assert_eq!(result["sprint"]["name"], "new-sprint");
    assert_eq!(result["items"].as_array().expect("new items").len(), 0);
    assert_eq!(result["reused"][0]["key"], "S-1");
    assert_eq!(result["reused"][0]["sprint_id"], result["sprint"]["id"]);
}

#[test]
fn planner_plans_can_pull_improvements_and_mark_goal_items() {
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
            "item",
            "new",
            "Pair on reviews",
            "--kind",
            "improvement",
            "--json",
        ],
    );
    let plan = temp.path().join("plan.json");
    fs::write(
        &plan,
        r#"{"goal":"ship","days":7,"items":[
            {"title":"Login","goal_item":true},
            {"title":"reuse","existing_key":"S-1","goal_item":true}
        ]}"#,
    )
    .expect("plan");
    let applied = scrum_json(
        &state,
        &config,
        &project,
        &["plan", "--from", plan.to_str().unwrap(), "--json"],
    );
    assert_eq!(applied["items"][0]["goal_item"], true);
    assert_eq!(applied["reused"][0]["goal_item"], true);
    assert_eq!(applied["reused"][0]["kind"], "improvement");
}

#[test]
fn a_plan_that_cannot_mark_a_goal_item_or_link_its_document_leaves_nothing_behind() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "Reuse me", "--json"],
    );
    let database = rusqlite::Connection::open(state.join("scrum.db")).expect("database");
    database
        .execute_batch(
            "CREATE TRIGGER refuse_goal BEFORE UPDATE OF goal_item ON item
             BEGIN SELECT RAISE(ABORT, 'goal refused'); END",
        )
        .expect("trigger");
    let plan = project.join("plan.json");
    fs::write(
        &plan,
        r##"{"goal":"ship","days":7,"requirements":"# Spec","items":[
            {"title":"Fresh"},
            {"title":"Reuse me","existing_key":"S-1","goal_item":true}
        ]}"##,
    )
    .expect("plan");
    let document = project.join("docs/requirements/blocked.md");
    let args = [
        "plan",
        "--from",
        plan.to_str().unwrap(),
        "--name",
        "blocked",
        "--json",
    ];

    let output = scrum(&state, &config, &project, &args);
    assert!(!output.status.success(), "the goal mark is refused");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("goal refused"), "stderr: {stderr}");
    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(current["sprint"].is_null());
    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    let items = items.as_array().expect("items");
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["goal_item"], false);
    assert!(!document.exists(), "the document is removed again");
    assert!(
        !project.join("docs/requirements").exists(),
        "the directory made for it is removed again"
    );
    assert!(
        !project.join("docs").exists(),
        "the directory made for it is removed again"
    );

    database
        .execute_batch("DROP TRIGGER refuse_goal")
        .expect("drop trigger");
    fs::create_dir_all(project.join("docs/requirements")).expect("existing requirements dir");
    database
        .execute_batch(
            "CREATE TRIGGER refuse_link BEFORE UPDATE OF requirements_path ON sprint
             BEGIN SELECT RAISE(ABORT, 'link refused'); END",
        )
        .expect("trigger");
    let output = scrum(&state, &config, &project, &args);
    assert!(!output.status.success(), "the document link is refused");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("link refused"), "stderr: {stderr}");
    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(current["sprint"].is_null());
    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    let items = items.as_array().expect("items");
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["goal_item"], false, "the goal mark is rolled back");
    assert!(!document.exists(), "the document is removed again");
    assert!(
        project.join("docs/requirements").is_dir(),
        "a directory that was there before stays"
    );
}
