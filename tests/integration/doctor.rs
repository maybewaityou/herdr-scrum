//! `doctor`: herdr detection and config validation.

use std::fs;

use crate::common::{
    fake_herdr, fixture, herdr_scrum, scrum_json, scrum_with_fake, write_config, write_script,
};

#[test]
fn doctor_reads_herdr_state_through_a_fake_binary() {
    let temp = tempfile::tempdir().expect("tempdir");
    let script = temp.path().join("herdr");
    let workspace_fixture = fixture("workspace_list.json");
    let agent_fixture = fixture("agent_list.json");

    let script_body = format!(
        "#!/bin/sh\n\
         case \"$1\" in\n\
           --version) echo 'herdr 0.9.5' ;;\n\
           workspace) cat '{}' ;;\n\
           agent) cat '{}' ;;\n\
           *) echo \"unexpected args: $*\" >&2; exit 2 ;;\n\
         esac\n",
        workspace_fixture.display(),
        agent_fixture.display()
    );

    write_script(&script, script_body);

    let config_dir = temp.path().join("config");
    let state_dir = temp.path().join("state");

    let output = herdr_scrum()
        .arg("doctor")
        .env("HERDR_BIN_PATH", &script)
        .env("HERDR_PLUGIN_CONFIG_DIR", &config_dir)
        .env("HERDR_PLUGIN_STATE_DIR", &state_dir)
        .output()
        .expect("run doctor");

    assert!(output.status.success(), "doctor failed: {output:?}");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("herdr version: herdr 0.9.5"),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("workspaces: 1"), "stdout: {stdout}");
    assert!(stdout.contains("agents: 1"), "stdout: {stdout}");
}

#[test]
fn doctor_reports_a_broken_config_and_an_old_herdr() {
    let temp = tempfile::tempdir().expect("tempdir");
    let script = temp.path().join("herdr");
    write_script(&script, "#!/bin/sh\necho 'herdr 0.8.0'\n");

    let config_dir = temp.path().join("config");
    let state_dir = temp.path().join("state");
    fs::create_dir_all(&config_dir).expect("config dir");
    fs::write(config_dir.join("config.toml"), "not = [valid").expect("config");

    let output = herdr_scrum()
        .arg("doctor")
        .env("HERDR_BIN_PATH", &script)
        .env("HERDR_PLUGIN_CONFIG_DIR", &config_dir)
        .env("HERDR_PLUGIN_STATE_DIR", &state_dir)
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .output()
        .expect("run doctor");

    assert!(output.status.success(), "doctor must not fail: {output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("config: ERROR"), "stdout: {stdout}");
    assert!(stdout.contains("requires >= 0.9.5"), "stdout: {stdout}");
}

#[test]
fn doctor_shows_the_version_of_git_and_warns_if_it_is_too_old() {
    let temp = tempfile::tempdir().expect("tempdir");
    let git = temp.path().join("git");
    let line = |script: &str| {
        write_script(&git, script);
        let output = herdr_scrum()
            .arg("doctor")
            .env("PATH", temp.path())
            .env("HERDR_BIN_PATH", "/nonexistent/herdr")
            .env("HERDR_PLUGIN_CONFIG_DIR", temp.path().join("config"))
            .env("HERDR_PLUGIN_STATE_DIR", temp.path().join("state"))
            .output()
            .expect("run doctor");
        assert!(output.status.success(), "doctor must not fail: {output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut lines = stdout.lines().filter(|it| it.starts_with("git version"));
        lines.next().expect("a line about Git").to_string()
    };
    for version in ["2.38.0", "2.54.0 (Apple Git-157)"] {
        let said = line(&format!("#!/bin/sh\necho 'git version {version}'\n"));
        assert_eq!(said, format!("git version: {version}"));
    }
    for version in ["2.30.0", "2.37.7"] {
        let said = line(&format!("#!/bin/sh\necho 'git version {version}'\n"));
        assert_eq!(
            said,
            format!(
                "git version: {version} (with 2.38.0 or newer, the board also says which files a \
                 merge commit changes beyond the merge)"
            )
        );
    }
    for version in ["2.9.5", "2.29.3"] {
        let said = line(&format!("#!/bin/sh\necho 'git version {version}'\n"));
        assert_eq!(
            said,
            format!(
                "git version: {version} (WARNING: requires >= 2.30.0; with this one, the base \
                 branch of a board from another machine may not follow, and other things can fail)"
            )
        );
    }
    assert_eq!(
        line("#!/bin/sh\necho 'no tools' >&2\nexit 1\n"),
        "git version: ERROR no tools"
    );
}

/// A section at the start of the file takes in the settings that were at the top of it.
#[test]
fn doctor_and_the_warning_of_a_command_say_where_a_misplaced_setting_belongs() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (state, config) = (temp.path().join("state"), temp.path().join("config"));
    write_config(
        &config,
        "[machines.vps]\npriority = 1\nagent_language = \"zh\"\n",
    );
    let said = format!(
        "parse {}: `[machines.vps]` has no setting `agent_language`; move it above the first \
         `[...]`\nTOML parse error at line 3, column 1\n",
        config.join("config.toml").display()
    );
    let run = |args: &[&str]| {
        let output = herdr_scrum()
            .args(args)
            .current_dir(temp.path())
            .env("HERDR_BIN_PATH", "/nonexistent/herdr")
            .env("HERDR_PLUGIN_CONFIG_DIR", &config)
            .env("HERDR_PLUGIN_STATE_DIR", &state)
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
            .output()
            .expect("run herdr-scrum");
        assert!(output.status.success(), "{output:?}");
        output
    };

    let doctor = run(&["doctor"]);
    let stdout = String::from_utf8_lossy(&doctor.stdout);
    let error = format!("config: ERROR {said}");
    assert!(stdout.contains(&error), "stdout: {stdout}");

    let command = run(&["item", "new", "first"]);
    let stderr = String::from_utf8_lossy(&command.stderr);
    let warning = format!("warning: {said}");
    assert!(stderr.contains(&warning), "stderr: {stderr}");
}

/// Nothing of this makes the file invalid: the rest of it counts, and the exit status is the same.
#[test]
fn doctor_warns_of_what_has_no_effect_in_keys() {
    let temp = tempfile::tempdir().expect("tempdir");
    let config = temp.path().join("config");
    let doctor = |text: &str| {
        write_config(&config, text);
        let output = herdr_scrum()
            .arg("doctor")
            .current_dir(temp.path())
            .env("HERDR_BIN_PATH", "/nonexistent/herdr")
            .env("HERDR_PLUGIN_CONFIG_DIR", &config)
            .env("HERDR_PLUGIN_STATE_DIR", temp.path().join("state"))
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
            .output()
            .expect("run doctor");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };

    let stdout = doctor(
        "agent_language = \"zh\"\n[keys]\nstart = \"e\"\ndone = \"ctrl-d\"\nstrat = \"x\"\n\
         workspace_mode = \"worktree\"\nreview = \"w\"\n",
    );
    let warnings: Vec<&str> = stdout.lines().filter(|it| it.contains("WARNING")).collect();
    assert_eq!(
        warnings,
        [
            "config: WARNING `[keys] done = \"ctrl-d\"` has no effect: a key is a single character",
            "config: WARNING `[keys] start = \"e\"` has no effect: this is the key of `edit`",
            "config: WARNING `[keys]` has no setting `strat`",
            "config: WARNING `[keys]` has no setting `workspace_mode`; move it above the first \
             `[...]`",
        ]
    );
    assert!(stdout.contains("config: OK"), "{stdout}");
    assert!(stdout.contains("agent language: zh"), "{stdout}");

    // `rework` came later than `review`, so it leaves its key to that.
    let stdout = doctor("[keys]\nreview = \"w\"\n");
    assert!(!stdout.contains("WARNING"), "{stdout}");

    // A value that is not a string only has no effect; the rest of the file counts.
    let stdout = doctor("agent_language = \"zh\"\n[ui]\nlocale = \"zh\"\n[keys]\nhelp = 1\n");
    assert!(stdout.contains("config: OK"), "{stdout}");
    assert!(stdout.contains("agent language: zh"), "{stdout}");
    let warnings: Vec<&str> = stdout.lines().filter(|it| it.contains("WARNING")).collect();
    assert_eq!(
        warnings,
        ["config: WARNING `[keys] help = 1` has no effect: a key is a single character"]
    );

    let stdout = doctor("[wip_limits.machines]\ndefault_sprint_days = 7\n");
    let error = "`[wip_limits.machines]` has no setting `default_sprint_days`; move it above the \
                 first `[...]`\n";
    assert!(stdout.contains(error), "{stdout}");
}

#[test]
fn doctor_names_overrides_for_boards_that_do_not_exist() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    write_config(
        &config,
        "[boards.demo-project]\nworkspace_mode = \"worktree\"\n\
         [boards.demo-projet.worktree]\nbase_branch = \"develop\"\n",
    );
    let (herdr, log) = fake_herdr(temp.path());
    let doctor = || {
        let output = scrum_with_fake(&state, &config, &project, &herdr, &log, None, &["doctor"]);
        assert!(output.status.success(), "doctor failed: {output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let unknown = |slug: &str| format!("[boards.{slug}]: WARNING no board with this slug exists");

    // Without any board, every override is still without effect.
    let stdout = doctor();
    assert!(stdout.contains(&unknown("demo-project")), "{stdout}");
    assert!(stdout.contains(&unknown("demo-projet")), "{stdout}");

    scrum_json(&state, &config, &project, &["item", "new", "x", "--json"]);
    let stdout = doctor();
    assert!(!stdout.contains(&unknown("demo-project")), "{stdout}");
    assert!(stdout.contains(&unknown("demo-projet")), "{stdout}");
}

#[test]
fn doctor_shows_an_agent_test_limit_that_is_not_the_default() {
    let temp = tempfile::tempdir().expect("tempdir");
    let config = temp.path().join("config");
    let doctor = |text: &str| {
        write_config(&config, text);
        let output = herdr_scrum()
            .arg("doctor")
            .current_dir(temp.path())
            .env("HERDR_BIN_PATH", "/nonexistent/herdr")
            .env("HERDR_PLUGIN_CONFIG_DIR", &config)
            .env("HERDR_PLUGIN_STATE_DIR", temp.path().join("state"))
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
            .output()
            .expect("run doctor");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let default = doctor("");
    assert!(!default.contains("[agent_tests]"), "{default}");
    let same = doctor("[agent_tests]\nmax_mins = 60\n");
    assert!(!same.contains("[agent_tests]"), "{same}");
    let longer = doctor("[agent_tests]\nmax_mins = 90\n");
    assert!(longer.contains("[agent_tests]: max_mins = 90"), "{longer}");
}

#[test]
fn doctor_and_commands_name_the_range_of_an_out_of_range_agent_test_limit() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (state, config) = (temp.path().join("state"), temp.path().join("config"));
    for given in ["0", "1441", "-1"] {
        write_config(&config, &format!("[agent_tests]\nmax_mins = {given}\n"));
        let expected = format!("[agent_tests] max_mins must be 1 to 1440, not {given}");
        let doctor = herdr_scrum()
            .arg("doctor")
            .current_dir(temp.path())
            .env("HERDR_BIN_PATH", "/nonexistent/herdr")
            .env("HERDR_PLUGIN_CONFIG_DIR", &config)
            .env("HERDR_PLUGIN_STATE_DIR", &state)
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
            .output()
            .expect("run doctor");
        assert!(doctor.status.success(), "{doctor:?}");
        let stdout = String::from_utf8_lossy(&doctor.stdout);
        assert!(stdout.contains("config: ERROR"), "{given}: {stdout}");
        assert!(stdout.contains(&expected), "{given}: {stdout}");

        let command = herdr_scrum()
            .args(["item", "list"])
            .current_dir(temp.path())
            .env("HERDR_BIN_PATH", "/nonexistent/herdr")
            .env("HERDR_PLUGIN_CONFIG_DIR", &config)
            .env("HERDR_PLUGIN_STATE_DIR", &state)
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
            .output()
            .expect("run herdr-scrum");
        assert!(command.status.success(), "{command:?}");
        let stderr = String::from_utf8_lossy(&command.stderr);
        assert!(stderr.contains(&expected), "{given}: {stderr}");
    }
}
