//! Finding Extra Changes: merge commits are made again in memory, and what they change beyond that
//! is for the human to see. It never keeps anything from being merged.

use std::collections::HashSet;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow};

use super::finalize::shell_word;
use super::git_version::is_older;
use crate::config::REDO_GIT_VERSION;
use crate::domain::ExtraChanges;
use crate::process;

/// How long all of it may take. Git needs a few hundredths of a second for each merge, and the agent
/// that waits for `item finalize finish` cannot wait for long, see `REMOVAL_LIMIT`.
pub(super) const LIMIT: Duration = Duration::from_secs(5);

/// What has got into a Base Branch.
#[derive(Debug)]
pub(super) struct NewWork<'a> {
    /// The repository, for the human.
    pub repo: &'a Path,
    /// Some checkout of it. Git has to merge here as it did for the item.
    pub checkout: &'a Path,
    pub tested: &'a str,
    /// What was accepted of that.
    pub accepted: &'a str,
    /// Where the Base Branch was before.
    pub old: &'a str,
}

/// The Extra Changes of the merge commits that are new in `work`: neither accepted nor in the Base
/// Branch before. The problem says why not all of them could be looked at. That an older Git cannot
/// do it is none: `doctor` says so.
pub(super) fn find(work: &NewWork<'_>, limit: Duration) -> (Vec<ExtraChanges>, Option<String>) {
    let mut found = Vec::new();
    let git = Git {
        checkout: work.checkout,
        end: Instant::now() + limit,
    };
    let problem = git.look(work, &mut found).err();
    let problem = problem.map(|error| {
        format!("the merge commits were not checked for changes beyond the merge: {error:#}")
    });
    (found, problem)
}

/// A file as Git names it, which need not be UTF-8.
type File = Vec<u8>;

struct Git<'a> {
    checkout: &'a Path,
    /// When nobody waits for an answer any more.
    end: Instant,
}

impl Git<'_> {
    fn look(&self, work: &NewWork<'_>, found: &mut Vec<ExtraChanges>) -> anyhow::Result<()> {
        let [not_accepted, not_old] = [work.accepted, work.old].map(|known| format!("^{known}"));
        let merges = self.said(Command::new("git").args([
            "rev-list",
            "--min-parents=2",
            "--topo-order",
            "--reverse",
            "--parents",
            work.tested,
            &not_accepted,
            &not_old,
        ]))?;
        let merges = String::from_utf8_lossy(&merges);
        if merges.is_empty() {
            return Ok(());
        }
        let version = self.said(Command::new("git").arg("--version"))?;
        if is_older(&String::from_utf8_lossy(&version), REDO_GIT_VERSION) {
            return Ok(());
        }
        for merge in merges.lines() {
            let (commit, parents) = merge.split_once(' ').context("a merge without parents")?;
            let parents: Vec<&str> = parents.split(' ').collect();
            let files = self.changed_beyond_merge(commit, &parents)?;
            if !files.is_empty() {
                let command = show_command(work.repo, commit, parents.len());
                found.push(ExtraChanges::new(commit.to_string(), files, command));
            }
        }
        Ok(())
    }

    /// The files without a conflict that `commit` has otherwise than Git merges its `parents`.
    fn changed_beyond_merge(&self, commit: &str, parents: &[&str]) -> anyhow::Result<Vec<String>> {
        let (tree, conflicts) = self.merge_again(parents)?;
        let differ = self.said(Command::new("git").args([
            "diff-tree",
            "-r",
            "-z",
            "--name-only",
            "--no-renames",
            "--ignore-submodules=none",
            &tree,
            commit,
        ]))?;
        let differ = differ.split(|byte| *byte == 0);
        let extra = differ.filter(|file| !file.is_empty() && !conflicts.contains(*file));
        Ok(extra.map(printable).collect())
    }

    /// The tree that Git makes of these commits, and the files with a conflict. Nothing but objects
    /// that nobody refers to is written. More than two commits are merged one after the other, as
    /// Git does it.
    fn merge_again(&self, commits: &[&str]) -> anyhow::Result<(String, HashSet<File>)> {
        let (first, others) = commits.split_first().context("a merge without parents")?;
        let (last, others) = others.split_last().context("a merge with one parent")?;
        let mut conflicts = HashSet::new();
        let mut ours = (*first).to_string();
        for theirs in others {
            let tree = self.merge_two(first, &ours, theirs, &mut conflicts)?;
            let merged = self.said(
                Command::new("git")
                    .args(["commit-tree", &tree, "-m", "merged again"])
                    .args(["-p", &ours, "-p", theirs])
                    .envs(["AUTHOR", "COMMITTER"].map(|who| (format!("GIT_{who}_NAME"), "scrum")))
                    .envs(["AUTHOR", "COMMITTER"].map(|who| (format!("GIT_{who}_EMAIL"), "-"))),
            )?;
            ours = String::from_utf8_lossy(&merged).trim().to_string();
        }
        let tree = self.merge_two(first, &ours, last, &mut conflicts)?;
        Ok((tree, conflicts))
    }

    /// Merge two commits, and add the files with a conflict to `conflicts`.
    ///
    /// The checkout was on `first` at the time, and had its `.gitattributes`. By now it has those of
    /// the merge: if that has brought in `merge=union` for a file, there would be no conflict where
    /// there was one. Git before 2.41 does not know this variable and takes what is there now.
    fn merge_two(
        &self,
        first: &str,
        ours: &str,
        theirs: &str,
        conflicts: &mut HashSet<File>,
    ) -> anyhow::Result<String> {
        let mut merge = Command::new("git");
        merge
            .args(["merge-tree", "--write-tree", "-z", "--name-only"])
            .args(["--allow-unrelated-histories", ours, theirs])
            .env("GIT_ATTR_SOURCE", first);
        let output = self.run(&mut merge)?;
        // 1 says that there are conflicts. Git 2.39 also ends with 1 when it cannot read an
        // object, and says why on the standard error.
        let conflicts_only = output.status.code() == Some(1) && output.stderr.is_empty();
        if !matches!(output.status.code(), Some(0)) && !conflicts_only {
            return Err(failed(&merge, &output));
        }
        let (tree, files) = read_merge(&output.stdout);
        if tree.is_empty() {
            return Err(failed(&merge, &output));
        }
        conflicts.extend(files);
        Ok(tree)
    }

    fn said(&self, command: &mut Command) -> anyhow::Result<Vec<u8>> {
        let output = self.run(command)?;
        if !output.status.success() {
            return Err(failed(command, &output));
        }
        Ok(output.stdout)
    }

    fn run(&self, command: &mut Command) -> anyhow::Result<Output> {
        let left = self.end.saturating_duration_since(Instant::now());
        let output = process::output_within(command.current_dir(self.checkout), left);
        output
            .with_context(|| format!("run git in {}", self.checkout.display()))?
            .ok_or_else(|| anyhow!("Git took too long"))
    }
}

fn failed(command: &Command, output: &Output) -> anyhow::Error {
    let what = command.get_args().next().unwrap_or_default();
    let said = String::from_utf8_lossy(&output.stderr);
    anyhow!("git {} failed: {}", what.to_string_lossy(), said.trim())
}

/// What `git merge-tree -z --name-only` prints: the tree, the files that have a conflict, and after
/// an empty field the messages, each with the files that it is about.
///
/// The messages name more files than the list does. If a directory was renamed, for example, a new
/// file has its conflict where Git puts it, and whoever resolves that can move it back.
fn read_merge(said: &[u8]) -> (String, HashSet<File>) {
    let mut fields = said.split(|byte| *byte == 0);
    let tree = String::from_utf8_lossy(fields.next().unwrap_or_default());
    let tree = tree.trim().to_string();
    let listed = fields.by_ref().take_while(|file| !file.is_empty());
    let mut conflicts: HashSet<File> = listed.map(<[u8]>::to_vec).collect();
    while let Some(count) = fields.next().and_then(number) {
        let files: Vec<&[u8]> = fields.by_ref().take(count).collect();
        let (kind, _message) = (fields.next(), fields.next());
        if kind.is_some_and(|kind| kind.starts_with(b"CONFLICT")) {
            conflicts.extend(files.into_iter().map(<[u8]>::to_vec));
        }
    }
    (tree, conflicts)
}

fn number(field: &[u8]) -> Option<usize> {
    std::str::from_utf8(field).ok()?.parse().ok()
}

/// A file name for a line of text: a newline or an escape sequence in it stays harmless.
fn printable(file: &[u8]) -> String {
    String::from_utf8_lossy(file).replace(char::is_control, "\u{fffd}")
}

/// The command with which the human sees how `commit` differs from the same merge by Git, files with
/// a conflict included. Git does not make a merge of more than two again for that, and then shows
/// how the commit differs from each of its parents.
fn show_command(repo: &Path, commit: &str, parents: usize) -> String {
    let repo = shell_word(&repo.to_string_lossy());
    let how = if parents == 2 { "--remerge-diff" } else { "-m" };
    // Unlike the seven characters that people read, these are unique in any repository.
    let commit = commit.get(..12).unwrap_or(commit);
    format!("git -C {repo} show {how} {commit}")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::service::bundle::tests::{identify, shell};
    use crate::service::finalize::rev_parse;
    use crate::service::git_version::installed;

    fn is_git_older(version: &str) -> bool {
        installed().is_some_and(|git| is_older(&git, version))
    }

    /// A repository in which an item, on the branch `item`, was accepted at the tag `accepted`, and
    /// `main` has moved on since, to the tag `old`. The checkout is on `item`.
    struct Repository {
        _dir: tempfile::TempDir,
        repo: PathBuf,
    }

    impl Repository {
        /// `base` is run for the commit that both begin with, `item` and `main` for what each of
        /// them commits. `None` if the Git here cannot make a merge again.
        fn new(base: &str, item: &str, main: &str) -> Option<Self> {
            if is_git_older(REDO_GIT_VERSION) {
                eprintln!("skipped: this Git cannot make a merge again");
                return None;
            }
            let dir = tempfile::tempdir().expect("tempdir");
            let repo = dir.path().join("repo");
            std::fs::create_dir(&repo).expect("mkdir");
            shell(&repo, "git init -q -b main");
            identify(&repo);
            shell(
                &repo,
                &format!(
                    "set -e; seq 20 > lines; seq 20 > same; {base}
                     git add .; git commit -qm base
                     git switch -qc item; {item}
                     git add .; git commit -qm item; git tag accepted
                     git switch -q main; {main}
                     git add .; git commit -qm main; git tag old
                     git switch -q item"
                ),
            );
            Some(Self { _dir: dir, repo })
        }

        /// Run `script`, which merges, and look at what has come of it.
        fn after(&self, script: &str) -> (Vec<ExtraChanges>, Option<String>) {
            shell(&self.repo, &format!("set -e; {script}"));
            self.found(LIMIT * 10)
        }

        fn found(&self, limit: Duration) -> (Vec<ExtraChanges>, Option<String>) {
            let commit = |name: &str| rev_parse(&self.repo, name).expect("a commit");
            let work = NewWork {
                repo: &self.repo,
                checkout: &self.repo,
                tested: &commit("item"),
                accepted: &commit("accepted"),
                old: &commit("old"),
            };
            find(&work, limit)
        }

        /// The files that are found after `script`. Nothing may go wrong.
        fn files_after(&self, script: &str) -> Vec<String> {
            let (found, problem) = self.after(script);
            assert_eq!(problem, None);
            found.into_iter().flat_map(|extra| extra.files).collect()
        }
    }

    /// Both have a commit of their own, in files without a conflict.
    fn without_conflict() -> Option<Repository> {
        Repository::new("", "echo item >> lines", "echo main > theirs")
    }

    const MERGE: &str = "git merge -q --no-edit main";
    /// The merge stops at a conflict, or before its commit, and something else is done first.
    const BEGIN: &str = "git merge -q --no-commit main > /dev/null || true";
    const END: &str = "git add -A; git commit -qm merge";

    #[test]
    fn a_file_without_a_conflict_that_the_merge_changes_is_named() {
        let conflict = ["item", "main"].map(|who| format!("echo {who} > both"));
        let Some(made) = Repository::new("echo base > both", &conflict[0], &conflict[1]) else {
            return;
        };
        let more = format!("{BEGIN}; echo resolved > both; echo more >> same; rm lines; {END}");
        let (found, problem) = made.after(&more);
        assert_eq!(problem, None);
        let [extra] = &found[..] else {
            panic!("{found:?}");
        };
        assert_eq!(extra.files, ["lines", "same"]);
        assert_eq!(extra.more, 0);
        assert_eq!(rev_parse(&made.repo, "item").as_ref(), Some(&extra.commit));

        // Anybody can run the command anywhere. It also shows how the conflict was resolved.
        let command = format!("cd /; {}", extra.command);
        let output = process::output(Command::new("sh").args(["-c", &command]));
        let shown = String::from_utf8(output.expect("run it").stdout).expect("utf-8");
        for part in ["+more", "+resolved", "deleted file mode"] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
    }

    #[test]
    fn only_the_merges_since_the_acceptance_count() {
        let Some(made) = without_conflict() else {
            return;
        };
        // The item had one with more changes when it was accepted, and main has one of its own.
        let (found, problem) = made.after(&format!(
            "{BEGIN}; echo more >> same; {END}; git tag -f accepted
             git switch -q main; git switch -qc other HEAD~1; echo other > other; git add .
             git commit -qm other; git switch -q main
             git merge -q --no-commit other > /dev/null; echo theirs >> theirs; {END}
             git tag -f old; git switch -q item"
        ));
        assert_eq!((found, problem), (Vec::new(), None));
        // The next one brings in the merge of main, which still does not count.
        assert_eq!(made.files_after(MERGE), [""; 0]);
        // Two later ones do, each on its own, the older one first.
        let (found, problem) = made.after(&format!(
            "git switch -q main; echo 2 > second; git add .; git commit -qm 2
             git switch -q item; {BEGIN}; echo a > a; {END}
             git switch -q main; echo 3 > third; git add .; git commit -qm 3
             git switch -q item; {BEGIN}; echo b > b; {END}"
        ));
        assert_eq!(problem, None);
        let files: Vec<_> = found.iter().map(|extra| &extra.files[..]).collect();
        assert_eq!(files, [["a"], ["b"]]);
    }

    #[test]
    fn what_git_merges_or_has_conflicts_in_is_not_named() {
        let union = "echo 'log merge=union' > .gitattributes; echo base > log";
        let moved = "mkdir old; for i in 1 2 3; do seq $i 30 > old/$i; done";
        let long = "seq 30 > long";
        let edit = "sed 's/^5$/item/' long > new; mv new long";
        let rename = "git mv long longer; sed 's/^25$/main/' longer > new; mv new longer";
        for (what, base, item, main, merge) in [
            (
                "a resolved conflict",
                "echo base > both",
                "echo item > both",
                "echo main > both",
                format!("{BEGIN}; echo resolved > both; {END}"),
            ),
            (
                "a conflict that is resolved by deleting the file",
                "echo base > both",
                "echo item > both",
                "git rm -q both; echo main > theirs",
                format!("{BEGIN}; git rm -q both; {END}"),
            ),
            (
                "a file with merge=union",
                union,
                "echo item >> log",
                "echo main >> log",
                MERGE.to_string(),
            ),
            (
                "a file that main has renamed",
                long,
                edit,
                rename,
                format!("{MERGE}; grep -q item longer; grep -q main longer"),
            ),
            (
                "a conflict in a file that main has renamed",
                long,
                "sed 's/^5$/item/' long > new; mv new long",
                "git mv long longer; sed 's/^5$/main/' longer > new; mv new longer",
                format!("{BEGIN}; seq 31 > longer; {END}"),
            ),
            (
                // Git puts it into the new directory, and says that this is a conflict.
                "a new file in a directory that main has renamed",
                moved,
                "seq 5 40 > old/new",
                "git mv old young",
                format!("{BEGIN}; mkdir -p old; mv young/new old/new; {END}"),
            ),
        ] {
            let Some(made) = Repository::new(base, item, main) else {
                return;
            };
            assert_eq!(made.files_after(&merge), [""; 0], "{what}");
        }
    }

    /// When the item was merged, its checkout did not know of `merge=union` yet.
    #[test]
    fn the_attributes_count_that_the_checkout_had() {
        let union = "echo 'log merge=union' > .gitattributes; echo main >> log";
        let Some(made) = Repository::new("echo base > log", "echo item >> log", union) else {
            return;
        };
        if is_git_older("2.41.0") {
            return;
        }
        let resolved = format!("{BEGIN}; printf 'base\\nboth\\n' > log; {END}");
        assert_eq!(made.files_after(&resolved), [""; 0]);
    }

    #[test]
    fn a_submodule_counts_like_a_file() {
        let add = |commit: &str| format!("git update-index --add --cacheinfo 160000,{commit},sub");
        let [one, two] = ["1", "2"].map(|digit| digit.repeat(40));
        // Git has nothing to check out for it, as in a worktree where nobody has set it up.
        let base = format!("mkdir sub; git add .; {}", add(&one));
        let Some(made) = Repository::new("", "echo item >> lines", "echo main > theirs") else {
            return;
        };
        shell(
            &made.repo,
            &format!(
                "set -e; {base}; git commit -qm sub; git tag -f accepted
                 git switch -q main; git merge -q --ff-only item || git merge -q --no-edit item
                 {}; git commit -qm 'move it'; git tag -f old; git switch -q item",
                add(&two)
            ),
        );
        assert_eq!(made.files_after(&format!("{MERGE} --no-ff")), [""; 0]);
        shell(&made.repo, "git reset -q --hard accepted");
        let (found, problem) = made.after(&format!(
            "git merge -q --no-ff --no-commit main; {}; git commit -qm merge",
            add(&"3".repeat(40))
        ));
        assert_eq!(problem, None);
        assert_eq!(found[0].files, ["sub"]);
    }

    /// `-s ours` keeps nothing of what main has, which the human should know.
    #[test]
    fn a_merge_that_leaves_out_what_main_has_names_it() {
        let main = "for i in 1 2 3 4 5 6 7 8 9; do echo main > main$i; done";
        let Some(made) = Repository::new("", "echo item >> lines", main) else {
            return;
        };
        let (found, problem) = made.after("git merge -q --no-edit -s ours main");
        assert_eq!(problem, None);
        assert_eq!((found[0].files.len(), found[0].more), (8, 1));
    }

    #[test]
    fn a_merge_of_more_than_two_commits_is_made_again_step_by_step() {
        let Some(made) = without_conflict() else {
            return;
        };
        shell(
            &made.repo,
            "set -e; git switch -qc third accepted~1; sed 's/^1$/third/' lines > new; mv new lines
             git commit -qam third; git tag -f old; git switch -q main
             git merge -q --no-edit third; git tag -f old; git switch -q item",
        );
        let octopus = "git merge -q --no-edit main~1 third > /dev/null";
        assert_eq!(made.files_after(octopus), [""; 0]);
        let (found, problem) = made.after("echo more >> same; git commit -qa --amend --no-edit");
        assert_eq!(problem, None);
        assert_eq!(found[0].files, ["same"]);
        let command = format!("{} | grep -q '^+more'", found[0].command);
        shell(&made.repo, &command);
    }

    #[test]
    fn a_problem_is_told_with_what_was_found_until_then() {
        let Some(made) = without_conflict() else {
            return;
        };
        let (found, _) = made.after(&format!("{BEGIN}; echo more >> same; {END}"));
        assert_eq!(found.len(), 1);
        let (found, problem) = made.found(Duration::ZERO);
        assert!(found.is_empty(), "{found:?}");
        let problem = problem.expect("no time");
        assert!(
            problem.ends_with("beyond the merge: Git took too long"),
            "{problem}"
        );

        // Without a readable tree of main, Git cannot make the second merge again. Git 2.39
        // treats a missing tree as conflicts and still prints a tree, so the object stays as an
        // empty, corrupt file, which every version refuses to read.
        let tree = "git rev-parse old^{tree} | sed 's,^\\(..\\),.git/objects/\\1/,'";
        let (found, problem) = made.after(&format!(
            "git switch -q main; echo 2 > second; git add .; git commit -qm 2; git tag -f old
             git switch -q item; {MERGE}; t=$({tree}); rm -f \"$t\"; : > \"$t\""
        ));
        assert_eq!(found.len(), 1, "{found:?}");
        let problem = problem.expect("a broken repository");
        assert!(problem.contains("git merge-tree failed"), "{problem}");
    }

    #[test]
    fn a_file_name_cannot_do_anything_to_a_terminal() {
        assert_eq!(
            printable("src/é \u{1b}[2J\n.rs".as_bytes()),
            "src/é \u{fffd}[2J\u{fffd}.rs"
        );
        assert_eq!(printable(b"caf\xe9"), "caf\u{fffd}");
    }
}
