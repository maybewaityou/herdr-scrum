//! Finalize rounds that merge reviewed work before Done.

use std::fs;
use std::os::unix::fs::symlink;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

use crate::common::{
    fake_herdr, finalize_token_from_log, git, git_init, git_run, item_in_review_with_fake,
    review_token_from_log, scrum_json, scrum_json_with_fake, scrum_with_fake, write_config,
};

#[test]
fn done_starts_the_configured_finalizer_instead_of_moving_immediately() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"per-item\"\n[finalize]\nagent = \"claude\"\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    let moved = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "move", &key, "done", "--json"],
    );
    assert_eq!(moved["status"], "review");
    assert!(
        fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("agent start finalize-demo-project-s-1"),
        "finalizer was not started"
    );

    let token = finalize_token_from_log(&log);
    let finished = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item", "finalize", "finish", &key, "--note", "merged", "--token", &token, "--json",
        ],
    );
    assert_eq!(finished["finalize"]["state"], "completed");
    assert_eq!(finished["item"]["status"], "done");
    assert!(finished["item"]["workspace_id"].is_null());
    assert!(finished["item"]["agent_name"].is_null());
}

#[test]
fn force_bypasses_the_finalize_gate() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"per-item\"\n[finalize]\nagent = \"claude\"\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    let moved = scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", &key, "done", "--force", "--json"],
    );
    assert_eq!(moved["status"], "done");

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "finalize", "show", &key, "--json"],
    );
    assert_eq!(shown["finalizes"].as_array().unwrap().len(), 0);
    assert!(
        !fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("agent start finalize-demo-project-s-1"),
        "force must not start a finalizer"
    );
}

#[test]
fn auto_done_review_starts_finalize_before_done() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"per-item\"\n[review]\nauto_done = true\n[finalize]\nagent = \"claude\"\n",
    )
    .expect("write config");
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
    let review_token = review_token_from_log(&log);
    let approved = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item",
            "review",
            "finish",
            &key,
            "--verdict",
            "approved",
            "--token",
            &review_token,
            "--json",
        ],
    );
    assert_eq!(approved["item"]["status"], "review");
    assert_eq!(approved["finalize_started"], true);

    let finalize_token = finalize_token_from_log(&log);
    let finished = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item",
            "finalize",
            "finish",
            &key,
            "--token",
            &finalize_token,
            "--json",
        ],
    );
    assert_eq!(finished["item"]["status"], "done");
}

/// S-1 in Review in `worktree` mode, with one commit to merge in a real checkout.
struct WorktreeItem {
    _temp: tempfile::TempDir,
    state: PathBuf,
    config: PathBuf,
    project: PathBuf,
    herdr: PathBuf,
    log: PathBuf,
    checkout: PathBuf,
}

impl WorktreeItem {
    const BRANCH: &str = "scrum/demo-project/s-1";

    const CONFIG: &str =
        "workspace_mode = \"worktree\"\n[finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n";

    fn in_review() -> Self {
        Self::in_review_with(Self::CONFIG, |_| {})
    }

    /// `prepare` gets the repository, with one commit on `main`, before the item
    /// starts.
    fn in_review_with(settings: &str, prepare: impl Fn(&Path)) -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let state = temp.path().join("state");
        let config = temp.path().join("config");
        let project = temp.path().join("demo-project");
        fs::create_dir_all(&project).expect("project dir");
        write_config(&config, settings);
        git_init(&project);
        prepare(&project);

        let (herdr, log) = fake_herdr(temp.path());
        item_in_review_with_fake(&state, &config, &project, &herdr, &log);

        let checkout = PathBuf::from(format!("{}.state", log.display())).join("wt-checkout");
        fs::write(checkout.join("work.txt"), "change\n").expect("write change");
        git_run(&checkout, &["add", "work.txt"]);
        git_run(&checkout, &["commit", "--quiet", "-m", "feature"]);

        Self {
            _temp: temp,
            state,
            config,
            project,
            herdr,
            log,
            checkout,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        scrum_with_fake(
            &self.state,
            &self.config,
            &self.project,
            &self.herdr,
            &self.log,
            None,
            args,
        )
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?} failed: {output:?}");
        serde_json::from_slice(&output.stdout).expect("valid json")
    }

    /// Accept the item, do the finalizer's merge, and return the workspace the
    /// finalizer runs in.
    fn accept_and_merge(&self) -> String {
        self.json(&["item", "move", "S-1", "done", "--json"]);
        git_run(
            &self.project,
            &["merge", "--quiet", "--no-ff", Self::BRANCH, "-m", "merge"],
        );
        self.finalize()["workspace_id"]
            .as_str()
            .expect("finalizer workspace")
            .to_string()
    }

    /// Run the Git commands of the finalizer's brief.
    fn merge_as_briefed(&self) {
        let calls = self.herdr_calls();
        let commands: Vec<&str> = calls
            .lines()
            .filter(|line| line.starts_with("git -C "))
            .collect();
        assert_eq!(commands.len(), 2, "checkout and merge: {calls}");
        for command in commands {
            let output = Command::new("/bin/sh")
                .args(["-c", command])
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .env("GIT_MERGE_AUTOEDIT", "no")
                .output()
                .expect("run a command of the brief");
            assert!(output.status.success(), "{command}: {output:?}");
        }
    }

    /// Run the finish command exactly as the finalizer's brief gives it. Nothing
    /// puts the binary on PATH, so the brief has to name it.
    fn finish(&self) -> Output {
        let calls = self.herdr_calls();
        let command = calls
            .lines()
            .find(|line| line.contains(" item finalize finish S-1 "))
            .expect("a finish command in the brief")
            .replace("\"...\"", "merged");
        Command::new("/bin/sh")
            .args(["-c", &format!("exec {} --json", command.trim())])
            .current_dir(&self.project)
            .env("PATH", "/usr/bin:/bin")
            .env("HERDR_PLUGIN_STATE_DIR", &self.state)
            .env("HERDR_PLUGIN_CONFIG_DIR", &self.config)
            .env("HERDR_BIN_PATH", &self.herdr)
            .env("FAKE_HERDR_LOG", &self.log)
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
            .output()
            .expect("run the finish command")
    }

    fn status(&self) -> String {
        let shown = self.json(&["item", "show", "S-1", "--json"]);
        shown["item"]["status"]
            .as_str()
            .expect("status")
            .to_string()
    }

    /// The latest finalize round.
    fn finalize(&self) -> Value {
        let shown = self.json(&["item", "finalize", "show", "S-1", "--json"]);
        shown["finalizes"]
            .as_array()
            .expect("rounds")
            .last()
            .expect("a round")
            .clone()
    }

    fn herdr_calls(&self) -> String {
        fs::read_to_string(&self.log).expect("read fake herdr log")
    }

    fn worktree_exists(&self) -> bool {
        let listed = Command::new("git")
            .arg("-C")
            .arg(&self.project)
            .args(["worktree", "list", "--porcelain"])
            .output()
            .expect("git worktree list");
        self.checkout.exists() || String::from_utf8_lossy(&listed.stdout).contains(Self::BRANCH)
    }
}

#[test]
fn a_board_merges_into_its_own_base_branch() {
    let item = WorktreeItem::in_review_with(
        "workspace_mode = \"worktree\"\n\
         [worktree]\nbase_branch = \"main\"\n\
         [finalize]\nagent = \"claude\"\nmerge_args = [\"--no-ff\", \"--log\"]\n\
         [boards.demo-project.worktree]\nbase_branch = \"develop\"\n",
        |project| git_run(project, &["branch", "develop"]),
    );

    item.json(&["item", "move", "S-1", "done", "--json"]);

    assert_eq!(item.finalize()["base_ref"], "develop");
    let calls = item.herdr_calls();
    let merge = format!("merge --no-ff --log {}", WorktreeItem::BRANCH);
    assert!(calls.contains("checkout develop\n"), "{calls}");
    assert!(calls.contains(&merge), "{calls}");
}

#[test]
fn the_worktree_base_branch_wins_over_its_finalize_alias() {
    let item = WorktreeItem::in_review_with(
        "workspace_mode = \"worktree\"\n\
         [worktree]\nbase_branch = \"develop\"\n\
         [finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n",
        |project| git_run(project, &["branch", "develop"]),
    );

    item.json(&["item", "move", "S-1", "done", "--json"]);

    assert_eq!(item.finalize()["base_ref"], "develop");
}

/// Its worktree was cut from the old base, so merging into the new one would
/// bring along whatever the two do not share.
#[test]
fn a_started_item_keeps_its_base_branch_when_the_config_changes() {
    let item = WorktreeItem::in_review_with(WorktreeItem::CONFIG, |project| {
        git_run(project, &["branch", "develop"]);
    });
    write_config(
        &item.config,
        "workspace_mode = \"worktree\"\n\
         [worktree]\nbase_branch = \"develop\"\n\
         [finalize]\nagent = \"claude\"\n",
    );

    // A restart goes on in the same worktree.
    item.json(&["item", "move", "S-1", "in-progress", "--json"]);
    item.json(&["item", "move", "S-1", "ready", "--json"]);
    let restarted = item.json(&["item", "start", "S-1", "--json"]);
    assert_eq!(restarted["base_branch"], "main");
    item.json(&["item", "move", "S-1", "review", "--json"]);
    item.json(&["item", "move", "S-1", "done", "--json"]);

    assert_eq!(item.finalize()["base_ref"], "main");
}

#[test]
fn without_a_configured_base_the_branch_at_the_start_counts() {
    let item = WorktreeItem::in_review_with(
        "workspace_mode = \"worktree\"\n[finalize]\nagent = \"claude\"\n",
        commit_on_other_branch,
    );
    git_run(&item.project, &["checkout", "--quiet", "main"]);

    item.json(&["item", "move", "S-1", "done", "--json"]);
    item.merge_as_briefed();
    item.finish();

    assert_eq!(item.status(), "done");
    assert_eq!(item.finalize()["base_ref"], "other");
    assert_eq!(
        new_commits(&item.project, "main", "other"),
        "feature\nunrelated"
    );
}

#[test]
fn a_board_can_turn_the_finalize_gate_off() {
    let item = WorktreeItem::in_review();
    write_config(
        &item.config,
        "workspace_mode = \"worktree\"\n\
         [finalize]\nagent = \"claude\"\n\
         [boards.demo-project.finalize]\nagent = \"\"\n",
    );

    let refused = item.run(&["item", "finalize", "start", "S-1"]);
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("finalize is disabled"), "{stderr}");

    let moved = item.json(&["item", "move", "S-1", "done", "--json"]);
    assert_eq!(moved["status"], "done");
    assert!(!item.herdr_calls().contains("agent start finalize-"));
}

/// The finalizer runs in the worktree's own workspace, and closing that kills
/// it. Everything else has to be over by then, or the item stays in Review with
/// its branch merged and its worktree gone.
#[test]
fn a_worktree_finalizer_records_done_before_its_workspace_closes() {
    let item = WorktreeItem::in_review();
    let workspace = item.accept_and_merge();
    assert_eq!(workspace, "w8", "the finalizer runs next to the work");

    let output = item.finish();

    assert_eq!(output.status.signal(), Some(9), "not killed: {output:?}");
    assert_eq!(item.status(), "done");
    let finalize = item.finalize();
    assert_eq!(finalize["state"], "completed");
    assert_eq!(finalize["note"], "merged");
    let printed: Value = serde_json::from_slice(&output.stdout).expect("a complete result");
    assert_eq!(printed["item"]["status"], "done");
    assert!(!item.worktree_exists());
    assert!(item.herdr_calls().ends_with("workspace close w8\n"));
}

/// The main checkout often sits on a branch that is ahead of `main`. Those
/// commits are not the item's, so accepting it must not bring them along.
#[test]
fn only_the_items_commits_reach_the_base_branch() {
    let item = WorktreeItem::in_review_with(WorktreeItem::CONFIG, commit_on_other_branch);
    git_run(&item.project, &["tag", "before", "main"]);

    item.json(&["item", "move", "S-1", "done", "--json"]);
    item.merge_as_briefed();
    item.finish();

    assert_eq!(item.status(), "done");
    assert_eq!(new_commits(&item.project, "before", "main"), "feature");
}

/// Subjects of the commits `to` has and `from` has not, merges aside, sorted.
fn new_commits(project: &Path, from: &str, to: &str) -> String {
    let range = format!("{from}..{to}");
    let log = git(project, &["log", "--no-merges", "--format=%s", &range]);
    let mut subjects: Vec<&str> = log.lines().collect();
    subjects.sort_unstable();
    subjects.join("\n")
}

/// Leave the main checkout on `other`, one commit ahead of `main`.
fn commit_on_other_branch(project: &Path) {
    git_run(project, &["checkout", "--quiet", "-b", "other"]);
    git_run(
        project,
        &["commit", "--quiet", "--allow-empty", "-m", "unrelated"],
    );
}

/// Done cannot be taken back, so a worktree Git refuses to remove has to stop
/// the item before that, with nothing closed.
#[test]
fn uncommitted_work_in_the_worktree_keeps_the_item_in_review() {
    let item = WorktreeItem::in_review();
    item.accept_and_merge();
    let notes = item.checkout.join("notes.txt");
    fs::write(&notes, "not committed\n").expect("write notes");

    let output = item.finish();

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(item.status(), "review");
    let finalize = item.finalize();
    assert_eq!(finalize["state"], "failed");
    let reason = finalize["note"].as_str().expect("a reason");
    assert!(reason.contains("modified or untracked files"), "{reason}");
    assert!(notes.exists(), "the uncommitted file was deleted");
    let calls = item.herdr_calls();
    assert!(!calls.contains("workspace close"), "{calls}");
    assert!(!calls.contains("tab close"), "{calls}");
}

#[test]
fn a_finalizer_outside_the_worktree_workspace_survives_finish() {
    let item = WorktreeItem::in_review();
    // The human closed the item's workspace before accepting it.
    let closed = Command::new(&item.herdr)
        .args(["workspace", "close", "w8"])
        .env("FAKE_HERDR_LOG", &item.log)
        .output()
        .expect("close the workspace");
    assert!(closed.status.success(), "{closed:?}");
    let workspace = item.accept_and_merge();
    assert_eq!(workspace, "w9", "falls back to the shared workspace");

    let output = item.finish();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(item.status(), "done");
    assert!(!item.worktree_exists());
}

/// The board often runs with the Herdr server's bare PATH, so a link in
/// ~/.local/bin counts as well. It only counts while it leads to this build.
#[test]
fn the_brief_names_the_command_without_a_path_when_a_link_leads_to_this_build() {
    let item = WorktreeItem::in_review();
    let home = item.project.join("home");
    let link = home.join(".local/bin/herdr-scrum");
    fs::create_dir_all(link.parent().unwrap()).expect("bin dir");
    let finish_command = || {
        let output = Command::new(env!("CARGO_BIN_EXE_herdr-scrum"))
            .args(["item", "finalize", "start", "S-1", "--dry-run"])
            .current_dir(&item.project)
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &home)
            .env("HERDR_PLUGIN_STATE_DIR", &item.state)
            .env("HERDR_PLUGIN_CONFIG_DIR", &item.config)
            .env("HERDR_BIN_PATH", &item.herdr)
            .env("FAKE_HERDR_LOG", &item.log)
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
            .output()
            .expect("preview the brief");
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find(|line| line.contains(" item finalize finish S-1 "))
            .unwrap_or_else(|| panic!("no finish command: {output:?}"))
            .to_string()
    };
    let with_path = format!(
        "'{}' --board",
        fs::canonicalize(env!("CARGO_BIN_EXE_herdr-scrum"))
            .expect("this build")
            .display()
    );

    assert!(finish_command().starts_with(&with_path), "no link");

    symlink(env!("CARGO_BIN_EXE_herdr-scrum"), &link).expect("link");
    assert!(finish_command().starts_with("herdr-scrum --board"));

    fs::remove_file(&link).expect("unlink");
    fs::write(&link, "an older build").expect("older build");
    assert!(finish_command().starts_with(&with_path), "older build");
}
