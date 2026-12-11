//! The Product Goal, the Definition of Ready, refinement and estimation.

use std::fs;

use crate::common::{fake_planner, scrum, scrum_json, write_config};

#[test]
fn product_goal_has_one_active_goal_and_keeps_history() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    let goal = scrum_json(
        &state,
        &config,
        &project,
        &["boards", "goal", "set", "Fastest notes app", "--json"],
    );
    assert_eq!(goal["state"], "active");
    let second = scrum(
        &state,
        &config,
        &project,
        &["boards", "goal", "set", "Other"],
    );
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stderr).contains("achieved or abandoned"));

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
    assert_eq!(review["product_goal"], "Fastest notes app");

    let achieved = scrum_json(
        &state,
        &config,
        &project,
        &[
            "boards",
            "goal",
            "achieve",
            "--note",
            "shipped v1",
            "--json",
        ],
    );
    assert_eq!(achieved["state"], "achieved");
    scrum_json(
        &state,
        &config,
        &project,
        &["boards", "goal", "set", "Sync everywhere", "--json"],
    );
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["boards", "goal", "show", "--json"],
    );
    assert_eq!(shown["active"]["text"], "Sync everywhere");
    assert_eq!(shown["history"][0]["text"], "Fastest notes app");
    assert_eq!(shown["history"][0]["note"], "shipped v1");

    // Product Goals survive a backup round trip.
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "keep me", "--json"],
    );
    let backup = temp.path().join("backup.json");
    scrum(
        &state,
        &config,
        &project,
        &["backup", "--out", backup.to_str().unwrap()],
    );
    let restored = scrum(
        &state,
        &config,
        &project,
        &[
            "restore",
            "--from",
            backup.to_str().unwrap(),
            "--as-slug",
            "copy",
        ],
    );
    assert!(restored.status.success(), "{restored:?}");
    let copy = scrum_json(
        &state,
        &config,
        &project,
        &["--board", "copy", "boards", "goal", "show", "--json"],
    );
    assert_eq!(copy["active"]["text"], "Sync everywhere");
}

#[test]
fn definition_of_ready_gates_backlog_to_ready_and_refine_fixes_it() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let planner = fake_planner(
        temp.path(),
        r#"{"acceptance":"- exports a CSV\n- includes headers","points":13,
            "split":[{"title":"CSV writer","points":5},{"title":"Export button","kind":"story","points":3}],
            "notes":"split to fit the sprint"}"#,
    );
    write_config(
        &config,
        &format!(
            "[dor]\nrequire_acceptance = true\nrequire_points = true\nenforce = \"block\"\n\
             [sprint_planner]\ncommand = \"{}\"\nargs = [\"--fake\"]\n",
            planner.display()
        ),
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "Export data", "--json"],
    );

    let refused = scrum(&state, &config, &project, &["item", "move", "S-1", "ready"]);
    assert!(!refused.status.success(), "{refused:?}");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("no acceptance criteria"), "{stderr}");
    assert!(stderr.contains("item refine S-1"), "{stderr}");

    let not_ready = scrum_json(
        &state,
        &config,
        &project,
        &["item", "list", "--not-ready", "--json"],
    );
    assert_eq!(not_ready.as_array().unwrap().len(), 1);
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["dor"]["ready"], false);

    // Without --apply and without a terminal nothing is written.
    let preview = scrum_json(
        &state,
        &config,
        &project,
        &["item", "refine", "S-1", "--json"],
    );
    assert_eq!(preview["applied"], false);
    assert_eq!(preview["refinement"]["points"], 13);
    let unchanged = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert!(unchanged["item"]["acceptance"].is_null());

    let applied = scrum_json(
        &state,
        &config,
        &project,
        &["item", "refine", "S-1", "--apply", "--json"],
    );
    assert_eq!(applied["applied"], true);
    assert_eq!(applied["item"]["points"], 13);
    assert_eq!(applied["children"].as_array().unwrap().len(), 2);
    assert_eq!(applied["children"][1]["kind"], "story");
    let child = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-2", "--json"],
    );
    assert_eq!(child["hierarchy"]["parent"], "S-1");

    let ready = scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );
    assert_eq!(ready["status"], "ready");

    // A hand-written refinement can be applied without a planner.
    let file = temp.path().join("refine.json");
    fs::write(&file, r#"{"acceptance":"- done","points":2}"#).expect("file");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "Tiny", "--json"],
    );
    let from_file = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "refine",
            "S-4",
            "--from",
            file.to_str().unwrap(),
            "--apply",
            "--json",
        ],
    );
    assert_eq!(from_file["item"]["points"], 2);
}

#[test]
fn item_estimate_collects_independent_estimates() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let planner = fake_planner(temp.path(), r#"{"points":5,"rationale":"medium"}"#);
    write_config(
        &config,
        &format!(
            "[sprint_planner]\ncommand = \"{}\"\nargs = [\"--fake\"]\n",
            planner.display()
        ),
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "Estimate me", "--json"],
    );
    let estimates = scrum_json(
        &state,
        &config,
        &project,
        &["item", "estimate", "S-1", "--runs", "3", "--json"],
    );
    assert_eq!(estimates["estimates"].as_array().unwrap().len(), 3);
    assert_eq!(estimates["spread"]["median"], 5);
    assert_eq!(estimates["spread"]["diverges"], false);
    // Estimating never writes the points.
    assert!(estimates["current_points"].is_null());
}
