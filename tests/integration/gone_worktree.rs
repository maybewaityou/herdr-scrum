//! An item on a board in `worktree` mode whose branch exists, but is not checked out in a
//! worktree. The main checkout holds something else, so nothing that runs there says anything
//! about the item.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::Value;

use crate::auto_accept::{BOTH, status};
use crate::auto_review::{AUTO, Board, succeeded};
use crate::common::{git, list_agents, record_worktree, with_git};
use crate::own_worktree::{BRANCH, canonical, checkout, commit, ran, returned_commits};

const WORKTREE: &str = "[boards.demo]\nworkspace_mode = \"worktree\"\n";

/// How a worktree gets lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lost {
    /// By `git worktree remove`.
    Removed,
    /// Somebody has deleted its directory, and Git still has it on record.
    Deleted,
}

const WAYS: [Lost; 2] = [Lost::Removed, Lost::Deleted];

/// S-1 with one commit in its worktree. The main checkout lacks it.
struct Item {
    board: Board,
    checkout: PathBuf,
    commit: String,
}

impl Item {
    /// Its only check says where it ran, and passes on the commit of the item.
    fn started(enforce: &str, more: &str) -> Self {
        let board = Board::with_an_item("");
        configure(&board, enforce, &format!("{more}{WORKTREE}"));
        board.ok(&["item", "start", "S-1", "--agent", "claude"]);
        let checkout = checkout(&board);
        let commit = commit(&checkout, "ok");
        Self {
            board,
            checkout,
            commit,
        }
    }

    /// The same on a board with Automatic Review and no Definition of Done check commands.
    fn without_checks() -> Self {
        let board = Board::with_an_item("");
        board.configure(&format!("{AUTO}{WORKTREE}"));
        board.ok(&["item", "start", "S-1", "--agent", "claude"]);
        let checkout = checkout(&board);
        let commit = commit(&checkout, "ok");
        Self {
            board,
            checkout,
            commit,
        }
    }

    fn lose_worktree(&self, how: Lost) {
        match how {
            Lost::Removed => {
                let path = self.checkout.to_str().expect("UTF-8");
                git(&self.board.project, &["worktree", "remove", path]);
                // Herdr lists what Git does.
                let listed = self.checkout.with_file_name("worktree_path");
                fs::remove_file(listed).expect("forget it");
            }
            Lost::Deleted => fs::remove_dir_all(&self.checkout).expect("delete"),
        }
    }

    /// Run the command that `said` gives, like a human who pastes it into some shell, and let
    /// Herdr list the worktree again, as it follows what Git has.
    fn reopen_as_told(&self, said: &str) {
        let (_, command) = said.split_once("open it again with `").expect("the way");
        let (command, _) = command.split_once('`').expect("the end of the command");
        assert!(command.starts_with("git -C "), "{command}");
        run_as_a_human(&self.board, command);
        assert_eq!(git(&self.checkout, &["branch", "--show-current"]), BRANCH);
        let listed = self.checkout.with_file_name("worktree_path");
        fs::write(listed, self.checkout.to_str().expect("UTF-8")).expect("list it");
    }

    /// The workspace of the worktree is no longer open in Herdr, as after a restart of it.
    fn close_workspace(&self) {
        let _ = fs::remove_file(self.checkout.with_file_name("worktree_workspace"));
    }

    /// Move its worktree to where Herdr would name a worktree of its branch, `base`.
    fn move_checkout(&self, to: &Path) {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).expect("mkdir");
        }
        let from = self.checkout.to_str().expect("UTF-8");
        let to_text = to.to_str().expect("UTF-8");
        git(&self.board.project, &["worktree", "move", from, to_text]);
        fs::write(self.checkout.with_file_name("worktree_path"), to_text).expect("write");
        // As if it had been created there.
        let database = self.board.temp.path().join("state/scrum.db");
        record_worktree(&database, "demo", "S-1", to);
    }

    /// The human checks out the branch in a directory of their own, with a file there that Git
    /// ignores. Returns that file.
    fn check_out_elsewhere(&self) -> PathBuf {
        let project = &self.board.project;
        let mine = self.board.temp.path().join("mine");
        let path = mine.to_str().expect("UTF-8");
        git(project, &["worktree", "add", "--quiet", path, BRANCH]);
        // Herdr lists what Git does.
        let entry = serde_json::json!({
            "path": path, "branch": BRANCH, "is_linked_worktree": true,
        });
        let listed = self.checkout.with_file_name("earlier_worktrees");
        fs::write(listed, format!("{entry},")).expect("list it");
        fs::write(project.join(".git/info/exclude"), "local.env\n").expect("ignore it");
        let file = mine.join("local.env");
        fs::write(&file, "mine\n").expect("write my file");
        file
    }

    /// Why Automatic Review has stopped. It has left the item to the human, once, and not to
    /// its agent.
    fn stopped(&self) -> (String, String) {
        let shown = self.board.show();
        assert_eq!(shown["item"]["status"], "review");
        assert_eq!(shown["auto_review"]["step"], "stopped", "{shown}");
        assert_eq!(self.board.events("auto_rework_requested"), 0);
        let text = |name: &str| {
            let text = shown["auto_review"][name].as_str();
            text.unwrap_or_default().to_string()
        };
        let (cause, note) = (text("stop_cause"), text("note"));
        self.board.ok(&["sync"]);
        let told = self.board.notifications();
        let told: Vec<&str> = told.lines().filter(|line| line.contains(&note)).collect();
        assert_eq!(told.len(), 1, "{told:?}");
        (cause, note)
    }
}

fn configure(board: &Board, enforce: &str, more: &str) {
    let ran = format!("{}.ran", board.log.display());
    board.configure(&format!(
        "[dod]\nenforce = \"{enforce}\"\n\
         items = [{{ text = \"tests pass\", check = \"pwd -P >> {ran}; test -f ok\" }}]\n{more}"
    ));
}

fn is_refusal(said: &str) -> bool {
    said.contains("S-1 cannot be checked: its branch has no worktree here; open it again with `")
}

/// The warning after the directory of a worktree was deleted and it was created again.
///
/// Git reports resolved paths, so on systems where the temporary directory has a symbolic
/// link in its path, the warning may name another spelling of `path`.
fn assert_recreated_warning(said: &str, key: &str, path: &Path) {
    let prefix = format!("{key}: the directory of its worktree ");
    let suffix = " was deleted; the worktree was created again at the same place, and \
                  uncommitted changes that were in it are gone";
    let at = said
        .find(&prefix)
        .unwrap_or_else(|| panic!("no warning in: {said}"));
    let rest = &said[at + prefix.len()..];
    let (shown, _) = rest
        .split_once(suffix)
        .unwrap_or_else(|| panic!("incomplete warning: {said}"));
    let shown = Path::new(shown);
    let same = shown == path
        || match (std::fs::canonicalize(shown), std::fs::canonicalize(path)) {
            (Ok(shown), Ok(path)) => shown == path,
            _ => false,
        };
    assert!(same, "{shown:?} is not {}: {said}", path.display());
}

/// The command between the backticks that `said` gives.
fn command_in(said: &str) -> String {
    let (_, rest) = said.split_once(" with `").expect("a command is given");
    let (command, _) = rest.split_once('`').expect("the end of the command");
    command.to_string()
}

/// Run `command` as a human would paste it into a shell.
fn run_in_shell(command: &str) {
    let mut shell = with_git("sh");
    shell.args(["-c", command]).current_dir("/");
    succeeded(shell.output().expect("run the command"));
}

/// The same with the stand-in for `herdr` on its `PATH`.
fn run_as_a_human(board: &Board, command: &str) {
    let mut shell = with_git("sh");
    let own = shell.get_envs().find(|(name, _)| *name == "PATH");
    let own = own.and_then(|(_, path)| path.map(|path| path.to_os_string()));
    let own = own.or_else(|| std::env::var_os("PATH")).expect("a PATH");
    let programs = board.temp.path().to_path_buf();
    let path = std::env::join_paths([programs].into_iter().chain(std::env::split_paths(&own)));
    shell
        .args(["-c", command])
        .current_dir("/")
        .env("PATH", path.expect("a PATH"))
        .env("FAKE_HERDR_LOG", &board.log);
    succeeded(shell.output().expect("run the command"));
}

#[test]
fn item_check_waits_until_the_worktree_is_back() {
    let item = Item::started("block", "");
    let board = &item.board;
    item.lose_worktree(Lost::Removed);

    let error = board.fails(&["item", "check", "S-1"]);
    assert!(is_refusal(&error), "{error}");
    assert!(ran(board).is_empty() && board.round().is_null());

    item.reopen_as_told(&error);
    board.ok(&["item", "check", "S-1"]);
    assert_eq!(ran(board), [canonical(&item.checkout)]);
    assert_eq!(board.round()["commit"], item.commit);
}

#[test]
fn a_deleted_worktree_is_created_again_for_checks() {
    let item = Item::started("block", "");
    let board = &item.board;
    fs::write(item.checkout.join("draft"), "wip").expect("write");
    item.lose_worktree(Lost::Deleted);

    let output = board.run(&["item", "check", "S-1"]);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    succeeded(output);
    assert_recreated_warning(&stderr, "S-1", &item.checkout);
    assert_eq!(git(&item.checkout, &["branch", "--show-current"]), BRANCH);
    assert_eq!(git(&item.checkout, &["rev-parse", "HEAD"]), item.commit);
    assert!(!item.checkout.join("draft").exists());
    assert_eq!(ran(board), [canonical(&item.checkout)]);
    assert_eq!(board.round()["state"], "passed");
    assert_eq!(board.round()["commit"], item.commit);
}

/// Herdr has been told to create worktrees in another directory since the worktree was recorded,
/// and the worktree was removed. The first command creates it again where it was recorded, so
/// following it once is enough, also when that path has spaces, quotes and Chinese.
#[test]
fn a_removed_worktree_is_restored_to_its_recorded_place_after_herdr_moved_its_directory() {
    let mut item = Item::started("block", "");
    let board = &item.board;
    let state = item
        .checkout
        .parent()
        .expect("the fake herdr state")
        .to_path_buf();
    let recorded = board
        .temp
        .path()
        .join("旧 place")
        .join("it's \"odd\"")
        .join("scrum-demo-s-1");
    item.move_checkout(&recorded);
    git(
        &board.project,
        &["worktree", "remove", recorded.to_str().expect("UTF-8")],
    );
    fs::remove_file(state.join("worktree_path")).expect("forget it");
    item.checkout = recorded.clone();

    let elsewhere = board.temp.path().join("new place").join("scrum-demo-s-1");
    fs::create_dir_all(elsewhere.parent().expect("its parent")).expect("mkdir");
    fs::write(
        state.join("worktree_create_path"),
        elsewhere.to_str().expect("UTF-8"),
    )
    .expect("write it");

    let error = board.fails(&["item", "check", "S-1"]);
    assert!(is_refusal(&error), "{error}");
    let command = command_in(&error);
    let real = fs::canonicalize(recorded.parent().expect("its parent"))
        .expect("its real parent")
        .join("scrum-demo-s-1");
    let quoted = real.display().to_string().replace('\'', r"'\''");
    assert!(
        command.starts_with("git -C '") && command.contains(&quoted),
        "{command}"
    );
    assert!(!command.contains("herdr worktree create"), "{command}");

    run_as_a_human(board, &command);
    fs::write(state.join("worktree_path"), real.to_str().expect("UTF-8")).expect("list it");
    assert_eq!(git(&real, &["branch", "--show-current"]), BRANCH);
    assert!(
        !elsewhere.exists(),
        "it was created at the new directory: {elsewhere:?}"
    );
    let listed = git(&board.project, &["worktree", "list", "--porcelain"]);
    assert!(
        listed.contains(&format!("worktree {}", real.display())),
        "{listed}"
    );
    assert!(item.checkout.join("ok").is_file());

    board.ok(&["item", "check", "S-1"]);
    assert_eq!(ran(board), [real]);
    assert_eq!(board.round()["commit"], item.commit);
}

#[test]
fn accepting_waits_until_the_worktree_is_back() {
    let item = Item::started("block", "");
    let board = &item.board;
    board.ok(&["item", "move", "S-1", "review"]);
    item.lose_worktree(Lost::Removed);

    let error = board.fails(&["item", "move", "S-1", "done"]);
    assert!(is_refusal(&error), "{error}");
    assert_eq!(status(board), "review");
    assert!(ran(board).is_empty());

    item.reopen_as_told(&error);
    board.ok(&["item", "move", "S-1", "done"]);
    assert_eq!(status(board), "done");
    assert_eq!(ran(board), [canonical(&item.checkout)]);
}

#[test]
fn accepting_after_a_deleted_worktree_creates_it_again() {
    let item = Item::started("block", "");
    let board = &item.board;
    board.ok(&["item", "move", "S-1", "review"]);
    item.lose_worktree(Lost::Deleted);

    let output = board.run(&["item", "move", "S-1", "done"]);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    succeeded(output);
    assert_recreated_warning(&stderr, "S-1", &item.checkout);
    assert_eq!(status(board), "done");
    assert_eq!(git(&item.checkout, &["branch", "--show-current"]), BRANCH);
    assert_eq!(ran(board), [canonical(&item.checkout)]);
}

#[test]
fn where_the_definition_of_done_only_warns_so_does_this() {
    for (enforce, is_warned) in [("warn", true), ("off", false)] {
        let item = Item::started(enforce, "");
        let board = &item.board;
        board.ok(&["item", "move", "S-1", "review"]);
        item.lose_worktree(Lost::Removed);

        let output = board.run(&["item", "move", "S-1", "done"]);
        let warnings = String::from_utf8_lossy(&output.stderr).into_owned();
        assert_eq!(is_refusal(&warnings), is_warned, "{enforce}: {warnings}");
        assert_eq!(status(board), "done", "{enforce}");
        assert!(ran(board).is_empty(), "{enforce}");
    }
}

#[test]
fn what_has_passed_on_the_commit_of_the_branch_still_counts() {
    let item = Item::started("block", "");
    let board = &item.board;
    board.ok(&["item", "check", "S-1"]);
    assert_eq!(ran(board).len(), 1);
    board.ok(&["item", "move", "S-1", "review"]);

    // Nobody has checked this one.
    commit(&item.checkout, "more");
    item.lose_worktree(Lost::Removed);
    let error = board.fails(&["item", "move", "S-1", "done"]);
    assert!(is_refusal(&error), "{error}");

    git(&board.project, &["branch", "--force", BRANCH, &item.commit]);
    board.ok(&["item", "move", "S-1", "done"]);
    assert_eq!(status(board), "done");
    assert_eq!(ran(board).len(), 1, "nothing ran again");
}

#[test]
fn automatic_review_leaves_the_item_to_the_human() {
    let item = Item::started("block", AUTO);
    let board = &item.board;
    item.lose_worktree(Lost::Removed);
    board.report();
    let (cause, note) = item.stopped();
    assert_eq!(cause, "failed");
    assert!(is_refusal(&note), "{note}");
    assert!(board.tab_commands().is_empty() && ran(board).is_empty());

    // It begins again with the next report.
    item.reopen_as_told(&note);
    board.report();
    succeeded(board.run_tab());
    assert_eq!(board.step(), "reviewing");
    assert_eq!(ran(board), [canonical(&item.checkout)]);
}

#[test]
fn automatic_review_continues_when_the_deleted_worktree_is_created_again() {
    let item = Item::started("block", AUTO);
    let board = &item.board;
    item.lose_worktree(Lost::Deleted);

    let output = board.run(&["item", "move", "S-1", "review", "--summary", "it works"]);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    succeeded(output);
    assert_recreated_warning(&stderr, "S-1", &item.checkout);
    assert_eq!(board.step(), "checking");
    succeeded(board.run_tab());
    assert_eq!(board.step(), "reviewing");
    assert_eq!(ran(board), [canonical(&item.checkout)]);
}

#[test]
fn automatic_review_without_checks_warns_when_the_worktree_is_created_again() {
    let item = Item::without_checks();
    let board = &item.board;
    fs::write(item.checkout.join("draft"), "wip").expect("write");
    item.lose_worktree(Lost::Deleted);

    let output = board.run(&["item", "move", "S-1", "review", "--summary", "it works"]);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    succeeded(output);
    assert_recreated_warning(&stderr, "S-1", &item.checkout);
    assert_eq!(board.step(), "asking");
    assert_eq!(git(&item.checkout, &["branch", "--show-current"]), BRANCH);
    assert_eq!(git(&item.checkout, &["rev-parse", "HEAD"]), item.commit);
    assert!(!item.checkout.join("draft").exists());
}

#[test]
fn automatic_review_stops_whenever_the_worktree_gets_lost() {
    // Before the tab runs the checks.
    let item = Item::started("block", AUTO);
    let board = &item.board;
    board.report();
    item.lose_worktree(Lost::Removed);
    succeeded(board.run_tab());
    let (cause, note) = item.stopped();
    assert_eq!(cause, "no_check_result");
    assert!(is_refusal(&note), "{note}");
    assert!(ran(board).is_empty());

    // While the Reviewer reads. Neither verdict is acted upon, also if nobody knows which
    // commit was reviewed.
    for (verdict, expected, is_known) in [
        ("rejected", "failed", true),
        ("approved", "not_accepted", true),
        ("approved", "not_accepted", false),
    ] {
        let item = Item::started("block", BOTH);
        let board = &item.board;
        board.report();
        succeeded(board.run_tab());
        let checked = ran(board);
        item.lose_worktree(Lost::Removed);
        if !is_known {
            Connection::open(board.temp.path().join("state/scrum.db"))
                .expect("open database")
                .execute("UPDATE auto_review SET head_commit = NULL", [])
                .expect("forget it");
        }
        let mut verdict = board.verdict(verdict, "looked at it");
        verdict.args([
            "--dod-json",
            r#"[{"text":"tests pass","met":true,"note":"yes"}]"#,
        ]);
        succeeded(verdict.output().expect("finish"));
        let (cause, note) = item.stopped();
        assert_eq!(cause, expected);
        assert!(is_refusal(&note), "{note}");
        assert_eq!(ran(board), checked, "nothing ran in the main checkout");
    }
}

#[test]
fn a_rework_is_about_the_commit_of_the_branch() {
    for how in WAYS {
        let item = Item::started("block", "");
        let board = &item.board;
        board.ok(&["item", "move", "S-1", "review"]);
        item.lose_worktree(how);
        list_agents(&board.log, &[("scrum-demo-s-1", "w8:p1", "done")]);

        board.ok(&["item", "rework", "S-1", "no tests"]);
        assert_eq!(status(board), "in_progress");
        let main = git(&board.project, &["rev-parse", "HEAD"]);
        assert_ne!(item.commit, main);
        let returned = returned_commits(board);
        assert_eq!(returned, [item.commit.as_str()], "{how:?}");
    }
}

/// The main checkout is the right place then, or the only one.
#[test]
fn the_main_checkout_is_used_where_the_work_is_there() {
    let checked_in_main = |board: &Board| {
        board.run(&["item", "check", "S-1"]);
        assert_eq!(ran(board), [canonical(&board.project)]);
    };

    // It is on the branch itself.
    let item = Item::started("block", "");
    item.lose_worktree(Lost::Removed);
    git(&item.board.project, &["switch", "--quiet", BRANCH]);
    checked_in_main(&item.board);
    assert_eq!(item.board.round()["commit"], item.commit);
    assert_eq!(item.board.round()["state"], "passed");

    // The item has no branch, because somebody works on it right there.
    let board = Board::new("");
    configure(&board, "block", WORKTREE);
    checked_in_main(&board);

    // The items of the board share the main checkout, once their branch has no work of its
    // own that the main checkout lacks.
    for mode in ["shared", "per-item"] {
        let item = Item::started("block", "");
        git(&item.checkout, &["reset", "--quiet", "--hard", "main"]);
        item.lose_worktree(Lost::Removed);
        let mode = format!("[boards.demo]\nworkspace_mode = \"{mode}\"\n");
        configure(&item.board, "block", &mode);
        checked_in_main(&item.board);
    }
}

/// Such an item has often come back from another machine.
#[test]
fn an_item_that_always_has_a_worktree_says_the_same_on_any_board() {
    let item = Item::started("block", "");
    let board = &item.board;
    configure(board, "block", "");
    Connection::open(board.temp.path().join("state/scrum.db"))
        .expect("open database")
        .execute("UPDATE item SET always_worktree = 1", [])
        .expect("mark");
    item.lose_worktree(Lost::Removed);

    let error = board.fails(&["item", "check", "S-1"]);
    assert!(is_refusal(&error), "{error}");
    item.reopen_as_told(&error);
    board.ok(&["item", "check", "S-1"]);
    assert_eq!(ran(board), [canonical(&item.checkout)]);
}

#[test]
fn a_deleted_worktree_is_created_again_on_restart() {
    let item = Item::started("block", "");
    let board = &item.board;
    // What was not committed goes with the directory; the commit is kept.
    fs::write(item.checkout.join("draft"), "wip").expect("write");
    board.ok(&["item", "move", "S-1", "ready"]);
    item.lose_worktree(Lost::Deleted);
    item.close_workspace();

    let output = board.run(&["item", "start", "S-1", "--agent", "claude", "--json"]);
    let stdout = succeeded(output);
    let started: Value = serde_json::from_str(&stdout).expect("json");
    let warning = started["warning"].as_str().expect("a warning");
    assert_recreated_warning(warning, "S-1", &item.checkout);
    assert_eq!(git(&item.checkout, &["branch", "--show-current"]), BRANCH);
    assert_eq!(git(&item.checkout, &["rev-parse", "HEAD"]), item.commit);
    assert!(!item.checkout.join("draft").exists());
    let log = fs::read_to_string(&board.log).expect("log");
    let open = log
        .lines()
        .find(|line| line.starts_with("worktree open "))
        .unwrap_or_else(|| panic!("no worktree open in: {log}"));
    let project = canonical(&board.project);
    assert!(
        open.contains(&format!(" --cwd {} ", project.display())),
        "{log}"
    );
    let path = item.checkout.display().to_string();
    let resolved = canonical(&item.checkout).display().to_string();
    assert!(
        open.contains(&format!(" --path {path} "))
            || open.contains(&format!(" --path {resolved} ")),
        "{log}"
    );
}

#[test]
fn a_deleted_worktree_is_created_again_for_a_rework_with_a_new_agent() {
    let item = Item::started("block", "");
    let board = &item.board;
    board.ok(&["item", "move", "S-1", "review"]);
    item.lose_worktree(Lost::Deleted);
    item.close_workspace();
    list_agents(&board.log, &[]);

    let output = board.run(&["item", "rework", "S-1", "no tests", "--json"]);
    let stdout = succeeded(output);
    let outcome: Value = serde_json::from_str(&stdout).expect("json");
    let warnings = outcome["warnings"].as_array().expect("warnings");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let warning = warnings[0].as_str().expect("a warning");
    assert_recreated_warning(warning, "S-1", &item.checkout);
    assert_eq!(git(&item.checkout, &["branch", "--show-current"]), BRANCH);
    assert_eq!(git(&item.checkout, &["rev-parse", "HEAD"]), item.commit);
    assert_eq!(outcome["started"]["agent_name"], outcome["agent"]);
}

#[test]
fn a_deleted_worktree_is_created_again_for_a_reviewer() {
    let item = Item::started("block", "");
    let board = &item.board;
    board.ok(&["item", "move", "S-1", "review"]);
    item.lose_worktree(Lost::Deleted);
    item.close_workspace();

    let output = board.run(&[
        "item", "review", "start", "S-1", "--agent", "claude", "--json",
    ]);
    let stdout = succeeded(output);
    let started: Value = serde_json::from_str(&stdout).expect("json");
    let warning = started["warning"].as_str().expect("a warning");
    assert_recreated_warning(warning, "S-1", &item.checkout);
    assert_eq!(git(&item.checkout, &["branch", "--show-current"]), BRANCH);
    assert_eq!(git(&item.checkout, &["rev-parse", "HEAD"]), item.commit);
    assert_eq!(board.review()["state"], "pending");
}

#[test]
fn a_locked_deleted_worktree_is_not_cleared() {
    let item = Item::started("block", "");
    let board = &item.board;
    let path = canonical(&item.checkout)
        .to_str()
        .expect("UTF-8")
        .to_string();
    item.lose_worktree(Lost::Deleted);
    git(
        &board.project,
        &[
            "worktree",
            "lock",
            "--reason",
            "on a disk that is not mounted",
            &path,
        ],
    );

    let error = board.fails(&["item", "check", "S-1"]);
    assert!(error.contains("S-1: its worktree"), "{error}");
    assert!(error.contains(&path), "{error}");
    assert!(
        error.contains("locked (on a disk that is not mounted)"),
        "{error}"
    );
    assert!(!item.checkout.exists());
    let listed = git(&board.project, &["worktree", "list", "--porcelain"]);
    assert!(listed.contains(&path), "{listed}");
    assert!(
        listed.contains("locked on a disk that is not mounted"),
        "{listed}"
    );

    // A restart refuses too and leaves the registration as it is.
    board.ok(&["item", "move", "S-1", "ready"]);
    let error = board.fails(&["item", "start", "S-1", "--agent", "claude"]);
    assert!(error.contains("on a disk that is not mounted"), "{error}");
    assert!(!item.checkout.exists());
    let listed = git(&board.project, &["worktree", "list", "--porcelain"]);
    assert!(
        listed.contains("locked on a disk that is not mounted"),
        "{listed}"
    );
}

#[test]
fn only_the_registration_of_the_deleted_worktree_is_cleared() {
    let item = Item::started("block", "");
    let board = &item.board;
    // Another worktree on record, whose directory is gone as well, stays on record.
    let other = canonical(board.temp.path()).join("other-worktree");
    let other_text = other.to_str().expect("UTF-8");
    git(
        &board.project,
        &["worktree", "add", "--quiet", "-b", "other", other_text],
    );
    fs::remove_dir_all(&other).expect("delete");
    item.lose_worktree(Lost::Deleted);

    board.ok(&["item", "check", "S-1"]);
    let listed = git(&board.project, &["worktree", "list", "--porcelain"]);
    assert!(
        listed.contains("branch refs/heads/scrum/demo/s-1"),
        "{listed}"
    );
    assert!(listed.contains(other_text), "{listed}");
    assert!(listed.contains("branch refs/heads/other"), "{listed}");
    assert!(listed.contains("prunable"), "{listed}");
    assert!(!other.exists());
    assert!(item.checkout.is_dir());
}

#[test]
fn a_worktree_on_another_branch_is_left_as_it_is() {
    for kind in ["another", "detached"] {
        let item = Item::started("block", "");
        let board = &item.board;
        // Herdr names the directory of a worktree after the branch; its parent may have
        // spaces and quotes.
        let moved = board.temp.path().join("it's odd").join("scrum-demo-s-1");
        item.move_checkout(&moved);
        if kind == "detached" {
            git(&moved, &["checkout", "--quiet", "--detach"]);
        } else {
            git(&board.project, &["branch", "another"]);
            git(&moved, &["switch", "--quiet", "another"]);
        }
        let head = git(&moved, &["rev-parse", "HEAD"]);
        let listed = git(&board.project, &["worktree", "list", "--porcelain"]);

        let error = board.fails(&["item", "check", "S-1"]);
        assert!(
            error.contains("its worktree is on another branch or a detached HEAD"),
            "{kind}: {error}"
        );
        let command = command_in(&error);
        let quoted = canonical(&moved)
            .display()
            .to_string()
            .replace('\'', r"'\''");
        assert_eq!(
            command,
            format!("git -C '{quoted}' switch 'scrum/demo/s-1'"),
            "{kind}"
        );
        // Nothing was changed: the directory, its branch, its files and the listing stay.
        assert_eq!(git(&moved, &["rev-parse", "HEAD"]), head, "{kind}");
        assert_eq!(git(&moved, &["status", "--porcelain"]), "", "{kind}");
        assert_eq!(
            git(&board.project, &["worktree", "list", "--porcelain"]),
            listed,
            "{kind}"
        );
        let current = git(&moved, &["rev-parse", "--abbrev-ref", "HEAD"]);
        assert_eq!(
            current,
            if kind == "detached" {
                "HEAD"
            } else {
                "another"
            },
            "{kind}"
        );

        run_in_shell(&command);
        assert_eq!(git(&moved, &["branch", "--show-current"]), BRANCH, "{kind}");
        board.ok(&["item", "check", "S-1"]);
        assert_eq!(ran(board), [canonical(&moved)], "{kind}");
    }
}

#[test]
fn a_worktree_on_another_branch_is_not_touched_by_a_review() {
    let item = Item::started("block", "");
    let board = &item.board;
    board.ok(&["item", "move", "S-1", "review"]);
    let moved = board.temp.path().join("scrum-demo-s-1");
    item.move_checkout(&moved);
    git(&board.project, &["branch", "another"]);
    git(&moved, &["switch", "--quiet", "another"]);
    let head = git(&moved, &["rev-parse", "HEAD"]);

    let error = board.fails(&["item", "review", "start", "S-1", "--agent", "claude"]);
    assert!(
        error.contains("its worktree is on another branch or a detached HEAD"),
        "{error}"
    );
    let command = command_in(&error);
    assert_eq!(git(&moved, &["branch", "--show-current"]), "another");
    assert_eq!(git(&moved, &["rev-parse", "HEAD"]), head);

    run_in_shell(&command);
    board.ok(&["item", "review", "start", "S-1", "--agent", "claude"]);
    assert_eq!(git(&moved, &["branch", "--show-current"]), BRANCH);
}

const START: [&str; 5] = ["item", "start", "S-1", "--agent", "claude"];
const REVIEW: [&str; 6] = ["item", "review", "start", "S-1", "--agent", "claude"];

#[test]
fn a_restart_does_not_work_in_the_checkout_of_others() {
    nobody_works_in_the_checkout_of_others("ready", &START, |item| {
        item.lose_worktree(Lost::Removed);
    });
}

#[test]
fn a_restart_does_not_leave_a_detached_worktree_for_the_checkout_of_others() {
    nobody_works_in_the_checkout_of_others("ready", &START, |item| {
        git(&item.checkout, &["switch", "--quiet", "--detach"]);
    });
}

#[test]
fn a_reviewer_does_not_work_in_the_checkout_of_others() {
    nobody_works_in_the_checkout_of_others("review", &REVIEW, |item| {
        item.lose_worktree(Lost::Removed);
    });
}

/// The human has the branch in a directory of their own, after something has happened to the
/// worktree of the item. Every agent works in the worktree of the item, and the checks run there.
fn nobody_works_in_the_checkout_of_others(status: &str, launch: &[&str], lose: impl Fn(&Item)) {
    let item = Item::started("block", "");
    let board = &item.board;
    lose(&item);
    let file = item.check_out_elsewhere();
    let mine = file.parent().expect("its directory");
    let before = fs::read_to_string(&board.log).expect("log");

    let check = board.fails(&["item", "check", "S-1"]);
    board.ok(&["item", "move", "S-1", status]);
    let errors = [check, board.fails(launch)];

    let calls = fs::read_to_string(&board.log).expect("log");
    let calls = calls.strip_prefix(&before).expect("only more calls");
    for call in ["agent start", "worktree open", "tab create"] {
        assert!(!calls.contains(call), "{calls}");
    }
    assert!(ran(board).is_empty());
    let place = canonical(mine).display().to_string();
    let why = format!("its branch {BRANCH} is checked out in {place}");
    for error in &errors {
        assert!(error.contains(&why), "{error}");
    }
    assert_eq!(git(mine, &["branch", "--show-current"]), BRANCH);

    run_in_shell(&command_in(&errors[1]));
    let listed = item.checkout.with_file_name("worktree_path");
    fs::write(listed, item.checkout.to_str().expect("UTF-8")).expect("list it");
    board.ok(launch);
    assert_eq!(git(&item.checkout, &["branch", "--show-current"]), BRANCH);
    let prompts = fs::read_to_string(&board.log).expect("log");
    assert!(
        !prompts.contains(&format!("{}", mine.display())),
        "{prompts}"
    );
    // Nothing has changed there but that it is on no branch.
    assert_eq!(fs::read_to_string(&file).expect("my file"), "mine\n");
    assert_eq!(git(mine, &["rev-parse", "HEAD"]), item.commit);
    assert_eq!(git(mine, &["status", "--porcelain"]), "");
}

/// Nobody has started the item: the human works on it in a directory of their own. The checks and a
/// Reviewer look at it there, but the board does not take that for the worktree of the item.
#[test]
fn what_a_human_does_by_hand_is_reviewed_in_their_checkout() {
    let item = Item::started("block", "");
    let board = &item.board;
    item.lose_worktree(Lost::Removed);
    let database = rusqlite::Connection::open(board.temp.path().join("state/scrum.db"));
    let database = database.expect("open database");
    database
        .execute_batch(
            "UPDATE item SET worktree_path = NULL, base_branch = NULL, branch = NULL;
             DELETE FROM item_event WHERE kind = 'started'",
        )
        .expect("as if nobody had started it");
    let file = item.check_out_elsewhere();
    let mine = file.parent().expect("its directory");

    board.ok(&["item", "check", "S-1"]);
    assert!(!ran(board).is_empty());
    board.ok(&["item", "move", "S-1", "review"]);
    board.ok(&REVIEW);

    let calls = fs::read_to_string(&board.log).expect("log");
    let (_, brief) = calls.rsplit_once("agent prompt ").expect("a brief");
    assert!(brief.contains(mine.to_str().expect("UTF-8")), "{brief}");
    let recorded = "SELECT worktree_path FROM item WHERE key = 'S-1'";
    let recorded: Option<String> = database
        .query_row(recorded, [], |row| row.get(0))
        .expect("the item");
    assert_eq!(recorded, None);
    assert_eq!(git(mine, &["branch", "--show-current"]), BRANCH);
    assert_eq!(fs::read_to_string(&file).expect("my file"), "mine\n");
}

const SHARED: &str = "[boards.demo]\nworkspace_mode = \"shared\"\n";

/// S-1 in Review whose worktree was removed, and the board now says `shared`.
fn removed_worktree_and_changed_mode() -> Item {
    let item = Item::started("block", "");
    let board = &item.board;
    board.ok(&["item", "move", "S-1", "review"]);
    item.lose_worktree(Lost::Removed);
    configure(board, "block", SHARED);
    item.close_workspace();
    list_agents(&board.log, &[]);
    item
}

/// The brief that the agent started last was given.
fn last_prompt(board: &Board) -> String {
    let calls = fs::read_to_string(&board.log).expect("log");
    let (_, brief) = calls.rsplit_once("agent prompt ").expect("a brief");
    brief.to_string()
}

/// What S-1 starts with by `action`: the Reviewer of a review, or the new agent of a Rework.
fn started_for(board: &Board, action: &str) -> Value {
    match action {
        "review" => {
            let output = board.ok(&[
                "item", "review", "start", "S-1", "--agent", "claude", "--json",
            ]);
            serde_json::from_str(&output).expect("json")
        }
        "rework" => {
            list_agents(&board.log, &[]);
            let output = board.ok(&["item", "rework", "S-1", "no tests", "--json"]);
            let outcome: Value = serde_json::from_str(&output).expect("json");
            outcome["started"].clone()
        }
        other => panic!("unknown action {other}"),
    }
}

/// The worktree was removed and the board says `shared`, but the item's branch still has
/// commits that `main` lacks: the Reviewer works on the branch, not in the main checkout.
#[test]
fn a_review_looks_at_the_branch_after_the_worktree_was_removed_and_the_mode_changed() {
    let item = removed_worktree_and_changed_mode();
    let board = &item.board;
    let main = git(&board.project, &["rev-parse", "HEAD"]);
    let status = git(&board.project, &["status", "--porcelain"]);

    let started = started_for(board, "review");

    assert_eq!(started["workspace_mode"], "worktree", "{started}");
    assert_eq!(started["branch"], BRANCH, "{started}");
    assert_eq!(git(&item.checkout, &["branch", "--show-current"]), BRANCH);
    assert_eq!(git(&item.checkout, &["rev-parse", "HEAD"]), item.commit);
    let prompt = last_prompt(board);
    let checkout = item.checkout.to_str().expect("UTF-8");
    assert!(prompt.contains(checkout), "{prompt}");
    assert_eq!(board.review()["state"], "pending");
    // The user's own checkout stays as it was.
    assert_eq!(git(&board.project, &["rev-parse", "HEAD"]), main);
    assert_eq!(git(&board.project, &["status", "--porcelain"]), status);
}

/// The same for a Rework with a new agent.
#[test]
fn a_rework_looks_at_the_branch_after_the_worktree_was_removed_and_the_mode_changed() {
    let item = removed_worktree_and_changed_mode();
    let board = &item.board;
    let main = git(&board.project, &["rev-parse", "HEAD"]);
    let status = git(&board.project, &["status", "--porcelain"]);

    let started = started_for(board, "rework");

    assert_eq!(started["workspace_mode"], "worktree", "{started}");
    assert_eq!(started["branch"], BRANCH, "{started}");
    assert_eq!(git(&item.checkout, &["branch", "--show-current"]), BRANCH);
    assert_eq!(git(&item.checkout, &["rev-parse", "HEAD"]), item.commit);
    let prompt = last_prompt(board);
    let checkout = item.checkout.to_str().expect("UTF-8");
    assert!(prompt.contains(checkout), "{prompt}");
    assert_eq!(returned_commits(board), [item.commit.as_str()]);
    // The user's own checkout stays as it was.
    assert_eq!(git(&board.project, &["rev-parse", "HEAD"]), main);
    assert_eq!(git(&board.project, &["status", "--porcelain"]), status);
}

/// How the branch of S-1 looks when the new mode is to count: without commits, merged into
/// `main`, or gone.
fn follows_the_new_mode(how: &str) {
    for action in ["review", "rework"] {
        let item = Item::started("block", "");
        let board = &item.board;
        match how {
            "no commits" => {
                git(&item.checkout, &["reset", "--quiet", "--hard", "main"]);
            }
            "merged" => {
                git(&board.project, &["merge", "--quiet", BRANCH]);
            }
            "no branch" => {}
            other => panic!("unknown {other}"),
        }
        board.ok(&["item", "move", "S-1", "review"]);
        item.lose_worktree(Lost::Removed);
        if how == "no branch" {
            git(&board.project, &["branch", "-D", BRANCH]);
        }
        configure(board, "block", SHARED);
        item.close_workspace();
        let main = git(&board.project, &["rev-parse", "HEAD"]);
        let status = git(&board.project, &["status", "--porcelain"]);

        let started = started_for(board, action);

        assert_eq!(
            started["workspace_mode"], "shared",
            "{how}: {action}: {started}"
        );
        assert_eq!(started["branch"], Value::Null, "{how}: {action}: {started}");
        assert!(
            !item.checkout.exists(),
            "{how}: {action}: a worktree was made again"
        );
        let prompt = last_prompt(board);
        let project = board.project.to_str().expect("UTF-8");
        assert!(prompt.contains(project), "{how}: {action}: {prompt}");
        // The user's own checkout stays as it was.
        assert_eq!(
            git(&board.project, &["rev-parse", "HEAD"]),
            main,
            "{how}: {action}"
        );
        assert_eq!(
            git(&board.project, &["status", "--porcelain"]),
            status,
            "{how}: {action}"
        );
    }
}

#[test]
fn review_and_rework_follow_the_new_mode_when_the_branch_has_no_commits() {
    follows_the_new_mode("no commits");
}

#[test]
fn review_and_rework_follow_the_new_mode_when_the_branch_is_merged() {
    follows_the_new_mode("merged");
}

#[test]
fn review_and_rework_follow_the_new_mode_when_there_is_no_branch() {
    follows_the_new_mode("no branch");
}

/// The branch is checked out in a directory of the user's own: nothing works or changes there.
#[test]
fn a_review_and_a_rework_leave_your_checkout_alone_after_the_mode_changed() {
    for action in ["review", "rework"] {
        let item = removed_worktree_and_changed_mode();
        let board = &item.board;
        let file = item.check_out_elsewhere();
        let mine = file.parent().expect("its directory");
        let head = git(mine, &["rev-parse", "HEAD"]);
        let before = fs::read_to_string(&board.log).expect("log");

        let error = match action {
            "review" => board.fails(&["item", "review", "start", "S-1", "--agent", "claude"]),
            _ => board.fails(&["item", "rework", "S-1", "no tests"]),
        };

        let why = format!(
            "its branch {BRANCH} is checked out in {}",
            canonical(mine).display()
        );
        assert!(error.contains(&why), "{action}: {error}");
        let calls = fs::read_to_string(&board.log).expect("log");
        let calls = calls.strip_prefix(&before).expect("only more calls");
        assert!(!calls.contains("agent start"), "{action}: {calls}");
        assert_eq!(git(mine, &["branch", "--show-current"]), BRANCH, "{action}");
        assert_eq!(git(mine, &["rev-parse", "HEAD"]), head, "{action}");
        assert_eq!(
            fs::read_to_string(&file).expect("my file"),
            "mine\n",
            "{action}"
        );
    }
}

/// S-1 In Progress with a commit on its branch, the directory of its worktree deleted, and the
/// board now saying `shared`.
fn deleted_worktree_after_the_mode_changed(more: &str) -> Item {
    let item = Item::started("block", more);
    let board = &item.board;
    item.lose_worktree(Lost::Deleted);
    configure(board, "block", &format!("{more}{SHARED}"));
    item
}

/// The item's branch still has commits that `main` lacks, so the checks run on them, also after
/// the mode changed and the worktree directory was deleted.
#[test]
fn item_check_runs_on_the_branch_after_the_mode_changed() {
    let item = deleted_worktree_after_the_mode_changed("");
    let board = &item.board;
    let main = git(&board.project, &["rev-parse", "HEAD"]);
    let status = git(&board.project, &["status", "--porcelain"]);

    board.ok(&["item", "check", "S-1"]);

    assert_eq!(ran(board), [canonical(&item.checkout)]);
    assert_eq!(board.round()["state"], "passed");
    assert_eq!(board.round()["commit"], item.commit);
    assert_eq!(git(&item.checkout, &["branch", "--show-current"]), BRANCH);
    assert_eq!(git(&item.checkout, &["rev-parse", "HEAD"]), item.commit);
    assert_eq!(git(&board.project, &["rev-parse", "HEAD"]), main);
    assert_eq!(git(&board.project, &["status", "--porcelain"]), status);
}

/// Moving the item to Review starts its checks on the branch, not in the main checkout.
#[test]
fn checks_on_moving_to_review_run_on_the_branch_after_the_mode_changed() {
    let item = deleted_worktree_after_the_mode_changed(AUTO);
    let board = &item.board;
    let main = git(&board.project, &["rev-parse", "HEAD"]);
    let status = git(&board.project, &["status", "--porcelain"]);

    board.ok(&["item", "move", "S-1", "review"]);
    assert_eq!(board.step(), "checking");
    succeeded(board.run_tab());

    assert_eq!(ran(board), [canonical(&item.checkout)]);
    assert_eq!(board.round()["state"], "passed");
    assert_eq!(board.round()["commit"], item.commit);
    assert_eq!(board.step(), "reviewing");
    assert_eq!(git(&board.project, &["rev-parse", "HEAD"]), main);
    assert_eq!(git(&board.project, &["status", "--porcelain"]), status);
}

/// The checks that Automatic Review runs after a Completion Report are on the branch too.
#[test]
fn automatic_review_checks_run_on_the_branch_after_the_mode_changed() {
    let item = deleted_worktree_after_the_mode_changed(AUTO);
    let board = &item.board;
    let main = git(&board.project, &["rev-parse", "HEAD"]);
    let status = git(&board.project, &["status", "--porcelain"]);

    board.report();
    assert_eq!(board.step(), "checking");
    succeeded(board.run_tab());

    assert_eq!(ran(board), [canonical(&item.checkout)]);
    assert_eq!(board.round()["state"], "passed");
    assert_eq!(board.round()["commit"], item.commit);
    assert_eq!(board.step(), "reviewing");
    assert_eq!(git(&board.project, &["rev-parse", "HEAD"]), main);
    assert_eq!(git(&board.project, &["status", "--porcelain"]), status);
}

/// Accepting an item runs the checks that have not passed yet on its branch as well.
#[test]
fn accepting_runs_on_the_branch_after_the_mode_changed() {
    let item = Item::started("block", "");
    let board = &item.board;
    board.ok(&["item", "move", "S-1", "review"]);
    item.lose_worktree(Lost::Deleted);
    configure(board, "block", SHARED);
    let main = git(&board.project, &["rev-parse", "HEAD"]);
    let clean = git(&board.project, &["status", "--porcelain"]);

    board.ok(&["item", "move", "S-1", "done"]);

    assert_eq!(status(board), "done");
    assert_eq!(ran(board), [canonical(&item.checkout)]);
    assert_eq!(git(&item.checkout, &["branch", "--show-current"]), BRANCH);
    assert_eq!(git(&item.checkout, &["rev-parse", "HEAD"]), item.commit);
    assert_eq!(git(&board.project, &["rev-parse", "HEAD"]), main);
    assert_eq!(git(&board.project, &["status", "--porcelain"]), clean);
}

/// Herdr now creates worktrees elsewhere. A Reviewer or a Rework with a new agent opens the
/// removed worktree again at the place that the board recorded for the item.
#[test]
fn a_review_and_a_rework_reopen_a_removed_worktree_at_its_recorded_place() {
    for action in ["review", "rework"] {
        let item = Item::started("block", "");
        let board = &item.board;
        board.ok(&["item", "move", "S-1", "review"]);
        let state = item
            .checkout
            .parent()
            .expect("the fake herdr state")
            .to_path_buf();
        item.lose_worktree(Lost::Removed);
        item.close_workspace();
        list_agents(&board.log, &[]);

        let elsewhere = board.temp.path().join("new place").join("scrum-demo-s-1");
        fs::create_dir_all(elsewhere.parent().expect("its parent")).expect("mkdir");
        fs::write(
            state.join("worktree_create_path"),
            elsewhere.to_str().expect("UTF-8"),
        )
        .expect("write it");

        let main = git(&board.project, &["rev-parse", "HEAD"]);
        let clean = git(&board.project, &["status", "--porcelain"]);
        let before = fs::read_to_string(&board.log).expect("log");
        let started = started_for(board, action);

        assert_eq!(started["workspace_mode"], "worktree", "{action}: {started}");
        assert_eq!(started["branch"], BRANCH, "{action}: {started}");
        assert!(
            item.checkout.is_dir(),
            "{action}: the recorded place has no worktree"
        );
        assert_eq!(
            git(&item.checkout, &["branch", "--show-current"]),
            BRANCH,
            "{action}"
        );
        assert_eq!(
            git(&item.checkout, &["rev-parse", "HEAD"]),
            item.commit,
            "{action}"
        );
        assert!(
            !elsewhere.exists(),
            "{action}: it was created where Herdr creates worktrees now: {elsewhere:?}"
        );
        let calls = fs::read_to_string(&board.log).expect("log");
        let calls = calls.strip_prefix(&before).expect("only more calls");
        assert!(!calls.contains("worktree create"), "{action}: {calls}");
        assert!(calls.contains("worktree open"), "{action}: {calls}");
        let database = Connection::open(board.temp.path().join("state/scrum.db")).expect("open");
        let recorded: String = database
            .query_row(
                "SELECT worktree_path FROM item WHERE key = 'S-1'",
                [],
                |row| row.get(0),
            )
            .expect("recorded");
        assert_eq!(
            canonical(Path::new(&recorded)),
            canonical(&item.checkout),
            "{action}"
        );
        assert_eq!(git(&board.project, &["rev-parse", "HEAD"]), main);
        assert_eq!(git(&board.project, &["status", "--porcelain"]), clean);
    }
}

/// Put the `ok` file that the check of these tests needs into the main checkout, when the
/// branch has not brought it there.
fn ok_in_main_checkout(board: &Board) {
    if board.project.join("ok").exists() {
        return;
    }
    fs::write(board.project.join("ok"), "").expect("write");
    git(&board.project, &["add", "."]);
    git(&board.project, &["commit", "--quiet", "-m", "ok"]);
}

/// When the branch of S-1 has no own work or is gone, `action` runs its checks in the main
/// checkout, as the new `mode` says.
fn check_follows_the_new_mode(how: &str, mode: &str, action: &str) {
    let item = Item::started("block", AUTO);
    let board = &item.board;
    match how {
        "no commits" => {
            git(&item.checkout, &["reset", "--quiet", "--hard", "main"]);
        }
        "merged" => {
            git(&board.project, &["merge", "--quiet", BRANCH]);
        }
        "no branch" => {}
        other => panic!("unknown {other}"),
    }
    item.lose_worktree(Lost::Removed);
    if how == "no branch" {
        git(&board.project, &["branch", "-D", BRANCH]);
    }
    configure(
        board,
        "block",
        &format!("{AUTO}[boards.demo]\nworkspace_mode = \"{mode}\"\n"),
    );
    ok_in_main_checkout(board);
    let main = git(&board.project, &["rev-parse", "HEAD"]);

    match action {
        "check" => {
            board.ok(&["item", "check", "S-1"]);
        }
        "review" => {
            board.ok(&["item", "move", "S-1", "review"]);
            assert_eq!(board.step(), "checking", "{how}: {mode}");
            succeeded(board.run_tab());
            assert_eq!(board.step(), "reviewing", "{how}: {mode}");
        }
        other => panic!("unknown action {other}"),
    }

    assert_eq!(
        ran(board),
        [canonical(&board.project)],
        "{how}: {mode}: {action}"
    );
    assert_eq!(board.round()["commit"], main, "{how}: {mode}: {action}");
    assert_eq!(board.round()["state"], "passed", "{how}: {mode}: {action}");
    assert!(
        !item.checkout.exists(),
        "{how}: {mode}: {action}: a worktree was made again"
    );
}

#[test]
fn item_check_follows_the_new_mode_when_the_branch_has_no_commits_or_is_merged() {
    for how in ["no commits", "merged"] {
        for mode in ["shared", "per-item"] {
            check_follows_the_new_mode(how, mode, "check");
        }
    }
}

#[test]
fn item_check_follows_the_new_mode_when_there_is_no_branch() {
    for mode in ["shared", "per-item"] {
        check_follows_the_new_mode("no branch", mode, "check");
    }
}

#[test]
fn checks_on_moving_to_review_follow_the_new_mode_when_the_branch_has_no_commits_or_is_merged() {
    for how in ["no commits", "merged"] {
        for mode in ["shared", "per-item"] {
            check_follows_the_new_mode(how, mode, "review");
        }
    }
}

#[test]
fn checks_on_moving_to_review_follow_the_new_mode_when_there_is_no_branch() {
    for mode in ["shared", "per-item"] {
        check_follows_the_new_mode("no branch", mode, "review");
    }
}

/// The worktree is removed and the board says `shared` or `per-item`, but the branch still has
/// commits that `main` lacks: the badges and the tabs follow the item's branch, as its checks do.
#[test]
fn badges_follow_the_branch_after_the_mode_changed() {
    for mode in ["shared", "per-item"] {
        let item = Item::started("block", "");
        let board = &item.board;
        let workspace = board.show()["item"]["workspace_id"]
            .as_str()
            .expect("a workspace")
            .to_string();
        board.ok(&["item", "move", "S-1", "review"]);
        item.lose_worktree(Lost::Removed);
        configure(
            board,
            "block",
            &format!("[boards.demo]\nworkspace_mode = \"{mode}\"\n"),
        );
        let badge = format!("workspace report-metadata {workspace} ");
        for action in [
            &["badges"][..],
            &["item", "block", "S-1", "--reason", "wait"],
            &["item", "unblock", "S-1"],
            &["item", "move", "S-1", "review"],
        ] {
            let before = fs::read_to_string(&board.log).expect("log");
            board.ok(action);
            let after = fs::read_to_string(&board.log).expect("log");
            let calls = after.strip_prefix(&before).expect("only more calls");
            assert!(
                calls
                    .lines()
                    .any(|line| line.starts_with(&badge) && line.contains("scrum_key=S-1")),
                "{mode}: {action:?}: {calls}"
            );
        }
    }
}

/// After `workspace_mode` changed from `worktree` to `shared` or `per-item`, releasing an item
/// in this way follows the item's branch, as its checks do: the managed tab stays open, the
/// workspace badges are cleared, and the commit and the worktree stay where they are.
fn assert_release_follows_the_work(mode: &str, way: &str) {
    let item = Item::started("block", "");
    let board = &item.board;
    let shown = board.show();
    let workspace = shown["item"]["workspace_id"]
        .as_str()
        .expect("a workspace")
        .to_string();
    let tab = shown["item"]["tab_id"].as_str().expect("a tab").to_string();
    if way == "close sprint" {
        board.ok(&["sprint", "start", "--name", "s1", "--days", "7"]);
        let database = board.temp.path().join("state/scrum.db");
        let changed = Connection::open(database)
            .expect("open database")
            .execute(
                "UPDATE item SET sprint_id = (SELECT id FROM sprint WHERE state = 'active')
                 WHERE key = 'S-1'",
                [],
            )
            .expect("put it in the sprint");
        assert_eq!(changed, 1);
    }
    configure(
        board,
        "block",
        &format!("[boards.demo]\nworkspace_mode = \"{mode}\"\n"),
    );
    let before = fs::read_to_string(&board.log).expect("log");
    match way {
        "unlink" => drop(board.ok(&["item", "unlink", "S-1"])),
        "archive" => drop(board.ok(&["item", "archive", "S-1"])),
        "close sprint" => drop(board.ok(&["sprint", "close"])),
        other => panic!("unknown {other}"),
    }
    let after = fs::read_to_string(&board.log).expect("log");
    let calls = after.strip_prefix(&before).expect("only more calls");
    assert!(
        !calls.lines().any(|line| line == format!("tab close {tab}")),
        "{mode}: {way}: the managed tab was closed:\n{calls}"
    );
    let badge = format!("workspace report-metadata {workspace} ");
    assert!(
        calls
            .lines()
            .any(|line| line.starts_with(&badge) && line.contains("--clear-token")),
        "{mode}: {way}: the workspace badges were not cleared:\n{calls}"
    );
    assert_eq!(
        git(&board.project, &["rev-parse", BRANCH]),
        item.commit,
        "{mode}: {way}: the commit is gone"
    );
    assert!(
        item.checkout.is_dir(),
        "{mode}: {way}: the worktree is gone"
    );
    assert!(
        item.checkout.join("ok").is_file(),
        "{mode}: {way}: the worktree was changed"
    );
}

#[test]
fn unlinking_an_item_follows_its_work_after_the_mode_changed() {
    for mode in ["shared", "per-item"] {
        assert_release_follows_the_work(mode, "unlink");
    }
}

#[test]
fn archiving_an_item_follows_its_work_after_the_mode_changed() {
    for mode in ["shared", "per-item"] {
        assert_release_follows_the_work(mode, "archive");
    }
}

#[test]
fn closing_a_sprint_follows_the_work_of_carryover_items_after_the_mode_changed() {
    for mode in ["shared", "per-item"] {
        assert_release_follows_the_work(mode, "close sprint");
    }
}
