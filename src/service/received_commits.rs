//! Which commits of a branch here have come from the Main Machine, also after the history was
//! rewritten there.
//!
//! As long as nobody does that, where the branch is there tells it. What was there before a
//! rewrite is kept at `refs/scrum/received/<branch>/<commit>`: the log of the reference forgets
//! it, after 30 days unless the user has set something else. No more is kept than the branch
//! here needs, and nothing once it follows again.

use std::collections::BTreeSet;
use std::path::Path;

use super::bundle::{Destination, git, is_commit_id, line_of, without_hooks};
use super::finalize::rev_parse;

/// What has arrived for a branch from the Main Machine.
#[derive(Debug)]
pub(super) struct ReceivedCommits {
    /// Where the branch is there now.
    pub newest: String,
    /// What is kept from before a rewrite.
    kept: BTreeSet<String>,
}

/// The commits that a branch here has and the Main Machine has not.
#[derive(Debug)]
pub(super) struct OwnCommits {
    /// How many of them have never been there.
    pub count: usize,
    /// The newest others, which have come from there. All further ones come before them.
    pub received: BTreeSet<String>,
}

fn directory(branch: &str) -> String {
    format!("refs/scrum/received/{branch}/")
}

/// Keep `commit`, where the branch was on the Main Machine before a rewrite.
pub(super) fn keep(repo: &Path, branch: &str, commit: &str) -> anyhow::Result<()> {
    update(repo, &[&(directory(branch) + commit), commit])
}

fn update(repo: &Path, change: &[&str]) -> anyhow::Result<()> {
    let settings = without_hooks(repo);
    let mut args: Vec<&str> = settings.iter().map(String::as_str).collect();
    args.extend(["update-ref", "--no-deref"]);
    args.extend(change);
    git(repo, &args).map(|_| ())
}

impl ReceivedCommits {
    /// `None` if nothing has arrived yet.
    pub fn of(repo: &Path, branch: &str) -> anyhow::Result<Option<Self>> {
        let arrived = Destination::Branch(branch).reference();
        let directory = directory(branch);
        let list = ["for-each-ref", "--format=%(objectname) %(refname)"];
        let list = git(repo, &[&list[..], &[&arrived, &directory]].concat())?;
        let mut newest = None;
        let mut kept = BTreeSet::new();
        for line in String::from_utf8_lossy(&list).lines() {
            let Some((commit, reference)) = line.split_once(' ') else {
                continue;
            };
            if reference == arrived {
                newest = Some(commit.to_string());
            } else if let Some(name) = reference.strip_prefix(&directory)
                // It could belong to a branch whose name begins like this one.
                && is_commit_id(name)
            {
                kept.insert(name.to_string());
            }
        }
        // The name may mean a commit without being that of a reference.
        let newest = newest.or_else(|| rev_parse(repo, &arrived));
        Ok(newest.map(|newest| Self { newest, kept }))
    }

    /// Look through the commits that `old` has and [`Self::newest`] has not.
    pub fn own_commits(&self, repo: &Path, branch: &str, old: &str) -> anyhow::Result<OwnCommits> {
        // It also has what was there before this program kept it, and what the human goes back to.
        let arrived = Destination::Branch(branch).reference();
        let log = git(repo, &["rev-list", "--walk-reflogs", &arrived])?;
        let log = String::from_utf8_lossy(&log);
        let received: BTreeSet<&str> = log
            .lines()
            .chain(self.kept.iter().map(String::as_str))
            .chain([self.newest.as_str()])
            .collect();
        let received: Vec<String> = received.iter().map(|it| format!("^{it}")).collect();
        let mut list = vec!["rev-list", "--boundary", "--ignore-missing", old];
        list.extend(received.iter().map(String::as_str));
        let list = String::from_utf8_lossy(&git(repo, &list)?).into_owned();

        let (ends, own): (Vec<&str>, Vec<&str>) =
            list.lines().partition(|line| line.starts_with('-'));
        let ends: Vec<&str> = ends.iter().map(|line| &line[1..]).collect();
        let ends = match ends[..] {
            // Then it has no end either.
            _ if own.is_empty() => vec![old.to_string()],
            [] => Vec::new(),
            [end] => vec![end.to_string()],
            // One can come before another if the human has merged.
            _ => {
                let newest = git(
                    repo,
                    &[&["merge-base", "--independent"], &ends[..]].concat(),
                )?;
                line_of(&newest).lines().map(str::to_string).collect()
            }
        };
        Ok(OwnCommits {
            count: own.len(),
            received: ends.into_iter().collect(),
        })
    }

    /// Keep these commits from before a rewrite and no others.
    pub fn keep_only(
        &self,
        repo: &Path,
        branch: &str,
        commits: &BTreeSet<String>,
    ) -> anyhow::Result<()> {
        // The new ones first, so that nothing is missing in between.
        for commit in commits.difference(&self.kept) {
            keep(repo, branch, commit)?;
        }
        for commit in self.kept.difference(commits) {
            update(repo, &["-d", &(directory(branch) + commit)])?;
        }
        Ok(())
    }
}
