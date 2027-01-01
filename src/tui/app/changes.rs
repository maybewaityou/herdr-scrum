//! How much the items in Review change, and at which commits they are.
//!
//! Git can take long in a large repository, so it runs in a thread of its own. Neither a key
//! nor a reload waits for it, and what goes wrong there only leaves out the numbers.

use std::collections::HashMap;
use std::mem;
use std::thread::{self, JoinHandle};

use super::App;
use crate::domain::Item;
use crate::service::worktree::modes_without_the_branch;
use crate::service::{Counted, Tips, count_changes, is_elsewhere, work_commits};

/// The count that is under way. There is one at a time, however often the board reloads.
#[derive(Default)]
pub(super) struct Counting {
    thread: Option<JoinHandle<Found>>,
    /// Somebody has asked for another one since it began, which it may not know all about.
    again: bool,
    /// See [`Counted::apart`].
    apart: HashMap<i64, [String; 2]>,
}

/// What Git says about the items in Review, by their ids.
#[derive(Default)]
struct Found {
    counted: Counted,
    commits: HashMap<i64, String>,
}

impl App {
    /// Begin to count what the items in Review change by now.
    pub(super) fn count_changes(&mut self) {
        // The commits of a joined board are at its Main Machine.
        if self.is_joined() {
            return;
        }
        if self.counting.thread.is_some() {
            self.counting.again = true;
            return;
        }
        let view = &self.view;
        let is_here = |item: &Item| !view.dispatches.get(&item.id).is_some_and(is_elsewhere);
        let items = view.items.iter();
        let items = items.filter(|item| item.is_in_review() && is_here(item));
        let items: Vec<Item> = items.cloned().collect();
        if items.is_empty() {
            self.view.changes.clear();
            self.view.commits.clear();
            return;
        }
        let (board, config) = (self.board.clone(), self.config.clone());
        let base = self.config.base_branch_for(&board.slug);
        let otherwise = modes_without_the_branch(&self.store, &board, &config, &items);
        let known = Counted {
            changes: self.view.changes.clone(),
            apart: self.counting.apart.clone(),
        };
        let count = move || {
            let Some(tips) = Tips::of(&board, &items, base.as_deref()) else {
                return Found::default();
            };
            Found {
                counted: count_changes(&board, &items, &tips, &known),
                commits: work_commits(&board, &items, &tips, |item| otherwise[&item.id]),
            }
        };
        self.counting.thread = Some(thread::spawn(count));
    }

    /// Take in what has been counted by now. Returns whether there is anything new to show.
    pub fn poll_changes(&mut self) -> bool {
        let thread = &mut self.counting.thread;
        let Some(finished) = thread.take_if(|thread| thread.is_finished()) else {
            return false;
        };
        let Found { counted, commits } = finished.join().unwrap_or_default();
        let Counted { changes, apart } = counted;
        self.counting.apart = apart;
        let is_new = self.view.changes != changes || self.view.commits != commits;
        self.view.changes = changes;
        self.view.commits = commits;
        if mem::take(&mut self.counting.again) {
            self.count_changes();
        }
        is_new
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::mpsc;
    use std::time::Duration;

    use crossterm::event::{KeyCode, KeyModifiers};

    use super::super::joined_tests::open_here;
    use super::super::test_support::*;
    use super::*;
    use crate::domain::{ProgressBar, Status, Steps};
    use crate::process;
    use crate::service::auto_review::{CheckRequest, CheckRun, check_item};
    use crate::service::joined_boards::tests::Joining;
    use crate::store::dispatched_to_mini;

    fn git(repo: &Path, args: &[&str]) {
        let status = process::status(Command::new("git").arg("-C").arg(repo).args(args));
        assert!(status.expect("run git").success(), "git {args:?}");
    }

    fn git_out(repo: &Path, args: &[&str]) -> String {
        let output =
            process::output(Command::new("git").arg("-C").arg(repo).args(args)).expect("run git");
        assert!(output.status.success(), "git {args:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// Commit a file with this many lines on the branch that is checked out.
    fn commit(repo: &Path, file: &str, lines: usize) {
        std::fs::write(repo.join(file), "line\n".repeat(lines)).expect("write");
        git(repo, &["add", "."]);
        git(repo, &["commit", "-q", "-m", file]);
    }

    /// A repository that has the branch of S-1 checked out, with 3 lines on it. It has left
    /// `main` alone.
    fn repository(dir: &Path) -> PathBuf {
        let repo = dir.join("repo");
        std::fs::create_dir(&repo).expect("mkdir");
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        git(&repo, &["checkout", "-q", "-b", "scrum/demo/s-1"]);
        commit(&repo, "work.txt", 3);
        repo
    }

    /// Automatic Review has nothing to begin with after that.
    fn move_to(app: &mut App, status: Status) {
        let moved = app.store.move_item(app.board.id, "S-1", status);
        let item = moved.expect("move");
        app.store.settle_due_review(item.id).expect("settle");
    }

    /// S-1 in Review on such a repository.
    fn board(dir: &Path) -> (App, PathBuf) {
        herdr_listing(dir, "w1:p1", "idle");
        let mut app = test_app();
        let repo = repository(dir);
        app.board.repo_root = Some(repo.to_string_lossy().into_owned());
        app.config.worktree.base_branch = Some("main".to_string());
        detail_test_item(&mut app);
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            move_to(&mut app, status);
        }
        (app, repo)
    }

    fn wait(app: &mut App) {
        while app.counting.thread.is_some() {
            app.poll_changes();
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// The lines that S-1 adds, as far as its card says so.
    fn added(app: &App) -> Option<u64> {
        let item = app.view.items.iter().find(|item| item.key == "S-1");
        Some(app.view.changes_of(item.expect("S-1"))?.added)
    }

    /// The same after a refresh.
    fn refreshed(app: &mut App) -> Option<u64> {
        app.reload();
        wait(app);
        assert_eq!(app.view.notice, "", "that is nobody's concern");
        added(app)
    }

    #[test]
    fn a_refresh_brings_the_changes_up_to_date() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut app, repo) = board(dir.path());
        assert_eq!(refreshed(&mut app), Some(3));
        assert!(shown(&app).contains("+3 -0"), "{}", shown(&app));

        // Nothing has moved, so nobody counts again what is wrong by now.
        let id = app.view.items[0].id;
        app.view.changes.get_mut(&id).expect("changes").added = 1000;
        assert_eq!(refreshed(&mut app), Some(1000));
        commit(&repo, "more.txt", 2);
        assert_eq!(refreshed(&mut app), Some(5));

        // Without the repository, the board goes on without them.
        std::fs::remove_dir_all(&repo).expect("remove");
        assert!(shown(&app).contains("+5 -0"), "drawing needs no Git");
        assert_eq!(refreshed(&mut app), None);
    }

    /// A result only counts for its commit. The branch moves without the database, so a reload
    /// alone would not notice.
    #[test]
    fn a_refresh_takes_back_what_a_new_commit_has_undone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut app, repo) = board(dir.path());
        let settings = "[dod]\nitems = [{ text = \"tests\", check = \"true\" }]\n\
                        [review]\nauto = true\n";
        app.config = toml::from_str(settings).expect("config");
        let bar = |app: &mut App| {
            refreshed(app);
            app.view.progress_bar(&app.view.items[0]).expect("a bar")
        };
        let done = |done| ProgressBar::Done { done, total: 3 };
        assert_eq!(bar(&mut app), done(0));

        let check = |app: &mut App| {
            let (board, config) = (app.board.clone(), app.config.clone());
            let mut out = Vec::new();
            let request = CheckRequest::ByHand { all: false };
            let checked = check_item(
                &mut app.store,
                &board,
                &config,
                "S-1",
                request,
                None,
                &mut out,
            );
            assert!(matches!(checked.expect("check"), CheckRun::Finished { .. }));
        };
        check(&mut app);
        assert_eq!(bar(&mut app), done(1));
        assert!(shown(&app).contains(" 1/3"), "{}", shown(&app));
        commit(&repo, "more.txt", 2);
        assert_eq!(bar(&mut app), done(0));
        check(&mut app);
        assert_eq!(bar(&mut app), done(1));

        // Once it is returned, it is up to the agent to say how far it is.
        move_to(&mut app, Status::InProgress);
        assert_eq!(bar(&mut app), ProgressBar::Unknown);
        let steps = Steps { done: 3, total: 5 };
        let reported = app.store.report_steps(app.board.id, "S-1", steps, None);
        reported.expect("report");
        assert_eq!(bar(&mut app), ProgressBar::Done { done: 3, total: 5 });
        assert!(app.view.stages.is_empty() && app.view.commits.is_empty());
        move_to(&mut app, Status::Review);
        assert_eq!(bar(&mut app), done(0), "although nothing is new");
    }

    #[test]
    fn only_items_in_review_have_their_changes_counted() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut app, _) = board(dir.path());
        assert_eq!(refreshed(&mut app), Some(3));
        move_to(&mut app, Status::InProgress);
        // The reload has begun by then, and what it knew about the item is still there.
        app.reload();
        assert_eq!(added(&app), None);
        assert_eq!(refreshed(&mut app), None);
        assert!(app.view.changes.is_empty());

        move_to(&mut app, Status::Review);
        assert_eq!(refreshed(&mut app), Some(3));
        let archived = app.store.archive_item(app.board.id, "S-1");
        archived.expect("archive");
        app.view.show_archived = true;
        assert_eq!(refreshed(&mut app), None);
    }

    /// The checks run on the branch of the item. Once its worktree is gone and the board says
    /// `shared` or `per-item`, the card still shows that branch's changes and commit, so its
    /// stages count for the same commit as the checks did.
    #[test]
    fn the_card_follows_the_branch_when_the_mode_changed_and_the_worktree_is_gone() {
        for mode in ["shared", "per-item"] {
            let dir = tempfile::tempdir().expect("tempdir");
            herdr_listing(dir.path(), "w1:p1", "idle");
            let mut app = test_app();
            let repo = dir.path().join("repo");
            std::fs::create_dir(&repo).expect("mkdir");
            git(&repo, &["init", "-q", "-b", "main"]);
            git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
            let worktree = dir.path().join("worktree");
            let worktree_text = worktree.to_str().expect("UTF-8");
            git(
                &repo,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    "scrum/demo/s-1",
                    worktree_text,
                ],
            );
            commit(&worktree, "work.txt", 3);
            app.board.repo_root = Some(repo.to_string_lossy().into_owned());
            let settings = |mode: &str| {
                toml::from_str(&format!(
                    "workspace_mode = \"{mode}\"\n[worktree]\nbase_branch = \"main\"\n\
                     [dod]\nitems = [{{ text = \"tests\", check = \"true\" }}]\n\
                     [review]\nauto = true\n"
                ))
                .expect("config")
            };
            app.config = settings("worktree");
            let item = detail_test_item(&mut app);
            for status in [Status::Ready, Status::InProgress, Status::Review] {
                move_to(&mut app, status);
            }
            let check = |app: &mut App| {
                let (board, config) = (app.board.clone(), app.config.clone());
                let mut out = Vec::new();
                let request = CheckRequest::ByHand { all: false };
                let checked = check_item(
                    &mut app.store,
                    &board,
                    &config,
                    "S-1",
                    request,
                    None,
                    &mut out,
                );
                assert!(matches!(checked.expect("check"), CheckRun::Finished { .. }));
            };
            check(&mut app);
            assert_eq!(refreshed(&mut app), Some(3), "{mode}");
            let bar = app.view.progress_bar(&app.view.items[0]).expect("a bar");
            assert_eq!(bar, ProgressBar::Done { done: 1, total: 3 }, "{mode}");

            git(&repo, &["worktree", "remove", worktree_text]);
            app.config = settings(mode);
            assert_eq!(refreshed(&mut app), Some(3), "{mode}");
            let branch = git_out(&repo, &["rev-parse", "scrum/demo/s-1"]);
            let main = git_out(&repo, &["rev-parse", "main"]);
            assert_ne!(branch, main, "{mode}");
            assert_eq!(app.view.commit(item.id), Some(branch.as_str()), "{mode}");
            let bar = app.view.progress_bar(&app.view.items[0]).expect("a bar");
            assert_eq!(bar, ProgressBar::Done { done: 1, total: 3 }, "{mode}");
        }
    }

    /// Git hangs. The board reloads and does what the keys say, and does not start another
    /// one each time.
    #[test]
    fn neither_a_reload_nor_a_key_waits_for_git() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut app, _) = board(dir.path());
        let (go_on, waits) = mpsc::channel::<()>();
        app.counting.thread = Some(thread::spawn(move || {
            let _ = waits.recv();
            Found::default()
        }));
        for _ in 0..2 {
            app.reload();
            assert!(!app.poll_changes());
            assert_eq!(added(&app), None);
            assert_eq!(app.view.notice, "");
        }
        app.handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
        assert!(app.view.help_open);

        // It began before the item was in Review, so what it says is not the last word.
        drop(go_on);
        wait(&mut app);
        assert_eq!(added(&app), Some(3));
    }

    #[test]
    fn the_changes_from_another_machine_count_once_they_have_come_back() {
        let dir = tempfile::tempdir().expect("tempdir");
        herdr_listing(dir.path(), "w1:p1", "idle");
        let mut app = test_app();
        let dispatch = dispatched_to_mini(&mut app.store, &app.board);
        assert_eq!(dispatch.key, "S-1");
        // From when it was worked on here before.
        let repo = repository(dir.path());
        app.board.repo_root = Some(repo.to_string_lossy().into_owned());
        app.config.worktree.base_branch = Some("main".to_string());
        move_to(&mut app, Status::Review);
        assert_eq!(refreshed(&mut app), None);

        let reported = app
            .store
            .in_one_transaction(|handling| handling.dispatch_reported(&dispatch.id));
        reported.expect("report");
        assert_eq!(refreshed(&mut app), Some(3));
    }

    /// This computer may have a branch of the same name, but not what the item is about.
    #[test]
    fn nothing_is_counted_for_the_board_of_another_machine() {
        let mut both = Joining::new();
        let board = both.demo.id;
        let store = &mut both.mac.store;
        let item = store.create_item(board, &sample_new_item("read"), None);
        let key = item.expect("an item").key;
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            store.move_item(board, &key, status).expect("move");
        }
        both.check_in();
        // These are the settings of this computer.
        let settings = toml::from_str("[review]\nauto = true\n").expect("config");
        let mut app = open_here(&both, settings);
        assert!(app.view.items.iter().any(Item::is_in_review));
        app.board.repo_root = Some("/nowhere".to_string());
        app.reload();
        assert!(app.counting.thread.is_none());
        assert!(app.view.changes.is_empty() && app.view.commits.is_empty());
        let item = app.view.items.iter().find(|item| item.is_in_review());
        let bar = app.view.progress_bar(item.expect("the item"));
        assert_eq!(bar, Some(ProgressBar::Done { done: 0, total: 1 }));
    }
}
