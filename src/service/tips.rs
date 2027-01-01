//! The commits that many items are at, asked with as few Git processes as for one.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::start::worktree_branch;
use super::worktree::{
    BranchCheckout, checkout_in, find_worktree_path, main_checkout_branch, started_base_branch_or,
    worktree_listing,
};
use crate::config::WorkspaceMode;
use crate::domain::{Board, Item};
use crate::process;

/// Where the branches of some items and their Base Branches were at one moment.
///
/// The board asks for this again at each refresh. However many items there are, that takes one
/// `git cat-file` and at most one `git worktree list`.
pub struct Tips {
    repo: PathBuf,
    /// The Base Branch in the settings.
    configured: Option<String>,
    /// What `git worktree list` says, from when somebody first needs it.
    listing: OnceCell<Option<String>>,
    /// The commits by the names that Git was asked for, such as `main` or `refs/heads/main`.
    commits: HashMap<String, String>,
    /// The local branches merged into each Base Branch, by the Base Branch's name, from one
    /// `git branch --merged`; `None` if Git could not say.
    merged: RefCell<HashMap<String, Option<HashSet<String>>>>,
}

impl Tips {
    /// Ask Git, which can take as long as it likes. `configured` is the Base Branch in the
    /// settings. `None` if the board has no repository.
    pub fn of(board: &Board, items: &[Item], configured: Option<&str>) -> Option<Self> {
        let repo = board.repo_root.as_deref()?;
        Some(Self::in_repository(
            Path::new(repo),
            board,
            items,
            configured,
        ))
    }

    /// The same for the repository of the board. If Git fails there, no commit is known.
    pub(super) fn in_repository(
        repo: &Path,
        board: &Board,
        items: &[Item],
        configured: Option<&str>,
    ) -> Self {
        let mut tips = Self {
            repo: repo.to_path_buf(),
            configured: configured.map(str::to_string),
            listing: OnceCell::new(),
            commits: HashMap::new(),
            merged: RefCell::new(HashMap::new()),
        };
        let mut names = BTreeSet::from(["HEAD".to_string()]);
        for item in items {
            let branch = worktree_branch(board, item);
            names.extend(tips.base_branch(item, &branch).ok());
            names.insert(full_name(&branch));
            names.insert(branch);
        }
        tips.commits = commits_of(repo, names);
        tips
    }

    pub(super) fn repo(&self) -> &Path {
        &self.repo
    }

    /// The commit that `name` means to Git, if it was asked for.
    pub(super) fn commit(&self, name: &str) -> Option<&str> {
        self.commits.get(name).map(String::as_str)
    }

    /// The commit that a local branch is at. `None` if there is no such branch.
    pub(super) fn branch(&self, branch: &str) -> Option<&str> {
        self.commit(&full_name(branch))
    }

    /// See [`super::worktree::branch_checkout`].
    pub(super) fn checkout(&self, branch: &str) -> BranchCheckout {
        let listing = self.listing().unwrap_or_default();
        checkout_in(listing, &self.repo, branch, None, || {
            self.branch(branch).is_some()
        })
    }

    /// See [`super::worktree::started_base_branch`].
    pub(super) fn base_branch(&self, item: &Item, branch: &str) -> anyhow::Result<String> {
        let configured = self.configured.as_deref();
        started_base_branch_or(&self.repo, item, branch, configured, || {
            main_checkout_branch(self.listing()?)
        })
    }

    /// The linked worktree checkout of the item's branch, if one exists, from the listing that
    /// `self` knows; see [`super::worktree::item_worktree_path`].
    fn item_worktree_path(&self, board: &Board, item: &Item) -> Option<PathBuf> {
        if !self.repo.is_dir() {
            return None;
        }
        let branch = worktree_branch(board, item);
        find_worktree_path(self.listing()?, &branch)
    }

    /// Whether the item's branch exists and holds commits that its Base Branch lacks, from what
    /// `self` knows; see [`super::worktree::branch_has_unmerged_commits`].
    fn branch_has_unmerged_commits(&self, board: &Board, item: &Item) -> bool {
        if !self.repo.is_dir() {
            return false;
        }
        let branch = worktree_branch(board, item);
        if self.branch(&branch).is_none() {
            return false;
        }
        let Ok(base) = self.base_branch(item, &branch) else {
            // Without a Base Branch nobody can tell that the commits are merged; keep them in view.
            return true;
        };
        if base == branch {
            return true;
        }
        !self.is_merged(&branch, &base).unwrap_or(false)
    }

    /// Whether the local branch `branch` is merged into `base`, as
    /// [`super::finalize::branch_is_merged`] says; `None` if Git could not say. All branches
    /// with the same Base Branch are asked about in one process.
    fn is_merged(&self, branch: &str, base: &str) -> Option<bool> {
        let mut merged = self.merged.borrow_mut();
        let branches = merged
            .entry(base.to_string())
            .or_insert_with(|| merged_branches(&self.repo, base));
        branches
            .as_ref()
            .map(|branches| branches.contains(&format!("refs/heads/{branch}")))
    }

    /// The workspace mode that leads to the work already done on `item`, with the worktrees,
    /// Base Branch and commit tips that `self` knows, so that this asks Git for nothing more.
    /// `otherwise` is the mode that [`super::worktree::modes_without_the_branch`] gives the
    /// item, which [`super::worktree::mode_of_the_work`] returns when its work is not on its
    /// branch.
    pub(super) fn mode_of_the_work(
        &self,
        board: &Board,
        item: &Item,
        otherwise: WorkspaceMode,
    ) -> WorkspaceMode {
        if self.item_worktree_path(board, item).is_some()
            || self.branch_has_unmerged_commits(board, item)
        {
            return WorkspaceMode::Worktree;
        }
        otherwise
    }

    fn listing(&self) -> Option<&str> {
        let listing = self.listing.get_or_init(|| worktree_listing(&self.repo));
        listing.as_deref()
    }
}

/// The refs of the local branches merged into `base`, from one `git branch --merged`; `None`
/// if Git could not say. Git resolves `base` by whatever name it has: a local branch, a
/// remote-tracking branch or a tag.
fn merged_branches(repo: &Path, base: &str) -> Option<HashSet<String>> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .args(["branch", "--merged", base, "--format=%(refname)"]);
    let output = process::output(&mut command).ok()?;
    if !output.status.success() {
        return None;
    }
    let names = String::from_utf8_lossy(&output.stdout);
    Some(
        names
            .lines()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

fn full_name(branch: &str) -> String {
    format!("refs/heads/{branch}")
}

/// What [`super::finalize::rev_parse`] says about each of `names`, from a single process. Names
/// that mean no commit are left out.
fn commits_of(repo: &Path, names: BTreeSet<String>) -> HashMap<String, String> {
    // Git reads one name from each line. None that it knows has more than one.
    let names = names.into_iter().filter(|name| !name.contains('\n'));
    let names: Vec<String> = names.collect();
    let lines = names.iter().map(|name| format!("{name}^{{commit}}\n"));
    let lines: String = lines.collect();
    let mut command = Command::new("git");
    command.arg("-C").arg(repo);
    command.args(["cat-file", "--batch-check=%(objectname)"]);
    let Ok(output) = process::output_for(&mut command, lines.as_bytes()) else {
        return HashMap::new();
    };
    // It answers each line with one of its own: the commit, or the name and what is wrong.
    let answers = String::from_utf8_lossy(&output.stdout);
    let is_commit = |answer: &str| answer.bytes().all(|byte| byte.is_ascii_hexdigit());
    let answered = names.into_iter().zip(answers.lines());
    answered
        .filter(|(_, answer)| is_commit(answer))
        .map(|(name, commit)| (name, commit.to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::config::{Config, WorkspaceMode};
    use crate::process::STARTED;
    use crate::service::dod::{check_dir, head, work_commit};
    use crate::service::finalize::{git, rev_parse};
    use crate::service::moves::tests::new_item;
    use crate::service::worktree::{branch_tip, mode_of_the_work_in, modes_without_the_branch};
    use crate::service::{Counted, count_changes, work_commits};
    use crate::store::Store;

    fn run(dir: &Path, args: &[&str]) -> String {
        let output = git(dir, args).expect("git");
        String::from_utf8_lossy(&output).trim().to_string()
    }

    /// Commit a file with one line in the checkout.
    fn commit(checkout: &Path, file: &str) {
        std::fs::write(checkout.join(file), "line\n").expect("write");
        run(checkout, &["add", "."]);
        run(checkout, &["commit", "-q", "-m", file]);
    }

    /// Items on a repository whose `main` has one commit. Each has a worktree on its branch,
    /// with one more commit.
    struct Desk {
        root: tempfile::TempDir,
        store: Store,
        board: Board,
        items: Vec<Item>,
        config: Config,
    }

    /// What a refresh of the board finds out.
    struct Found {
        counted: Counted,
        commits: HashMap<i64, String>,
        /// How many processes that took.
        processes: usize,
    }

    impl Desk {
        fn new(items: usize) -> Self {
            let root = tempfile::tempdir().expect("tempdir");
            let repo = root.path().join("repo");
            std::fs::create_dir(&repo).expect("mkdir");
            run(&repo, &["init", "-q", "-b", "main"]);
            run(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
            let mut store = Store::open_in_memory().expect("store");
            let board = store.get_or_create_board("demo", "Demo", Some(&repo));
            let board = board.expect("board");
            let mut create = |_| store.create_item(board.id, &new_item("work"), None);
            let items = (0..items).map(|number| create(number).expect("item"));
            let items: Vec<Item> = items.collect();
            let desk = Self {
                root,
                store,
                board,
                items,
                config: toml::from_str("workspace_mode = \"worktree\"").expect("config"),
            };
            for item in &desk.items {
                let (branch, path) = (desk.branch(item), desk.worktree(item));
                let path = path.to_str().expect("UTF-8");
                run(&repo, &["worktree", "add", "-q", "-b", &branch, path]);
                commit(&desk.worktree(item), &format!("{}.txt", item.key));
            }
            desk
        }

        fn repo(&self) -> PathBuf {
            self.root.path().join("repo")
        }

        fn branch(&self, item: &Item) -> String {
            worktree_branch(&self.board, item)
        }

        fn worktree(&self, item: &Item) -> PathBuf {
            self.root.path().join(&item.key)
        }

        fn remove_worktrees(&self) {
            for item in &self.items {
                let path = self.worktree(item);
                let path = path.to_str().expect("UTF-8");
                run(&self.repo(), &["worktree", "remove", path]);
            }
        }

        fn refresh(&self, known: &Counted) -> Found {
            let before = STARTED.get();
            let (board, items) = (&self.board, &self.items);
            let tips = Tips::of(board, items, None).expect("a repository");
            let otherwise = modes_without_the_branch(&self.store, board, &self.config, items);
            Found {
                counted: count_changes(board, items, &tips, known),
                commits: work_commits(board, items, &tips, |item| otherwise[&item.id]),
                processes: STARTED.get() - before,
            }
        }

        /// The lines that the first item adds, and the commit that it is at.
        fn first(&self) -> (Option<u64>, Option<String>) {
            let item = &self.items[0];
            let mut found = self.refresh(&Counted::default());
            let commit = found.commits.remove(&item.id);
            // The results of its checks are about the commit of the checkout they run in.
            let checked = match check_dir(&self.store, &self.board, item, WorkspaceMode::Worktree) {
                Ok(dir) => head(&dir.expect("a repository")),
                Err(_) => branch_tip(&self.board, item),
            };
            assert_eq!(commit, checked);
            let changes = found.counted.changes.get(&item.id);
            (changes.map(|changes| changes.added), commit)
        }
    }

    /// The Base Branch is whatever Git resolves by its name: a local branch, a remote-tracking
    /// branch or a tag. Only a name that Git cannot resolve counts as not merged.
    #[test]
    fn the_base_branch_is_whatever_git_resolves() {
        let mut desk = Desk::new(1);
        desk.remove_worktrees();
        desk.config = toml::from_str("workspace_mode = \"shared\"").expect("config");
        let repo = desk.repo();
        let branch = desk.branch(&desk.items[0]);
        let work = rev_parse(&repo, &full_name(&branch)).expect("work");
        let main = rev_parse(&repo, "main").expect("main");
        run(&repo, &["branch", "release", &main]);
        run(&repo, &["update-ref", "refs/remotes/origin/main", &main]);
        run(&repo, &["tag", "v1", &main]);

        for base in ["main", "release", "origin/main", "v1"] {
            desk.items[0].base_branch = Some(base.to_string());
            let tips = Tips::of(&desk.board, &desk.items, None).expect("tips");
            let item = &desk.items[0];
            assert!(
                tips.branch_has_unmerged_commits(&desk.board, item),
                "{base} lacks the work"
            );
            assert_eq!(
                tips.mode_of_the_work(&desk.board, item, WorkspaceMode::Shared),
                WorkspaceMode::Worktree,
                "{base}"
            );
        }
        desk.items[0].base_branch = Some("no-such-base".to_string());
        let tips = Tips::of(&desk.board, &desk.items, None).expect("tips");
        let item = &desk.items[0];
        assert!(
            tips.branch_has_unmerged_commits(&desk.board, item),
            "a name Git cannot resolve counts as not merged"
        );

        // Once each of them has the work, Git sees it as merged.
        run(&repo, &["update-ref", "refs/heads/release", &work]);
        run(&repo, &["update-ref", "refs/remotes/origin/main", &work]);
        run(&repo, &["tag", "-f", "v1", &work]);
        run(&repo, &["update-ref", "refs/heads/main", &work]);
        for base in ["main", "release", "origin/main", "v1"] {
            desk.items[0].base_branch = Some(base.to_string());
            let tips = Tips::of(&desk.board, &desk.items, None).expect("tips");
            let item = &desk.items[0];
            assert!(
                !tips.branch_has_unmerged_commits(&desk.board, item),
                "{base} has the work"
            );
            assert_eq!(
                tips.mode_of_the_work(&desk.board, item, WorkspaceMode::Shared),
                WorkspaceMode::Shared,
                "{base}"
            );
        }
    }

    #[test]
    fn a_refresh_takes_as_many_processes_for_one_item_as_for_many() {
        for count in [1, 4] {
            let mut desk = Desk::new(count);
            let first = desk.refresh(&Counted::default());
            assert_eq!(first.processes, 2 + count, "each is counted once");
            assert_eq!(first.counted.changes.len(), count);
            assert_eq!(first.commits.len(), count);
            let again = desk.refresh(&first.counted);
            assert_eq!(again.processes, 2, "{count} items");
            assert_eq!(again.counted, first.counted);
            assert_eq!(again.commits, first.commits);

            // Only the one that has moved is counted.
            commit(&desk.worktree(&desk.items[0]), "more.txt");
            let moved = desk.refresh(&again.counted);
            assert_eq!(moved.processes, 3, "{count} items");
            let id = desk.items[0].id;
            assert_eq!(moved.counted.changes[&id].added, 2);
            assert_ne!(moved.commits[&id], first.commits[&id]);
            // All of them have the same Base Branch.
            commit(&desk.repo(), "theirs.txt");
            let behind = desk.refresh(&moved.counted);
            assert_eq!(behind.processes, 2 + count);
            assert_eq!(behind.counted.changes[&id].added, 2);

            desk.remove_worktrees();
            let known = behind.counted;
            // One more process for all of them: which branches are merged into the Base Branch.
            assert_eq!(desk.refresh(&known).processes, 3, "without worktrees");
            // They are not compared again, although there is nothing to show.
            run(&desk.repo(), &["checkout", "-q", "--orphan", "apart"]);
            run(&desk.repo(), &["commit", "-q", "-m", "apart"]);
            let apart = desk.refresh(&known);
            assert!(apart.counted.changes.is_empty());
            assert_eq!(apart.counted.apart.len(), count);
            let again = desk.refresh(&apart.counted);
            assert_eq!(again.processes, 3, "{count} items");
            assert_eq!(again.counted, apart.counted);

            for branch in desk.items.iter().map(|item| desk.branch(item)) {
                run(&desk.repo(), &["branch", "-q", "-D", &branch]);
            }
            let without = desk.refresh(&known);
            assert_eq!(without.processes, 2, "without branches");
            assert_eq!(without.counted, Counted::default());

            // It asks for the worktrees twice if that fails.
            desk.board.repo_root = Some(desk.root.path().display().to_string());
            let nowhere = desk.refresh(&known);
            assert_eq!(nowhere.processes, 3, "it is no repository of Git");
            assert_eq!(nowhere.counted, Counted::default());
            assert!(nowhere.commits.is_empty());
        }
    }

    /// With the board now saying `shared` or `per-item` and the worktrees gone, the work of
    /// each item is still on its branch, as its checks see it, and asking Git once more for all
    /// of them takes the same number of processes for one item as for many.
    #[test]
    fn the_work_stays_on_its_branch_after_the_mode_changed_and_the_worktrees_are_gone() {
        for mode in ["shared", "per-item"] {
            for count in [1, 4] {
                let mut desk = Desk::new(count);
                desk.remove_worktrees();
                desk.config =
                    toml::from_str(&format!("workspace_mode = \"{mode}\"")).expect("config");
                let main = rev_parse(&desk.repo(), "main").expect("main");
                let found = desk.refresh(&Counted::default());
                for item in &desk.items {
                    let branch = desk.branch(item);
                    let tip = rev_parse(&desk.repo(), &branch).expect("branch tip");
                    assert_ne!(tip, main, "{mode}: {}", item.key);
                    let shown = found.commits.get(&item.id);
                    assert_eq!(shown, Some(&tip), "{mode}: {} at {count} items", item.key);
                    let checked = work_commit(
                        &desk.board,
                        item,
                        mode_of_the_work_in(&desk.store, &desk.board, &desk.config, item),
                    );
                    assert_eq!(
                        checked.as_deref(),
                        Some(tip.as_str()),
                        "{mode}: {}",
                        item.key
                    );
                    assert!(found.counted.changes[&item.id].added > 0);
                }
                // One cat-file, one worktree list and one `git branch --merged` for all items,
                // plus one `git diff` for each.
                assert_eq!(found.processes, 3 + count, "{mode}: {count} items");
            }
        }
    }

    #[test]
    fn an_item_is_at_its_branch_and_without_one_in_the_main_checkout() {
        let mut desk = Desk::new(1);
        let repo = desk.repo();
        let branch = desk.branch(&desk.items[0]);
        let [main, work] = ["main", &branch].map(|name| rev_parse(&repo, name));
        assert_ne!(main, work);
        assert_eq!(desk.first(), (Some(1), work.clone()));
        desk.remove_worktrees();
        assert_eq!(desk.first(), (Some(1), work.clone()), "not checked out");

        // The Base Branch is there under the name of the remote one only.
        run(
            &repo,
            &["update-ref", "refs/remotes/origin/release", "main"],
        );
        for (base, added) in [("release", None), ("origin/release", Some(1))] {
            desk.items[0].base_branch = Some(base.to_string());
            assert_eq!(desk.first(), (added, work.clone()), "{base}");
        }
        desk.items[0].base_branch = Some("main".to_string());
        run(&repo, &["checkout", "-q", &branch]);
        assert_eq!(desk.first(), (Some(1), work), "in the main checkout");

        run(&repo, &["checkout", "-q", "main"]);
        run(&repo, &["branch", "-q", "-D", &branch]);
        assert_eq!(desk.first(), (None, main), "it has no branch");
        desk.items[0].always_worktree = true;
        assert_eq!(desk.first(), (None, None), "that is not its work");

        // A worktree can be on a branch that does not have a commit yet.
        desk.items[0].always_worktree = false;
        let path = desk.worktree(&desk.items[0]);
        let path = path.to_str().expect("UTF-8");
        run(&repo, &["worktree", "add", "-q", "--detach", path]);
        run(Path::new(path), &["checkout", "-q", "--orphan", &branch]);
        assert_eq!(desk.first(), (None, None), "nothing is committed");
    }

    #[test]
    fn many_names_mean_what_each_of_them_does() {
        let desk = Desk::new(1);
        let repo = desk.repo();
        let branch = desk.branch(&desk.items[0]);
        // Git takes the tag for a name that both have.
        run(&repo, &["tag", &branch, "main"]);
        run(&repo, &["tag", "-a", "-m", "note", "note", &branch]);
        run(&repo, &["update-ref", "refs/remotes/origin/main", "main"]);
        run(&repo, &["update-ref", "refs/remotes/origin/far", "main"]);
        let blob = run(&desk.worktree(&desk.items[0]), &["rev-parse", ":S-1.txt"]);
        let work = rev_parse(&repo, &full_name(&branch)).expect("the branch");
        let known = [
            "HEAD",
            "main",
            "origin/main",
            "note",
            &branch,
            &full_name(&branch),
            &work,
            &work[..12],
        ];
        let unknown = [
            "far",
            "refs/heads/far",
            "gone",
            "a b",
            "",
            &blob,
            "main\nHEAD",
        ];
        let names = known.iter().chain(&unknown).map(|name| name.to_string());
        let commits = commits_of(&repo, names.collect());
        for name in known {
            let commit = rev_parse(&repo, name).expect(name);
            assert_eq!(commits.get(name), Some(&commit), "{name}");
        }
        assert_ne!(commits[&branch], commits[&full_name(&branch)]);
        assert_eq!(commits.len(), known.len(), "{commits:?}");
    }
}
