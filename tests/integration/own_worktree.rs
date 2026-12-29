//! An item that always has a worktree of its own, on a board whose items share the main
//! checkout, next to an item that goes by the setting of the board.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::Value;

use crate::agent_event::hook_args;
use crate::auto_accept::{BOTH, FINALIZE, FINALIZER, REVIEWER, approve, status};
use crate::auto_review::{Board, succeeded};
use crate::common::{git, list_agents, with_git};
use crate::notifications::{finalize, finalizer};

/// The settings of a board under which its items work in the main checkout.
const MODES: [&str; 2] = ["shared", "per-item"];
pub const BRANCH: &str = "scrum/demo/s-1";
/// Only an item with a worktree is told this.
const COMMIT: &str = "Commit the completed work on the item's branch";
/// It says in which checkout it ran.
const CHECK: &str = "[dod]\nenforce = \"block\"\n\
                     items = [{ text = \"tests pass\", check = \"pwd -P >> ${log}.ran; test -f ok\" }]\n";

/// S-1 always has a worktree, and S-2 is like any other item. Both are Ready.
fn board(mode: &str, more: &str) -> Board {
    let board = Board::with_an_item("");
    let more = more.replace("${log}", &board.log.display().to_string());
    board.configure(&format!(
        "{more}[boards.demo]\nworkspace_mode = \"{mode}\"\n"
    ));
    board.ok(&["item", "new", "tidy up"]);
    board.ok(&["item", "move", "S-2", "ready"]);
    // No command does this: it comes with what hands the item to another Machine.
    let marked = Connection::open(board.temp.path().join("state/scrum.db"))
        .expect("open database")
        .execute("UPDATE item SET always_worktree = 1 WHERE key = 'S-1'", [])
        .expect("mark");
    assert_eq!(marked, 1);
    board
}

/// Another project has a board of this name.
fn other_board(board: &Board) {
    let project = board.temp.path().join("other");
    fs::create_dir(&project).expect("another project");
    let mut new = board.command(&["item", "new", "elsewhere"]);
    succeeded(new.current_dir(project).output().expect("run"));
}

fn json_of(board: &Board, args: &[&str]) -> Value {
    serde_json::from_str(&board.ok(&[args, &["--json"]].concat())).expect("valid json")
}

/// Start an agent on `key`, and return what the command says about it.
fn start(board: &Board, key: &str) -> Value {
    json_of(board, &["item", "start", key, "--agent", "claude"])
}

pub fn checkout(board: &Board) -> PathBuf {
    PathBuf::from(format!("{}.state", board.log.display())).join("wt-checkout")
}

pub fn commit(checkout: &Path, file: &str) -> String {
    fs::write(checkout.join(file), "").expect("write");
    git(checkout, &["add", "."]);
    git(checkout, &["commit", "--quiet", "-m", file]);
    git(checkout, &["rev-parse", "HEAD"])
}

/// Where the checks have run so far.
pub fn ran(board: &Board) -> Vec<PathBuf> {
    let ran = fs::read_to_string(format!("{}.ran", board.log.display())).unwrap_or_default();
    ran.lines().map(PathBuf::from).collect()
}

/// The commits that were not accepted, oldest first.
pub fn returned_commits(board: &Board) -> Vec<String> {
    let database = Connection::open(board.temp.path().join("state/scrum.db")).expect("open");
    let mut commits = database
        .prepare(
            "SELECT json_extract(payload_json, '$.commit') FROM item_event
             WHERE kind = 'rework_requested' ORDER BY id",
        )
        .expect("prepare");
    let commits = commits.query_map([], |row| row.get(0)).expect("query");
    commits.map(|commit| commit.expect("a commit")).collect()
}

pub fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).expect("a directory")
}

fn with_key<'a>(args: &[&'a str], key: &'a str) -> Vec<&'a str> {
    let args = args.iter();
    args.map(|arg| if *arg == "KEY" { key } else { arg })
        .collect()
}

/// What Herdr is told from now on, once `act` is done.
fn calls(board: &Board, act: impl FnOnce()) -> Vec<String> {
    let calls = || fs::read_to_string(&board.log).expect("log");
    let before = calls().len();
    act();
    calls()[before..].lines().map(str::to_string).collect()
}

fn has(calls: &[String], start: &str, part: &str) -> bool {
    let mut calls = calls.iter();
    calls.any(|call| call.starts_with(start) && call.contains(part))
}

#[test]
fn it_starts_in_a_worktree_and_the_others_as_the_board_says() {
    for mode in MODES {
        let board = board(mode, "");
        let dry_run = json_of(&board, &["item", "start", "S-1", "--dry-run"]);
        assert_eq!(dry_run["workspace_mode"], "worktree", "{mode}");
        assert_eq!(dry_run["branch"], BRANCH);

        // Only in this order: the first start opens the workspace that is in the summary.
        let other = start(&board, "S-2");
        assert_eq!(other["workspace_mode"], mode);
        assert_eq!(other["branch"], Value::Null);
        assert_eq!(other["workspace_id"], "w9");
        let brief = other["prompt"].as_str().expect("a brief");
        assert!(!brief.contains(COMMIT), "{brief}");

        let mut marked = Value::Null;
        let told = calls(&board, || marked = start(&board, "S-1"));
        assert_eq!(marked["workspace_mode"], "worktree", "{mode}");
        assert_eq!(marked["branch"], BRANCH);
        assert_eq!(marked["base_branch"], "main");
        let checkout = checkout(&board);
        assert_eq!(marked["worktree_path"], checkout.to_str().unwrap());
        assert_eq!(git(&checkout, &["branch", "--show-current"]), BRANCH);
        let brief = marked["prompt"].as_str().expect("a brief");
        assert!(brief.contains(COMMIT), "{brief}");
        let own_badge = "workspace report-metadata w8 ";
        assert!(has(&told, own_badge, "scrum_key=S-1"), "{told:?}");
        // The summary of the shared workspace counts all items of the board.
        let summary = "workspace report-metadata w9 ";
        let is_shared = mode == "shared";
        assert_eq!(
            has(&told, summary, "scrum_working=2"),
            is_shared,
            "{told:?}"
        );

        for command in [&["badges"][..], &["sync"]] {
            let told = calls(&board, || drop(board.ok(command)));
            assert!(has(&told, own_badge, "scrum_key=S-1"), "{told:?}");
            assert_eq!(has(&told, summary, "scrum_key=S-2"), !is_shared, "{told:?}");
            assert_eq!(has(&told, summary, "scrum_items=2"), is_shared, "{told:?}");
        }
    }
}

/// The workspace of another item on a shared board only has the summary.
#[test]
fn whatever_happens_to_it_shows_on_its_own_workspace() {
    let board = board("shared", "");
    start(&board, "S-2");
    start(&board, "S-1");
    let own = checkout(&board);
    let refinement = board.temp.path().join("refinement.json");
    fs::write(&refinement, r#"{"points":2}"#).expect("write");
    let refinement = refinement.to_str().expect("UTF-8");
    let is_shown = |told: &[String], key: &str, workspace: &str| {
        let badge = format!("workspace report-metadata {workspace} ");
        has(told, &badge, &format!("scrum_key={key}"))
    };
    let changes: [&[&str]; 7] = [
        &["item", "refine", "KEY", "--from", refinement, "--apply"],
        &["item", "edit", "KEY", "--points", "3"],
        &["item", "link", "KEY", "--agent", "dev"],
        &["item", "block", "KEY", "--reason", "which bucket?"],
        &["item", "unblock", "KEY"],
        &["item", "move", "KEY", "review"],
        &["item", "move", "--to", "in-progress", "--key", "KEY"],
    ];
    for change in changes {
        for (key, workspace, is_marked) in [("S-2", "w9", false), ("S-1", "w8", true)] {
            let change = with_key(change, key);
            let told = calls(&board, || drop(board.ok(&change)));
            let is_shown = is_shown(&told, key, workspace);
            assert_eq!(is_shown, is_marked, "{change:?}: {told:?}");
        }
    }

    board.ok(&["item", "move", "S-1", "review"]);
    board.ok(&["item", "review", "start", "S-1"]);
    let told = calls(&board, || drop(approve(&board, "", false)));
    assert!(is_shown(&told, "S-1", "w8"), "{told:?}");
    board.ok(&["item", "move", "S-1", "in-progress"]);

    // Their agents go on, and stop without a commit.
    for dir in [&own, &board.project] {
        fs::write(dir.join("draft"), "").expect("write");
    }
    let agents_are = |status| {
        let agents = [("one", "w9:p1", status), ("two", "w8:p1", status)];
        list_agents(&board.log, &agents);
    };
    agents_are("working");
    board.ok(&["sync"]);
    agents_are("done");
    let event = r#"{"event":"pane_agent_status_changed","data":{"pane_id":"w8:p1"}}"#;
    let args = hook_args();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut hook = board.command(&args);
    let mut output = None;
    let told = calls(&board, || {
        let hook = hook.env("HERDR_PLUGIN_EVENT_JSON", event);
        output = Some(hook.output().expect("run the hook"));
    });
    let shown = [("S-1", "w8"), ("S-2", "w9")].map(|(key, id)| is_shown(&told, key, id));
    assert_eq!(shown, [true, false], "{told:?}");
    let output = output.expect("its output");
    let warnings = String::from_utf8_lossy(&output.stderr).into_owned();
    let is_warned = |key: &str| warnings.contains(&format!("{key} worktree has uncommitted"));
    assert_eq!(["S-1", "S-2"].map(is_warned), [true, false], "{warnings}");
}

/// Its workspace may hold work that the human wants to keep, like any with a worktree.
#[test]
fn what_ends_the_work_leaves_its_worktree_open() {
    let ways: [&[&str]; 4] = [
        &["item", "unlink", "KEY"],
        &["item", "move", "KEY", "ready"],
        &["item", "archive", "KEY"],
        &["item", "transfer", "KEY", "--to-board", "other"],
    ];
    for way in ways {
        let board = board("shared", "");
        other_board(&board);
        for (key, tab, is_closed) in [("S-2", "w9:t1", true), ("S-1", "w8:t1", false)] {
            start(&board, key);
            let way = with_key(way, key);
            let told = calls(&board, || drop(board.ok(&way)));
            let closed = has(&told, &format!("tab close {tab}"), "");
            assert_eq!(closed, is_closed, "{way:?}: {told:?}");
            let cleared = has(&told, "workspace report-metadata w8 ", "--clear-token");
            assert_eq!(cleared, !is_closed, "{way:?}: {told:?}");
        }
    }
}

#[test]
fn its_checks_run_in_its_worktree_and_those_of_the_others_in_the_main_checkout() {
    for mode in MODES {
        let board = board(mode, CHECK);
        start(&board, "S-2");
        start(&board, "S-1");
        let checkout = checkout(&board);
        let done = commit(&checkout, "ok");

        board.ok(&["item", "check", "S-1"]);
        assert_eq!(board.round()["commit"], done);
        board.fails(&["item", "check", "S-2"]);
        let [own, main] = [&checkout, &board.project].map(|path| canonical(path));
        assert_eq!(ran(&board), [own.clone(), main.clone()], "{mode}");

        // Before it is Done, somebody else may have committed. The gate looks there, too.
        commit(&checkout, "more");
        for key in ["S-1", "S-2"] {
            board.ok(&["item", "move", key, "review"]);
        }
        board.ok(&["item", "move", "S-1", "done"]);
        board.fails(&["item", "move", "S-2", "done"]);
        let again = [own.clone(), main.clone(), own, main];
        assert_eq!(ran(&board), again, "{mode}");
    }
}

/// From the report to the merge, without a human.
#[test]
fn it_is_reported_reviewed_and_merged_as_in_worktree_mode() {
    for mode in MODES {
        let config = format!("{BOTH}{FINALIZE}{CHECK}");
        let board = board(mode, &config);
        start(&board, "S-2");
        start(&board, "S-1");
        let checkout = checkout(&board);
        let done = commit(&checkout, "ok");
        // What is not committed would not be merged. Nobody can tell whose it is elsewhere.
        for (key, dir) in [("S-1", &checkout), ("S-2", &board.project)] {
            fs::write(dir.join("draft"), "").expect("write");
            let report = ["item", "move", key, "review", "--summary", "it works"];
            let output = board.run(&report);
            let warning = String::from_utf8_lossy(&output.stderr).into_owned();
            let is_warned = warning.contains("worktree has uncommitted changes");
            assert_eq!(is_warned, key == "S-1", "{warning}");
            fs::remove_file(dir.join("draft")).expect("remove");
            board.ok(&["item", "move", key, "in-progress"]);
        }

        board.report();
        succeeded(board.run_tab());
        assert_eq!(board.step(), "reviewing");
        assert_eq!(ran(&board), [canonical(&checkout)]);
        assert_eq!(board.review()["head_ref"], BRANCH);
        assert_eq!(board.review()["base_ref"], "main");
        assert_eq!(board.review()["commit"], done);
        let brief = board.prompts(REVIEWER).pop().expect("a brief");
        assert!(brief.contains(checkout.to_str().unwrap()), "{brief}");

        approve(&board, &config, false);
        succeeded(board.run_tab());
        assert_eq!(finalizer(&board)["reviewed_commit"], done);
        let brief = board.prompts(FINALIZER).pop().expect("a brief");
        let mut lines = brief.lines().map(str::trim_start);
        let merge = lines.find(|line| line.starts_with("git -C "));
        let mut shell = with_git("sh");
        shell.args(["-c", merge.expect("a merge command")]);
        succeeded(shell.output().expect("merge"));
        let told = calls(&board, || {
            let output = finalize(&board, "finish", "merged");
            // Herdr kills it with the workspace, once everything is done.
            assert!(output.stderr.is_empty(), "{output:?}");
        });

        assert_eq!(status(&board), "done", "{mode}");
        let merged = git(&board.project, &["log", "--format=%H", "main"]);
        assert!(merged.contains(&done), "{merged}");
        assert!(!checkout.exists());
        assert_eq!(git(&board.project, &["branch", "--list", BRANCH]), "");
        assert!(has(&told, "workspace close w8", ""), "{told:?}");
        assert!(!has(&told, "tab close w9:t1", ""), "S-2 goes on: {told:?}");
        assert!(!has(&told, "workspace close w9", ""), "{told:?}");
        let other = json_of(&board, &["item", "show", "S-2"]);
        assert_eq!(other["item"]["status"], "in_progress");
    }
}

#[test]
fn a_rework_goes_on_in_its_worktree() {
    for mode in MODES {
        let board = board(mode, CHECK);
        let agent = |key: &str| start(&board, key)["agent_name"].clone();
        let [other, marked] = ["S-2", "S-1"].map(agent);
        let [other, marked] = [&other, &marked].map(|name| name.as_str().expect("an agent"));
        let done = commit(&checkout(&board), "ok");
        let to_review = |key: &str| drop(board.ok(&["item", "move", key, "review"]));

        // Their agents are still there.
        let agents = [(other, "w9:p1", "done"), (marked, "w8:p1", "done")];
        list_agents(&board.log, &agents);
        for (key, agent, is_marked) in [("S-2", other, false), ("S-1", marked, true)] {
            to_review(key);
            board.ok(&["item", "rework", key, "no tests"]);
            let told = board.prompts(agent).pop().expect("a message");
            assert!(told.contains("no tests"), "{told}");
            assert_eq!(told.contains(COMMIT), is_marked, "{mode}: {told}");
        }
        let shown = board.show();
        let events = shown["events"].as_array().expect("events").iter();
        let returned = events.filter(|event| event["kind"] == "rework_requested");
        assert_eq!(returned.count(), 1);
        // Automatic Review does not judge the same commit again.
        let main = git(&board.project, &["rev-parse", "HEAD"]);
        assert_eq!(returned_commits(&board), [main, done.clone()], "{mode}");

        // Both are gone.
        list_agents(&board.log, &[]);
        for (key, mode) in [("S-2", mode), ("S-1", "worktree")] {
            to_review(key);
            let outcome = json_of(&board, &["item", "rework", key, "still no tests"]);
            let started = &outcome["started"];
            assert_eq!(started["workspace_mode"], mode);
            let brief = started["prompt"].as_str().expect("a brief");
            assert!(brief.contains("still no tests"), "{brief}");
            assert_eq!(brief.contains(COMMIT), key == "S-1", "{brief}");
        }
        assert_eq!(git(&checkout(&board), &["rev-parse", "HEAD"]), done);
    }
}

/// Another agent could be at work in the directory of the board.
#[test]
fn without_a_repository_it_is_not_started_at_all() {
    let board = board("shared", "");
    fs::remove_dir_all(board.project.join(".git")).expect("remove");
    let error = board.fails(&["item", "start", "S-1", "--agent", "claude"]);
    assert!(
        error.contains("S-1 needs a worktree of its own, but "),
        "{error}"
    );
    assert_eq!(status(&board), "ready");
    assert_eq!(start(&board, "S-2")["workspace_mode"], "shared");
}

#[test]
fn a_backup_and_a_transfer_keep_the_mark() {
    let board = board("shared", "");
    let file = board.temp.path().join("backup.json");
    let file = file.to_str().expect("UTF-8");
    let backup = json_of(&board, &["backup", "--out", file]);
    // Nothing changes for whoever reads the JSON of the other items.
    let is_marked = |item: &Value| item.get("always_worktree").cloned();
    let items = backup["items"].as_array().expect("items");
    let mut marks: Vec<_> = items
        .iter()
        .map(|item| (item["key"].clone(), is_marked(item)))
        .collect();
    marks.sort_by_key(|(key, _)| key.to_string());
    let expected = [("S-1", Some(true.into())), ("S-2", None)];
    assert_eq!(marks, expected.map(|(key, mark)| (key.into(), mark)));

    board.ok(&["restore", "--from", file, "--as-slug", "restored"]);
    other_board(&board);
    for key in ["S-1", "S-2"] {
        board.ok(&["item", "transfer", key, "--to-board", "other", "--copy"]);
    }
    for (name, keys) in [("restored", ["S-1", "S-2"]), ("other", ["S-2", "S-3"])] {
        for (key, expected) in keys.into_iter().zip([Some(true.into()), None]) {
            let shown = json_of(&board, &["--board", name, "item", "show", key]);
            assert_eq!(is_marked(&shown["item"]), expected, "{key} of {name}");
        }
    }
}
