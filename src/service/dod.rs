//! Definition of Done: running `check` commands and building the per-item
//! status shown by `item show` and the TUI.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::finalize::{git, merged_into};
use super::start::worktree_branch;
use super::tips::Tips;
use super::worktree::{
    BranchCheckout, OwnWorktree, branch_checkout, branch_tip, mode_of_the_work_in,
};
use super::{Refusal, shell};
use crate::config::{Config, DodConfig, WorkspaceMode};
use crate::domain::{
    Board, DodCheckResult, DodItem, DodStatus, EntryVerdict, Item, Message, same_text,
};
use crate::store::Store;

/// Definition of Done state for one item: configured entries merged with the
/// current review round's verdicts and the latest check run.
pub fn dod_status(store: &Store, dod: &DodConfig, item: &Item) -> anyhow::Result<DodStatus> {
    if dod.is_empty() {
        return Ok(DodStatus::default());
    }
    let verdicts = store
        .current_review(item.id)?
        .map(|review| review.dod)
        .unwrap_or_default();
    let checks = store.latest_dod_check(item.id)?;
    Ok(DodStatus::build(
        &dod.items,
        dod.enforce,
        &verdicts,
        checks
            .as_ref()
            .map(|(at, results)| (at.as_str(), results.as_slice())),
    ))
}

/// Where an item's checks run: in `worktree` mode wherever its branch is checked out, else
/// in the board's repository; `None` if the board has none.
///
/// A check of the main checkout would pass for code that has nothing to do with the item, so
/// it is refused if the branch exists and is not checked out. Without a branch, the item is
/// worked on in the main checkout, unless it always has a worktree: then another Machine may
/// be at work on it.
///
/// An item that the board has started has a worktree of its own, so it is refused as well if
/// somebody else has the branch checked out. One that a human works on is checked where they do.
///
/// A directory that was deleted, with its worktree still on record in Git, is returned at
/// the path where it belongs; [`check_dir_ready`] creates it again before the checks run.
pub fn check_dir(
    store: &Store,
    board: &Board,
    item: &Item,
    mode: WorkspaceMode,
) -> anyhow::Result<Option<PathBuf>> {
    let checkout = |repo: &Path, branch: &str| checkout_for_checks(store, item, repo, branch);
    check_dir_by(board, item, mode, checkout)
}

fn checkout_for_checks(
    store: &Store,
    item: &Item,
    repo: &Path,
    branch: &str,
) -> anyhow::Result<BranchCheckout> {
    let own = OwnWorktree::of(store, repo, item, branch)?;
    let checkout = branch_checkout(repo, &own);
    match &checkout {
        BranchCheckout::Worktree(path) | BranchCheckout::Deleted { path, locked: None }
            if own.is_known() && !own.is_at(path) =>
        {
            Err(own.in_checkout_of_others(repo, &item.key, path).into())
        }
        _ => Ok(checkout),
    }
}

/// [`check_dir`] for whoever finds out in another way where a branch of the repository has its
/// `checkout`.
fn check_dir_by(
    board: &Board,
    item: &Item,
    mode: WorkspaceMode,
    checkout: impl FnOnce(&Path, &str) -> anyhow::Result<BranchCheckout>,
) -> anyhow::Result<Option<PathBuf>> {
    let Some(repo) = board.repo_root.as_deref().map(PathBuf::from) else {
        return Ok(None);
    };
    if !repo.is_dir() {
        return Ok(None);
    }
    let key = || item.key.clone();
    if mode == WorkspaceMode::Worktree {
        match checkout(&repo, &worktree_branch(board, item))? {
            BranchCheckout::Worktree(path) => return Ok(Some(path)),
            BranchCheckout::Main => return Ok(Some(repo)),
            BranchCheckout::Deleted { path, locked } => {
                if let Some(reason) = locked {
                    return Err(Refusal::locked(&repo, &item.key, &path, reason).into());
                }
                return Ok(Some(path));
            }
            BranchCheckout::Elsewhere { switch } => {
                return Err(Refusal::WorktreeElsewhere { key: key(), switch }.into());
            }
            BranchCheckout::Missing { reopen } => {
                return Err(Refusal::WorktreeGone { key: key(), reopen }.into());
            }
            BranchCheckout::NoBranch => {}
        }
    }
    if item.always_worktree {
        return Err(Refusal::NoWorktree { key: key() }.into());
    }
    Ok(Some(repo))
}

/// Where the checks of `item` run, creating the worktree again at its old place if its
/// directory was deleted. Returns the warning that uncommitted changes are gone then.
pub(super) fn check_dir_ready(
    store: &Store,
    board: &Board,
    item: &Item,
    mode: WorkspaceMode,
) -> anyhow::Result<Option<(PathBuf, Option<Message>)>> {
    let Some(repo) = board.repo_root.as_deref().map(PathBuf::from) else {
        return Ok(None);
    };
    if !repo.is_dir() {
        return Ok(None);
    }
    let key = || item.key.clone();
    if mode == WorkspaceMode::Worktree {
        let branch = worktree_branch(board, item);
        match checkout_for_checks(store, item, &repo, &branch)? {
            BranchCheckout::Worktree(path) => return Ok(Some((path, None))),
            BranchCheckout::Main => return Ok(Some((repo, None))),
            BranchCheckout::Deleted { path, locked } => {
                let warning = super::worktree::recreate_deleted_worktree(
                    &repo,
                    &branch,
                    &path,
                    &key(),
                    locked,
                )?;
                return Ok(Some((path, Some(warning))));
            }
            BranchCheckout::Elsewhere { switch } => {
                return Err(Refusal::WorktreeElsewhere { key: key(), switch }.into());
            }
            BranchCheckout::Missing { reopen } => {
                return Err(Refusal::WorktreeGone { key: key(), reopen }.into());
            }
            BranchCheckout::NoBranch => {}
        }
    }
    if item.always_worktree {
        return Err(Refusal::NoWorktree { key: key() }.into());
    }
    Ok(Some((repo, None)))
}

/// The commit that the work on an item is at: that of the checkout in which its checks run,
/// or of its branch if that is not checked out.
pub(super) fn work_commit(board: &Board, item: &Item, mode: WorkspaceMode) -> Option<String> {
    let tips = Tips::of(board, std::slice::from_ref(item), None)?;
    work_commit_in(&tips, board, item, mode)
}

/// [`work_commit`] of an item that `tips` is about.
fn work_commit_in(tips: &Tips, board: &Board, item: &Item, mode: WorkspaceMode) -> Option<String> {
    let commit = match check_dir_by(board, item, mode, |_, branch| Ok(tips.checkout(branch))) {
        Ok(None) => None,
        Ok(Some(dir)) if dir == tips.repo() => tips.commit("HEAD"),
        // Its worktree is on the branch.
        Ok(Some(_)) | Err(_) => tips.branch(&worktree_branch(board, item)),
    };
    commit.map(str::to_string)
}

/// [`work_commit`] of each of `items`, by its id, as far as this computer knows it. `tips` has
/// to be about all of them, and `otherwise` gives the mode that the work of an item is in when
/// it is not on its branch: see [`super::worktree::modes_without_the_branch`].
pub fn work_commits(
    board: &Board,
    items: &[Item],
    tips: &Tips,
    otherwise: impl Fn(&Item) -> WorkspaceMode,
) -> HashMap<i64, String> {
    let commit = |item: &Item| {
        let mode = tips.mode_of_the_work(board, item, otherwise(item));
        work_commit_in(tips, board, item, mode)
    };
    let commits = items
        .iter()
        .filter_map(|item| Some((item.id, commit(item)?)));
    commits.collect()
}

/// Why the checks that an item still needs for Done cannot run, if so.
///
/// What has passed on the commit of its branch does not run again, and what is
/// [`merged`] needs no checks, so it does not matter then whether the branch is checked out.
pub fn why_uncheckable(
    store: &Store,
    config: &Config,
    board: &Board,
    item: &Item,
) -> anyhow::Result<Option<Refusal>> {
    let dod = config.dod_for(&board.slug);
    if !dod.gate_active() {
        return Ok(None);
    }
    let mode = mode_of_the_work_in(store, board, config, item);
    let Err(error) = check_dir(store, board, item, mode) else {
        return Ok(None);
    };
    let refusal: Refusal = error.downcast()?;
    let passed = PassedChecks::on_branch(store, &dod.items, board, item)?;
    let needs_checks = passed.is_none() && merged(config, board, item).is_none();
    Ok(needs_checks.then_some(refusal))
}

/// The Base Branch of an item if that already has all commits of its branch: an earlier acceptance
/// was interrupted after the merge, or a human has merged it. Its worktree need not come back for
/// the checks then. They could not keep anything out of the Base Branch any more.
pub(super) fn merged(config: &Config, board: &Board, item: &Item) -> Option<String> {
    let repo = board.repo_root.as_deref().map(Path::new)?;
    let configured = config.base_branch_for(&board.slug);
    let branch = worktree_branch(board, item);
    merged_into(repo, item, &branch, configured.as_deref())
}

/// The checks of an item, and which of them the checkout has passed as it is.
pub struct Checks {
    pub dir: PathBuf,
    /// See [`clean_commit`].
    pub commit: Option<String>,
    timeout: Duration,
    entries: Vec<Check>,
}

struct Check {
    text: String,
    command: String,
    /// The result of an earlier run that still holds.
    passed: Option<DodCheckResult>,
}

/// Whether the checks go on after one has failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnFailure {
    /// Stop at the first failure; the checks after it do not run.
    Stop,
    /// Run every check, so that one run shows all failures.
    Continue,
}

/// A check that did not run because an earlier one failed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CheckNotRun {
    pub text: String,
    pub command: String,
}

/// What a run of the checks came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckResults {
    /// Results of the checks that ran, and of those that had passed earlier on this commit.
    pub results: Vec<DodCheckResult>,
    /// Checks that did not run, because an earlier one failed.
    pub not_run: Vec<CheckNotRun>,
    /// The check whose failure stopped the run, if it stopped.
    pub stopped_by: Option<String>,
}

impl Checks {
    /// Look up what there is to run for `item` in `dir`.
    ///
    /// A check that has passed on this very commit is not run again, whether
    /// Automatic Review or the Done gate ran it.
    pub fn plan(store: &Store, dod: &DodConfig, item: &Item, dir: PathBuf) -> anyhow::Result<Self> {
        let commit = clean_commit(&dir);
        let passed = match &commit {
            Some(commit) => store.passed_checks(item.id, commit)?,
            None => Vec::new(),
        };
        let entries = dod.items.iter().filter_map(|entry| {
            let command = entry.check()?;
            Some(Check {
                text: entry.text.clone(),
                command: command.to_string(),
                passed: result_of(entry, &passed).cloned(),
            })
        });
        Ok(Self {
            entries: entries.collect(),
            dir,
            commit,
            timeout: dod.timeout(),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether there is nothing left to run.
    pub fn all_passed(&self) -> bool {
        self.entries.iter().all(|check| check.passed.is_some())
    }

    /// Run what is left, one after the other, and write a transcript to `out`.
    ///
    /// With [`OnFailure::Stop`], the first check that fails ends the run: the checks after it do
    /// not run, and are listed in [`CheckResults::not_run`]. A check that had passed earlier on
    /// the commit still counts as passed.
    ///
    /// Before each command, `go_on` tells whether the result is still wanted;
    /// `None` when it was not.
    pub fn run(
        self,
        out: &mut dyn Write,
        go_on: &mut dyn FnMut() -> bool,
        on_failure: OnFailure,
    ) -> Option<CheckResults> {
        let count = self.entries.len();
        let mut ran = false;
        let mut results = Vec::with_capacity(count);
        let mut not_run = Vec::new();
        let mut stopped_by: Option<String> = None;
        for (index, check) in self.entries.into_iter().enumerate() {
            if stopped_by.is_some() && check.passed.is_none() {
                not_run.push(CheckNotRun {
                    text: check.text,
                    command: check.command,
                });
                continue;
            }
            // The transcript is a service to whoever watches; the results count.
            let _ = writeln!(out, "\n[{}/{count}] {}", index + 1, check.text);
            if let Some(passed) = check.passed {
                let _ = writeln!(out, "✓ passed earlier on this commit");
                results.push(passed);
                continue;
            }
            if !go_on() {
                return None;
            }
            ran = true;
            let _ = writeln!(out, "$ {}", check.command);
            let started = Instant::now();
            let commit = self.commit.clone();
            let result = run_check(check, commit, &self.dir, self.timeout, out);
            let verdict = match (result.passed, result.exit_code) {
                (true, _) => "✓ passed".to_string(),
                (false, Some(code)) => format!("✗ failed with exit code {code}"),
                (false, None) => "✗ did not finish".to_string(),
            };
            let seconds = started.elapsed().as_secs();
            let _ = writeln!(out, "{verdict} after {seconds}s");
            if !result.passed && on_failure == OnFailure::Stop {
                stopped_by = Some(result.text.clone());
            }
            results.push(result);
        }
        if ran && self.commit.is_some() && head(&self.dir) != self.commit {
            // Somebody committed in the meantime, so nobody knows which commit
            // each command saw.
            for result in &mut results {
                result.commit = None;
            }
        }
        Some(CheckResults {
            results,
            not_run,
            stopped_by,
        })
    }
}

/// The result of the check of `entry`, unless its command has changed since.
fn result_of<'a>(entry: &DodItem, results: &'a [DodCheckResult]) -> Option<&'a DodCheckResult> {
    let command = entry.check()?;
    results
        .iter()
        .find(|result| result.command == command && same_text(&result.text, &entry.text))
}

/// A commit that has passed every check of the Definition of Done. Whoever judges or
/// merges exactly this commit has no reason to run them again.
pub struct PassedChecks {
    pub commit: String,
    /// One result for each entry that has a check.
    pub results: Vec<DodCheckResult>,
}

impl PassedChecks {
    /// `None` if a check is left to run on what `dir` holds, or if there are no checks.
    pub fn find(
        store: &Store,
        dod: &[DodItem],
        item: &Item,
        dir: &Path,
    ) -> anyhow::Result<Option<Self>> {
        match clean_commit(dir) {
            Some(commit) => Self::on(store, dod, item, commit),
            None => Ok(None),
        }
    }

    /// The same for the commit that the item's branch is at, wherever that is checked out.
    pub fn on_branch(
        store: &Store,
        dod: &[DodItem],
        board: &Board,
        item: &Item,
    ) -> anyhow::Result<Option<Self>> {
        match branch_tip(board, item) {
            Some(commit) => Self::on(store, dod, item, commit),
            None => Ok(None),
        }
    }

    fn on(
        store: &Store,
        dod: &[DodItem],
        item: &Item,
        commit: String,
    ) -> anyhow::Result<Option<Self>> {
        let passed = store.passed_checks(item.id, &commit)?;
        Ok(Self::among(dod, commit, &passed))
    }

    /// The same for the commit that the last run since the last Rework was about, wherever the
    /// work is by now.
    pub fn in_last_run(
        store: &Store,
        dod: &[DodItem],
        item: &Item,
    ) -> anyhow::Result<Option<Self>> {
        let results = store.latest_dod_check_since_rework(item.id)?;
        let mut results = results.unwrap_or_default();
        results.retain(|result| result.passed);
        let commit = results.first().and_then(|result| result.commit.clone());
        Ok(commit.and_then(|commit| Self::among(dod, commit, &results)))
    }

    /// `None` if one of the checks is not among those that `passed` on this commit.
    fn among(dod: &[DodItem], commit: String, passed: &[DodCheckResult]) -> Option<Self> {
        let results: Option<Vec<_>> = dod
            .iter()
            .filter(|entry| entry.check().is_some())
            .map(|entry| {
                let result = result_of(entry, passed)?.clone();
                // Spelled as the entry is now.
                let text = entry.text.clone();
                Some(DodCheckResult { text, ..result })
            })
            .collect();
        results
            .filter(|results| !results.is_empty())
            .map(|results| Self { commit, results })
    }

    /// What this settles about the Definition of Done.
    pub fn verdicts(&self) -> Vec<EntryVerdict> {
        let verdict = |result: &DodCheckResult| EntryVerdict {
            text: result.text.clone(),
            met: true,
            note: None,
            checked_commit: Some(self.commit.clone()),
        };
        self.results.iter().map(verdict).collect()
    }
}

fn run_check(
    check: Check,
    commit: Option<String>,
    cwd: &Path,
    timeout: Duration,
    out: &mut dyn Write,
) -> DodCheckResult {
    let (status, output) = match shell::run(&check.command, cwd, timeout, out) {
        Ok(run) if run.status.is_none() => (
            None,
            format!("timed out after {}s\n{}", timeout.as_secs(), run.output),
        ),
        Ok(run) => (run.status, run.output),
        Err(error) => (None, format!("could not run check: {error}")),
    };
    DodCheckResult {
        text: check.text,
        command: check.command,
        passed: status.is_some_and(|status| status.success()),
        exit_code: status.and_then(|status| status.code()),
        output,
        commit,
        machine: None,
    }
}

/// The commit that the checkout in `dir` holds, if it holds nothing else: with
/// uncommitted changes, a result would not be about that commit.
pub fn clean_commit(dir: &Path) -> Option<String> {
    if is_clean(dir).ok()? { head(dir) } else { None }
}

/// Whether the checkout in `dir` holds nothing but a commit.
pub(super) fn is_clean(dir: &Path) -> anyhow::Result<bool> {
    Ok(changes(dir)?.is_empty())
}

/// What the checkout in `dir` holds besides a commit, in the words of `git status`.
pub(super) fn changes(dir: &Path) -> anyhow::Result<String> {
    let status = [
        // The user may run Git there at the same moment, so do not take a lock.
        "--no-optional-locks",
        "status",
        "--porcelain",
        // They may have turned this off. Tests that pass here can fail without a new
        // file that nobody has committed.
        "--untracked-files=normal",
    ];
    Ok(String::from_utf8_lossy(&git(dir, &status)?).into_owned())
}

/// Whether `dir` is in a Git repository, even if that has no commit yet.
///
/// This does not ask Git, which also fails if it does not trust the owner of the
/// repository, or cannot read it.
pub(super) fn is_in_repository(dir: &Path) -> bool {
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    dir.ancestors().any(|dir| dir.join(".git").exists())
}

/// The commit the checkout in `dir` is on.
pub(super) fn head(dir: &Path) -> Option<String> {
    let commit = git(dir, &["rev-parse", "--verify", "HEAD"]).ok()?;
    Some(String::from_utf8_lossy(&commit).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::RefCell;
    use std::process::Command;

    use crate::domain::DodItem;
    use crate::process::{assert_gone, pid_in, with_enough_time};
    use crate::service::bundle::tests::identify;
    use crate::service::moves::tests::new_item;
    use crate::test_script::for_at_most;

    fn dod(entries: &[(&str, Option<&str>)], timeout_secs: u64) -> DodConfig {
        let entry = |(text, check): &(&str, Option<&str>)| DodItem {
            text: text.to_string(),
            check: check.map(str::to_string),
        };
        DodConfig {
            items: entries.iter().map(entry).collect(),
            timeout_secs: Some(timeout_secs),
            ..DodConfig::default()
        }
    }

    fn work_item() -> (Store, Board, Item) {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let item = store
            .create_item(board.id, &new_item("work"), None)
            .expect("item");
        (store, board, item)
    }

    /// Run the checks in `dir` and record them, like the gate does.
    fn run(
        (store, board, item): &mut (Store, Board, Item),
        dod: &DodConfig,
        dir: &Path,
    ) -> (Vec<DodCheckResult>, String) {
        let checks = Checks::plan(store, dod, item, dir.to_path_buf()).expect("plan");
        let mut out = Vec::new();
        let outcome = checks
            .run(&mut out, &mut || true, OnFailure::Continue)
            .expect("results");
        let results = outcome.results;
        store
            .record_dod_check(board.id, &item.key, &results)
            .expect("record");
        (results, String::from_utf8(out).expect("UTF-8"))
    }

    fn git_ok(dir: &Path, args: &[&str]) -> String {
        let output = git(dir, args).expect("git");
        String::from_utf8_lossy(&output).trim().to_string()
    }

    /// A repository with one commit, in which every check leaves a line in
    /// `ran`, next to it.
    fn repository() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).expect("mkdir");
        git_ok(&repo, &["init", "-q"]);
        identify(&repo);
        git_ok(&repo, &["commit", "-q", "--allow-empty", "-m", "one"]);
        (dir, repo)
    }

    fn runs(repo: &Path) -> String {
        std::fs::read_to_string(repo.join("../ran")).unwrap_or_default()
    }

    #[test]
    fn a_checkout_with_a_new_file_is_not_clean_whatever_git_shows_the_user() {
        let (_dir, repo) = repository();
        assert!(is_clean(&repo).expect("status"));
        git_ok(&repo, &["config", "status.showUntrackedFiles", "no"]);
        std::fs::write(repo.join("new"), "x").expect("write");
        assert_eq!(git_ok(&repo, &["status", "--porcelain"]), "");
        assert_eq!(changes(&repo).expect("status"), "?? new\n");
        assert!(!is_clean(&repo).expect("status"));
        assert_eq!(clean_commit(&repo), None);
    }

    #[test]
    fn a_repository_is_one_before_its_first_commit() {
        let dir = tempfile::tempdir().expect("tempdir");
        let inside = dir.path().join("a/b");
        std::fs::create_dir_all(&inside).expect("mkdir");
        assert!(!is_in_repository(&inside));
        git_ok(dir.path(), &["init", "-q"]);
        assert_eq!(head(&inside), None);
        assert!(is_in_repository(&inside));

        let (dir, repo) = repository();
        let worktree = dir.path().join("worktree");
        let path = worktree.to_str().expect("UTF-8");
        git_ok(&repo, &["worktree", "add", "-q", path]);
        assert!(is_in_repository(&worktree));
    }

    #[test]
    fn runs_checks_and_reports_failures() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("marker"), "x").expect("write");
        let dod = dod(
            &[
                ("marker exists", Some("test -f marker")),
                ("manual", None),
                ("fails", Some("echo boom >&2; exit 3")),
            ],
            10,
        );
        let (results, transcript) = run(&mut work_item(), &dod, dir.path());
        assert_eq!(results.len(), 2);
        assert!(results[0].passed);
        assert_eq!(results[0].commit, None, "there is no repository");
        assert!(!results[1].passed);
        assert_eq!(results[1].exit_code, Some(3));
        assert!(results[1].output.contains("boom"));
        // On a busy machine a check takes longer, but no longer than its limit.
        let transcript = (1..=10).fold(transcript, |text, secs| {
            text.replace(&format!(" after {secs}s\n"), " after 0s\n")
        });
        assert_eq!(
            transcript,
            "\n[1/2] marker exists\n$ test -f marker\n✓ passed after 0s\n\
             \n[2/2] fails\n$ echo boom >&2; exit 3\nboom\n✗ failed with exit code 3 after 0s\n"
        );
    }

    #[test]
    fn a_slow_check_times_out() {
        let (pid, dir) = with_enough_time(|limit| {
            let dir = tempfile::tempdir().expect("tempdir");
            let secs = limit.as_secs().max(1);
            let finished = dir.path().join("finished");
            // The check would pass, and write the marker, if the program waited for it instead
            // of stopping it.
            let slow = for_at_most(60, dir.path());
            let command = format!(
                "echo $$ >pid; echo begun; {slow}; touch '{}'",
                finished.display()
            );
            let dod = dod(&[("slow", Some(&command))], secs);
            let (results, _) = run(&mut work_item(), &dod, dir.path());
            assert!(!results[0].passed);
            assert_eq!(results[0].exit_code, None);
            let why = format!("timed out after {secs}s\n");
            let output = results[0].output.strip_prefix(&why).expect("says why");
            if output.is_empty() {
                return None;
            }
            assert_eq!(output, "begun");
            let pid = pid_in(&dir.path().join("pid"))?;
            Some((pid, dir))
        });
        assert_gone(pid);
        assert!(!dir.path().join("finished").exists(), "it was waited for");
    }

    #[test]
    fn what_passed_on_a_commit_is_not_run_on_it_again() {
        let (_dir, repo) = repository();
        let mut work = work_item();
        let lint = ("lint", Some("echo lint >> ../ran"));
        let dod_with = |test| dod(&[lint, ("test", Some(test))], 10);
        let failing = dod_with("echo test >> ../ran; exit 1");
        let first = git_ok(&repo, &["rev-parse", "HEAD"]);

        let (results, _) = run(&mut work, &failing, &repo);
        assert_eq!(results[0].commit.as_deref(), Some(first.as_str()));
        assert_eq!(results[1].commit.as_deref(), Some(first.as_str()));
        let (results, transcript) = run(&mut work, &failing, &repo);
        assert_eq!(runs(&repo), "lint\ntest\ntest\n", "only the failed one");
        assert!(results[0].passed);
        assert!(transcript.contains("[1/2] lint\n✓ passed earlier on this commit"));

        // Another command is another check.
        let (results, _) = run(&mut work, &dod_with("echo new >> ../ran"), &repo);
        assert!(results[1].passed);
        assert_eq!(runs(&repo), "lint\ntest\ntest\nnew\n");

        git_ok(&repo, &["commit", "-q", "--allow-empty", "-m", "two"]);
        run(&mut work, &dod_with("echo new >> ../ran"), &repo);
        assert_eq!(runs(&repo), "lint\ntest\ntest\nnew\nlint\nnew\n");
    }

    fn refused<T>(result: anyhow::Result<T>) -> Result<T, Refusal> {
        result.map_err(|error| error.downcast().expect("a refusal"))
    }

    #[test]
    fn an_item_with_its_own_worktree_is_never_checked_in_the_main_checkout() {
        let (_dir, repo) = repository();
        let (mut store, board, item) = work_item();
        let board = Board {
            repo_root: Some(repo.display().to_string()),
            ..board
        };
        let mode = WorkspaceMode::Shared;
        let dir = |store: &Store, item: &Item| {
            refused(check_dir(store, &board, item, mode.for_item(item)))
        };
        assert_eq!(dir(&store, &item), Ok(Some(repo.clone())));

        let marked = store.set_always_worktree(board.id, &item.key, true);
        let marked = marked.expect("mark");
        let key = item.key.clone();
        assert_eq!(dir(&store, &marked), Err(Refusal::NoWorktree { key }));
        // Without a repository, there is nothing that could be mistaken for its work.
        let nowhere = Board {
            repo_root: None,
            ..board.clone()
        };
        assert_eq!(
            refused(check_dir(
                &store,
                &nowhere,
                &marked,
                WorkspaceMode::Worktree
            )),
            Ok(None)
        );

        // Its worktree is where it belongs, whatever the board does.
        let worktree = repo.with_file_name("worktree");
        let branch = worktree_branch(&board, &marked);
        let path = worktree.display().to_string();
        git_ok(&repo, &["worktree", "add", "--quiet", "-b", &branch, &path]);
        let found = dir(&store, &marked)
            .expect("a worktree")
            .expect("a repository");
        assert_eq!(found.canonicalize().ok(), worktree.canonicalize().ok());
    }

    #[test]
    fn a_branch_without_a_worktree_is_only_checked_where_it_is_checked_out() {
        let (temp, repo) = repository();
        // The command has to work in a shell.
        let odd = temp.path().join("it's odd");
        std::fs::rename(&repo, &odd).expect("rename");
        let repo = std::fs::canonicalize(&odd).expect("canonical");
        let (store, board, item) = work_item();
        let store = RefCell::new(store);
        let board = Board {
            repo_root: Some(repo.display().to_string()),
            ..board
        };
        let branch = worktree_branch(&board, &item);
        let dir = |mode| refused(check_dir(&store.borrow(), &board, &item, mode));
        let ready = |mode| check_dir_ready(&store.borrow(), &board, &item, mode);
        let created_at = |place: &Path| {
            let recorded = store.borrow_mut().record_worktree(item.id, place);
            recorded.expect("record it");
        };
        let tip = || work_commit(&board, &item, WorkspaceMode::Worktree);
        let main = Ok(Some(repo.clone()));
        assert_eq!(dir(WorkspaceMode::Worktree), main, "there is no branch");

        let base = git_ok(&repo, &["rev-parse", "HEAD"]);
        git_ok(&repo, &["switch", "-q", "-c", &branch]);
        git_ok(&repo, &["commit", "-q", "--allow-empty", "-m", "work"]);
        let work = git_ok(&repo, &["rev-parse", "HEAD"]);
        assert_eq!(dir(WorkspaceMode::Worktree), main, "it is on the branch");

        git_ok(&repo, &["switch", "-q", "-"]);
        let quoted = repo.display().to_string().replace('\'', r"'\''");
        let create =
            format!("herdr worktree create --cwd '{quoted}' --branch 'scrum/demo/s-1' --no-focus");
        let gone = Refusal::WorktreeGone {
            key: item.key.clone(),
            reopen: create,
        };
        assert_eq!(dir(WorkspaceMode::Worktree), Err(gone.clone()));
        assert_eq!(
            ready(WorkspaceMode::Worktree)
                .expect_err("gone")
                .downcast_ref::<Refusal>(),
            Some(&gone)
        );
        for mode in [WorkspaceMode::Shared, WorkspaceMode::PerItem] {
            assert_eq!(dir(mode), main, "{mode:?}");
        }
        assert_eq!(tip().as_ref(), Some(&work), "not {base}");

        // Git keeps the place of a worktree whose directory somebody has deleted. It is
        // created again when the checks run.
        let worktree = repo.with_file_name("worktree");
        let path = worktree.display().to_string();
        git_ok(&repo, &["worktree", "add", "--quiet", &path, &branch]);
        std::fs::remove_dir_all(&worktree).expect("delete");
        assert_eq!(dir(WorkspaceMode::Worktree), Ok(Some(worktree.clone())));
        assert_eq!(tip(), Some(work.clone()));
        let (recreated, warning) = ready(WorkspaceMode::Worktree)
            .expect("ready")
            .expect("a checkout");
        assert_eq!(
            std::fs::canonicalize(&recreated).ok(),
            std::fs::canonicalize(&worktree).ok()
        );
        let warning = warning.expect("a warning").to_string();
        assert!(warning.contains("uncommitted changes"), "{warning}");
        assert!(warning.contains("are gone"), "{warning}");
        assert!(worktree.is_dir());
        assert_eq!(dir(WorkspaceMode::Worktree), Ok(Some(worktree.clone())));

        // A locked worktree is not cleared, and says why.
        std::fs::remove_dir_all(&worktree).expect("delete again");
        git_ok(&repo, &["worktree", "lock", "--reason", "on usb", &path]);
        let unlock = format!(
            "git -C '{quoted}' worktree unlock '{}'",
            path.replace('\'', r"'\''")
        );
        let refusal = Refusal::WorktreeLocked {
            key: item.key.clone(),
            path: path.clone(),
            reason: Some("on usb".to_string()),
            unlock,
        };
        assert_eq!(dir(WorkspaceMode::Worktree).expect_err("locked"), refusal);
        assert_eq!(
            ready(WorkspaceMode::Worktree)
                .expect_err("locked")
                .downcast_ref::<Refusal>(),
            Some(&refusal)
        );
        assert!(!worktree.exists());
        git_ok(&repo, &["worktree", "unlock", &path]);
        ready(WorkspaceMode::Worktree)
            .expect("ready")
            .expect("a checkout");

        // The directory is there, but another branch or a detached HEAD is checked out.
        let elsewhere = repo
            .parent()
            .expect("parent")
            .join("wt 'odd'")
            .join("scrum-demo-s-1");
        std::fs::create_dir_all(elsewhere.parent().expect("parent")).expect("mkdir");
        let elsewhere_text = elsewhere.display().to_string();
        git_ok(&repo, &["worktree", "move", &path, &elsewhere_text]);
        created_at(&elsewhere);
        git_ok(&elsewhere, &["switch", "-q", "-c", "other"]);
        let quoted_elsewhere = elsewhere_text.replace('\'', r"'\''");
        let switch = format!("git -C '{quoted_elsewhere}' switch 'scrum/demo/s-1'");
        let refusal = Refusal::WorktreeElsewhere {
            key: item.key.clone(),
            switch: switch.clone(),
        };
        assert_eq!(
            dir(WorkspaceMode::Worktree).expect_err("elsewhere"),
            refusal
        );
        assert_eq!(
            ready(WorkspaceMode::Worktree)
                .expect_err("elsewhere")
                .downcast_ref::<Refusal>(),
            Some(&refusal)
        );
        assert_eq!(
            git_ok(&elsewhere, &["branch", "--show-current"]),
            "other",
            "nothing was switched"
        );
        git_ok(&elsewhere, &["checkout", "-q", "--detach"]);
        assert_eq!(dir(WorkspaceMode::Worktree).expect_err("detached"), refusal);
        assert_eq!(
            git_ok(&elsewhere, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "HEAD"
        );
        // The command that it gives works in a shell, with spaces and quotes in the path.
        let status = crate::process::status(Command::new("sh").arg("-c").arg(&switch))
            .expect("run the command");
        assert!(status.success());
        assert_eq!(git_ok(&elsewhere, &["branch", "--show-current"]), branch);
        assert_eq!(dir(WorkspaceMode::Worktree), Ok(Some(elsewhere)));
    }

    #[test]
    fn a_commit_has_passed_once_every_check_has() {
        let (_dir, repo) = repository();
        let mut work = work_item();
        let find = |(store, _, item): &(Store, Board, Item), dod: &DodConfig| {
            let passed = PassedChecks::find(store, &dod.items, item, &repo).expect("find");
            passed.map(|passed| (passed.commit.clone(), passed.verdicts()))
        };
        let lint = ("lint", Some("true"));
        let both = dod(&[lint, ("docs", None), ("test", Some("test -f ../ok"))], 10);
        assert_eq!(find(&work, &both), None, "nothing ran");
        run(&mut work, &both, &repo);
        assert_eq!(find(&work, &both), None, "one failed");
        std::fs::write(repo.join("../ok"), "").expect("write");
        run(&mut work, &both, &repo);
        let (commit, verdicts) = find(&work, &both).expect("passed");
        assert_eq!(commit, git_ok(&repo, &["rev-parse", "HEAD"]));
        let texts: Vec<_> = verdicts.iter().map(|it| it.text.as_str()).collect();
        assert_eq!(texts, ["lint", "test"]);
        assert!(verdicts.iter().all(|it| it.met));
        assert_eq!(verdicts[0].checked_commit.as_ref(), Some(&commit));

        // The entry may be spelled differently now, but not have another command.
        let renamed = dod(&[("Lint", Some("true"))], 10);
        assert_eq!(find(&work, &renamed).expect("passed").1[0].text, "Lint");
        assert_eq!(find(&work, &dod(&[("lint", Some("false"))], 10)), None);
        assert_eq!(find(&work, &dod(&[("docs", None)], 10)), None, "no check");

        std::fs::write(repo.join("draft"), "").expect("write");
        assert_eq!(find(&work, &both), None, "more than the commit");
        std::fs::remove_file(repo.join("draft")).expect("remove");
        git_ok(&repo, &["commit", "-q", "--allow-empty", "-m", "two"]);
        assert_eq!(find(&work, &both), None, "another commit");
    }

    #[test]
    fn a_result_only_counts_for_a_commit_that_was_checked_alone() {
        let (_dir, repo) = repository();
        let mut work = work_item();
        let lint = dod(&[("lint", Some("echo lint >> ../ran"))], 10);

        std::fs::write(repo.join("uncommitted"), "x").expect("write");
        let (results, _) = run(&mut work, &lint, &repo);
        assert_eq!(results[0].commit, None);
        run(&mut work, &lint, &repo);
        assert_eq!(runs(&repo), "lint\nlint\n");

        std::fs::remove_file(repo.join("uncommitted")).expect("remove");
        let commits = dod(
            &[("commits", Some("git commit -q --allow-empty -m meanwhile"))],
            10,
        );
        let (results, _) = run(&mut work, &commits, &repo);
        assert!(results[0].passed);
        assert_eq!(results[0].commit, None);
    }

    #[test]
    fn nothing_more_runs_once_the_result_is_not_wanted() {
        let (_dir, repo) = repository();
        let (store, _, item) = work_item();
        let echo = Some("echo x >> ../ran");
        let dod = dod(&[("a", echo), ("b", echo)], 10);
        let checks = Checks::plan(&store, &dod, &item, repo.clone()).expect("plan");
        let mut left = 1;
        let results = checks.run(
            &mut std::io::sink(),
            &mut || {
                left -= 1;
                left >= 0
            },
            OnFailure::Continue,
        );
        assert!(results.is_none());
        assert_eq!(runs(&repo), "x\n");
    }

    #[test]
    fn a_failure_stops_the_checks_after_it_unless_they_are_all_wanted() {
        let (_dir, repo) = repository();
        let mut work = work_item();
        // The second check has passed on this commit before.
        let only_second = dod(&[("second", Some("echo second >> ../ran"))], 10);
        let (passed, _) = run(&mut work, &only_second, &repo);
        assert!(passed[0].passed);
        std::fs::write(repo.join("../ran"), "").expect("clear the log");

        let all = dod(
            &[
                ("first", Some("echo first >> ../ran; exit 1")),
                ("second", Some("echo second >> ../ran")),
                ("third", Some("echo third >> ../ran")),
                ("manual", None),
            ],
            10,
        );
        let plan = || Checks::plan(&work.0, &all, &work.2, repo.clone()).expect("plan");
        let mut out = Vec::new();
        let stopped = plan()
            .run(&mut out, &mut || true, OnFailure::Stop)
            .expect("results");
        assert_eq!(stopped.stopped_by.as_deref(), Some("first"));
        assert_eq!(
            stopped.results.len(),
            2,
            "the failed check and the one passed earlier"
        );
        assert!(!stopped.results[0].passed);
        assert!(stopped.results[1].passed, "passed earlier still counts");
        let not_run: Vec<_> = stopped
            .not_run
            .iter()
            .map(|check| check.text.as_str())
            .collect();
        assert_eq!(not_run, ["third"]);
        assert_eq!(stopped.not_run[0].command, "echo third >> ../ran");
        assert_eq!(
            runs(&repo),
            "first\n",
            "the checks after the failure did not run"
        );
        let transcript = String::from_utf8(out).expect("UTF-8");
        assert!(
            transcript.contains("✗ failed with exit code 1"),
            "{transcript}"
        );
        assert!(
            transcript.contains("[2/3] second\n✓ passed earlier on this commit"),
            "{transcript}"
        );
        assert!(!transcript.contains("[3/3]"), "{transcript}");

        let ran_all = plan()
            .run(&mut std::io::sink(), &mut || true, OnFailure::Continue)
            .expect("results");
        assert_eq!(ran_all.stopped_by, None);
        assert!(ran_all.not_run.is_empty());
        assert_eq!(ran_all.results.len(), 3);
        assert_eq!(
            runs(&repo),
            "first\nfirst\nthird\n",
            "the second passed earlier"
        );
    }

    #[test]
    fn a_timeout_stops_the_checks_after_it() {
        let (_dir, repo) = repository();
        let work = work_item();
        let dod = dod(
            &[
                ("slow", Some("sleep 5")),
                ("after", Some("echo after >> ../ran")),
            ],
            1,
        );
        let checks = Checks::plan(&work.0, &dod, &work.2, repo.clone()).expect("plan");
        let stopped = checks
            .run(&mut std::io::sink(), &mut || true, OnFailure::Stop)
            .expect("results");
        assert!(!stopped.results[0].passed);
        assert_eq!(stopped.results[0].exit_code, None);
        assert_eq!(stopped.stopped_by.as_deref(), Some("slow"));
        assert_eq!(stopped.not_run.len(), 1);
        assert_eq!(stopped.not_run[0].text, "after");
        assert_eq!(runs(&repo), "");
    }
}
