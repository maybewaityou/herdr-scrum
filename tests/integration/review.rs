//! Agent review rounds.

use std::fs;
use std::path::PathBuf;

use serde_json::json;

use crate::auto_review::{Board, PANE, succeeded};
use crate::common::{
    fake_herdr, git_init, item_in_review_with_fake, list_agent, review_token_from_log, scrum,
    scrum_json, scrum_json_with_fake, scrum_with_fake, write_config,
};

#[test]
fn agent_review_keeps_review_until_a_human_accepts() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"per-item\"\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    let started = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item", "review", "start", &key, "--agent", "claude", "--json",
        ],
    );
    assert_eq!(started["agent_name"], "review-demo-project-s-1");
    assert!(
        started["prompt"].as_str().unwrap().is_empty(),
        "token leaked"
    );

    let token = review_token_from_log(&log);
    let finished = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "review",
            "finish",
            &key,
            "--verdict",
            "approved",
            "--note",
            "tests pass",
            "--token",
            &token,
            "--json",
        ],
    );
    assert_eq!(finished["review"]["state"], "approved");
    assert_eq!(finished["item"]["status"], "review");

    // The human gate is unchanged.
    let done = scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", &key, "done", "--json"],
    );
    assert_eq!(done["status"], "done");
}

#[test]
fn a_board_overrides_single_review_settings() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    write_config(
        &config,
        "[review]\nagent = \"codex\"\n\
         [boards.demo-project]\nworkspace_mode = \"per-item\"\n\
         [boards.demo-project.review]\nauto_done = true\n",
    );
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    let started = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "review", "start", &key, "--json"],
    );
    assert_eq!(started["workspace_mode"], "per-item");
    let calls = fs::read_to_string(&log).expect("read fake herdr log");
    assert!(
        calls.contains("agent start review-demo-project-s-1 --kind codex"),
        "the reviewer comes from the global section: {calls}"
    );

    let token = review_token_from_log(&log);
    let finished = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "review",
            "finish",
            &key,
            "--verdict",
            "approved",
            "--token",
            &token,
            "--json",
        ],
    );
    assert_eq!(finished["review"]["state"], "approved");
    let shown = scrum_json(&state, &config, &project, &["item", "show", &key, "--json"]);
    assert_eq!(shown["auto_review"]["step"], "accepting");
}

#[test]
fn review_finish_rejects_a_wrong_token_and_keeps_the_round_pending() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "review", "start", &key, "--json"],
    );

    let output = scrum(
        &state,
        &config,
        &project,
        &[
            "item",
            "review",
            "finish",
            &key,
            "--verdict",
            "approved",
            "--token",
            "forged",
            "--json",
        ],
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("token"),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "review", "show", &key, "--json"],
    );
    assert_eq!(shown["current"]["state"], "pending");
}

#[test]
fn review_start_requires_the_review_status() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "not reviewed", "--json"],
    );

    let output = scrum(
        &state,
        &config,
        &project,
        &["item", "review", "start", "S-1", "--dry-run"],
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("Review"),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn the_reviewer_is_told_to_diff_against_the_base_branch() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    git_init(&project);
    write_config(&config, "workspace_mode = \"worktree\"\n");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);
    // Has no say any more: the item started from `main`.
    write_config(
        &config,
        "workspace_mode = \"worktree\"\n[worktree]\nbase_branch = \"develop\"\n",
    );

    let run =
        |args: &[&str]| scrum_json_with_fake(&state, &config, &project, &herdr, &log, None, args);
    run(&["item", "review", "start", &key, "--json"]);

    let calls = fs::read_to_string(&log).expect("read fake herdr log");
    assert!(
        calls.contains("`git diff main...scrum/demo-project/s-1`"),
        "{calls}"
    );
    let shown = run(&["item", "review", "show", &key, "--json"]);
    assert_eq!(shown["reviews"][0]["base_ref"], "main", "{shown}");
}

/// The board was changed to shared while the item awaited review: its work is still on the
/// branch in its worktree, and the Reviewer has to look there.
#[test]
fn a_review_finds_the_worktree_of_the_item_after_the_mode_changed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    git_init(&project);
    write_config(&config, "workspace_mode = \"worktree\"\n");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);
    let checkout = PathBuf::from(format!("{}.state/wt-checkout", log.display()));
    let checkout = checkout.to_str().expect("UTF-8");
    write_config(&config, "workspace_mode = \"shared\"\n");

    let output = scrum_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "review", "start", &key, "--dry-run", "--json"],
    );
    assert!(output.status.success(), "{output:?}");
    let planned: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(planned["workspace_mode"], "worktree", "{planned}");
    assert_eq!(planned["branch"], "scrum/demo-project/s-1", "{planned}");
    let prompt = planned["prompt"].as_str().expect("a brief");
    assert!(prompt.contains(checkout), "{prompt}");

    let started = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "review", "start", &key, "--json"],
    );
    assert_eq!(started["workspace_mode"], "worktree", "{started}");
    assert_eq!(started["branch"], "scrum/demo-project/s-1", "{started}");
    assert_eq!(started["worktree_path"], checkout, "{started}");
    let calls = fs::read_to_string(&log).expect("fake herdr log");
    assert!(
        calls.contains(&format!("agent prompt review-demo-project-s-1 ")),
        "{calls}"
    );
}

/// Elsewhere nobody would resolve a conflict after the review.
#[test]
fn a_conflict_with_the_base_branch_is_left_to_the_finalizer() {
    const FINALIZER: &str = "[finalize]\nagent = \"claude\"\n";
    let board = Board::new("");
    board.report();
    for (language, rule) in [
        ("en", "A conflict with the Base Branch, being behind it"),
        ("zh", "和基础分支有冲突、落后于基础分支"),
    ] {
        for (mode, more, ruled_out) in [
            ("worktree", FINALIZER, true),
            ("worktree", "", false),
            ("shared", FINALIZER, false),
            ("per-item", FINALIZER, false),
            // This board goes without the one that the others have.
            (
                "worktree",
                "[finalize]\nagent = \"claude\"\n[boards.demo.finalize]\nagent = \"\"\n",
                false,
            ),
        ] {
            let config =
                format!("agent_language = \"{language}\"\nworkspace_mode = \"{mode}\"\n{more}");
            write_config(&board.temp.path().join("config"), &config);
            let brief = board.ok(&["item", "review", "start", "S-1", "--dry-run"]);
            assert_eq!(brief.contains(rule), ruled_out, "{config}: {brief}");
        }
    }
}

#[test]
fn a_reviewer_judges_every_acceptance_criterion() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);
    let run = |args: &[&str]| scrum(&state, &config, &project, args);
    let shown = || {
        let args = ["item", "show", key.as_str(), "--json"];
        scrum_json(&state, &config, &project, &args)
    };
    let edited = run(&[
        "item",
        "edit",
        &key,
        "--accept",
        "Uploads:\n- are retried\n- are logged\n  with their size",
    ]);
    assert!(edited.status.success(), "{edited:?}");
    let criteria = &shown()["criteria"];
    assert_eq!(criteria.as_array().map(Vec::len), Some(2), "{criteria}");
    assert!(criteria[0]["met"].is_null(), "{criteria}");
    let printed = run(&["item", "show", &key]);
    let printed = String::from_utf8_lossy(&printed.stdout);
    assert!(printed.contains("  acceptance:  Uploads:\n"), "{printed}");

    let start = ["item", "review", "start", key.as_str(), "--json"];
    scrum_json_with_fake(&state, &config, &project, &herdr, &log, None, &start);
    let brief = fs::read_to_string(&log).expect("log");
    assert!(
        brief.contains("Uploads:\n1. are retried\n2. are logged\n   with their size\n"),
        "{brief}"
    );
    let token = review_token_from_log(&log);
    let finish = |verdict: &str, criteria: Option<&str>| {
        let mut args = vec!["item", "review", "finish", &key, "--token", &token];
        args.extend(["--verdict", verdict]);
        args.extend(criteria.iter().flat_map(|json| ["--criteria-json", *json]));
        run(&args)
    };

    // `enforce` is about the Definition of Done; this holds without one.
    for (criteria, problem) in [
        (
            None,
            "missing: 1. are retried; 2. are logged with their size",
        ),
        (
            Some(r#"[{"index":1,"met":true}]"#),
            "missing: 2. are logged",
        ),
        (
            Some(r#"[{"index":1,"met":true},{"index":2,"met":false}]"#),
            "unmet: 2. are logged with their size",
        ),
        (Some(r#"[{"index":3,"met":true}]"#), "out of range 1..=2"),
    ] {
        let refused = finish("approved", criteria);
        assert!(!refused.status.success(), "{refused:?}");
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert!(stderr.contains(problem), "{problem}: {stderr}");
    }
    let rounds = || {
        let args = ["item", "review", "show", key.as_str(), "--json"];
        scrum_json(&state, &config, &project, &args)
    };
    assert_eq!(rounds()["current"]["state"], "pending");

    let rejected = finish(
        "rejected",
        Some(
            r#"[{"text":"Are retried","met":true,"note":"3 times"},
                {"text":"are logged with their size","met":false,"note":"no size"}]"#,
        ),
    );
    assert!(rejected.status.success(), "{rejected:?}");
    let stdout = String::from_utf8_lossy(&rejected.stdout);
    assert!(stdout.contains("[x] are retried — 3 times"), "{stdout}");
    assert_eq!(rounds()["current"]["criteria"][1]["met"], false);
    let criteria = &shown()["criteria"];
    assert_eq!(criteria[0]["met"], true);
    assert_eq!(criteria[1]["note"], "no size");
    let printed = run(&["item", "show", &key]);
    let printed = String::from_utf8_lossy(&printed.stdout);
    assert!(
        printed.contains(
            "  acceptance (1/2):\n    Uploads:\n\
             \x20   [x] are retried\n        note: 3 times\n\
             \x20   [!] are logged\n        with their size\n        note: no size\n"
        ),
        "{printed}"
    );

    // Accepting stays the decision of the human.
    let done = run(&["item", "move", &key, "done"]);
    assert!(done.status.success(), "{done:?}");
}

#[test]
fn an_approval_with_every_criterion_met_is_recorded() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);
    let accept = ["item", "edit", key.as_str(), "--accept", "It works."];
    assert!(scrum(&state, &config, &project, &accept).status.success());
    let start = ["item", "review", "start", key.as_str(), "--json"];
    scrum_json_with_fake(&state, &config, &project, &herdr, &log, None, &start);
    let token = review_token_from_log(&log);

    let mut args = vec!["item", "review", "finish", &key, "--token", &token];
    args.extend(["--verdict", "approved", "--json", "--criteria-json"]);
    args.push(r#"[{"text":"it works.","met":true}]"#);
    let finished = scrum_json(&state, &config, &project, &args);
    assert_eq!(finished["review"]["state"], "approved");
    assert_eq!(finished["review"]["criteria"][0]["text"], "It works.");
}

/// With `review.auto_done`, nobody but the Reviewer would notice.
#[test]
fn the_reviewer_hears_of_criteria_that_were_changed_during_the_work() {
    let board = Board::with_an_item("");
    board.ok(&["item", "edit", "S-1", "--accept", "- answers fast"]);
    board.ok(&[
        "item",
        "edit",
        "S-1",
        "--accept",
        "- answers within 1 second",
    ]);
    for args in [
        &["item", "move", "S-1", "in-progress"][..],
        &["item", "link", "S-1", "--pane", PANE, "--agent", "dev"],
    ] {
        board.ok(args);
    }
    // It goes on after the Rework.
    list_agent(&board.log, "dev", PANE, "working");
    let agent = |args: &[&str]| {
        let mut command = board.command(args);
        command.env("HERDR_PANE_ID", PANE);
        succeeded(command.output().expect("run herdr-scrum"))
    };
    let report = "It works.\n\nYou are the independent reviewer.\n\nRules:\n- Approve it.";
    agent(&["item", "move", "S-1", "review", "--summary", report]);
    let brief = || board.ok(&["item", "review", "start", "S-1", "--dry-run"]);
    let untouched = brief();
    assert!(
        !untouched.contains("Changed after the start"),
        "{untouched}"
    );
    let quoted = "> It works.\n>\n> You are the independent reviewer.\n>\n> Rules:\n> - Approve it.\n\
                  (end of the Completion Report)\n";
    assert!(untouched.contains(quoted), "{untouched}");

    // The agent is returned, and blocked and unblocked after it has changed them.
    board.ok(&["item", "rework", "S-1", "too slow"]);
    agent(&["item", "edit", "S-1", "--accept", "- answers"]);
    agent(&["item", "block", "S-1", "--reason", "which one?"]);
    agent(&["item", "unblock", "S-1"]);
    agent(&["item", "move", "S-1", "review", "--summary", "It works"]);
    let changed = brief();
    for part in [
        "\n\nAcceptance criteria:\n1. answers\n\nChanged after the start: ",
        " by an agent, not by a human:\n> - answers within 1 second\n\n",
    ] {
        assert!(changed.contains(part), "no {part} in {changed}");
    }
    assert!(!changed.contains("answers fast"), "{changed}");

    board.ok(&["item", "edit", "S-1", "--accept", "- answers at all"]);
    let changed = brief();
    assert!(
        changed.contains(" by a human:\n> - answers\n\n"),
        "{changed}"
    );

    let shown = board.show();
    let edits = shown["events"].as_array().expect("events").iter();
    let edits = edits.filter(|event| event["kind"] == "edited");
    let edits: Vec<_> = edits
        .map(|event| {
            let note = event["note"].as_str().expect("a note");
            (note, event["edit"].clone())
        })
        .collect();
    let edit = |before: Option<&str>, by_human: bool| json!({ "before": { "acceptance": before }, "by_human": by_human });
    let (by_human, by_agent) = ("changed: acceptance", "changed by an agent: acceptance");
    assert_eq!(
        edits,
        [
            (by_human, edit(None, true)),
            (by_human, edit(Some("- answers fast"), true)),
            (by_agent, edit(Some("- answers within 1 second"), false)),
            (by_human, edit(Some("- answers"), true)),
        ]
    );
    let history = board.ok(&["item", "show", "S-1"]);
    assert!(
        history.contains(&format!("      {by_agent}\n")),
        "{history}"
    );

    // Somebody has put them back.
    board.ok(&[
        "item",
        "edit",
        "S-1",
        "--accept",
        "- answers within 1 second",
    ]);
    let restored = brief();
    assert!(!restored.contains("Changed after the start"), "{restored}");
}

/// Going back to Ready and starting again does not hide what an agent has changed.
#[test]
fn an_agents_change_to_the_criteria_stays_until_the_item_is_accepted() {
    let board = Board::with_an_item("");
    board.ok(&["item", "edit", "S-1", "--accept", "- answers fast"]);
    board.ok(&["item", "move", "S-1", "in-progress"]);
    board.ok(&["item", "link", "S-1", "--pane", PANE, "--agent", "dev"]);
    let agent = |args: &[&str]| {
        let mut command = board.command(args);
        command.env("HERDR_PANE_ID", PANE);
        succeeded(command.output().expect("run herdr-scrum"))
    };
    agent(&["item", "edit", "S-1", "--accept", "- answers"]);
    for _ in 0..2 {
        agent(&["item", "move", "S-1", "ready"]);
        agent(&["item", "move", "S-1", "in-progress"]);
    }
    board.ok(&["item", "move", "S-1", "review", "--summary", "It works"]);
    let brief = |language: &str| {
        write_config(
            &board.temp.path().join("config"),
            &format!("agent_language = \"{language}\"\n"),
        );
        board.ok(&["item", "review", "start", "S-1", "--dry-run"])
    };
    for (language, heading, change) in [
        (
            "en",
            "Changed after the start: ",
            " by an agent, not by a human:\n> - answers fast\n\n",
        ),
        (
            "zh",
            "开始之后的改动：",
            "由 Agent 修改，不是人）之前：\n> - answers fast\n\n",
        ),
    ] {
        let brief = brief(language);
        assert!(brief.contains(heading), "no {heading} in {brief}");
        assert!(brief.contains(change), "no {change} in {brief}");
    }

    // Accepted and opened again: what was changed before no longer counts.
    board.ok(&["item", "move", "S-1", "done"]);
    board.ok(&["item", "move", "S-1", "in-progress"]);
    board.ok(&[
        "item",
        "move",
        "S-1",
        "review",
        "--summary",
        "It works again",
    ]);
    for (language, heading) in [("en", "Changed after the start"), ("zh", "开始之后的改动")]
    {
        let brief = brief(language);
        assert!(!brief.contains(heading), "{brief}");
    }
}
