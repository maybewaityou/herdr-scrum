//! Finalize rounds that merge reviewed work before Done.

use std::fs;
use std::os::unix::fs::symlink;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use rusqlite::Connection;
use serde_json::Value;

use crate::common::{
    add_pane, can_merge_again, close_surface, command_with_fake, fake_herdr,
    finalize_token_from_log, git, git_init, git_run, herdr_scrum, item_in_review_with_fake,
    keep_settle_grace, path_with_git, scrum_json, scrum_json_with_fake, scrum_with_fake, with_git,
    write_config, write_script,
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

/// S-1 in Review in `worktree` mode, with one commit to merge in a real checkout.
struct WorktreeItem {
    temp: tempfile::TempDir,
    state: PathBuf,
    config: PathBuf,
    project: PathBuf,
    herdr: PathBuf,
    log: PathBuf,
    /// What the fake Herdr remembers.
    fake: PathBuf,
    checkout: PathBuf,
}

impl WorktreeItem {
    const BRANCH: &str = "scrum/demo-project/s-1";
    /// How Herdr names the directory of a worktree on that branch.
    const DIRECTORY: &str = "scrum-demo-project-s-1";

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

        let fake = PathBuf::from(format!("{}.state", log.display()));
        let checkout = fake.join("wt-checkout");
        fs::write(checkout.join("work.txt"), "change\n").expect("write change");
        git_run(&checkout, &["add", "work.txt"]);
        git_run(&checkout, &["commit", "--quiet", "-m", "feature"]);

        Self {
            temp,
            state,
            config,
            project,
            herdr,
            log,
            fake,
            checkout,
        }
    }

    /// An older version has started the item, so nobody has recorded where its worktree is. Herdr
    /// has created that where it creates all of them.
    fn of_an_older_version(settings: &str) -> Self {
        let mut item = Self::in_review_with(settings, |_| {});
        let worktrees = item.temp.path().join("worktrees");
        let setting = format!("[worktrees]\ndirectory = \"{}\"\n", worktrees.display());
        fs::write(item.herdr_config(), setting).expect("the settings of Herdr");
        let place = worktrees.join("demo-project").join(Self::DIRECTORY);
        fs::create_dir_all(place.parent().expect("its parent")).expect("mkdir");
        let [from, to] = [&item.checkout, &place].map(|path| path.to_str().expect("utf-8"));
        git_run(&item.project, &["worktree", "move", from, to]);
        fs::write(item.fake.join("worktree_path"), to).expect("list it there");
        item.change("UPDATE item SET worktree_path = NULL");
        item.checkout = place;
        item
    }

    fn herdr_config(&self) -> PathBuf {
        self.temp.path().join("herdr.toml")
    }

    /// Change the database, which has this one item.
    fn change(&self, sql: &str) {
        let database = Connection::open(self.state.join("scrum.db")).expect("open database");
        database.execute_batch(sql).expect("change it");
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = command_with_fake(
            &self.state,
            &self.config,
            &self.project,
            &self.herdr,
            &self.log,
            None,
            args,
        );
        command.env("HERDR_CONFIG_PATH", self.herdr_config());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run herdr-scrum")
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?} failed: {output:?}");
        serde_json::from_slice(&output.stdout).expect("valid json")
    }

    /// Take the item back and start it with a new agent. The old one has to be gone for that, so
    /// only the settle grace keeps the item In Progress on the way.
    fn start_again(&self) -> Value {
        for status in ["in-progress", "ready"] {
            let mut command = self.command(&["item", "move", "S-1", status]);
            keep_settle_grace(&mut command);
            let output = command.output().expect("run herdr-scrum");
            assert!(output.status.success(), "{status}: {output:?}");
        }
        self.json(&["item", "start", "S-1", "--json"])
    }

    /// Accept the item, do the finalizer's part of the merge, and return the
    /// workspace the finalizer runs in.
    fn accept_and_merge(&self) -> String {
        self.json(&["item", "move", "S-1", "done", "--json"]);
        self.merge_as_briefed();
        self.finalize()["workspace_id"]
            .as_str()
            .expect("finalizer workspace")
            .to_string()
    }

    /// Run the Git command of the finalizer's latest brief.
    fn merge_as_briefed(&self) {
        let calls = self.herdr_calls();
        let command = calls
            .lines()
            .rfind(|line| line.starts_with("git -C "))
            .expect("a merge command in the brief");
        let output = self.shell(command).output().expect("run the merge");
        assert!(output.status.success(), "{command}: {output:?}");
    }

    /// Run the finish command exactly as the finalizer's brief gives it. Nothing
    /// puts the binary on PATH, so the brief has to name it.
    fn finish(&self) -> Output {
        self.report("finish", "merged")
    }

    /// Run the finish command as a finalizer does whose tab was in the worktree when that was
    /// removed: its directory does not exist any more.
    fn finish_from_removed_worktree(&self) -> Output {
        fs::create_dir(&self.checkout).expect("a directory to remove");
        let finish = self.report_command("finish", "merged");
        self.shell(&format!("rmdir \"$PWD\" && {finish}"))
            .output()
            .expect("run the command")
    }

    /// Run a report command of the finalizer's latest brief.
    fn report(&self, outcome: &str, note: &str) -> Output {
        self.shell(&self.report_command(outcome, note))
            .output()
            .expect("run the command")
    }

    fn report_command(&self, outcome: &str, note: &str) -> String {
        let calls = self.herdr_calls();
        let command = calls
            .lines()
            .rfind(|line| line.contains(&format!(" item finalize {outcome} S-1 ")))
            .expect("the command in the brief")
            .replace("\"...\"", &format!("'{note}'"));
        format!("exec {} --json", command.trim())
    }

    /// A command in the finalizer's tab, which starts in the item's checkout, or in the main one
    /// if that is gone.
    fn shell(&self, command: &str) -> Command {
        let is_gone = !self.checkout.exists();
        let directory = if is_gone {
            &self.project
        } else {
            &self.checkout
        };
        let mut shell = with_git("/bin/sh");
        shell
            .args(["-c", command])
            .current_dir(directory)
            .env("PATH", path_with_git("/usr/bin:/bin"))
            .env("HERDR_PLUGIN_STATE_DIR", &self.state)
            .env("HERDR_PLUGIN_CONFIG_DIR", &self.config)
            .env("HERDR_BIN_PATH", &self.herdr)
            .env("HERDR_CONFIG_PATH", self.herdr_config())
            .env("FAKE_HERDR_LOG", &self.log)
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON");
        shell
    }

    /// The commit `branch` is on.
    fn tip(&self, branch: &str) -> String {
        git(&self.project, &["rev-parse", branch])
    }

    /// Commit `file` on `main` in the main checkout, as another item's merge does.
    fn commit_on_main(&self, file: &str) {
        fs::write(self.project.join(file), "theirs\n").expect("write their file");
        git_run(&self.project, &["add", file]);
        git_run(&self.project, &["commit", "--quiet", "-m", file]);
    }

    /// The human checks out the item's branch in a second place, with a file there that Git
    /// ignores. Returns that file.
    fn check_out_elsewhere(&self) -> PathBuf {
        self.check_out_at(&self.project.with_file_name("second"))
    }

    fn check_out_at(&self, second: &Path) -> PathBuf {
        let path = second.to_str().expect("utf-8");
        let add = ["worktree", "add", "--quiet", "--force", path];
        git_run(&self.project, &[&add[..], &[Self::BRANCH]].concat());
        // Herdr may list it before the item's own.
        let entry = serde_json::json!({
            "path": path, "branch": Self::BRANCH, "is_linked_worktree": true,
        });
        let listed = self.fake.join("earlier_worktrees");
        fs::write(listed, format!("{entry},")).expect("list it");
        fs::write(self.project.join(".git/info/exclude"), "local.env\n").expect("ignore it");
        let file = second.join("local.env");
        fs::write(&file, "mine\n").expect("write my file");
        file
    }

    fn status(&self) -> String {
        let shown = self.json(&["item", "show", "S-1", "--json"]);
        shown["item"]["status"]
            .as_str()
            .expect("status")
            .to_string()
    }

    /// The human accepts the item while nothing can merge it. Returns the command that the refusal
    /// gives them to bring its worktree back.
    fn refused_to_merge(&self) -> String {
        let before = self.tip("main");
        let calls = self.herdr_calls();
        let output = self.run(&["item", "move", "S-1", "done", "--json"]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(self.status(), "review");
        assert_eq!(self.tip("main"), before);
        assert!(self.branch_exists());
        let calls = self.herdr_calls().split_off(calls.len());
        assert!(!calls.contains("agent start"), "{calls}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        let why = "S-1 is not merged: scrum/demo-project/s-1 has commits that main lacks";
        assert!(stderr.contains(why), "{stderr}");
        let command = stderr.split('`').nth(1).expect("a command");
        command.to_string()
    }

    /// The human removes the worktree of the item, and Herdr does not list it any more.
    fn remove_worktree(&self) {
        let path = self.checkout.to_str().expect("utf-8");
        git_run(&self.project, &["worktree", "remove", "--force", path]);
        let listed = self.fake.join("worktree_path");
        fs::remove_file(listed).expect("forget it");
    }

    /// Run the command of a refusal, accept the item again and merge it. The real Herdr asks Git
    /// and lists the worktree once it is back.
    fn merge_after(&self, back: &str) {
        // It may be one of Herdr.
        let bin = format!("{}:", self.herdr.parent().expect("its directory").display());
        let path = bin + &path_with_git("/usr/bin:/bin");
        let output = self.shell(back).env("PATH", path).output();
        let output = output.expect("run the command");
        assert!(output.status.success(), "{back}: {output:?}");
        let path = self.checkout.to_str().expect("utf-8");
        fs::write(self.fake.join("worktree_path"), path).expect("list it");
        self.accept_and_merge();
        let output = self.finish();
        assert_eq!(self.status(), "done", "{output:?}");
        assert_eq!(git(&self.project, &["show", "main:work.txt"]), "change");
        assert!(!self.worktree_exists());
        assert!(!self.branch_exists());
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
        let listed = with_git("git")
            .arg("-C")
            .arg(&self.project)
            .args(["worktree", "list", "--porcelain"])
            .output()
            .expect("git worktree list");
        self.checkout.exists() || String::from_utf8_lossy(&listed.stdout).contains(Self::BRANCH)
    }

    fn branch_exists(&self) -> bool {
        !git(&self.project, &["branch", "--list", Self::BRANCH]).is_empty()
    }
}

/// It has no agent any more, and its card still says which one did the work.
#[test]
fn an_item_whose_new_agent_could_not_start_can_be_accepted_and_merged() {
    let item = WorktreeItem::in_review();
    let broken = PathBuf::from(format!("{}.state", item.log.display())).join("agents_broken");
    fs::write(&broken, "").expect("break agents");
    let output = item.run(&["item", "rework", "S-1", "no tests"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(item.status(), "review");
    fs::remove_file(broken).expect("repair agents");

    assert_eq!(item.accept_and_merge(), "w8");
    let output = item.finish();

    assert_eq!(output.status.signal(), Some(9), "{output:?}");
    assert_eq!(item.status(), "done");
    assert_eq!(item.finalize()["state"], "completed");
    assert!(!item.branch_exists());
}

#[test]
fn an_accepted_items_branch_is_deleted_wherever_the_main_checkout_is() {
    for elsewhere in [false, true] {
        let item = WorktreeItem::in_review_with(WorktreeItem::CONFIG, |project| {
            if elsewhere {
                commit_on_other_branch(project);
            }
            // The item joins the sprint that is active when it is created.
            let state = project.with_file_name("state");
            let config = project.with_file_name("config");
            scrum_json(&state, &config, project, &["sprint", "start", "--json"]);
        });
        item.accept_and_merge();

        let output = item.finish();

        assert_eq!(item.status(), "done");
        assert!(!item.branch_exists());
        assert_eq!(new_commits(&item.project, "main^1", "main"), "feature");
        let printed: Value = serde_json::from_slice(&output.stdout).expect("json");
        assert_eq!(printed["warnings"], serde_json::json!([]));
        let review = item.run(&["sprint", "review", "--print"]);
        let review = String::from_utf8_lossy(&review.stdout);
        let merged = format!(
            "merged `{}` @ `{}`",
            WorktreeItem::BRANCH,
            &item.tip("main")[..12]
        );
        assert!(review.contains(&merged), "{review}");
    }
}

/// It used to go on from the old branch, which lacks what was merged since.
#[test]
fn a_reopened_item_starts_from_the_current_base_branch() {
    let item = WorktreeItem::in_review();
    item.accept_and_merge();
    item.finish();
    item.commit_on_main("later.txt");
    // The real Herdr asks Git, which does not list a removed worktree.
    fs::remove_file(item.fake.join("worktree_path")).expect("forget it");

    item.start_again();

    assert_eq!(item.tip(WorktreeItem::BRANCH), item.tip("main"));
    assert!(item.checkout.join("later.txt").exists());
}

/// Done stands, because the work is merged. Only the branch stays.
#[test]
fn a_branch_that_cannot_be_deleted_is_only_a_warning() {
    let item = WorktreeItem::in_review();
    item.accept_and_merge();
    let work = item.tip(WorktreeItem::BRANCH);
    item.check_out_elsewhere();

    let output = item.finish();

    assert_eq!(item.status(), "done", "{output:?}");
    assert!(!item.checkout.exists());
    let printed: Value = serde_json::from_slice(&output.stdout).expect("json");
    let warning = printed["warnings"][0].as_str().expect("a warning");
    assert!(warning.contains("it is checked out in"), "{warning}");
    assert!(item.branch_exists());
    assert_eq!(item.tip("main^2"), work);
    let second = item.project.with_file_name("second");
    assert!(second.join("work.txt").exists(), "not the item's checkout");
}

#[test]
fn done_without_a_merge_keeps_the_branch() {
    let forced = WorktreeItem::in_review();
    forced.json(&["item", "move", "S-1", "done", "--force", "--json"]);

    let no_finalizer = WorktreeItem::in_review_with("workspace_mode = \"worktree\"\n", |_| {});
    no_finalizer.json(&["item", "move", "S-1", "done", "--json"]);

    for item in [forced, no_finalizer] {
        assert_eq!(item.status(), "done");
        assert!(item.branch_exists());
        assert_eq!(
            new_commits(&item.project, "main", WorktreeItem::BRANCH),
            "feature"
        );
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

    let main = item.tip("main");

    item.accept_and_merge();
    item.finish();

    assert_eq!(item.finalize()["base_ref"], "develop");
    assert_eq!(item.status(), "done");
    assert_eq!(item.tip("main"), main);
    assert_eq!(new_commits(&item.project, "main", "develop"), "feature");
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
    let restarted = item.start_again();
    assert_eq!(restarted["base_branch"], "main");
    item.json(&["item", "move", "S-1", "review", "--json"]);
    item.json(&["item", "move", "S-1", "done", "--json"]);

    assert_eq!(item.finalize()["base_ref"], "main");
}

/// An item starts from a remote-tracking branch or a tag, and a restart goes on from it.
#[test]
fn an_item_starts_from_a_remote_branch_or_tag() {
    for (base, reference) in [
        ("origin/main", "refs/remotes/origin/main"),
        ("v1", "refs/tags/v1"),
    ] {
        let settings =
            format!("workspace_mode = \"worktree\"\n[worktree]\nbase_branch = \"{base}\"\n");
        let item = WorktreeItem::in_review_with(&settings, |project| {
            let main = git(project, &["rev-parse", "main"]);
            git_run(project, &["update-ref", reference, &main]);
        });
        let restarted = item.start_again();
        assert_eq!(restarted["base_branch"], base);
    }
}

#[test]
fn without_a_configured_base_the_branch_at_the_start_counts() {
    let item = WorktreeItem::in_review_with(
        "workspace_mode = \"worktree\"\n[finalize]\nagent = \"claude\"\n",
        commit_on_other_branch,
    );
    git_run(&item.project, &["checkout", "--quiet", "main"]);

    item.accept_and_merge();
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

/// S-1, whose `item finalize finish` was killed after the merge and before Done.
struct Interrupted {
    item: WorktreeItem,
    /// The commit that `main` got.
    merge: String,
}

impl Interrupted {
    fn with_worktree() -> Self {
        Self::killed_at(WorktreeItem::in_review(), "worktree list", true)
    }

    fn without_worktree() -> Self {
        Self::without_worktree_of(WorktreeItem::in_review())
    }

    fn without_worktree_of(item: WorktreeItem) -> Self {
        // Herdr is asked for the workspace of the worktree once that is gone.
        let interrupted = Self::killed_at(item, "workspace list", false);
        // The real Herdr asks Git, which does not list a removed worktree.
        let listed = interrupted.item.fake.join("worktree_path");
        fs::remove_file(listed).expect("forget it");
        interrupted
    }

    /// Killed at this call of `herdr`.
    fn killed_at(item: WorktreeItem, call: &str, has_worktree: bool) -> Self {
        let before = item.tip("main");
        item.accept_and_merge();
        let work = item.tip(WorktreeItem::BRANCH);
        let killed_at = item.fake.join("killed_at");
        fs::write(killed_at, format!("{call}\n")).expect("have it killed");

        let output = item.finish();

        assert_eq!(output.status.signal(), Some(9), "not killed: {output:?}");
        assert_eq!(item.tip("main^1"), before, "not merged");
        assert_eq!(item.tip("main^2"), work);
        assert_eq!(item.worktree_exists(), has_worktree);
        assert!(item.branch_exists());
        assert_eq!(item.status(), "review");
        assert_eq!(item.finalize()["state"], "pending");
        let merge = item.tip("main");
        Self { item, merge }
    }

    /// The finalizer is gone as well, so the human ends its round to accept the item once more.
    fn cancel(&self) {
        let cancel = ["item", "finalize", "cancel", "S-1", "--json"];
        self.item.json(&cancel);
    }

    /// Without its worktree, the brief has nothing to merge.
    fn accept(&self) {
        self.item.json(&["item", "move", "S-1", "done", "--json"]);
        let calls = self.item.herdr_calls();
        let brief = calls.rfind("agent prompt finalize-").expect("a brief");
        assert!(!calls[brief..].contains("git -C "), "{calls}");
    }

    /// The item is Done with the merge that it had. Returns the warnings.
    fn assert_done(&self, output: &Output) -> Vec<String> {
        let item = &self.item;
        assert_eq!(item.status(), "done", "{output:?}");
        assert_eq!(item.tip("main"), self.merge, "merged twice");
        let finalize = item.finalize();
        assert_eq!(finalize["state"], "completed");
        assert_eq!(finalize["merge_commit"], self.merge);
        let printed: Value = serde_json::from_slice(&output.stdout).expect("a complete result");
        serde_json::from_value(printed["warnings"].clone()).expect("warnings")
    }

    fn assert_clean(&self, output: &Output) {
        assert_eq!(self.assert_done(output), [""; 0]);
        assert!(!self.item.worktree_exists());
        assert!(!self.item.branch_exists());
    }

    fn assert_workspace_closed_last(&self) {
        let calls = self.item.herdr_calls();
        assert!(calls.ends_with("workspace close w8\n"), "{calls}");
    }

    /// `file` is in a checkout of the item's branch that is none of its own.
    fn assert_kept(&self, file: &Path, warnings: &[String]) {
        assert_eq!(fs::read_to_string(file).expect("my file"), "mine\n");
        let checkout = file.parent().expect("its checkout");
        let on = git(checkout, &["symbolic-ref", "--short", "HEAD"]);
        assert_eq!(on, WorktreeItem::BRANCH);
        let kept = "was not deleted: it is checked out in";
        assert!(warnings.iter().any(|it| it.contains(kept)), "{warnings:?}");
    }
}

/// The merge cannot be taken back, so whoever goes on has to find it and do the rest.
#[test]
fn a_finish_killed_after_the_merge_can_run_again() {
    let interrupted = Interrupted::with_worktree();

    let output = interrupted.item.finish();

    interrupted.assert_clean(&output);
    interrupted.assert_workspace_closed_last();
}

#[test]
fn an_item_whose_finish_was_killed_after_the_merge_can_be_accepted_again() {
    let interrupted = Interrupted::with_worktree();

    interrupted.cancel();
    interrupted.item.accept_and_merge();
    let output = interrupted.item.finish();

    interrupted.assert_clean(&output);
    interrupted.assert_workspace_closed_last();
}

#[test]
fn a_finish_killed_after_it_removed_the_worktree_can_run_again() {
    let interrupted = Interrupted::without_worktree();

    let output = interrupted.item.finish_from_removed_worktree();

    interrupted.assert_clean(&output);
    interrupted.assert_workspace_closed_last();
}

#[test]
fn an_item_whose_finish_was_killed_after_it_removed_the_worktree_can_be_accepted_again() {
    let interrupted = Interrupted::without_worktree();

    interrupted.cancel();
    interrupted.accept();
    let output = interrupted.item.finish();

    interrupted.assert_clean(&output);
    interrupted.assert_workspace_closed_last();
}

/// Its agent may be gone as well, and then the human takes its link away.
#[test]
fn an_unlinked_item_whose_finish_was_killed_can_be_accepted_again() {
    let interrupted = Interrupted::without_worktree();

    interrupted.cancel();
    interrupted.item.json(&["item", "unlink", "S-1", "--json"]);
    interrupted.accept();
    let output = interrupted.item.finish();

    interrupted.assert_clean(&output);
}

/// The worktree of the item is gone, so what is checked out by now belongs to the human.
#[test]
fn a_finish_that_runs_again_keeps_the_checkouts_of_others() {
    let interrupted = Interrupted::without_worktree();
    let item = &interrupted.item;
    let file = item.check_out_elsewhere();
    // Another branch, where the worktree was.
    let place = item.checkout.to_str().expect("utf-8");
    let add = ["worktree", "add", "--quiet", "-b", "mine", place];
    git_run(&item.project, &add);
    fs::write(item.checkout.join("local.env"), "mine\n").expect("write my file");

    let output = item.finish();

    let warnings = interrupted.assert_done(&output);
    interrupted.assert_kept(&file, &warnings);
    assert!(item.checkout.join("local.env").exists());
    let stays = format!("worktree {place} stays: it is on mine by now");
    assert!(warnings.contains(&stays), "{warnings:?}");
}

#[test]
fn an_item_that_is_accepted_again_keeps_the_checkouts_of_others() {
    let interrupted = Interrupted::without_worktree();
    interrupted.cancel();
    interrupted.accept();
    let file = interrupted.item.check_out_elsewhere();

    let output = interrupted.item.finish();

    let warnings = interrupted.assert_done(&output);
    interrupted.assert_kept(&file, &warnings);
}

/// It looks like the worktree of the item, which is on the same branch.
#[test]
fn an_item_that_is_accepted_again_does_not_take_the_checkout_of_others_for_its_own() {
    let interrupted = Interrupted::without_worktree();
    interrupted.cancel();
    let file = interrupted.item.check_out_elsewhere();
    interrupted.accept();
    // Its tab is where the repository is, and not in their checkout.
    assert_eq!(interrupted.item.finalize()["workspace_id"], "w1");
    let calls = interrupted.item.herdr_calls();
    assert!(!calls.contains("worktree open"), "{calls}");

    let output = interrupted.item.finish();

    let warnings = interrupted.assert_done(&output);
    interrupted.assert_kept(&file, &warnings);
}

/// Merging new commits of `main` has made the tip of the branch one that no check has run on. That
/// does not matter any more once it is in `main`.
#[test]
fn a_merged_item_is_accepted_again_without_its_worktree_for_the_checks() {
    let settings = format!(
        "{}[dod]\nenforce = \"block\"\nitems = [{{ text = \"tests pass\", check = \"true\" }}]\n",
        WorktreeItem::CONFIG
    );
    let item = WorktreeItem::in_review_with(&settings, |_| {});
    item.commit_on_main("theirs.txt");
    let interrupted = Interrupted::without_worktree_of(item);

    interrupted.cancel();
    let output = interrupted
        .item
        .run(&["item", "move", "S-1", "done", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let skipped = "S-1: Definition of Done checks skipped; all commits of its branch are in main";
    assert!(stderr.contains(skipped), "{stderr}");
    let output = interrupted.item.finish();

    interrupted.assert_clean(&output);
}

/// It happens on a detached HEAD, so nobody finds the worktree by its branch after that.
#[test]
fn an_item_whose_finish_was_killed_in_its_merge_is_not_done_without_it() {
    let item = WorktreeItem::in_review();
    item.accept_and_merge();
    // Git goes as well, as when the tab closes.
    let hook = item.project.join(".git/hooks/commit-msg");
    let kill = "#!/bin/sh\nkill -9 $(/bin/ps -o ppid= -p $PPID) $PPID\n";
    write_script(&hook, kill);
    let output = item.finish();
    assert_eq!(output.status.signal(), Some(9), "not killed: {output:?}");
    fs::remove_file(&hook).expect("remove the hook");
    item.json(&["item", "finalize", "cancel", "S-1", "--json"]);

    let back = item.refused_to_merge();

    let output = item.shell(&back).output().expect("run the command");
    assert!(output.status.success(), "{back}: {output:?}");
    item.accept_and_merge();
    item.finish();
    assert_eq!(item.status(), "done");
    let on_main = git(&item.project, &["show", "main:work.txt"]);
    assert_eq!(on_main, "change");
    assert!(!item.worktree_exists());
    assert!(!item.branch_exists());
}

#[test]
fn an_item_without_its_worktree_is_not_done_before_it_is_merged() {
    let item = WorktreeItem::in_review();
    item.remove_worktree();

    let back = item.refused_to_merge();
    let place = fs::canonicalize(item.checkout.parent().expect("its directory"))
        .expect("its real directory")
        .join(item.checkout.file_name().expect("its name"));
    let path = place.display().to_string().replace('\'', r"'\''");
    assert!(
        back.starts_with("git -C '")
            && back.contains(&format!(" worktree add --force -- '{path}' ")),
        "{back}"
    );
    assert!(back.ends_with(" 'scrum/demo-project/s-1'"), "{back}");
    // Nor is it when it has lost its link as well.
    item.json(&["item", "unlink", "S-1", "--json"]);
    assert_eq!(item.refused_to_merge(), back);

    // The human can still say so.
    item.json(&["item", "move", "S-1", "done", "--force", "--json"]);
    assert_eq!(item.status(), "done");
    assert!(item.branch_exists());
}

#[test]
fn an_item_whose_worktree_was_deleted_is_merged_once_it_is_back() {
    let item = WorktreeItem::in_review();
    fs::remove_dir_all(&item.checkout).expect("delete the directory");

    let back = item.refused_to_merge();

    let output = item.shell(&back).output().expect("run the command");
    assert!(output.status.success(), "{back}: {output:?}");
    item.accept_and_merge();
    item.finish();
    assert_eq!(item.status(), "done");
    assert!(!item.branch_exists());
}

/// Without an answer of Herdr, its worktree only seems to be gone.
#[test]
fn an_item_is_not_done_without_its_merge_while_herdr_does_not_answer() {
    let item = WorktreeItem::in_review();
    item.json(&["item", "unlink", "S-1", "--json"]);
    write_script(&item.herdr, "#!/bin/sh\necho 'no server' >&2\nexit 1\n");

    let output = item.run(&["item", "move", "S-1", "done", "--json"]);

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("list herdr worktrees"), "{stderr}");
    assert_eq!(item.status(), "review");
}

#[test]
fn an_item_with_nothing_to_merge_is_done_without_its_worktree() {
    let item = WorktreeItem::in_review();
    git_run(&item.checkout, &["reset", "--quiet", "--hard", "main"]);
    item.remove_worktree();
    let before = item.tip("main");

    item.json(&["item", "move", "S-1", "done", "--json"]);
    let output = item.finish();

    assert_eq!(item.status(), "done", "{output:?}");
    assert_eq!(item.tip("main"), before);
    assert!(!item.branch_exists());

    let item = WorktreeItem::in_review();
    item.remove_worktree();
    git_run(&item.project, &["branch", "-D", WorktreeItem::BRANCH]);
    item.json(&["item", "unlink", "S-1", "--json"]);
    item.json(&["item", "move", "S-1", "done", "--json"]);
    assert_eq!(item.status(), "done");
}

/// Nothing is merged in the directory of the human, and nothing is removed there, whatever has
/// become of the worktree that the board has created.
fn is_merged_without_the_checkout_of_others(item: &WorktreeItem) {
    is_merged_without_the_one_of(item, &item.check_out_elsewhere());
}

/// The same for the checkout with this `file` of the human.
fn is_merged_without_the_one_of(item: &WorktreeItem, file: &Path) {
    let mine = file.parent().expect("its checkout");
    let work = item.tip(WorktreeItem::BRANCH);

    let back = item.refused_to_merge();

    let on = git(mine, &["symbolic-ref", "--short", "HEAD"]);
    assert_eq!(on, WorktreeItem::BRANCH, "nobody has asked the human yet");
    item.merge_after(&back);
    assert_eq!(fs::read_to_string(file).expect("my file"), "mine\n");
    assert_eq!(git(mine, &["rev-parse", "HEAD"]), work);
    assert_eq!(git(mine, &["status", "--porcelain"]), "");
}

#[test]
fn the_checkout_of_others_stays_while_the_items_worktree_is_on_a_detached_head() {
    let item = WorktreeItem::in_review();
    git_run(&item.checkout, &["switch", "--quiet", "--detach"]);

    is_merged_without_the_checkout_of_others(&item);
}

#[test]
fn the_checkout_of_others_stays_while_the_items_worktree_is_removed() {
    let item = WorktreeItem::in_review();
    item.remove_worktree();

    is_merged_without_the_checkout_of_others(&item);
}

/// Nobody has recorded where its worktree was, and the checkout of the human has the same name.
#[test]
fn the_checkout_of_others_stays_if_it_is_named_like_the_worktree_of_an_old_item() {
    let item = WorktreeItem::of_an_older_version(WorktreeItem::CONFIG);
    item.remove_worktree();
    let second = item.temp.path().join("mine").join(WorktreeItem::DIRECTORY);

    is_merged_without_the_one_of(&item, &item.check_out_at(&second));
}

#[test]
fn an_item_that_an_older_version_has_started_is_merged_and_its_worktree_removed() {
    let item = WorktreeItem::of_an_older_version(WorktreeItem::CONFIG);
    // The first versions did not record that either. Only the history has the start.
    item.change("UPDATE item SET base_branch = NULL");

    item.accept_and_merge();
    let output = item.finish();

    assert_eq!(item.status(), "done", "{output:?}");
    assert_eq!(git(&item.project, &["show", "main:work.txt"]), "change");
    assert!(!item.worktree_exists());
    assert!(!item.branch_exists());
}

/// The human has worked on it in a worktree that they have created, where Herdr creates all of them.
#[test]
fn the_worktree_of_an_item_that_nobody_has_started_stays() {
    let item = WorktreeItem::of_an_older_version(WorktreeItem::CONFIG);
    item.change(
        "UPDATE item SET base_branch = NULL; DELETE FROM item_event WHERE kind = 'started'",
    );
    fs::write(item.project.join(".git/info/exclude"), "local.env\n").expect("ignore it");
    let file = item.checkout.join("local.env");
    fs::write(&file, "mine\n").expect("write my file");

    let merge = item.refused_to_merge();

    let output = item.shell(&merge).output().expect("run the command");
    assert!(output.status.success(), "{merge}: {output:?}");
    assert_eq!(git(&item.project, &["show", "main:work.txt"]), "change");
    item.json(&["item", "move", "S-1", "done", "--json"]);
    let output = item.finish();
    assert_eq!(item.status(), "done", "{output:?}");
    assert_eq!(fs::read_to_string(&file).expect("my file"), "mine\n");
    let on = git(&item.checkout, &["symbolic-ref", "--short", "HEAD"]);
    assert_eq!(on, WorktreeItem::BRANCH);
}

/// Without a Base Branch on record it is the one of the main checkout, but never that of the item.
#[test]
fn an_item_is_not_merged_into_its_own_branch() {
    for recorded in ["NULL", "'scrum/demo-project/s-1'"] {
        let settings = "workspace_mode = \"worktree\"\n[finalize]\nagent = \"claude\"\n";
        let item = WorktreeItem::in_review_with(settings, |_| {});
        item.change(&format!("UPDATE item SET base_branch = {recorded}"));
        item.remove_worktree();
        git_run(&item.project, &["switch", "--quiet", WorktreeItem::BRANCH]);

        let output = item.run(&["item", "move", "S-1", "done", "--json"]);

        assert_eq!(item.status(), "review", "{recorded}: {output:?}");
        assert_eq!(output.status.code(), Some(1), "{recorded}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        let why = "scrum/demo-project/s-1 is its own branch";
        assert!(stderr.contains(why), "{recorded}: {stderr}");

        git_run(&item.project, &["switch", "--quiet", "main"]);
        let back = item.refused_to_merge();
        item.merge_after(&back);
    }
}

fn base_ref_name(base: &str) -> &'static str {
    match base {
        "origin/main" => "refs/remotes/origin/main",
        "v1" => "refs/tags/v1",
        other => panic!("not a ref of the test: {other}"),
    }
}

/// The Base Branch can be a remote-tracking branch or a tag. Once the work is there, accepting
/// it changes neither, whether the worktree is still there or its work has been merged already.
#[test]
fn an_item_already_merged_into_a_remote_branch_or_tag_can_be_accepted() {
    for base in ["origin/main", "v1"] {
        for with_worktree in [true, false] {
            let item = WorktreeItem::in_review();
            let work = item.tip(WorktreeItem::BRANCH);
            let main = item.tip("main");
            let reference = base_ref_name(base);
            git_run(&item.project, &["update-ref", reference, &work]);
            item.change(&format!("UPDATE item SET base_branch = '{base}'"));
            if !with_worktree {
                item.remove_worktree();
            }

            item.json(&["item", "move", "S-1", "done", "--json"]);
            assert_eq!(item.finalize()["base_ref"], base, "{base}");
            let output = item.finish();

            assert_eq!(
                item.status(),
                "done",
                "{base}, worktree {with_worktree}: {output:?}"
            );
            assert!(!item.branch_exists(), "{base}, worktree {with_worktree}");
            assert_eq!(
                item.tip(reference),
                work,
                "{base}, worktree {with_worktree}"
            );
            assert_eq!(item.tip("main"), main, "{base}, worktree {with_worktree}");
            assert_eq!(
                git(&item.project, &["branch", "--list", base]),
                "",
                "{base}: a local branch was created"
            );
        }
    }
}

/// Work can only be merged into a local branch. A remote-tracking branch or a tag is refused
/// with what to set instead, and nothing moves there.
#[test]
fn an_item_to_merge_into_a_remote_branch_or_tag_is_refused() {
    for base in ["origin/main", "v1", "no-such-base"] {
        for with_worktree in [true, false] {
            let item = WorktreeItem::in_review();
            let main = item.tip("main");
            let reference = (base != "no-such-base").then(|| base_ref_name(base));
            if let Some(reference) = reference {
                git_run(&item.project, &["update-ref", reference, &main]);
            }
            item.change(&format!("UPDATE item SET base_branch = '{base}'"));
            if !with_worktree {
                item.remove_worktree();
            }

            let calls = item.herdr_calls();
            let output = item.run(&["item", "move", "S-1", "done", "--json"]);

            let said = format!("{base}, worktree {with_worktree}: {output:?}");
            assert_eq!(output.status.code(), Some(1), "{said}");
            assert_eq!(item.status(), "review", "{said}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            let why = format!("base branch {base} is not a local branch");
            assert!(stderr.contains(&why), "{said}: {stderr}");
            assert!(
                stderr.contains("[worktree] base_branch"),
                "{said}: {stderr}"
            );
            let calls = item.herdr_calls().split_off(calls.len());
            assert!(!calls.contains("agent start"), "{said}: {calls}");
            if let Some(reference) = reference {
                assert_eq!(item.tip(reference), main, "{said}");
            }
            assert_eq!(item.tip("main"), main, "{said}");
            assert!(item.branch_exists(), "{said}");
            assert_eq!(
                git(&item.project, &["branch", "--list", base]),
                "",
                "{said}: a local branch was created"
            );
        }
    }
}

/// The main checkout is the human's as well, and Herdr lists it with the worktrees.
#[test]
fn an_item_is_not_merged_in_the_main_checkout() {
    let item = WorktreeItem::in_review();
    item.remove_worktree();
    git_run(&item.project, &["switch", "--quiet", WorktreeItem::BRANCH]);
    let entry = serde_json::json!({
        "path": item.project, "branch": WorktreeItem::BRANCH, "is_linked_worktree": false,
    });
    let listed = item.fake.join("earlier_worktrees");
    fs::write(&listed, format!("{entry},")).expect("list it");

    let back = item.refused_to_merge();

    fs::remove_file(listed).expect("it is on main from now on");
    item.merge_after(&back);
    let on = git(&item.project, &["symbolic-ref", "--short", "HEAD"]);
    assert_eq!(on, "main");
}

/// For example because its disk is not mounted.
#[test]
fn an_item_is_not_done_while_its_repository_is_not_there() {
    let item = WorktreeItem::in_review();
    item.json(&["item", "new", "no branch", "--json"]);
    item.json(&["item", "move", "S-2", "ready", "--json"]);
    item.json(&["item", "move", "S-2", "in-progress", "--json"]);
    item.json(&["item", "move", "S-2", "review", "--json"]);
    let away = item.project.with_file_name("away");
    fs::rename(&item.project, &away).expect("unmount it");
    let run = |args: &[&str]| {
        let args = [&["--board", "demo-project"], args].concat();
        let cwd = item.temp.path();
        scrum_with_fake(
            &item.state,
            &item.config,
            cwd,
            &item.herdr,
            &item.log,
            None,
            &args,
        )
    };

    let refused = run(&["item", "move", "S-1", "done", "--json"]);

    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    let place = item.project.file_name().expect("its name");
    assert!(stderr.contains("S-1 stays in Review"), "{stderr}");
    assert!(stderr.contains(place.to_str().expect("utf-8")), "{stderr}");
    // There is nothing to merge of this one.
    let accepted = run(&["item", "move", "S-2", "done", "--json"]);
    assert!(accepted.status.success(), "{accepted:?}");

    fs::rename(&away, &item.project).expect("mount it");
    assert_eq!(item.status(), "review");
    item.accept_and_merge();
    item.finish();
    assert_eq!(item.status(), "done");
    assert!(!item.branch_exists());
}

#[test]
fn a_finish_without_the_repository_leaves_the_item_in_review() {
    let item = WorktreeItem::in_review();
    item.accept_and_merge();
    let away = item.project.with_file_name("away");
    fs::rename(&item.project, &away).expect("unmount it");

    let output = item.finish();

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("S-1 stays in Review"), "{stderr}");
    fs::rename(&away, &item.project).expect("mount it");
    assert_eq!(item.status(), "review");
    item.accept_and_merge();
    item.finish();
    assert_eq!(item.status(), "done");
}

#[test]
fn an_item_whose_repository_is_not_there_can_be_forced_to_done() {
    let item = WorktreeItem::in_review();
    let away = item.project.with_file_name("away");
    fs::rename(&item.project, &away).expect("unmount it");

    let force = ["item", "move", "S-1", "done", "--force", "--json"];
    let args = [&["--board", "demo-project"], &force[..]].concat();
    let cwd = item.temp.path();
    let output = scrum_with_fake(
        &item.state,
        &item.config,
        cwd,
        &item.herdr,
        &item.log,
        None,
        &args,
    );

    assert!(output.status.success(), "{output:?}");
    fs::rename(&away, &item.project).expect("mount it");
    assert_eq!(item.status(), "done");
    assert!(item.branch_exists());
}

/// The round knows no branch, so it would not merge one that is there by now.
#[test]
fn a_finish_does_not_leave_out_a_branch_that_has_come_back() {
    let item = WorktreeItem::in_review();
    let work = item.tip(WorktreeItem::BRANCH);
    item.remove_worktree();
    git_run(&item.project, &["branch", "-D", WorktreeItem::BRANCH]);
    item.json(&["item", "move", "S-1", "done", "--json"]);
    git_run(&item.project, &["branch", WorktreeItem::BRANCH, &work]);

    let output = item.finish();

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(item.status(), "review");
    let finalize = item.finalize();
    assert_eq!(finalize["state"], "failed");
    let why = finalize["note"].as_str().expect("a reason");
    assert!(why.contains("Accept S-1 again"), "{why}");
}

/// The board follows the user, so it often is where the item is.
#[test]
fn a_board_in_the_items_workspace_outlives_it() {
    let item = WorktreeItem::in_review();
    item.accept_and_merge();
    let board = "\"scrum_board\":\"demo-project\"";
    add_pane(&item.log, "w8:p1", "w8:t1", "");
    add_pane(&item.log, "w8:p5", "w8:t1", board);
    add_pane(&item.log, "w1:p1", "w1:t1", "");
    let state = PathBuf::from(format!("{}.state", item.log.display()));
    fs::write(state.join("focus"), "w1:p1\n").expect("write the focus");

    let output = item.finish();

    assert_eq!(output.status.signal(), Some(9), "not killed: {output:?}");
    assert_eq!(item.status(), "done");
    let calls = item.herdr_calls();
    // The user is elsewhere and must not be interrupted.
    let moved = "pane move w8:p5 --new-tab --workspace w1 --label Scrum --no-focus\n";
    let moved_at = calls.find(moved).unwrap_or_else(|| panic!("{calls}"));
    assert!(
        calls[moved_at..].ends_with("workspace close w8\n"),
        "{calls}"
    );
    let focus = fs::read_to_string(state.join("focus")).expect("the focus");
    assert_eq!(focus, "w1:p1\n");
    let left: Vec<String> = fs::read_dir(state.join("panes"))
        .expect("panes")
        .map(|entry| fs::read_to_string(entry.expect("entry").path()).expect("tokens"))
        .collect();
    assert!(left.iter().any(|tokens| tokens == board), "{left:?}");
}

/// Closing it would lose what the user has typed there.
#[test]
fn a_board_that_cannot_move_keeps_the_items_workspace_open() {
    let item = WorktreeItem::in_review();
    item.accept_and_merge();
    let board = "\"scrum_board\":\"demo-project\"";
    add_pane(&item.log, "w8:p5", "w8:t1", board);
    let state = PathBuf::from(format!("{}.state", item.log.display()));
    fs::write(state.join("moves_refused"), "").expect("refuse moves");

    let output = item.finish();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(item.status(), "done");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("warning: close workspace w8"), "{stderr}");
    assert!(!item.herdr_calls().contains("workspace close w8"));
}

/// The main checkout often sits on a branch that is ahead of `main`. Those
/// commits are not the item's, so accepting it must not bring them along.
#[test]
fn only_the_items_commits_reach_the_base_branch() {
    let item = WorktreeItem::in_review_with(WorktreeItem::CONFIG, commit_on_other_branch);
    git_run(&item.project, &["tag", "before", "main"]);

    item.accept_and_merge();
    item.finish();

    assert_eq!(item.status(), "done");
    assert_eq!(new_commits(&item.project, "before", "main"), "feature");
    // The main checkout is none of the finalizer's business here.
    assert_eq!(
        git(&item.project, &["symbolic-ref", "--short", "HEAD"]),
        "other"
    );
    assert_eq!(git(&item.project, &["status", "--porcelain"]), "");
    assert!(!item.project.join("work.txt").exists());
}

/// Merging first and testing later used to leave a broken Base Branch behind.
#[test]
fn failed_tests_leave_the_base_branch_alone() {
    let item = WorktreeItem::in_review();
    let main = item.tip("main");
    item.accept_and_merge();

    let output = item.report("fail", "2 tests failed");

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(item.tip("main"), main);
    assert!(!item.project.join("work.txt").exists());
    assert_eq!(item.status(), "review");
    let finalize = item.finalize();
    assert_eq!(finalize["state"], "failed");
    assert_eq!(finalize["note"], "2 tests failed");

    // Once that is fixed, the item can be accepted again.
    item.accept_and_merge();
    item.finish();
    assert_eq!(item.status(), "done");
    assert_eq!(new_commits(&item.project, &main, "main"), "feature");
}

#[test]
fn the_finalizer_works_in_the_items_checkout() {
    let item = WorktreeItem::in_review();

    item.json(&["item", "move", "S-1", "done", "--json"]);

    let calls = item.herdr_calls();
    let tab = format!(
        "tab create --workspace w8 --cwd {} --label [S-1] review me · finalize",
        item.checkout.display()
    );
    assert!(calls.contains(&tab), "{calls}");
}

#[test]
fn a_main_checkout_on_the_base_branch_moves_along() {
    let item = WorktreeItem::in_review_with(WorktreeItem::CONFIG, |project| {
        fs::write(project.join("mine.txt"), "committed\n").expect("write");
        git_run(project, &["add", "mine.txt"]);
        git_run(project, &["commit", "--quiet", "-m", "mine"]);
    });
    // Nothing the item touches.
    fs::write(item.project.join("mine.txt"), "edited\n").expect("edit");

    item.accept_and_merge();
    item.finish();

    assert_eq!(item.status(), "done");
    let read = |file| fs::read_to_string(item.project.join(file)).expect("read");
    assert_eq!(read("work.txt"), "change\n");
    assert_eq!(read("mine.txt"), "edited\n");
    assert_eq!(
        git(&item.project, &["status", "--porcelain"]),
        "M mine.txt",
        "only the user's own edit"
    );
}

#[test]
fn the_base_branch_does_not_overwrite_uncommitted_files() {
    for ignored in [false, true] {
        let item = WorktreeItem::in_review();
        // Both would throw the user's file away or move it about.
        git_run(&item.project, &["config", "merge.autostash", "true"]);
        if ignored {
            fs::write(item.project.join(".git/info/exclude"), "work.txt\n").expect("ignore");
        }
        let mine = item.project.join("work.txt");
        fs::write(&mine, "mine\n").expect("write my file");
        let main = item.tip("main");
        item.accept_and_merge();

        let output = item.finish();

        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(fs::read_to_string(&mine).expect("my file"), "mine\n");
        assert_eq!(item.tip("main"), main);
        assert_eq!(item.status(), "review");
        let finalize = item.finalize();
        assert_eq!(finalize["state"], "failed");
        let reason = finalize["note"].as_str().expect("a reason");
        assert!(reason.contains("is on main"), "{reason}");
        assert!(reason.contains("work.txt"), "{reason}");
        // The next round and a restart look for the checkout by its branch.
        assert_eq!(
            git(&item.checkout, &["symbolic-ref", "--short", "HEAD"]),
            WorktreeItem::BRANCH
        );

        fs::remove_file(&mine).expect("move my file away");
        item.accept_and_merge();
        item.finish();
        assert_eq!(item.status(), "done");
    }
}

/// Another item may be merged while this one's tests run. They say nothing about
/// the two together.
#[test]
fn a_moved_base_branch_is_merged_and_tested_again() {
    for checked_out in [true, false] {
        let item = WorktreeItem::in_review();
        item.accept_and_merge();
        item.commit_on_main("theirs.txt");
        if !checked_out {
            git_run(&item.project, &["checkout", "--quiet", "-b", "elsewhere"]);
        }
        let theirs = item.tip("main");

        let output = item.finish();

        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("Run `git merge main`"), "{stderr}");
        assert_eq!(item.tip("main"), theirs);
        assert_eq!(item.status(), "review");
        assert_eq!(item.finalize()["state"], "pending", "the round goes on");

        item.merge_as_briefed();
        assert!(item.checkout.join("theirs.txt").exists(), "for the tests");
        item.finish();

        assert_eq!(item.status(), "done");
        assert_eq!(git(&item.project, &["rev-parse", "main^1"]), theirs);
        assert_eq!(new_commits(&item.project, &theirs, "main"), "feature");
    }
}

#[test]
fn merge_args_shape_the_merge_into_the_base_branch() {
    let settings = |args: &str| format!("{}merge_args = {args}\n", WorktreeItem::CONFIG);
    let merged = |args: &str| {
        let item = WorktreeItem::in_review_with(&settings(args), |_| {});
        let main = item.tip("main");
        item.accept_and_merge();
        let work = item.tip(WorktreeItem::BRANCH);
        item.finish();
        (item, main, work)
    };

    let (item, main, work) = merged(r#"["--no-ff", "--log"]"#);
    assert_eq!(item.status(), "done");
    assert_eq!(item.tip("main^1"), main);
    assert_eq!(item.tip("main^2"), work);
    assert_eq!(item.finalize()["merge_commit"], item.tip("main"));
    let message = git(&item.project, &["log", "-1", "--format=%B", "main"]);
    let title = format!("Merge branch '{}'\n", WorktreeItem::BRANCH);
    assert!(message.starts_with(&title), "{message}");
    assert!(message.contains("  feature"), "no --log: {message}");

    let (item, _, work) = merged(r#"["--ff-only"]"#);
    assert_eq!(item.status(), "done");
    assert_eq!(item.tip("main"), work);
    assert!(!item.branch_exists());

    // These do not merge the branch, so it would look unmerged forever.
    for args in [r#"["--squash"]"#, r#"["--no-ff", "--no-commit"]"#] {
        let (item, main, _) = merged(args);
        assert_eq!(item.status(), "review", "{args}");
        assert!(item.branch_exists(), "{args}");
        assert_eq!(item.tip("main"), main, "{args}");
        let reason = item.finalize()["note"].to_string();
        assert!(reason.contains("check [finalize] merge_args"), "{reason}");
        assert_eq!(git(&item.checkout, &["status", "--porcelain"]), "");
        assert_eq!(
            git(&item.checkout, &["symbolic-ref", "--short", "HEAD"]),
            WorktreeItem::BRANCH
        );
    }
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
    let [notifier, sent] = ["notify.sh", "sent"].map(|name| item.temp.path().join(name));
    let script = format!("#!/bin/sh\necho \"$2\" >> '{}'\n", sent.display());
    write_script(&notifier, script);
    let notifications = format!(
        "[notifications]\nenabled = true\ncommand = \"{}\"\n",
        notifier.display()
    );
    write_config(
        &item.config,
        &format!("{}{notifications}", WorktreeItem::CONFIG),
    );
    let main = item.tip("main");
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
    let sent = fs::read_to_string(&sent).expect("a notification");
    assert_eq!(sent.lines().count(), 1, "{sent}");
    assert!(
        sent.starts_with("S-1 needs you: the merge failed · "),
        "{sent}"
    );
    assert!(notes.exists(), "the uncommitted file was deleted");
    assert_eq!(item.tip("main"), main);
    let calls = item.herdr_calls();
    assert!(!calls.contains("workspace close"), "{calls}");
    assert!(!calls.contains("tab close"), "{calls}");
}

/// `git status` and `git worktree remove` go by a setting of the user, under
/// which a new file that nobody committed would get lost without a word.
#[test]
fn a_file_that_git_does_not_show_keeps_the_item_in_review_as_well() {
    // The second one has nothing to merge: its agent has committed nothing.
    for committed in [true, false] {
        let item = WorktreeItem::in_review();
        let hide = ["config", "status.showUntrackedFiles", "no"];
        git_run(&item.project, &hide);
        if !committed {
            git_run(&item.checkout, &["reset", "--quiet", "--hard", "main"]);
        }
        let main = item.tip("main");
        item.accept_and_merge();
        let new = item.checkout.join("new.txt");
        fs::write(&new, "not committed\n").expect("write");

        let output = item.finish();

        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(item.status(), "review");
        let finalize = item.finalize();
        assert_eq!(finalize["state"], "failed");
        let reason = finalize["note"].as_str().expect("a reason");
        assert!(reason.contains("modified or untracked files"), "{reason}");
        assert!(new.exists(), "the file was deleted");
        assert_eq!(item.tip("main"), main);
    }
}

#[test]
fn the_worktree_workspace_opens_again_after_the_human_has_closed_it() {
    let item = WorktreeItem::in_review();
    close_surface(&item.herdr, &item.log, "workspace", "w8");
    let workspace = item.accept_and_merge();
    assert_eq!(workspace, "w8");
    assert!(!item.herdr_calls().contains("workspace create"));

    let output = item.finish();

    assert_eq!(output.status.signal(), Some(9), "not killed: {output:?}");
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
        let output = herdr_scrum()
            .args(["item", "finalize", "start", "S-1", "--dry-run"])
            .current_dir(&item.project)
            .env("PATH", path_with_git("/usr/bin:/bin"))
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

/// Nothing in Git names the item any more: there is no merge commit, and its branch is deleted.
#[test]
fn an_item_that_was_merged_without_a_merge_commit_is_among_what_is_pushed() {
    let settings = format!("{}merge_args = [\"--ff-only\"]\n", WorktreeItem::CONFIG);
    let item = WorktreeItem::in_review_with(&settings, |project| {
        let origin = project.with_file_name("origin.git");
        let origin = origin.to_str().expect("utf-8");
        git_run(project, &["init", "-q", "--bare", "-b", "main", origin]);
        git_run(project, &["remote", "add", "origin", origin]);
        git_run(project, &["push", "-q", "-u", "origin", "main"]);
    });
    item.accept_and_merge();
    let output = item.finish();
    assert_eq!(item.status(), "done", "{output:?}");
    assert!(!item.branch_exists());

    let pushed = item.json(&["push", "--yes", "--json"]);
    assert_eq!(pushed["commits"], 1);
    assert_eq!(pushed["items"][0]["key"], "S-1");
    assert_eq!(pushed["items"][0]["status"], "done");
    assert_eq!(item.tip("origin/main"), item.tip("main"));
    let shown = item.json(&["item", "show", "S-1", "--json"]);
    let last = shown["events"].as_array().and_then(|all| all.last());
    assert_eq!(last.expect("an event")["kind"], "pushed", "{shown}");
}

impl WorktreeItem {
    /// While it is being merged, `main` moves on, and its Finalizer merges that. Whatever `more`
    /// does in the checkout gets into the same commit.
    fn merge_with(&self, theirs: &str, more: &str) {
        self.commit_on_main(theirs);
        self.merge_as_briefed();
        let commit = format!("{more}; git add -A && git commit -q --amend --no-edit");
        let output = self.shell(&commit).output().expect("run the command");
        assert!(output.status.success(), "{commit}: {output:?}");
    }

    /// The notes of the history about Extra Changes.
    fn extra_changes_in_history(&self) -> Vec<String> {
        let shown = self.json(&["item", "show", "S-1", "--json"]);
        let events = shown["events"].as_array().expect("events").iter();
        let extra = events.filter(|event| event["kind"] == "extra_changes");
        extra
            .map(|event| event["note"].as_str().expect("a note").to_string())
            .collect()
    }
}

#[test]
fn the_human_hears_which_files_a_merge_commit_also_changes() {
    if !can_merge_again() {
        return;
    }
    let item = WorktreeItem::in_review();
    item.json(&["item", "move", "S-1", "done", "--json"]);
    item.merge_with(
        "theirs.txt",
        "echo more > also.txt; echo more >> theirs.txt",
    );
    let commit = item.tip(WorktreeItem::BRANCH);

    // It ends together with its workspace, so its exit status says nothing.
    let output = item.finish();

    assert_eq!(item.status(), "done", "{output:?}");
    assert_eq!(git(&item.project, &["show", "main:also.txt"]), "more");
    let printed: Value = serde_json::from_slice(&output.stdout).expect("json");
    let command = format!(
        "git -C {} show --remerge-diff {}",
        printed["finalize"]["source_checkout"]
            .as_str()
            .expect("a directory"),
        &commit[..12]
    );
    let expected = serde_json::json!([{
        "commit": commit,
        "files": ["also.txt", "theirs.txt"],
        "more": 0,
        "command": command,
    }]);
    assert_eq!(printed["extra_changes"], expected);
    assert_eq!(printed["warnings"], serde_json::json!([]));
    for args in [&["item", "show"][..], &["item", "finalize", "show"]] {
        let shown = item.json(&[args, &["S-1", "--json"]].concat());
        assert_eq!(shown["extra_changes"], expected, "{args:?}");
    }
    let note = format!(
        "merge commit {} also changes files that had no conflict: also.txt, theirs.txt; \
         see `{command}`",
        &commit[..7]
    );
    assert_eq!(item.extra_changes_in_history(), [note.as_str()]);
    for args in [&["item", "show"][..], &["item", "finalize", "show"]] {
        let shown = item.run(&[args, &["S-1"]].concat());
        let shown = String::from_utf8_lossy(&shown.stdout).into_owned();
        assert_eq!(shown.matches(&note).count(), 1, "{args:?}: {shown}");
    }
    let shown = item.shell(&command).output().expect("run the command");
    let shown = String::from_utf8_lossy(&shown.stdout).into_owned();
    assert_eq!(shown.matches("\n+more").count(), 2, "{shown}");
}

/// The human has seen what the item had when they accepted it, a merge with more changes included.
#[test]
fn nothing_is_said_about_an_accepted_merge_and_one_as_git_makes_it() {
    let item = WorktreeItem::in_review();
    item.commit_on_main("earlier.txt");
    let merge = "git merge -q --no-commit main; echo more > also.txt; git add -A; git commit -qm m";
    let output = item.shell(merge).output().expect("merge");
    assert!(output.status.success(), "{output:?}");
    item.json(&["item", "move", "S-1", "done", "--json"]);
    item.merge_with("theirs.txt", "true");

    let finish = item
        .report_command("finish", "merged")
        .replace(" --json", "");
    let output = item.shell(&finish).output().expect("finish");

    assert_eq!(item.status(), "done", "{output:?}");
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(printed.starts_with("S-1 merged and finalized; moved to Done\nnote: merged\n"));
    for said in [&output.stdout, &output.stderr] {
        let said = String::from_utf8_lossy(said);
        assert!(!said.contains("merge commit"), "{said}");
    }
    assert_eq!(item.extra_changes_in_history(), [""; 0]);
}

#[test]
fn an_item_is_merged_if_git_cannot_look_for_extra_changes() {
    let real = with_git("sh").args(["-c", "command -v git"]).output();
    let real = String::from_utf8(real.expect("run sh").stdout).expect("utf-8");
    for (case, warnings) in [
        ("--version) echo 'git version 2.34.1'; exit 0", 0),
        ("merge-tree) echo 'no merge today' >&2; exit 128", 1),
    ] {
        let item = WorktreeItem::in_review();
        item.json(&["item", "move", "S-1", "done", "--json"]);
        item.merge_with("theirs.txt", "echo more > also.txt");
        let bin = item.temp.path().join("old");
        fs::create_dir(&bin).expect("mkdir");
        let script = format!(
            "#!/bin/sh\ncase \"$1\" in {case};; esac\nexec '{}' \"$@\"\n",
            real.trim()
        );
        write_script(bin.join("git"), &script);

        let path = format!("{}:{}", bin.display(), path_with_git("/usr/bin:/bin"));
        let mut finish = item.shell(&item.report_command("finish", "merged"));
        let output = finish.env("PATH", path).output().expect("finish");

        assert_eq!(item.status(), "done", "{case}: {output:?}");
        assert_eq!(git(&item.project, &["show", "main:also.txt"]), "more");
        assert_eq!(item.extra_changes_in_history(), [""; 0], "{case}");
        let printed: Value = serde_json::from_slice(&output.stdout).expect("json");
        assert_eq!(printed["extra_changes"], serde_json::json!([]));
        let said = printed["warnings"].as_array().expect("warnings");
        assert_eq!(said.len(), warnings, "{case}: {said:?}");
        if let Some(said) = said.first().and_then(Value::as_str) {
            let why = "were not checked for changes beyond the merge: git merge-tree failed: \
                       no merge today";
            assert!(said.contains(why), "{said}");
        }
    }
}
