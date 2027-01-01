//! `plan` and `requirements`: sprint plans from JSON and requirements documents.

use std::fs;

use serde_json::Value;

use crate::common::{
    fake_herdr, herdr_scrum, path_with_git, scrum, scrum_json, scrum_json_with_fake,
    scrum_with_stdin, write_script,
};
use crate::screen::Screen;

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
    assert!(
        stderr.contains("S-99") && stderr.contains("not an item on the board"),
        "stderr: {stderr}"
    );

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(
        current["items"].as_array().expect("items").is_empty(),
        "failed plan must not add items"
    );
}

/// A dry run refuses a reused item that applying would refuse, in text and with `--json`, so a
/// plan that looks possible is not rejected only later.
#[test]
fn plan_dry_run_refuses_missing_done_and_cancelled_reuse() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("dry-reuse-project");
    fs::create_dir_all(&project).expect("project dir");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "done work", "--json"],
    );
    for status in ["ready", "in-progress", "review", "done"] {
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "move", "S-1", status, "--json"],
        );
    }
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "cancelled work", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-2", "cancelled", "--json"],
    );

    for key in ["S-99", "S-1", "S-2"] {
        fs::write(
            project.join("reuse.json"),
            format!(r#"{{"items":[{{"title":"reuse","existing_key":"{key}"}}]}}"#),
        )
        .expect("plan");
        for extra in [&[][..], &["--json"][..]] {
            let mut args = vec!["plan", "--from", "reuse.json", "--dry-run"];
            args.extend_from_slice(extra);
            let output = scrum(&state, &config, &project, &args);
            assert!(
                !output.status.success(),
                "{key} {extra:?} was accepted: {output:?}"
            );
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(key), "{key} {extra:?}: {stderr}");
            assert!(
                stderr.contains("not an item on the board")
                    || stderr.contains("cannot join a sprint"),
                "{key} {extra:?}: {stderr}"
            );
        }
    }
    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(current["sprint"].is_null(), "{current}");
}

/// A preview shows the points that the sprint will have after applying the plan: a reused item
/// keeps the points it has on the board, and a different number in the plan does not take
/// effect. The text, `--json` and applying agree.
#[test]
fn plan_preview_uses_the_board_points_of_reused_items() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("reuse-points-project");
    fs::create_dir_all(&project).expect("project dir");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "reused work", "--points", "5", "--json"],
    );
    let plan_path = project.join("plan.json");

    // The plan writes no points for the reused item: the preview shows the board's 5.
    fs::write(
        &plan_path,
        r#"{"items":[
            {"title":"fresh","points":2},
            {"title":"reused work","existing_key":"S-1"}
        ]}"#,
    )
    .expect("plan");
    let preview = scrum_json(
        &state,
        &config,
        &project,
        &["plan", "--from", "plan.json", "--dry-run", "--json"],
    );
    assert_eq!(preview["items"][0]["points"], 2);
    assert_eq!(preview["items"][1]["points"], 5);
    assert!(
        preview["items"][1].get("ignored_points").is_none(),
        "{preview}"
    );
    assert_eq!(preview["sprint"]["total_points"], 7);
    assert_eq!(preview["warnings"], serde_json::json!([]));

    let text = scrum(
        &state,
        &config,
        &project,
        &["plan", "--from", "plan.json", "--dry-run"],
    );
    assert!(text.status.success(), "{text:?}");
    let said = String::from_utf8(text.stdout).expect("utf-8");
    assert!(said.contains("items: 2  (7 points)"), "{said}");
    let reused_line = said
        .lines()
        .find(|line| line.contains("(reuse S-1)"))
        .expect("reused item line");
    assert!(reused_line.contains(" 5 "), "{reused_line}");
    assert!(!said.contains("warning:"), "{said}");

    // The plan writes another number: the board's 5 stays and the preview says so.
    fs::write(
        &plan_path,
        r#"{"items":[{"title":"reused work","existing_key":"S-1","points":2}]}"#,
    )
    .expect("plan");
    let preview = scrum_json(
        &state,
        &config,
        &project,
        &["plan", "--from", "plan.json", "--dry-run", "--json"],
    );
    assert_eq!(preview["items"][0]["points"], 5);
    assert_eq!(preview["items"][0]["ignored_points"], 2);
    assert_eq!(preview["sprint"]["total_points"], 5);
    let warning =
        "S-1 already has 5 points on the board; the 2 points in the plan do not take effect";
    assert_eq!(preview["warnings"], serde_json::json!([warning]));

    let text = scrum(
        &state,
        &config,
        &project,
        &["plan", "--from", "plan.json", "--dry-run"],
    );
    assert!(text.status.success(), "{text:?}");
    let said = String::from_utf8(text.stdout).expect("utf-8");
    assert!(said.contains("items: 1  (5 points)"), "{said}");
    let reused_line = said
        .lines()
        .find(|line| line.contains("(reuse S-1)"))
        .expect("reused item line");
    assert!(reused_line.contains(" 5 "), "{reused_line}");
    assert!(said.contains(&format!("warning: {warning}")), "{said}");

    // Applying keeps the board's 5, as the preview said.
    let applied = scrum_json(
        &state,
        &config,
        &project,
        &["plan", "--from", "plan.json", "--json"],
    );
    assert_eq!(applied["reused"][0]["points"], 5);
    assert_eq!(applied["warnings"], serde_json::json!([warning]));
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["points"], 5);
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

#[test]
fn plan_writes_and_shows_dependencies() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("deps-project");
    fs::create_dir_all(&project).expect("project dir");
    let existing = scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "Existing blocker", "--json"],
    );
    assert_eq!(existing["key"], "S-1");

    let plan = r##"{
      "goal": "ship dependencies",
      "days": 7,
      "requirements": "# Spec",
      "items": [
        {"title":"Write CSV","id":"csv","kind":"story","priority":1,"points":2},
        {"title":"Download","id":"button","priority":1,"points":1,"depends_on":["csv","S-1"]},
        {"title":"Send mail","priority":2,"points":3,"depends_on":["button"]}
      ]
    }"##;
    let plan_path = project.join("plan.json");
    fs::write(&plan_path, plan).expect("write plan");
    let plan_arg = plan_path.to_str().expect("path");

    let output = scrum(
        &state,
        &config,
        &project,
        &["plan", "--from", plan_arg, "--name", "deps", "--dry-run"],
    );
    assert!(output.status.success(), "{output:?}");
    let said = String::from_utf8(output.stdout).expect("utf-8");
    assert!(said.contains("id csv"), "{said}");
    assert!(said.contains("depends on csv, S-1"), "{said}");
    assert!(said.contains("depends on button"), "{said}");
    assert!(!project.join("docs").exists(), "the dry run writes nothing");

    let preview = scrum_json(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            plan_arg,
            "--name",
            "deps",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(preview["items"][0]["id"], "csv");
    assert_eq!(
        preview["items"][1]["depends_on"],
        serde_json::json!(["csv", "S-1"])
    );
    assert_eq!(
        preview["items"][2]["depends_on"],
        serde_json::json!(["button"])
    );
    assert!(preview["items"][0].get("depends_on").is_none());
    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(current["sprint"].is_null());

    let applied = scrum_json(
        &state,
        &config,
        &project,
        &["plan", "--from", plan_arg, "--name", "deps", "--json"],
    );
    let items = applied["items"].as_array().expect("items");
    assert_eq!(items.len(), 3);
    assert_eq!(items[0]["key"], "S-2");
    assert_eq!(items[1]["depends_on"], serde_json::json!(["S-2", "S-1"]));
    assert_eq!(items[2]["depends_on"], serde_json::json!(["S-3"]));
    assert!(items[0].get("depends_on").is_none());

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-3", "--json"],
    );
    assert_eq!(
        shown["dependencies"]["blocked_by"],
        serde_json::json!(["S-2", "S-1"])
    );
    let events = shown["events"].as_array().expect("events");
    for note in ["blocked by S-2", "blocked by S-1"] {
        assert!(
            events
                .iter()
                .any(|event| event["kind"] == "dependency_added" && event["note"] == note),
            "{events:?}"
        );
    }
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-4", "--json"],
    );
    assert_eq!(
        shown["dependencies"]["blocked_by"],
        serde_json::json!(["S-3"])
    );
}

#[test]
fn a_plan_with_bad_dependencies_writes_nothing_and_names_the_item() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("bad-deps-project");
    fs::create_dir_all(&project).expect("project dir");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "first", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "second", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "depend", "S-2", "--on", "S-1", "--json"],
    );
    let before = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    let plan_path = project.join("plan.json");

    let cases = [
        (
            r#"{"items":[{"title":"a","id":"csv"},{"title":"b","id":"csv"}]}"#,
            vec!["item 2", "already uses"],
        ),
        (
            r##"{"requirements":"# Spec","items":[{"title":"a","id":"a","depends_on":["ghost"]}]}"##,
            vec!["item 1", "ghost"],
        ),
        (
            r#"{"items":[{"title":"a","id":"a","depends_on":["a"]}]}"#,
            vec!["item 1", "itself"],
        ),
        (
            r#"{"items":[{"title":"a","id":"a","depends_on":["b"]},{"title":"b","id":"b","depends_on":["a"]}]}"#,
            vec!["item 2", "cycle"],
        ),
        (
            r#"{"items":[{"title":"again","existing_key":"S-1","depends_on":["S-2"]}]}"#,
            vec!["item 1", "cycle"],
        ),
    ];
    for (index, (plan, needles)) in cases.into_iter().enumerate() {
        fs::write(&plan_path, plan).expect("write plan");
        let name = format!("blocked-{index}");
        let output = scrum(
            &state,
            &config,
            &project,
            &[
                "plan",
                "--from",
                plan_path.to_str().expect("path"),
                "--name",
                &name,
            ],
        );
        assert!(
            !output.status.success(),
            "case {index} must fail: {output:?}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        for needle in needles {
            assert!(
                stderr.contains(needle),
                "case {index}: `{needle}` missing from {stderr}"
            );
        }
        let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
        assert!(current["sprint"].is_null(), "case {index}: {current}");
        let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
        assert_eq!(
            items.as_array().expect("items").len(),
            2,
            "case {index}: {items}"
        );
        assert!(!project.join("docs").exists(), "case {index}");
        let after = scrum_json(
            &state,
            &config,
            &project,
            &["item", "show", "S-1", "--json"],
        );
        assert_eq!(
            after["dependencies"], before["dependencies"],
            "case {index}: the dependencies stay as they were"
        );
    }
}

#[test]
fn a_plan_reusing_items_keeps_their_dependencies_and_adds_to_them() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("reuse-deps-project");
    fs::create_dir_all(&project).expect("project dir");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "old blocker", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "reused", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "depend", "S-2", "--on", "S-1", "--json"],
    );
    let plan_path = project.join("plan.json");
    fs::write(
        &plan_path,
        r#"{"items":[
            {"title":"Fresh source","id":"fresh","points":1},
            {"title":"Reuse me","existing_key":"S-2","depends_on":["fresh","S-1"]},
            {"title":"After reuse","depends_on":["S-2"]}
        ]}"#,
    )
    .expect("plan");

    let applied = scrum_json(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            plan_path.to_str().expect("path"),
            "--json",
        ],
    );
    assert_eq!(applied["items"][0]["key"], "S-3");
    assert_eq!(applied["items"][1]["key"], "S-4");
    assert_eq!(
        applied["reused"][0]["key"], "S-2",
        "the reused item is still S-2"
    );
    assert_eq!(
        applied["reused"][0]["depends_on"],
        serde_json::json!(["S-1", "S-3"])
    );

    let reused = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-2", "--json"],
    );
    assert_eq!(
        reused["dependencies"]["blocked_by"],
        serde_json::json!(["S-1", "S-3"]),
        "the old dependency stays and the new one is added"
    );
    assert_eq!(reused["dependencies"]["blocks"], serde_json::json!(["S-4"]));
    let after = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-4", "--json"],
    );
    assert_eq!(
        after["dependencies"]["blocked_by"],
        serde_json::json!(["S-2"])
    );
}

#[test]
fn a_plan_without_the_new_fields_keeps_its_output() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("plain-plan-project");
    fs::create_dir_all(&project).expect("project dir");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "blocker", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "reused", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "depend", "S-2", "--on", "S-1", "--json"],
    );
    let plan_path = project.join("plan.json");
    fs::write(
        &plan_path,
        r#"{"items":[{"title":"fresh","points":1},{"title":"reuse","existing_key":"S-2"}]}"#,
    )
    .expect("plan");
    let plan_arg = plan_path.to_str().expect("path");

    let text = scrum(
        &state,
        &config,
        &project,
        &["plan", "--from", plan_arg, "--dry-run"],
    );
    assert!(text.status.success(), "{text:?}");
    let said = String::from_utf8(text.stdout).expect("utf-8");
    assert!(!said.contains("depends on"), "{said}");
    assert!(!said.contains("  id "), "{said}");

    let preview = scrum_json(
        &state,
        &config,
        &project,
        &["plan", "--from", plan_arg, "--dry-run", "--json"],
    );
    for item in preview["items"].as_array().expect("items") {
        assert!(item.get("id").is_none(), "{item}");
        assert!(item.get("depends_on").is_none(), "{item}");
    }

    let applied = scrum_json(
        &state,
        &config,
        &project,
        &["plan", "--from", plan_arg, "--json"],
    );
    for item in applied["items"].as_array().expect("items") {
        assert!(item.get("depends_on").is_none(), "{item}");
    }
    for item in applied["reused"].as_array().expect("reused") {
        assert!(
            item.get("depends_on").is_none(),
            "a reused item with an existing dependency gains no new field: {item}"
        );
    }
    let reused = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-2", "--json"],
    );
    assert_eq!(
        reused["dependencies"]["blocked_by"],
        serde_json::json!(["S-1"])
    );
}

#[test]
fn a_plan_with_dependencies_matches_item_depend() {
    let temp = tempfile::tempdir().expect("tempdir");
    let run = |name: &str, plan: &str, extra: &[&[&str]]| {
        let state = temp.path().join(format!("{name}-state"));
        let config = temp.path().join(format!("{name}-config"));
        let project = temp.path().join(name);
        fs::create_dir_all(&project).expect("project dir");
        fs::write(project.join("plan.json"), plan).expect("plan");
        let applied = scrum_json(
            &state,
            &config,
            &project,
            &["plan", "--from", "plan.json", "--json"],
        );
        for args in extra {
            scrum_json(&state, &config, &project, args);
        }
        let shown = scrum_json(
            &state,
            &config,
            &project,
            &["item", "show", "S-2", "--json"],
        );
        let events: Vec<_> = shown["events"]
            .as_array()
            .expect("events")
            .iter()
            .filter(|event| {
                event["kind"]
                    .as_str()
                    .is_some_and(|kind| kind.starts_with("dependency"))
            })
            .map(|event| serde_json::json!({"kind": event["kind"], "note": event["note"]}))
            .collect();
        (
            applied["items"].as_array().expect("items").len(),
            shown["dependencies"].clone(),
            events,
        )
    };
    let planned = run(
        "planned",
        r#"{"items":[{"title":"first","id":"first"},{"title":"second","depends_on":["first"]}]}"#,
        &[],
    );
    let manual = run(
        "manual",
        r#"{"items":[{"title":"first"},{"title":"second"}]}"#,
        &[&["item", "depend", "S-2", "--on", "S-1", "--json"]],
    );
    assert_eq!(planned, manual);
    assert_eq!(planned.1["blocked_by"], serde_json::json!(["S-1"]));
}

#[test]
fn a_plan_dry_run_checks_the_sprint_name_like_applying_it() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("plan-project");
    fs::create_dir_all(&project).expect("project dir");
    scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s1", "--days", "7", "--json"],
    );
    scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);
    fs::write(project.join("plan.json"), r#"{"items":[{"title":"work"}]}"#).expect("plan");

    for extra in [&[][..], &["--json"][..]] {
        let mut args = vec!["plan", "--from", "plan.json", "--name", "s1", "--dry-run"];
        args.extend_from_slice(extra);
        let output = scrum(&state, &config, &project, &args);
        assert!(!output.status.success(), "{args:?} accepted: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("already exists"), "{args:?}: {stderr}");
    }

    for name in ["   ", " s1 "] {
        let output = scrum(
            &state,
            &config,
            &project,
            &["plan", "--from", "plan.json", "--name", name, "--dry-run"],
        );
        assert!(
            !output.status.success(),
            "name {name:?} accepted: {output:?}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        let expected = if name.trim().is_empty() {
            "must not be empty"
        } else {
            "already exists"
        };
        assert!(stderr.contains(expected), "name {name:?}: {stderr}");
    }

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(current["sprint"].is_null(), "{current}");
    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    assert!(items.as_array().expect("items").is_empty(), "{items}");
}

/// A dry run refuses reuse keys that applying the plan would refuse.
#[test]
fn a_plan_dry_run_refuses_reuse_keys_that_applying_refuses() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("plan-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "backlog item", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "done item", "--json"],
    );
    for status in ["ready", "in-progress", "review", "done"] {
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "move", "S-2", status, "--json"],
        );
    }
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "cancelled item", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-3", "cancelled", "--json"],
    );

    let check = |key: &str, expected: &str| {
        fs::write(
            project.join("plan.json"),
            format!(r#"{{"items":[{{"title":"reuse","existing_key":"{key}"}}]}}"#),
        )
        .expect("plan");
        for extra in [&[][..], &["--json"][..]] {
            let mut args = vec!["plan", "--from", "plan.json", "--name", "dry", "--dry-run"];
            args.extend_from_slice(extra);
            let output = scrum(&state, &config, &project, &args);
            assert!(
                !output.status.success(),
                "{key}: dry run accepted: {output:?}"
            );
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(expected), "{key}: {stderr}");
        }
    };
    check("S-99", "not an item on the board");
    check("S-2", "Done and cannot join a sprint");
    check("S-3", "Cancelled and cannot join a sprint");

    fs::write(
        project.join("plan.json"),
        r#"{"items":[{"title":"reuse","existing_key":"S-1"}]}"#,
    )
    .expect("plan");
    let preview = scrum_json(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            "plan.json",
            "--name",
            "dry",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(preview["items"][0]["existing_key"], "S-1");

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(current["sprint"].is_null(), "{current}");
}

/// A Codex turn that fails after creating its thread must not make the next turn start a new
/// conversation, which would forget what the human had asked before.
#[test]
fn a_codex_planner_turn_that_did_not_answer_still_keeps_its_thread() {
    let root = tempfile::tempdir().expect("tempdir");
    let path = |name: &str| root.path().join(name);
    let (project, state, config) = (path("project"), path("state"), path("config"));
    let (bin, codex_home) = (path("bin"), path("codex-home"));
    for dir in [&project, &state, &config, &bin, &codex_home] {
        fs::create_dir_all(dir).expect("dir");
    }
    fs::write(
        config.join("config.toml"),
        "[sprint_planner]\nbackend = \"codex\"\ntimeout_secs = 5\n",
    )
    .expect("config");
    let (herdr, herdr_log) = fake_herdr(root.path());
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &herdr_log,
        None,
        &["item", "new", "first", "--json"],
    );

    let log = path("codex.log");
    let marker = path("answered-once");
    let sessions = codex_home.join("sessions/2026/01/01");
    let rollout = sessions.join("rollout-test.jsonl");
    write_script(
        bin.join("codex"),
        format!(
            "#!/bin/sh\n\
             printf 'TURN\\n' >> '{log}'\n\
             for arg in \"$@\"; do printf '%s\\n' \"$arg\" >> '{log}'; done\n\
             printf 'TURN-END\\n' >> '{log}'\n\
             if [ -f '{marker}' ]; then printf 'answer'; exit 0; fi\n\
             mkdir -p '{sessions}'\n\
             printf '{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"thread-1\",\"cwd\":\"%s\"}}}}\\n' \
             \"$(pwd -P)\" > '{rollout}'\n\
             : > '{marker}'\n\
             echo 'no answer' >&2\n\
             exit 1\n",
            log = log.display(),
            marker = marker.display(),
            sessions = sessions.display(),
            rollout = rollout.display(),
        ),
    );
    let path = format!(
        "{}:{}",
        bin.display(),
        path_with_git(&std::env::var("PATH").unwrap_or_default())
    );
    let mut command = herdr_scrum();
    command
        .arg("board")
        .current_dir(&project)
        .env("HERDR_PLUGIN_STATE_DIR", &state)
        .env("HERDR_PLUGIN_CONFIG_DIR", &config)
        .env("HERDR_BIN_PATH", &herdr)
        .env("FAKE_HERDR_LOG", &herdr_log)
        .env("CODEX_HOME", &codex_home)
        .env("PATH", path)
        .env_remove("HERDR_PANE_ID")
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .env_remove("NO_COLOR");
    let mut screen = Screen::show(command, root.path());
    screen.wait_to_see("▸ S-1");
    screen.send("G");
    screen.wait_to_see("describe requirements");
    screen.send("\x1b[200~Add a login page\x1b[201~");
    screen.wait_to_see("> Add a login page_");
    screen.send("\r");
    screen.wait_until("the first planner error", |shown| {
        shown.contains("planner error")
    });
    screen.send("\x1b[200~and a logout page\x1b[201~");
    screen.wait_to_see("> and a logout page_");
    screen.send("\r");
    screen.wait_until("the second planner turn", |_| {
        fs::read_to_string(&log)
            .map(|text| text.lines().filter(|line| *line == "TURN-END").count() >= 2)
            .unwrap_or(false)
    });

    let written = fs::read_to_string(&log).expect("the log of codex");
    let arguments: Vec<&str> = written.lines().collect();
    assert!(
        arguments.contains(&"resume"),
        "the second turn must resume the thread, not begin a new one: {written}"
    );
    assert!(arguments.contains(&"thread-1"), "{written}");
}
