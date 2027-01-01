//! The Product Goal, the Definition of Ready, refinement and estimation.

use std::fs;

use crate::common::{fake_planner, scrum, scrum_json, write_config, write_script};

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
fn a_blank_product_goal_names_the_product_goal_not_a_title() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    let output = scrum(&state, &config, &project, &["boards", "goal", "set", "   "]);
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Product Goal"), "{stderr}");
    assert!(!stderr.contains("title"), "{stderr}");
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
             {planner}"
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

/// The hint of `item refine` says to save the JSON and pass it back with `--from FILE --apply`.
#[test]
fn a_saved_refinement_json_can_be_applied_and_an_empty_one_is_refused() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let planner = fake_planner(
        temp.path(),
        r#"{"acceptance":"- exports a CSV","points":5,"split":[{"title":"Writer"}]}"#,
    );
    write_config(&config, &planner);
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "Export data", "--json"],
    );

    let preview = scrum(
        &state,
        &config,
        &project,
        &["item", "refine", "S-1", "--json"],
    );
    assert!(preview.status.success(), "{preview:?}");
    let file = temp.path().join("refinement.json");
    fs::write(&file, &preview.stdout).expect("save the printed refinement");
    let file = file.to_str().expect("UTF-8");
    let applied = scrum_json(
        &state,
        &config,
        &project,
        &["item", "refine", "S-1", "--from", file, "--apply", "--json"],
    );
    assert_eq!(applied["applied"], true);
    assert_eq!(applied["item"]["points"], 5);
    assert_eq!(applied["item"]["acceptance"], "- exports a CSV");
    assert_eq!(applied["children"][0]["title"], "Writer");

    // A refinement with nothing in it fails instead of writing nothing and saying it worked.
    let empty = temp.path().join("empty.json");
    fs::write(&empty, r#"{"key":"S-1","applied":false,"refinement":{}}"#).expect("empty");
    let empty = empty.to_str().expect("UTF-8");
    let refused = scrum(
        &state,
        &config,
        &project,
        &["item", "refine", "S-1", "--from", empty, "--apply"],
    );
    assert!(!refused.status.success(), "{refused:?}");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("empty"), "{stderr}");
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["points"], 5);
}

/// The planner takes minutes, and others go on working on the board.
#[test]
fn a_refinement_keeps_what_has_changed_while_the_planner_was_at_work() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (state, config) = (temp.path().join("state"), temp.path().join("config"));
    let project = temp.path().join("demo");
    fs::create_dir(&project).expect("project dir");
    let reply = r#"{"acceptance":"- exports a CSV","points":13,"split":[{"title":"Writer"}]}"#;
    write_config(&config, &fake_planner(temp.path(), reply));
    let run = |args: &[&str]| scrum_json(&state, &config, &project, &[args, &["--json"]].concat());
    run(&["item", "new", "Export data", "--priority", "3"]);
    let meanwhile = |args: &str| {
        let program = env!("CARGO_BIN_EXE_herdr-scrum");
        let reply = temp.path().join("fake-planner-reply.json");
        let script = format!(
            "#!/bin/sh\n'{program}' item edit S-1 {args} > /dev/null || exit 9\ncat '{}'\n",
            reply.display()
        );
        write_script(temp.path().join("fake-planner"), script);
    };

    meanwhile("--accept '- asks first'");
    let refine = ["item", "refine", "S-1", "--apply"];
    let refused = scrum(&state, &config, &project, &refine);
    assert!(!refused.status.success(), "{refused:?}");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    for part in [
        "S-1 was not refined, and nothing was written\n",
        "changed on the board in the meantime: acceptance\n",
    ] {
        assert!(stderr.contains(part), "{part}: {stderr}");
    }
    let item = run(&["item", "show", "S-1"])["item"].clone();
    assert_eq!(item["acceptance"], "- asks first");
    assert!(item["points"].is_null(), "{item}");
    assert_eq!(run(&["item", "list"]).as_array().unwrap().len(), 1);

    // The next one is about the criteria that are there now.
    meanwhile("--title 'Export all data' --priority 1");
    let applied = run(&refine);
    let item = &applied["item"];
    assert_eq!(item["title"], "Export all data");
    assert_eq!(item["priority"], 1);
    assert_eq!(item["acceptance"], "- exports a CSV");
    assert_eq!(item["points"], 13);
    assert_eq!(applied["children"][0]["priority"], 1);
}

#[test]
fn item_estimate_collects_independent_estimates() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let planner = fake_planner(temp.path(), r#"{"points":5,"rationale":"medium"}"#);
    write_config(&config, &planner);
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
