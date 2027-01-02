//! What is merged into the Base Branch and not on the remote yet: how many commits, and which items
//! of the board. The board on the screen shows that all the time, as far as this computer knows it
//! without asking the remote.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::bundle::git;
use super::finalize::rev_parse;
use super::remote::tracking_branch;
use super::start::worktree_branch;
use super::worktree::configured_or_current_branch;
use crate::domain::{Board, Item, Status};
use crate::store::{ItemFilter, SprintFilter, Store, StoreError, Written};

/// An item whose work is in some commits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MergedItem {
    #[serde(skip)]
    pub id: i64,
    pub key: String,
    pub title: String,
    /// Where the board shows it.
    pub status: Status,
}

/// Commits of the Base Branch that the remote does not have.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Unpushed {
    pub commits: usize,
    /// The items of the board that were merged with them.
    pub items: Vec<MergedItem>,
}

/// Some commits of the Base Branch, with all that Git has to say about the items in them.
#[derive(Debug)]
pub(super) struct Commits {
    /// The Base Branch.
    branch: String,
    all: HashSet<String>,
    /// The first lines of the merge commits in which Git names a branch.
    merges: Vec<String>,
    /// The branches whose last commit is among them.
    branches: HashSet<String>,
}

impl Commits {
    /// Those up to `new` that are not in `old`.
    pub fn between(
        repo: &Path,
        branch: &str,
        new: &str,
        old: Option<&str>,
    ) -> anyhow::Result<Self> {
        let without = old.map(|old| format!("^{old}"));
        let lines = |args: &[&str]| -> anyhow::Result<Vec<String>> {
            let output = git(repo, args)?;
            let output = String::from_utf8_lossy(&output);
            Ok(output.lines().map(str::to_string).collect())
        };
        let list = |options: &[&str]| {
            let mut args = vec!["rev-list"];
            args.extend(options);
            args.push(new);
            args.extend(without.as_deref());
            lines(&args)
        };
        let mut commits = Self {
            branch: branch.to_string(),
            all: list(&[])?.into_iter().collect(),
            merges: Vec::new(),
            branches: HashSet::new(),
        };
        if commits.all.is_empty() {
            return Ok(commits);
        }
        // Each comes after a line with its commit. Git quotes what was merged, but not where to.
        commits.merges = list(&["--merges", "--format=%s"])?;
        let is_merge = |line: &String| line.starts_with("Merge ") && line.contains('\'');
        commits.merges.retain(is_merge);
        let format = "--format=%(objectname) %(refname:lstrip=2)";
        let branches = lines(&["for-each-ref", format, "refs/heads/"])?;
        let branches = branches.iter().filter_map(|line| line.split_once(' '));
        let merged = branches.filter(|(tip, _)| commits.all.contains(*tip));
        commits.branches = merged.map(|(_, branch)| branch.to_string()).collect();
        Ok(commits)
    }

    /// How many there are, and the items of the board that they have merged.
    pub fn with_items(&self, store: &Store, board: &Board) -> Result<Unpushed, StoreError> {
        if self.all.is_empty() {
            return Ok(Unpushed::default());
        }
        let all = ItemFilter {
            include_archived: true,
            sprint: SprintFilter::All,
            status: None,
        };
        let items = store.list_items(board.id, all)?;
        let mut merged: HashMap<i64, Vec<String>> = HashMap::new();
        for (item, commit) in store.merge_commits(board.id)? {
            merged.entry(item).or_default().push(commit);
        }
        let is_in = |item: &&Item| {
            // The board has merged it.
            if let Some(own) = merged.get(&item.id)
                && own.iter().any(|commit| self.all.contains(commit))
            {
                return true;
            }
            // Somebody has done so by hand. Without a merge commit, only the branch can tell; it
            // also is among the commits as long as nobody has worked on the item, unless that is
            // Done.
            let branch = worktree_branch(board, item);
            let quoted = format!("'{branch}'");
            let is_done = item.status == Status::Done;
            branch != self.branch
                && (self.merges.iter().any(|merge| merge.contains(&quoted))
                    || (is_done && self.branches.contains(&branch)))
        };
        let items = items.iter().filter(is_in);
        let items = items.map(|item| MergedItem {
            id: item.id,
            key: item.key.clone(),
            title: item.title.clone(),
            status: item.column(),
        });
        Ok(Unpushed {
            commits: self.all.len(),
            items: items.collect(),
        })
    }
}

/// Where the Base Branch is, here and on the remote.
#[derive(Debug, PartialEq, Eq)]
struct Places {
    branch: String,
    here: String,
    /// Where it was on the remote when Git last heard of that. `None` if it has never been there.
    there: Option<String>,
}

impl Places {
    /// `None` if Git does not know where the Base Branch is pushed to, or keeps no record of where
    /// it is there.
    fn find(repo: &Path, configured: Option<&str>) -> anyhow::Result<Option<Self>> {
        let branch = configured_or_current_branch(repo, configured)?;
        let Some(tracking) = tracking_branch(repo, &branch)? else {
            return Ok(None);
        };
        // Where the branch is on the remote. A ref that points at a tree says that the branch
        // was found not to be there, which no commit can be taken for.
        let there = rev_parse(repo, &tracking);
        let here = rev_parse(repo, &format!("refs/heads/{branch}"));
        Ok(here.map(|here| Self {
            branch,
            here,
            there,
        }))
    }
}

/// What a look at the repository of a board has found.
#[derive(Debug)]
pub struct Look {
    places: Places,
    commits: Commits,
    /// What the items of the board made of the commits, and what was written in the database by
    /// then.
    counted: Option<(Written, Unpushed)>,
}

/// What of the repository a [`Look`] is about.
#[derive(Debug, Clone)]
pub struct Looked {
    repo: PathBuf,
    /// The Base Branch in the settings.
    configured: Option<String>,
}

impl Looked {
    /// `None` if the board has no repository.
    pub fn of(board: &Board, configured: Option<String>) -> Option<Self> {
        let repo = PathBuf::from(board.repo_root.as_deref()?);
        Some(Self { repo, configured })
    }

    /// Look at where the Base Branch and its branch on the remote are, as far as this computer
    /// knows: nobody is asked for that. Only if one of them has moved since the `last` look does
    /// Git list what is between them. `None` if there is no remote to push to, or if Git fails.
    pub fn look(&self, last: Option<Look>) -> Option<Look> {
        let configured = self.configured.as_deref();
        let places = Places::find(&self.repo, configured).ok().flatten()?;
        if let Some(last) = last
            && last.places == places
        {
            return Some(last);
        }
        let (new, old) = (&places.here, places.there.as_deref());
        let commits = Commits::between(&self.repo, &places.branch, new, old).ok()?;
        Some(Look {
            places,
            commits,
            counted: None,
        })
    }
}

impl Look {
    /// What is not on the remote yet, with the items as they are on the board now. They are only
    /// read and compared with the commits again if somebody has written in the database since.
    pub fn unpushed(&mut self, store: &Store, board: &Board) -> Result<&Unpushed, StoreError> {
        // Before the items are read: what others write meanwhile counts the next time.
        let written = store.written()?;
        let last = self.counted.take().filter(|(last, _)| *last == written);
        let counted = match last {
            Some(last) => last,
            None => (written, self.commits.with_items(store, board)?),
        };
        Ok(&self.counted.insert(counted).1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::ItemEdit;
    use crate::service::bundle::tests::{commit, git, path};
    use crate::service::push::ask_remote;
    use crate::service::push::tests::{Desk, keys};

    fn looked(desk: &Desk, last: Option<Look>) -> Option<Look> {
        let looked = Looked::of(&desk.board, None).expect("a repository");
        looked.look(last)
    }

    fn unpushed(desk: &Desk) -> Option<Unpushed> {
        let mut look = looked(desk, None)?;
        let unpushed = look.unpushed(&desk.store, &desk.board);
        Some(unpushed.expect("the items").clone())
    }

    #[test]
    fn a_look_says_what_was_merged_since_the_last_push_without_the_remote() {
        let mut desk = Desk::new(&["one", "two"]);
        assert_eq!(unpushed(&desk), Some(Unpushed::default()));
        desk.merge("S-1", "--no-ff");
        let plan = desk.plan().expect("a plan");
        let away = desk.dir.path().join("away.git");
        std::fs::rename(desk.origin(), &away).expect("no remote can be reached");
        desk.plan().expect_err("nobody answers");
        let shown = unpushed(&desk).expect("there is a remote");
        assert_eq!((shown.commits, keys(&shown)), (2, vec!["S-1"]));
        assert_eq!(shown, plan.unpushed, "the same as a push");

        std::fs::rename(&away, desk.origin()).expect("it is back");
        desk.push(&plan).expect("a push");
        assert_eq!(unpushed(&desk), Some(Unpushed::default()));
    }

    /// Somebody can push from another clone. This computer hears of that when it asks.
    #[test]
    fn whoever_asks_the_remote_also_corrects_the_number() {
        let desk = Desk::new(&["one"]);
        let merged = desk.merge("S-1", "--no-ff");
        // Pushing from this clone could update its own remote-tracking branch, which is not
        // what only asking the remote is to do.
        let (repo, origin) = (desk.repo(), desk.origin());
        let other = desk.dir.path().join("other");
        git(desk.dir.path(), &["clone", "-q", path(&repo), path(&other)]);
        git(&other, &["push", "-q", path(&origin), "main"]);
        assert_eq!(unpushed(&desk).expect("a remote").commits, 2);
        let asked = ask_remote(&desk.config, &desk.board).expect("an answer");
        let plan = asked.plan(&desk.store, &desk.board).expect("a plan");
        assert_eq!(plan.remote_commit, Some(merged));
        assert_eq!(unpushed(&desk), Some(Unpushed::default()));
    }

    #[test]
    fn the_commits_are_only_listed_again_once_a_branch_has_moved() {
        let desk = Desk::new(&["one", "two"]);
        desk.merge("S-1", "--no-ff");
        let mut look = looked(&desk, None).expect("a remote");
        // Nobody would say so if they were listed again.
        look.commits.all.clear();
        let mut look = looked(&desk, Some(look)).expect("a remote");
        assert!(look.commits.all.is_empty());
        for (moved, commits) in [("here", 4), ("there", 2)] {
            match moved {
                "here" => desk.merge("S-2", "--no-ff"),
                _ => git(
                    &desk.repo(),
                    &["update-ref", "refs/remotes/origin/main", "main~1"],
                ),
            };
            look = looked(&desk, Some(look)).expect("a remote");
            assert_eq!(look.commits.all.len(), commits, "{moved}");
        }
    }

    /// A board can have thousands of items, and it refreshes all the time.
    #[test]
    fn the_items_are_only_compared_again_once_somebody_has_written() {
        let mut desk = Desk::new(&["one", "two"]);
        desk.merge("S-1", "--no-ff");
        let count = |look: &mut Look, desk: &Desk| {
            let unpushed = look.unpushed(&desk.store, &desk.board).expect("the items");
            let titles = unpushed.items.iter().map(|item| item.title.clone());
            titles.collect::<Vec<_>>()
        };
        let mut look = looked(&desk, None).expect("a remote");
        assert_eq!(count(&mut look, &desk), ["one"]);
        // Nobody would find the item if it was compared again.
        let merges = std::mem::take(&mut look.commits.merges);
        let mut look = looked(&desk, Some(look)).expect("a remote");
        assert_eq!(count(&mut look, &desk), ["one"]);
        look.commits.merges = merges;

        let path = desk.store.path().expect("a file");
        let mut other = Store::open(path).expect("another connection");
        let board = desk.board.id;
        let renamed = |store: &mut Store, title: &str| {
            let edit = ItemEdit {
                title: Some(title.to_string()),
                ..ItemEdit::default()
            };
            store.update_item(board, "S-1", &edit, None).expect("write");
        };
        renamed(&mut desk.store, "by us");
        assert_eq!(count(&mut look, &desk), ["by us"]);
        renamed(&mut other, "by others");
        assert_eq!(count(&mut look, &desk), ["by others"]);

        // Another commit changes it without the database.
        desk.merge("S-2", "--no-ff");
        let mut look = looked(&desk, Some(look)).expect("a remote");
        assert_eq!(count(&mut look, &desk), ["by others", "two"]);
    }

    #[test]
    fn the_count_follows_the_push_address_when_it_is_another_than_the_fetch_address() {
        let mut desk = Desk::new(&["one"]);
        let repo = desk.repo();
        let base = desk.at_origin();
        let pushed = desk.dir.path().join("push.git");
        git(
            desk.dir.path(),
            &["init", "-q", "--bare", "-b", "main", path(&pushed)],
        );
        let tip = format!("{base}:refs/heads/main");
        git(&repo, &["push", "-q", path(&pushed), &tip]);
        desk.merge("S-1", "--no-ff");
        // The fetch address gets everything; the push address lacks it.
        git(&repo, &["push", "-q", "origin", "main"]);
        git(&repo, &["config", "remote.origin.pushurl", path(&pushed)]);
        assert_eq!(
            unpushed(&desk),
            None,
            "what Git knows of the fetch address is not the push address"
        );
        let plan = desk.plan().expect("a plan");
        let shown = unpushed(&desk).expect("the push address was asked");
        assert_eq!((shown.commits, keys(&shown)), (2, vec!["S-1"]));
        assert_eq!(shown, plan.unpushed, "the same as a push");
        desk.push(&plan).expect("a push");
        assert_eq!(unpushed(&desk), Some(Unpushed::default()));
    }

    #[test]
    fn a_push_address_that_is_the_fetch_address_is_counted_without_asking() {
        let desk = Desk::new(&["one"]);
        let repo = desk.repo();
        let origin = desk.origin();
        git(&repo, &["config", "remote.origin.pushurl", path(&origin)]);
        desk.merge("S-1", "--no-ff");
        let shown = unpushed(&desk).expect("the fetch address is the push address");
        assert_eq!((shown.commits, keys(&shown)), (2, vec!["S-1"]));
    }

    #[test]
    fn the_count_is_hidden_again_when_the_push_address_changes() {
        let desk = Desk::new(&["one"]);
        let repo = desk.repo();
        let base = desk.at_origin();
        let first = desk.dir.path().join("first.git");
        let second = desk.dir.path().join("second.git");
        for target in [&first, &second] {
            git(
                desk.dir.path(),
                &["init", "-q", "--bare", "-b", "main", path(target)],
            );
            let tip = format!("{base}:refs/heads/main");
            git(&repo, &["push", "-q", path(target), &tip]);
        }
        git(&repo, &["config", "remote.origin.pushurl", path(&first)]);
        desk.merge("S-1", "--no-ff");
        let plan = desk.plan().expect("a plan");
        assert_eq!(unpushed(&desk).expect("asked"), plan.unpushed);
        git(&repo, &["config", "remote.origin.pushurl", path(&second)]);
        assert_eq!(
            unpushed(&desk),
            None,
            "the other push address has not been asked"
        );
    }

    #[test]
    fn a_push_address_that_has_no_branch_yet_counts_everything_after_a_question() {
        let mut desk = Desk::new(&["one"]);
        let repo = desk.repo();
        let pushed = desk.dir.path().join("push.git");
        git(
            desk.dir.path(),
            &["init", "-q", "--bare", "-b", "main", path(&pushed)],
        );
        desk.merge("S-1", "--no-ff");
        git(&repo, &["config", "remote.origin.pushurl", path(&pushed)]);
        assert_eq!(
            unpushed(&desk),
            None,
            "nothing is known of the push address yet"
        );
        let plan = desk.plan().expect("a plan");
        assert_eq!(plan.remote_commit, None, "the push address has no branch");
        let shown = unpushed(&desk).expect("the push address was asked");
        assert_eq!(
            (shown.commits, keys(&shown)),
            (3, vec!["S-1"]),
            "the first commit, the work and the merge"
        );
        assert_eq!(shown, plan.unpushed, "the same as a push");
        desk.push(&plan).expect("a push");
        assert_eq!(unpushed(&desk), Some(Unpushed::default()));
    }

    #[test]
    fn a_repository_that_pushes_nowhere_has_nothing_to_show() {
        let desk = Desk::without_remote(&[]);
        assert!(looked(&desk, None).is_none());
        let origin = desk.origin();
        git(&desk.repo(), &["remote", "add", "origin", path(&origin)]);
        assert!(looked(&desk, None).is_none(), "nothing says to push there");

        // The branch is not there yet, as far as anybody here knows.
        git(
            &desk.repo(),
            &["config", "branch.main.pushRemote", "origin"],
        );
        commit(&desk.repo(), "second");
        assert_eq!(unpushed(&desk).expect("a remote").commits, 2);

        let mut board = desk.board.clone();
        board.repo_root = Some("/nonexistent".to_string());
        let gone = Looked::of(&board, None).expect("a path");
        assert!(gone.look(None).is_none());
        board.repo_root = None;
        assert!(Looked::of(&board, None).is_none());
    }
}
