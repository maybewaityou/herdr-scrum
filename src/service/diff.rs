//! An item's changes: showing them with the user's own tool, in a pane over the board, and
//! counting them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, anyhow};

use super::finalize::{git, shell_quote};
use super::refusal::Refusal;
use super::start::{expand_prompt_template, worktree_branch};
use super::tips::Tips;
use super::worktree::item_worktree_path;
use crate::config::{Config, DEFAULT_DIFF_COMMAND};
use crate::domain::dispatch::Dispatch;
use crate::domain::{Board, EventKind, Item, ItemFinalize, Status};
use crate::herdr::Herdr;
use crate::process;
use crate::store::Store;

/// Tells `scripts/show-diff.sh` what to run.
const COMMAND_VARIABLE: &str = "HERDR_SCRUM_DIFF_COMMAND";

/// Run `[ui] diff_command` for `item` in a pane that gives the board back when
/// it closes.
pub fn show_diff(
    herdr: &Herdr,
    store: &Store,
    board: &Board,
    item: &Item,
    config: &Config,
) -> anyhow::Result<()> {
    let (cwd, command) = diff_command(store, board, item, config)?;
    herdr
        .plugin_pane_open("diff", &cwd, &[(COMMAND_VARIABLE, &command)])
        .context("open the diff pane")?;
    Ok(())
}

/// The shell command for `item`, and where to run it: in the item's worktree,
/// or in the main checkout once that is gone.
fn diff_command(
    store: &Store,
    board: &Board,
    item: &Item,
    config: &Config,
) -> anyhow::Result<(PathBuf, String)> {
    let repo = board
        .repo_root
        .as_deref()
        .map(Path::new)
        .ok_or_else(|| anyhow!("board {} has no repository", board.slug))?;
    let dispatch = store.open_dispatch(item.id)?;
    let (base, branch) = match merged_commits(store, repo, item)? {
        Some(commits) => commits,
        None => {
            if let Some(dispatch) = dispatch.as_ref().filter(|it| is_elsewhere(it)) {
                let (key, machine) = (item.key.clone(), dispatch.machine.clone());
                return Err(Refusal::CodeElsewhere { key, machine }.into());
            }
            let configured = config.base_branch_for(&board.slug);
            let items = std::slice::from_ref(item);
            let tips = Tips::in_repository(repo, board, items, configured.as_deref());
            branches(&tips, board, item)?
        }
    };

    let mut template = config.ui.diff_command();
    // Git lists a worktree until it is pruned, even if its directory is gone.
    let worktree = item_worktree_path(board, item).filter(|path| path.is_dir());
    if worktree.is_none() && template.contains("{worktree}") {
        // Accepting an item removes its worktree. One that is worked on at another Machine may
        // never have had any here.
        if item.status != Status::Done && dispatch.is_none() {
            return Err(anyhow!(
                "{} has no worktree any more, and [ui] diff_command needs it",
                item.key
            ));
        }
        template = DEFAULT_DIFF_COMMAND;
    }
    let cwd = worktree.unwrap_or_else(|| repo.to_path_buf());

    let command = expand_prompt_template(
        template,
        &[
            ("base", shell_word(&base)),
            ("branch", shell_word(&branch)),
            ("worktree", shell_word(&cwd.to_string_lossy())),
            ("key", shell_word(&item.key)),
            ("board", shell_word(&board.slug)),
        ],
    );
    Ok((cwd, command))
}

/// Whether the work on an item is still at another Machine. What this computer has of its
/// branch is older then, or nothing.
pub fn is_elsewhere(dispatch: &Dispatch) -> bool {
    dispatch.reported_at.is_none()
}

/// The Base Branch of an item that is not merged yet, and the branch with its work.
fn branches(tips: &Tips, board: &Board, item: &Item) -> anyhow::Result<(String, String)> {
    let branch = worktree_branch(board, item);
    if tips.branch(&branch).is_none() {
        return Err(anyhow!(
            "{} has no branch {branch}; only items started in worktree mode have changes of their own",
            item.key
        ));
    }
    Ok((tips.base_branch(item, &branch)?, branch))
}

/// How much an item changes, as `git diff --numstat` counts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes {
    pub added: u64,
    pub removed: u64,
    /// Also the binary ones, of which no lines are counted.
    pub files: usize,
    /// The commits that this is about: the tips of the Base Branch and of the item's branch.
    pub tips: [String; 2],
}

/// What Git has counted, by the ids of the items.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counted {
    pub changes: HashMap<i64, Changes>,
    /// The tips of the items that have no history in common with their Base Branch. Git cannot
    /// compare those, however often somebody asks.
    pub apart: HashMap<i64, [String; 2]>,
}

/// How much each of `items` changes: what [`show_diff`] shows by default for an item that is not
/// merged yet. `tips` has to be about all of them.
///
/// What is `known` is not counted again as long as both branches are where they were. An item
/// without a branch of its own is left out, and so is one for which Git fails. Git can take as
/// long as it likes, so nobody should call this who has something else to do.
pub fn count_changes(board: &Board, items: &[Item], tips: &Tips, known: &Counted) -> Counted {
    let ends = |item: &Item| {
        let (base, branch) = branches(tips, board, item).ok()?;
        Some([&base, &branch].map(|name| tips.commit(name).map(str::to_string)))
    };
    let mut counted = Counted::default();
    for item in items {
        let Some([Some(base), Some(work)]) = ends(item) else {
            continue;
        };
        let (id, ends) = (item.id, [base, work]);
        if let Some(changes) = known.changes.get(&id).filter(|known| known.tips == ends) {
            counted.changes.insert(id, changes.clone());
        } else if known.apart.get(&id) == Some(&ends) {
            counted.apart.insert(id, ends);
        } else if let Ok(changes) = changes_between(tips.repo(), ends.clone()) {
            counted.changes.insert(id, changes);
        } else if are_apart(tips.repo(), &ends) {
            counted.apart.insert(id, ends);
        }
    }
    counted
}

/// Whether two commits certainly have no history in common. Git may also have failed for a
/// reason that is gone the next time.
fn are_apart(repo: &Path, commits: &[String; 2]) -> bool {
    let mut command = Command::new("git");
    command.arg("-C").arg(repo).arg("merge-base").args(commits);
    process::output(&mut command).is_ok_and(|output| output.status.code() == Some(1))
}

fn changes_between(repo: &Path, tips: [String; 2]) -> anyhow::Result<Changes> {
    let [base, work] = &tips;
    let listed = git(repo, &["diff", "--numstat", &format!("{base}...{work}")])?;
    let (mut added, mut removed, mut files) = (0, 0, 0);
    // One line for each file, such as `131\t36\tsrc/main.rs`. A binary one has `-` for both.
    for line in String::from_utf8_lossy(&listed).lines() {
        let mut counts = line.split('\t').map(|count| count.parse().unwrap_or(0));
        added += counts.next().unwrap_or(0);
        removed += counts.next().unwrap_or(0);
        files += 1;
    }
    Ok(Changes {
        added,
        removed,
        files,
        tips,
    })
}

/// The two commits that the merge of a Done item joined: the Base Branch before
/// it, and the item's work. `None` if the item is not Done or was not merged.
///
/// The Base Branch contains the item's branch by then, and the branch is usually
/// gone, so comparing those two would show nothing.
fn merged_commits(
    store: &Store,
    repo: &Path,
    item: &Item,
) -> anyhow::Result<Option<(String, String)>> {
    // An item that was reopened may have been accepted without a merge since.
    let events = store.events_for_item(item.id)?;
    let accepted = events
        .iter()
        .rfind(|event| event.to_status == Some(Status::Done));
    if item.status != Status::Done || !accepted.is_some_and(|event| event.is(EventKind::Finalized))
    {
        return Ok(None);
    }
    let Some(ItemFinalize {
        head_ref: Some(branch),
        merge_commit: Some(commit),
        ..
    }) = store.current_finalize(item.id)?
    else {
        return Ok(None);
    };

    // The recorded commit is the tip of the Base Branch, which is not always the
    // item's merge: a human may have merged it earlier, and after a fast-forward
    // it is the item's last commit, maybe a merge of the Base Branch. Git quotes
    // the branch that was merged, but not the one it was merged into.
    let named = format!("--grep='{branch}'");
    let search = [
        "rev-list",
        "--max-count=1",
        "--parents",
        "--first-parent",
        "--merges",
        "--fixed-strings",
        &named,
        &commit,
    ];
    let found = git(repo, &search)?;
    let found = String::from_utf8_lossy(&found);
    match found.split_whitespace().collect::<Vec<_>>()[..] {
        [_, base, work] => Ok(Some((base.to_string(), work.to_string()))),
        _ => Err(anyhow!(
            "{} was merged without a merge commit, so its changes cannot be told from others",
            item.key
        )),
    }
}

/// `text` as one word of a shell command. It is quoted only if it has to be, so
/// that a placeholder usually works inside the user's own quotes as well.
pub(super) fn shell_word(text: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "-_./+@%:,=".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        text.to_string()
    } else {
        shell_quote(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    use crate::domain::{ItemKind, NewItem};
    use crate::process;
    use crate::store::{NewFinalize, dispatched_to_mini};

    /// S-1 of a board on a repository whose `main` has one commit.
    struct Desk {
        root: tempfile::TempDir,
        store: Store,
        board: Board,
        item: Item,
        config: Config,
    }

    impl Desk {
        fn new() -> Self {
            let root = tempfile::tempdir().expect("tempdir");
            let repo = root.path().join("repo");
            std::fs::create_dir(&repo).expect("repo");
            let mut store = Store::open_in_memory().expect("store");
            let board = store
                .get_or_create_board("demo", "Demo", Some(&repo))
                .expect("board");
            let new = NewItem {
                kind: ItemKind::Task,
                title: "task".to_string(),
                description: None,
                acceptance: None,
                priority: 3,
                points: None,
                difficulty: None,
                labels: Vec::new(),
                external_ref: None,
                workspace_id: None,
                pane_id: None,
                tab_id: None,
                agent_name: None,
                due_on: None,
                estimate_minutes: None,
                spent_minutes: None,
                goal_item: false,
                machine: None,
            };
            let item = store.create_item(board.id, &new, None).expect("item");
            let desk = Self {
                root,
                store,
                board,
                item,
                config: Config::default(),
            };
            desk.git(&["init", "-q", "-b", "main"]);
            desk.git(&["commit", "-q", "--allow-empty", "-m", "init"]);
            desk
        }

        fn repo(&self) -> PathBuf {
            self.root.path().join("repo")
        }

        fn git(&self, args: &[&str]) {
            let status = process::status(
                Command::new("git")
                    .arg("-C")
                    .arg(self.repo())
                    .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
                    .args(args),
            )
            .expect("run git");
            assert!(status.success(), "git {args:?} failed");
        }

        /// Give the item a worktree with a space in its path.
        fn start(&self) -> PathBuf {
            let path = self.root.path().join("work tree");
            let name = path.to_string_lossy().into_owned();
            self.git(&["worktree", "add", "-q", "-b", "scrum/demo/s-1", &name]);
            path.canonicalize().expect("worktree")
        }

        /// Start the item, commit `work.txt` on its branch and merge that into
        /// `main`, which has got `theirs.txt` in the meantime.
        fn merge(&self, args: &[&str]) {
            let worktree = self.start();
            std::fs::write(worktree.join("work.txt"), "mine\n").expect("work");
            self.commit_work(&worktree);
            let worktree = worktree.to_str().expect("utf-8");
            self.commit("theirs.txt");
            self.git(&["-C", worktree, "merge", "-q", "main"]);
            self.git(&[&["merge", "-q"], args, &["scrum/demo/s-1"]].concat());
            self.git(&["worktree", "remove", worktree]);
            self.git(&["branch", "-q", "-D", "scrum/demo/s-1"]);
        }

        /// Commit all that is in the item's worktree.
        fn commit_work(&self, worktree: &Path) {
            let worktree = worktree.to_str().expect("utf-8");
            self.git(&["-C", worktree, "add", "."]);
            self.git(&["-C", worktree, "commit", "-q", "-m", "work"]);
        }

        /// What the item changes, if it was counted with this `known`.
        fn count(&self, known: &HashMap<i64, Changes>) -> Option<Changes> {
            let known = Counted {
                changes: known.clone(),
                ..Counted::default()
            };
            let items = std::slice::from_ref(&self.item);
            let tips = Tips::of(&self.board, items, None)?;
            let mut counted = count_changes(&self.board, items, &tips, &known);
            counted.changes.remove(&self.item.id)
        }

        /// Commit `file` on `main`.
        fn commit(&self, file: &str) {
            std::fs::write(self.repo().join(file), "theirs\n").expect("write");
            self.git(&["add", "."]);
            self.git(&["commit", "-q", "-m", file]);
        }

        /// Move the item from Review to Done with the tip of `main` as its merge.
        fn finalize(&mut self) {
            for status in [Status::Ready, Status::InProgress, Status::Review] {
                self.move_to(status);
            }
            let tip = git(&self.repo(), &["rev-parse", "main"]).expect("tip");
            let tip = String::from_utf8(tip).expect("utf-8");
            let round = NewFinalize {
                queued: None,
                board_id: self.board.id,
                key: "S-1",
                agent: "finalize-s-1",
                pane_id: None,
                workspace_id: None,
                tab_id: None,
                token: "token",
                base_ref: Some("main"),
                head_ref: Some("scrum/demo/s-1"),
                worktree_path: None,
                source_checkout: None,
                auto_review: None,
                ahead: None,
            };
            self.store.start_finalize(round).expect("start");
            self.item = self
                .store
                .finish_finalize(self.board.id, "S-1", "token", None, Some(tip.trim()))
                .expect("finish")
                .item;
        }

        fn move_to(&mut self, status: Status) {
            let moved = self.store.move_item(self.board.id, "S-1", status);
            self.item = moved.expect("move");
        }

        /// Names of the files in the default diff.
        fn changed_files(&self) -> Result<String, String> {
            let (cwd, command) = self.command("git diff --name-only {base}...{branch}")?;
            let output =
                process::output(Command::new("sh").args(["-c", &command]).current_dir(cwd))
                    .expect("run");
            assert!(output.status.success(), "{command}: {output:?}");
            Ok(String::from_utf8(output.stdout).expect("utf-8"))
        }

        fn command(&self, template: &str) -> Result<(PathBuf, String), String> {
            let mut config = self.config.clone();
            config.ui.diff_command = Some(template.to_string());
            diff_command(&self.store, &self.board, &self.item, &config)
                .map_err(|error| error.to_string())
        }
    }

    #[test]
    fn the_default_compares_the_branch_with_its_base() {
        let mut desk = Desk::new();
        let worktree = desk.start();

        // No recorded base: what a start would use now.
        let (cwd, command) =
            diff_command(&desk.store, &desk.board, &desk.item, &desk.config).expect("command");
        assert_eq!(cwd.canonicalize().expect("cwd"), worktree);
        assert_eq!(command, "git diff main...scrum/demo/s-1");

        desk.item.base_branch = Some("develop".to_string());
        let (_, command) =
            diff_command(&desk.store, &desk.board, &desk.item, &desk.config).expect("command");
        assert_eq!(command, "git diff develop...scrum/demo/s-1");
    }

    #[test]
    fn the_count_is_that_of_the_default_diff() {
        let desk = Desk::new();
        let lines = |from: usize, to: usize| {
            let lines = (from..to).map(|line| format!("line {line}\n"));
            lines.collect::<String>()
        };
        let main = desk.repo();
        std::fs::write(main.join("changed.txt"), lines(0, 20)).expect("write");
        std::fs::write(main.join("moved.txt"), lines(100, 120)).expect("write");
        desk.commit("theirs.txt");
        let worktree = desk.start();
        let write = |name: &str, bytes: &[u8]| {
            std::fs::write(worktree.join(name), bytes).expect("write");
        };
        write("changed.txt", lines(5, 30).as_bytes());
        write("新 文件\t.txt", b"one\ntwo\n");
        write("picture.png", &[0, 1, 2, b'\n', 0]);
        std::fs::rename(worktree.join("moved.txt"), worktree.join("there.txt")).expect("move");
        desk.commit_work(&worktree);
        // Neither of these is a part of it.
        write("changed.txt", b"not committed\n");
        desk.commit("later.txt");

        let changes = desk.count(&HashMap::new()).expect("changes");
        // The added ones are lines 20 to 29 and both of the new file.
        let counted = (changes.added, changes.removed, changes.files);
        assert_eq!(counted, (12, 5, 4));

        let (cwd, command) = desk
            .command("git diff --numstat {base}...{branch}")
            .expect("command");
        let listed = process::output(Command::new("sh").args(["-c", &command]).current_dir(cwd));
        let listed = String::from_utf8(listed.expect("run").stdout).expect("utf-8");
        let sum = |column: usize| -> u64 {
            let counts = listed.lines().map(|line| line.split('\t').nth(column));
            counts.filter_map(|count| count?.parse::<u64>().ok()).sum()
        };
        assert_eq!((sum(0), sum(1)), (12, 5), "{listed}");
        assert_eq!(listed.lines().count(), 4, "{listed}");
    }

    #[test]
    fn changes_are_only_counted_again_if_one_of_the_branches_has_moved() {
        let desk = Desk::new();
        let worktree = desk.start();
        let work = |name: &str| {
            std::fs::write(worktree.join(name), "mine\n").expect("write");
            desk.commit_work(&worktree);
        };
        let counted = |known: &Changes| {
            let known = HashMap::from([(desk.item.id, known.clone())]);
            desk.count(&known).expect("changes")
        };
        // Nothing is committed yet.
        let none = desk.count(&HashMap::new()).expect("changes");
        assert_eq!((none.added, none.removed, none.files), (0, 0, 0));

        // Nobody counts this many, so whoever says so has not counted.
        let made_up = |changes: &Changes| Changes {
            added: 1000,
            ..changes.clone()
        };
        assert_eq!(counted(&made_up(&none)), made_up(&none));

        work("one.txt");
        let one = counted(&made_up(&none));
        assert_eq!((one.added, one.files), (1, 1));
        assert_eq!(counted(&made_up(&one)), made_up(&one));

        // What others have done does not count, neither before nor after it is merged.
        desk.commit("theirs.txt");
        let behind = counted(&made_up(&one));
        assert_eq!((behind.added, behind.files), (1, 1));
        desk.git(&["-C", &worktree.to_string_lossy(), "merge", "-q", "main"]);
        let merged = counted(&made_up(&behind));
        assert_eq!((merged.added, merged.files), (1, 1));
        work("two.txt");
        assert_eq!(counted(&made_up(&merged)).added, 2);
    }

    #[test]
    fn changes_that_cannot_be_counted_are_left_out() {
        let mut desk = Desk::new();
        let nothing = HashMap::new();
        assert_eq!(desk.count(&nothing), None, "it has no branch");
        desk.start();
        let known = desk.count(&nothing).expect("changes");
        let known = HashMap::from([(desk.item.id, known)]);

        desk.item.base_branch = Some("gone".to_string());
        assert_eq!(desk.count(&known), None, "it has no Base Branch");
        // A history of its own has nothing in common with the branch.
        desk.git(&["checkout", "-q", "--orphan", "apart"]);
        desk.git(&["commit", "-q", "--allow-empty", "-m", "apart"]);
        desk.item.base_branch = Some("apart".to_string());
        assert_eq!(desk.count(&known), None, "Git cannot compare them");
        desk.item.base_branch = None;
        std::fs::remove_dir_all(desk.repo()).expect("remove");
        assert_eq!(desk.count(&known), None, "the repository is gone");
        desk.board.repo_root = None;
        assert_eq!(desk.count(&known), None, "the board never had one");
    }

    #[test]
    fn values_reach_the_tool_as_single_words() {
        let mut desk = Desk::new();
        let worktree = desk.start();
        desk.item.base_branch = Some("it's;exit".to_string());

        let template = "printf '%s|' {base} {branch} {worktree} {key} {board} {other}";
        let (cwd, command) = desk.command(template).expect("command");
        let output = process::output(Command::new("sh").args(["-c", &command]).current_dir(cwd))
            .expect("run");
        let output = String::from_utf8(output.stdout).expect("utf-8");
        let words: Vec<&str> = output.split('|').collect();
        assert_eq!(words[..2], ["it's;exit", "scrum/demo/s-1"]);
        assert_eq!(
            Path::new(words[2]).canonicalize().expect("path"),
            worktree,
            "{output}"
        );
        assert_eq!(words[3..], ["S-1", "demo", "{other}", ""]);
    }

    #[test]
    fn an_item_without_a_branch_has_no_diff() {
        let desk = Desk::new();
        let error = desk.command("git diff").expect_err("nothing to compare");
        assert!(error.contains("no branch scrum/demo/s-1"), "{error}");
    }

    #[test]
    fn the_branch_can_be_compared_after_its_worktree_is_gone() {
        let mut desk = Desk::new();
        let worktree = desk.start();
        // Git still lists it, as after an `rm -r` by hand.
        std::fs::remove_dir_all(worktree).expect("remove");

        let (cwd, _) = desk.command("git diff {base}...{branch}").expect("command");
        assert_eq!(cwd, desk.repo());

        let error = desk.command("tool {worktree}").expect_err("no worktree");
        assert!(error.contains("no worktree any more"), "{error}");

        // Accepted without a merge.
        desk.item.status = Status::Done;
        let (_, command) = desk.command("tool {worktree}").expect("command");
        assert_eq!(command, "git diff main...scrum/demo/s-1");
    }

    #[test]
    fn a_done_item_shows_what_its_merge_brought_in() {
        let mut desk = Desk::new();
        desk.merge(&["--no-ff"]);
        desk.finalize();

        assert_eq!(desk.changed_files().as_deref(), Ok("work.txt\n"));
        // The user's command needs the worktree, which went with the merge.
        let (cwd, fallback) = desk.command("tool {worktree}").expect("command");
        assert_eq!(cwd, desk.repo());
        let (_, default) = desk.command("").expect("command");
        assert_eq!(fallback, default);
        assert!(default.starts_with("git diff "), "{default}");
    }

    /// The finalizer then finds the work merged already and records whatever is
    /// the tip of the Base Branch.
    #[test]
    fn a_merge_by_hand_is_found_behind_later_commits() {
        let mut desk = Desk::new();
        desk.merge(&["--no-ff"]);
        desk.commit("later.txt");
        desk.finalize();

        assert_eq!(desk.changed_files().as_deref(), Ok("work.txt\n"));
    }

    /// The recorded commit is the one that merged `main` into the item's branch.
    /// Its parents would show what others have done.
    #[test]
    fn a_fast_forward_does_not_pass_off_other_changes_as_the_items() {
        let mut desk = Desk::new();
        desk.merge(&["--ff-only"]);
        desk.finalize();

        let error = desk.changed_files().expect_err("no merge commit");
        assert!(error.contains("without a merge commit"), "{error}");
    }

    #[test]
    fn a_reopened_item_shows_its_new_branch() {
        let mut desk = Desk::new();
        desk.merge(&["--no-ff"]);
        desk.finalize();
        desk.move_to(Status::InProgress);
        let error = desk.changed_files().expect_err("not started again");
        assert!(error.contains("no branch scrum/demo/s-1"), "{error}");

        let new_branch = "git diff main...scrum/demo/s-1";
        desk.start();
        let command = |desk: &Desk| desk.command("git diff {base}...{branch}").expect("command");
        assert_eq!(command(&desk).1, new_branch);

        // Accepted without a merge this time.
        desk.move_to(Status::Review);
        desk.move_to(Status::Done);
        assert_eq!(command(&desk).1, new_branch);
    }

    #[test]
    fn the_code_of_an_item_at_another_machine_is_shown_once_it_has_come_back() {
        let mut desk = Desk::new();
        let dispatch = dispatched_to_mini(&mut desk.store, &desk.board);
        let item = desk.store.get_item(desk.board.id, &dispatch.key);
        desk.item = item.expect("look up").expect("the item");
        let branch = "scrum/demo/s-2";
        // From when it was worked on here, or by the machine that had it before.
        desk.git(&["branch", "-q", branch]);
        let command =
            |desk: &Desk| diff_command(&desk.store, &desk.board, &desk.item, &desk.config);
        let refused = command(&desk).expect_err("nothing has come yet");
        let elsewhere = Refusal::CodeElsewhere {
            key: "S-2".to_string(),
            machine: "mini".to_string(),
        };
        assert_eq!(refused.downcast_ref(), Some(&elsewhere));

        let reported = desk
            .store
            .in_one_transaction(|handling| handling.dispatch_reported(&dispatch.id));
        reported.expect("report");
        // It needs no worktree here, whatever the command says.
        desk.config.ui.diff_command = Some("cd {worktree} && lazygit".to_string());
        let (cwd, command) = command(&desk).expect("command");
        assert_eq!(cwd, desk.repo());
        assert_eq!(command, format!("git diff main...{branch}"));
    }
}
