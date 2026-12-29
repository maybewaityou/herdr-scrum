//! An item on a board in `worktree` mode whose branch exists, but is not checked out in a
//! worktree. The main checkout holds something else, so nothing that runs there says anything
//! about the item.

use std::fs;
use std::path::PathBuf;

use rusqlite::Connection;

use crate::auto_accept::{BOTH, status};
use crate::auto_review::{AUTO, Board, succeeded};
use crate::common::{git, list_agents, with_git};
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

    /// Run the command that `said` gives, like a human who pastes it into some shell.
    fn reopen_as_told(&self, said: &str, how: Lost) {
        let (_, command) = said.split_once("open it again with `").expect("the way");
        let (command, _) = command.split_once('`').expect("the end of the command");
        let program = match how {
            Lost::Removed => "herdr worktree create ",
            Lost::Deleted => "git -C ",
        };
        assert!(command.starts_with(program), "{how:?}: {command}");

        let mut shell = with_git("sh");
        let own = shell.get_envs().find(|(name, _)| *name == "PATH");
        let own = own.and_then(|(_, path)| path.map(|path| path.to_os_string()));
        let own = own.or_else(|| std::env::var_os("PATH")).expect("a PATH");
        // The stand-in for `herdr` is there.
        let programs = self.board.temp.path().to_path_buf();
        let path = std::env::join_paths([programs].into_iter().chain(std::env::split_paths(&own)));
        shell
            .args(["-c", command])
            .current_dir("/")
            .env("PATH", path.expect("a PATH"))
            .env("FAKE_HERDR_LOG", &self.board.log);
        succeeded(shell.output().expect("run the command"));
        assert_eq!(git(&self.checkout, &["branch", "--show-current"]), BRANCH);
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

#[test]
fn item_check_waits_until_the_worktree_is_back() {
    for how in WAYS {
        let item = Item::started("block", "");
        let board = &item.board;
        item.lose_worktree(how);

        let error = board.fails(&["item", "check", "S-1"]);
        assert!(is_refusal(&error), "{how:?}: {error}");
        assert!(ran(board).is_empty() && board.round().is_null());

        item.reopen_as_told(&error, how);
        board.ok(&["item", "check", "S-1"]);
        assert_eq!(ran(board), [canonical(&item.checkout)], "{how:?}");
        assert_eq!(board.round()["commit"], item.commit);
    }
}

#[test]
fn accepting_waits_until_the_worktree_is_back() {
    for how in WAYS {
        let item = Item::started("block", "");
        let board = &item.board;
        board.ok(&["item", "move", "S-1", "review"]);
        item.lose_worktree(how);

        let error = board.fails(&["item", "move", "S-1", "done"]);
        assert!(is_refusal(&error), "{how:?}: {error}");
        assert_eq!(status(board), "review");
        assert!(ran(board).is_empty(), "{how:?}");

        item.reopen_as_told(&error, how);
        board.ok(&["item", "move", "S-1", "done"]);
        assert_eq!(status(board), "done");
        assert_eq!(ran(board), [canonical(&item.checkout)], "{how:?}");
    }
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
    for how in WAYS {
        let item = Item::started("block", AUTO);
        let board = &item.board;
        item.lose_worktree(how);
        board.report();
        let (cause, note) = item.stopped();
        assert_eq!(cause, "failed");
        assert!(is_refusal(&note), "{how:?}: {note}");
        assert!(board.tab_commands().is_empty() && ran(board).is_empty());

        // It begins again with the next report.
        item.reopen_as_told(&note, how);
        board.report();
        succeeded(board.run_tab());
        assert_eq!(board.step(), "reviewing");
        assert_eq!(ran(board), [canonical(&item.checkout)], "{how:?}");
    }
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
        item.lose_worktree(Lost::Deleted);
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

    // The items of the board share the main checkout, whatever branches there are.
    for mode in ["shared", "per-item"] {
        let item = Item::started("block", "");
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
    item.reopen_as_told(&error, Lost::Removed);
    board.ok(&["item", "check", "S-1"]);
    assert_eq!(ran(board), [canonical(&item.checkout)]);
}
