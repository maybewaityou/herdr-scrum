//! Work that another Machine has done for an item, on its way into Review on the Main
//! Machine.
//!
//! [`take_in`] puts the item's branch and worktree at the commit that has arrived, and records
//! the Completion Report. From there on, Automatic Review, the Merge Queue and the Finalizer
//! treat the item like one whose agent was at work here.
//!
//! [`super::bundle`] receives the commits, and [`super::arrived_reports`] calls both for each
//! report that arrives.

use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, anyhow};

use super::auto_review::tab::Alive;
use super::dod::{changes, head, is_clean};
use super::earlier_work;
use super::finalize::{branch_is_merged, git, git_once_unlocked, rev_parse};
use super::moves::{self, MoveOutcome};
use super::prepare::prepare;
use super::refusal::Refusal;
use super::start::{ensure_worktree, worktree_branch};
use super::warnings as own_warnings;
use super::worktree::{
    BranchCheckout, CREATION_LIMIT, OwnWorktree, branch_checkout, branch_tip, guard_worktree_place,
    hold_worktrees, recreate_deleted_worktree,
};
use crate::config::{Config, SetupSettings};
use crate::domain::{Board, Completion, Item, Message, Status, ensure_transition, short_commit};
use crate::process;
use crate::store::{IncomingReport, NewReport, RecordedReport, Store, StoreError};

/// Take over what another Machine reports about the item `key`, whose work there has ended
/// at `commit`. The checks in the `report` are about that commit, which is here already.
///
/// This can take minutes, because it prepares the worktree. Whatever interrupts it, it can be
/// repeated with the same report until it succeeds, and also after that: the message in the
/// report tells it what is done. The item only enters Review once its worktree is at the
/// commit. [`StoreError::DispatchOver`] if the report belongs to a Dispatch that does not count
/// any more.
///
/// If the worktree cannot be prepared, the item is in Review all the same, and it is the
/// human's turn. Repeating this prepares it again and then goes on.
pub fn take_in(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    commit: &str,
    report: IncomingReport<'_>,
) -> anyhow::Result<MoveOutcome> {
    let summary = moves::guard_summary(report.report.summary)?;
    let find = |store: &Store| {
        let item = store.get_item(board.id, key)?;
        item.ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    };
    let lock = format!("incoming-{}", find(store)?.id);
    let Some(_alone) = Alive::hold(store, &lock)? else {
        return Err(anyhow!("another process is taking in the work for {key}"));
    };
    // Another process may have had the lock until now.
    let item = find(store)?;
    let repo = board.repo_root.as_deref().map(Path::new);
    let repo = repo.ok_or_else(|| Refusal::NoRepository {
        board: board.slug.clone(),
    })?;

    guard_worktree_place(store, repo, &item, &worktree_branch(board, &item))?;
    let mut warnings: Vec<Message> = Vec::new();
    match store.incoming_report(item.id, report.message)? {
        Some(recorded) if is_over(store, board, &item, commit, recorded)? => {
            return Ok(MoveOutcome::default());
        }
        Some(_) => {}
        None => {
            guard_dispatch(store, &item, report.dispatch)?;
            guard_report(store, &item)?;
            warnings.extend(move_branch(store, board, &item, repo, commit)?);
        }
    }
    let (worktree, recreated) = ensure_worktree(store, board, &item, repo)?;
    warnings.extend(recreated);
    let setup = config.setup_for(&board.slug);
    let unprepared = make_ready(repo, &worktree, commit, &setup, &mut warnings)?;

    let mut checks = report.checks.to_vec();
    for check in &mut checks {
        check.commit = Some(commit.to_string());
    }
    let report = IncomingReport {
        report: NewReport {
            summary,
            ..report.report
        },
        checks: &checks,
        ..report
    };
    let unprepared = unprepared.as_deref();
    let mut outcome = moves::report_incoming(store, board, config, key, report, unprepared)?;
    outcome.warn(warnings);
    Ok(outcome)
}

/// Go on with an item that is in Review with a report from another Machine, and whose worktree
/// could not be prepared then. `None` if there is none like that.
///
/// Whoever has seen to it may have committed something to the item's branch. That is what
/// counts now.
pub(super) fn prepare_again(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
) -> anyhow::Result<Option<MoveOutcome>> {
    let Some((message, summary)) = store.unsettled_report(item)? else {
        return Ok(None);
    };
    let Some(commit) = branch_tip(board, item) else {
        return Ok(None);
    };
    let report = IncomingReport {
        message: &message,
        // Both only matter for a report that is not on record yet.
        dispatch: "",
        checks: &[],
        report: NewReport::from(summary.as_str()),
    };
    take_in(store, board, config, &item.key, &commit, report).map(Some)
}

/// Whether nothing is left to do for a report that is on record: the item was handed on to its
/// review, or somebody has gone on with it in the meantime.
fn is_over(
    store: &Store,
    board: &Board,
    item: &Item,
    commit: &str,
    recorded: RecordedReport,
) -> anyhow::Result<bool> {
    if recorded.is_settled || item.status != Status::Review {
        return Ok(true);
    }
    let latest = store.completion(item)?;
    let is_latest = matches!(
        latest,
        Some(Completion::Reported { event_id, .. }) if event_id == recorded.event_id
    );
    Ok(!is_latest
        || store.queued_finalize(item.id)?.is_some()
        || store.guard_unattended(item).is_err()
        || branch_tip(board, item).as_deref() != Some(commit))
}

/// Whether the item is still at the Machine that it was given to with this Dispatch.
fn guard_dispatch(store: &Store, item: &Item, dispatch: &str) -> Result<(), StoreError> {
    let open = store.open_dispatch(item.id)?;
    match open.is_some_and(|open| open.id == dispatch) {
        true => Ok(()),
        false => Err(StoreError::DispatchOver(dispatch.to_string())),
    }
}

/// Whether a Completion Report can move `item` to Review now. This has to be clear before its
/// branch moves.
pub(super) fn guard_report(store: &Store, item: &Item) -> Result<(), StoreError> {
    if item.status != Status::Review {
        ensure_transition(item.status, Status::Review)?;
    }
    // Its Finalizer tests and merges what is in the worktree.
    if let Some(finalize) = store.blocking_finalize(item.id)? {
        let (key, agent) = (item.key.clone(), finalize.agent);
        return Err(StoreError::BeingMerged { key, agent });
    }
    Ok(())
}

/// Put the item's branch at `commit`, together with its worktree if it has one. Nothing
/// happens if that holds anything that is not committed, or if somebody else has the branch
/// checked out.
///
/// The other Machine may have rewritten the history. The warning then says which commit is no
/// longer on the branch, in case somebody has added it here.
pub(super) fn move_branch(
    store: &Store,
    board: &Board,
    item: &Item,
    repo: &Path,
    commit: &str,
) -> anyhow::Result<Option<Message>> {
    if rev_parse(repo, commit).as_deref() != Some(commit) {
        let repo = repo.display();
        return Err(anyhow!("{commit} is not a commit in {repo}"));
    }
    let branch = worktree_branch(board, item);
    let before = branch_tip(board, item);
    if before.as_deref() == Some(commit) {
        return Ok(None);
    }
    let own = OwnWorktree::of(store, repo, item, &branch)?;
    own.guard(repo, &item.key)?;
    let mut warning = None;
    match branch_checkout(repo, &own) {
        BranchCheckout::Worktree(worktree) => {
            warning = move_worktree(item, &worktree, commit)?;
        }
        BranchCheckout::Deleted { path, locked } => {
            let recreated = recreate_deleted_worktree(repo, &branch, &path, &item.key, locked)?;
            let moved = move_worktree(item, &path, commit)?;
            warning =
                own_warnings::combine([Some(recreated), moved].into_iter().flatten().collect());
        }
        BranchCheckout::Elsewhere { switch } => {
            return Err(Refusal::WorktreeElsewhere {
                key: item.key.clone(),
                switch,
            }
            .into());
        }
        BranchCheckout::Missing { .. } | BranchCheckout::NoBranch | BranchCheckout::Main => {
            // Git looks into all worktrees, whether one of them is on the branch.
            let _alone = hold_worktrees(repo, CREATION_LIMIT)?;
            git(repo, &["branch", "--force", "--no-track", &branch, commit])?;
        }
    }
    let Some(before) = before else {
        return Ok(warning);
    };
    let is_left_behind = !branch_is_merged(repo, &before, commit)?;
    let left_behind = is_left_behind
        .then(|| own_warnings::incoming_branch_left_behind(&branch, short_commit(&before)));
    Ok(own_warnings::combine(
        warning.into_iter().chain(left_behind).collect(),
    ))
}

/// Move the branch that is checked out in `worktree`, and the files there with it. Returns what
/// the human has to know about that.
fn move_worktree(item: &Item, worktree: &Path, commit: &str) -> anyhow::Result<Option<Message>> {
    if is_clean(worktree)? {
        // Git takes a file for changed that was only written again, until it has looked.
        git_once_unlocked(worktree, &["update-index", "-q", "--refresh"])?;
        // This fails rather than overwrite what somebody changes at this very moment.
        git_once_unlocked(worktree, &["reset", "--quiet", "--keep", commit])?;
    } else if is_half_moved(worktree, commit)? {
        git_once_unlocked(worktree, &["reset", "--quiet", "--hard", commit])?;
    } else if let Some((sent, kept_at)) = earlier_work::sent_elsewhere(worktree, &item.key)? {
        // What has arrived goes on from that. Without this, it could never be taken in.
        earlier_work::replace(worktree, &sent, commit)?;
        return Ok(Some(own_warnings::incoming_worktree_replaced(
            &worktree.display().to_string(),
            &kept_at,
        )));
    } else {
        return Err(Refusal::UncommittedChanges {
            key: item.key.clone(),
            worktree: worktree.display().to_string(),
        }
        .into());
    }
    Ok(None)
}

/// Whether every file in `worktree` is as in its own commit or as in `commit`, and the index as
/// in one of them. That is what an interrupted `git reset` leaves behind, and nobody's work is
/// in there.
fn is_half_moved(worktree: &Path, commit: &str) -> anyhow::Result<bool> {
    let staged_over = |tree| git(worktree, &["diff-index", "--cached", "--name-only", tree]);
    if !staged_over("HEAD")?.is_empty() && !staged_over(commit)?.is_empty() {
        return Ok(false);
    }

    let directory = tempfile::tempdir().context("create a directory for an index")?;
    let index = directory.path().join("index");
    let git = |args: &[&str]| {
        let mut command = Command::new("git");
        command.arg("-C").arg(worktree).args(args);
        command.env("GIT_INDEX_FILE", &index);
        let output = process::output(&mut command).context("run git")?;
        if !output.status.success() {
            let reason = String::from_utf8_lossy(&output.stderr);
            return Err(anyhow!("git {} failed: {}", args[0], reason.trim()));
        }
        Ok(output.stdout)
    };
    let differing_from = |tree: &str| -> anyhow::Result<HashSet<Vec<u8>>> {
        git(&["read-tree", tree])?;
        // Otherwise every file counts as changed that Git has not compared yet.
        git(&["update-index", "-q", "--refresh"])?;
        let mut paths = git(&["diff-files", "--name-only", "-z"])?;
        paths.extend(git(&["ls-files", "--others", "--exclude-standard", "-z"])?);
        let paths = paths.split(|byte| *byte == 0);
        Ok(paths
            .filter(|it| !it.is_empty())
            .map(<[u8]>::to_vec)
            .collect())
    };
    Ok(differing_from("HEAD")?.is_disjoint(&differing_from(commit)?))
}

/// Prepare `worktree` for whoever judges and merges `commit` in there. Returns the reason if
/// it is not ready for them; what is only worth knowing goes to `warnings`.
fn make_ready(
    repo: &Path,
    worktree: &Path,
    commit: &str,
    setup: &SetupSettings,
    warnings: &mut Vec<Message>,
) -> anyhow::Result<Option<String>> {
    let prepared = match prepare(repo, worktree, setup, &mut |_| {}) {
        Ok(prepared) => prepared,
        // That says nothing about this worktree yet.
        Err(error) if matches!(error.downcast_ref(), Some(Refusal::BeingPrepared { .. })) => {
            return Err(error);
        }
        Err(error) => return Ok(Some(format!("{error:#}"))),
    };
    if let Some(warning) = prepared.warning {
        warnings.push(warning);
    }
    if head(worktree).as_deref() != Some(commit) {
        let commit = short_commit(commit);
        return Ok(Some(format!("it is not at commit {commit} any more")));
    }
    // With these, the checks that have passed would not count, and nothing could be merged.
    let changes = changes(worktree)?;
    Ok((!changes.is_empty()).then(|| format!("it has uncommitted changes:\n{changes}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;
    use std::io::sink;
    use std::path::PathBuf;

    use crate::config::TEST_HERDR_BIN;
    use crate::domain::{AutoReviewStep, DodCheckResult, EventKind, ReviewVerdict, StopCause};
    use crate::herdr::Herdr;
    use crate::service::auto_review::{
        self, CheckRequest, CheckRun, Notice, check_item, run_steps,
    };
    use crate::service::bundle::tests::identify;
    use crate::service::bundle::{Bundle, Destination, pack, receive};
    use crate::service::finalize::finish_finalize;
    use crate::service::notify::your_turns;
    use crate::store::{EntryVerdicts, dispatched_to_mini};
    use crate::test_fake::write_fake;

    /// The only worktree is next to this script. No workspace stays open, and no agent says
    /// anything.
    const HERDR: &str = r#"#!/bin/sh
here="${0%/*}"
echo "$*" >> "$here/herdr.log"
value() {
  wanted="$1"; shift; previous=""
  for it; do [ "$previous" = "$wanted" ] && printf %s "$it"; previous="$it"; done
}
answer() { printf '{"id":"cli","result":%s}\n' "$1"; }
place='"tab":{"tab_id":"w8:t1","workspace_id":"w8"},"root_pane":{"pane_id":"w8:p1","tab_id":"w8:t1"}'
case "$1 $2" in
  "worktree create")
    branch=$(value --branch "$@")
    git -C "$(value --cwd "$@")" worktree add --quiet "$here/worktree" "$branch" >&2 || exit 1
    answer "{\"workspace\":{\"workspace_id\":\"w8\",\"label\":\"demo\"},$place}" ;;
  "worktree open") answer "{\"workspace\":{\"workspace_id\":\"w8\",\"label\":\"demo\"},$place}" ;;
  "worktree list")
    known=""
    [ -d "$here/worktree" ] && known=$(printf '{"path":"%s","branch":"%s","is_linked_worktree":true}' \
      "$here/worktree" "$(git -C "$here/worktree" branch --show-current)")
    answer "{\"worktrees\":[$known]}" ;;
  "workspace create") answer "{\"workspace\":{\"workspace_id\":\"w8\",\"label\":\"demo\"},$place}" ;;
  "workspace list") answer '{"workspaces":[]}' ;;
  "tab create") answer "{$place}" ;;
  "pane list") answer '{"panes":[]}' ;;
  "agent list") answer '{"agents":[]}' ;;
  "agent start"|"agent prompt")
    answer "{\"agent\":{\"agent\":\"claude\",\"name\":\"$3\",\"pane_id\":\"w8:p1\",\"agent_status\":\"idle\"}}" ;;
  "agent wait") echo '{"error":{"code":"timeout","message":"timed out"}}' >&2; exit 1 ;;
  *) answer '{"type":"ok"}' ;;
esac
"#;

    const BRANCH: &str = "scrum/demo/s-1";
    /// Everything that a check or the setup command does is noted in `$NOTES`, which is
    /// replaced by the path of a file.
    const SETTINGS: &str = r#"
        workspace_mode = "worktree"
        [review]
        auto = true
        auto_done = true
        [finalize]
        agent = "claude"
        [dod]
        enforce = "block"
        items = [
            { text = "Tests pass", check = "echo tests >> $NOTES" },
            { text = "No warnings", check = "echo lint >> $NOTES" },
            { text = "Docs are up to date" },
        ]
    "#;

    /// The Main Machine with an item in progress, and the Machine that works on it.
    struct Machines {
        dir: tempfile::TempDir,
        main: PathBuf,
        other: PathBuf,
        store: Store,
        board: Board,
        config: Config,
        /// The number of the Dispatch.
        dispatch: String,
    }

    /// What the other Machine says, apart from the commit.
    struct Said<'a> {
        message: &'a str,
        passed: &'a [&'a str],
        failed: &'a [&'a str],
        follow_ups: &'a [&'a str],
    }

    const NOTHING_CHECKED: Said<'_> = Said {
        message: "m-1",
        passed: &[],
        failed: &[],
        follow_ups: &[],
    };
    const ALL_PASSED: Said<'_> = Said {
        passed: &["tests", "lint"],
        ..NOTHING_CHECKED
    };

    impl Machines {
        fn new(settings: &str) -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let [main, other] = ["main", "other"].map(|name| dir.path().join(name));
            fs::create_dir(&main).expect("mkdir");
            git(&main, &["init", "-q", "-b", "main"]);
            identify(&main);
            commit(&main, "first", "first");
            let clone = ["clone", "-q", path(&main), path(&other)];
            git(dir.path(), &clone);
            identify(&other);
            git(&other, &["switch", "-q", "-c", BRANCH]);

            let herdr = dir.path().join("herdr");
            write_fake(&herdr, HERDR);
            TEST_HERDR_BIN.set(path(&herdr).to_string());
            let mut store = Store::open(&dir.path().join("scrum.db")).expect("store");
            let board = store
                .get_or_create_board("demo", "Demo", Some(&main))
                .expect("board");
            let dispatch = dispatched_to_mini(&mut store, &board).id;
            let mut machines = Self {
                config: Config::default(),
                dir,
                main,
                other,
                store,
                board,
                dispatch,
            };
            machines.configure(settings);
            machines
        }

        fn configure(&mut self, settings: &str) {
            let settings = settings.replace("$NOTES", path(&self.dir.path().join("notes")));
            self.config = toml::from_str(&settings).expect("settings");
        }

        fn worktree(&self) -> PathBuf {
            self.dir.path().join("worktree")
        }

        /// The board has created its worktree, as for an earlier report.
        fn record_worktree(&mut self) {
            let place = self.worktree().canonicalize().expect("its real path");
            let item = self.item().id;
            self.store.record_worktree(item, &place).expect("record it");
        }

        /// What was run on the Main Machine since the last call.
        fn notes(&self) -> String {
            let file = self.dir.path().join("notes");
            let notes = fs::read_to_string(&file).unwrap_or_default();
            let _ = fs::remove_file(file);
            notes
        }

        fn herdr_calls(&self) -> String {
            fs::read_to_string(self.dir.path().join("herdr.log")).unwrap_or_default()
        }

        /// Send what the other Machine has on its branch, without any effect on the item yet.
        fn send(&self) -> String {
            let theirs = [at(&self.main, "main")];
            let file = self.dir.path().join("bundle");
            let packed = pack(&self.other, BRANCH, &theirs, &file).expect("pack");
            let sha256 = packed.sha256.expect("something new");
            let bundle = Bundle {
                file: &file,
                sha256: &sha256,
            };
            let to = Destination::Item("S-1");
            receive(&self.main, Some(bundle), &packed.commit, to).expect("receive");
            packed.commit
        }

        fn take_in(&mut self, commit: &str, said: &Said<'_>) -> anyhow::Result<MoveOutcome> {
            let dod = self.config.dod_for("demo");
            let results = |names: &[&str], passed: bool| -> Vec<DodCheckResult> {
                let named = |name: &&str| {
                    let command = format!("echo {name} ");
                    let entry = dod.items.iter().find_map(|entry| {
                        let check = entry.check().filter(|it| it.starts_with(&command))?;
                        Some((entry.text.clone(), check.to_string()))
                    });
                    let (text, command) = entry.expect("an entry with this check");
                    DodCheckResult {
                        text,
                        command,
                        passed,
                        exit_code: Some(i32::from(!passed)),
                        output: String::new(),
                        commit: None,
                        machine: None,
                    }
                };
                names.iter().map(named).collect()
            };
            let mut checks = results(said.passed, true);
            checks.extend(results(said.failed, false));
            let follow_ups: Vec<String> = said.follow_ups.iter().map(ToString::to_string).collect();
            let report = IncomingReport {
                message: said.message,
                dispatch: &self.dispatch,
                report: NewReport {
                    summary: "It is done",
                    follow_ups: &follow_ups,
                },
                checks: &checks,
            };
            let (store, board, config) = (&mut self.store, &self.board, &self.config);
            take_in(store, board, config, "S-1", commit, report)
        }

        fn item(&self) -> Item {
            let item = self.store.get_item(self.board.id, "S-1").expect("query");
            item.expect("item")
        }

        fn step(&self) -> Option<AutoReviewStep> {
            let review = self.store.current_auto_review(self.item().id);
            review.expect("query").map(|review| review.step)
        }

        fn reports(&self) -> usize {
            let events = self.store.events_for_item(self.item().id).expect("events");
            let reported = events
                .iter()
                .filter(|it| it.is(EventKind::CompletionReported));
            reported.count()
        }

        /// The item is in Review with exactly this commit in its worktree.
        fn assert_in_review_at(&self, commit: &str) {
            assert_eq!(self.item().status, Status::Review);
            assert_eq!(at(&self.main, BRANCH), commit);
            let worktree = self.worktree();
            assert_eq!(git(&worktree, &["branch", "--show-current"]), BRANCH);
            assert_eq!(at(&worktree, "HEAD"), commit);
            assert_eq!(git(&worktree, &["status", "--porcelain"]), "");
        }

        /// `item review continue`, which a tab runs.
        fn run_steps(&mut self) {
            let review = self.store.current_auto_review(self.item().id);
            let id = review.expect("query").expect("an Automatic Review").id;
            let (store, board, config) = (&mut self.store, &self.board, &self.config);
            run_steps(store, board, config, "S-1", id, &mut sink()).expect("steps");
        }

        /// `item check --round`, which a tab runs.
        fn run_checks(&mut self) {
            let round = self.store.current_check(self.item().id).expect("query");
            let id = round.map(|round| round.id);
            let (store, board, config) = (&mut self.store, &self.board, &self.config);
            let request = id.map_or(CheckRequest::ByHand { all: false }, CheckRequest::Round);
            let run = check_item(store, board, config, "S-1", request, None, &mut sink());
            let run = run.expect("checks");
            assert!(matches!(run, CheckRun::Finished { .. }), "{run:?}");
            drop(run);
            auto_review::after_checks(store, board, config, "S-1", &mut sink()).expect("steps");
        }

        /// The Reviewer has come to a verdict.
        fn finish_review(&mut self, verdict: ReviewVerdict) {
            let review = self.store.current_review(self.item().id).expect("query");
            let token = review.expect("a Reviewer").token;
            let (store, board, config) = (&mut self.store, &self.board, &self.config);
            let entries = EntryVerdicts::default();
            let outcome = store
                .finish_review(
                    board.id,
                    "S-1",
                    verdict,
                    Some("I see"),
                    &token,
                    true,
                    entries,
                )
                .expect("verdict");
            let herdr = Herdr::new();
            auto_review::after_review(store, &herdr, board, config, "S-1", &outcome.review)
                .expect("go on");
        }

        /// Let the Finalizer do what its brief says, and return the brief.
        fn finalize(&mut self) -> String {
            let round = self.store.current_finalize(self.item().id).expect("query");
            let token = round.expect("a Finalizer").token;
            let calls = self.herdr_calls();
            let (_, brief) = calls.rsplit_once("agent prompt ").expect("a brief");
            git(&self.worktree(), &["merge", "-q", "--no-edit", "main"]);
            let (item, merge_args) = (self.item(), ["--no-ff".to_string()]);
            let (store, board) = (&mut self.store, &self.board);
            finish_finalize(store, board, &item, &token, None, &merge_args).expect("finish");
            brief.to_string()
        }
    }

    fn path(path: &Path) -> &str {
        path.to_str().expect("utf8")
    }

    /// Shadows the function that the module uses, which tests are not to depend on.
    fn git(repo: &Path, args: &[&str]) -> String {
        let output = process::output(Command::new("git").arg("-C").arg(repo).args(args));
        let output = output.expect("run git");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "git {args:?} failed: {error}");
        String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_string()
    }

    fn commit(repo: &Path, name: &str, content: &str) -> String {
        fs::write(repo.join(name), content).expect("write");
        git(repo, &["add", name]);
        git(repo, &["commit", "-q", "-m", name]);
        at(repo, "HEAD")
    }

    fn at(repo: &Path, reference: &str) -> String {
        git(repo, &["rev-parse", reference])
    }

    #[test]
    fn work_from_another_machine_gets_through_to_done() {
        let mut machines = Machines::new(SETTINGS);
        let done = commit(&machines.other, "feature", "done");
        assert_eq!(machines.send(), done);
        let said = Said {
            passed: &["tests"],
            failed: &["lint"],
            follow_ups: &["The parser is slow", "`-x` has no test"],
            ..NOTHING_CHECKED
        };
        let outcome = machines.take_in(&done, &said).expect("take in");

        machines.assert_in_review_at(&done);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let notices = &outcome.review_notices;
        assert!(
            matches!(notices[..], [Notice::Checking { .. }]),
            "{notices:?}"
        );
        let follow_ups = machines.store.follow_ups(machines.board.id).expect("query");
        let follow_ups: Vec<&str> = follow_ups.iter().map(|it| it.text.as_str()).collect();
        assert_eq!(follow_ups, said.follow_ups);

        // Only what has not passed there runs here.
        machines.run_checks();
        assert_eq!(machines.notes(), "lint\n");
        assert_eq!(machines.step(), Some(AutoReviewStep::Reviewing));

        // Before it is merged, somebody else's work is.
        machines.finish_review(ReviewVerdict::Approved);
        let main = machines.main.clone();
        commit(&main, "other", "other");
        machines.run_steps();
        assert_eq!(machines.notes(), "");
        let brief = machines.finalize();

        assert!(brief.contains("Test even if it says"), "{brief}");
        assert_eq!(machines.item().status, Status::Done);
        assert_eq!(git(&main, &["show", "main:feature"]), "done");
        assert_eq!(git(&main, &["branch", "--list", BRANCH]), "");
        assert!(!machines.worktree().exists());
        assert_eq!(machines.reports(), 1);
    }

    #[test]
    fn nothing_that_has_passed_there_is_checked_again_here() {
        let mut machines = Machines::new(SETTINGS);
        commit(&machines.other, "feature", "done");
        let done = machines.send();
        let outcome = machines.take_in(&done, &ALL_PASSED).expect("take in");

        let passed = Notice::AlreadyPassed {
            key: "S-1".to_string(),
            commit: Some(done.clone()),
        };
        assert_eq!(outcome.review_notices[0], passed);
        machines.run_steps();
        machines.finish_review(ReviewVerdict::Approved);
        machines.run_steps();
        let brief = machines.finalize();

        assert!(brief.contains("do not test it again"), "{brief}");
        assert!(brief.contains(short_commit(&done)), "{brief}");
        assert_eq!(machines.item().status, Status::Done);
        assert_eq!(machines.notes(), "");
    }

    /// Neither checks nor Automatic Review.
    const PLAIN: &str = r#"workspace_mode = "worktree""#;

    fn message(message: &str) -> Said<'_> {
        Said {
            message,
            ..NOTHING_CHECKED
        }
    }

    impl Machines {
        fn move_to(&mut self, status: Status) {
            let moved = self.store.move_item(self.board.id, "S-1", status);
            moved.expect("move");
        }

        /// Give the item a worktree with some work in it, and let the other Machine go on.
        /// Returns the commit that is here, and the one that comes next.
        fn with_earlier_work(settings: &str) -> (Self, String, String) {
            let mut machines = Self::new(settings);
            commit(&machines.other, "feature", "half");
            let earlier = machines.send();
            machines
                .take_in(&earlier, &message("m-0"))
                .expect("take in");
            machines.move_to(Status::InProgress);
            commit(&machines.other, "feature", "done");
            commit(&machines.other, "tests", "done");
            let done = machines.send();
            (machines, earlier, done)
        }

        fn warnings(outcome: &MoveOutcome) -> String {
            let warnings = outcome.warnings.iter().map(ToString::to_string);
            warnings.collect::<Vec<_>>().join("\n")
        }
    }

    #[test]
    fn a_worktree_moves_to_what_has_arrived() {
        let (mut machines, _, done) = Machines::with_earlier_work(PLAIN);
        // An editor has saved a file without a change.
        fs::write(machines.worktree().join("feature"), "half").expect("write");
        let outcome = machines.take_in(&done, &message("m-1")).expect("advance");
        machines.assert_in_review_at(&done);
        assert_eq!(Machines::warnings(&outcome), "");

        // The agent was not finished after all, and has rewritten its history.
        let other = machines.other.clone();
        git(&other, &["reset", "-q", "--soft", "main"]);
        git(&other, &["commit", "-q", "-m", "all in one"]);
        let rewritten = machines.send();
        let outcome = machines.take_in(&rewritten, &message("m-2"));
        machines.assert_in_review_at(&rewritten);
        let warnings = Machines::warnings(&outcome.expect("rewrite"));
        assert!(warnings.contains(short_commit(&done)), "{warnings}");
        assert_eq!(machines.reports(), 3);
    }

    #[test]
    fn a_branch_without_a_worktree_moves_as_well() {
        for (rewritten, content) in [(false, "first"), (true, "rewritten")] {
            let mut machines = Machines::new(PLAIN);
            let main = machines.main.clone();
            git(&main, &["switch", "-q", "-c", BRANCH]);
            if rewritten {
                commit(&main, "first", content);
            }
            git(&main, &["switch", "-q", "main"]);
            let before = at(&main, BRANCH);
            commit(&machines.other, "feature", "done");
            let done = machines.send();
            let outcome = machines.take_in(&done, &message("m-1")).expect("take in");

            machines.assert_in_review_at(&done);
            let warnings = Machines::warnings(&outcome);
            let is_named = warnings.contains(short_commit(&before));
            assert_eq!(is_named, rewritten, "{warnings}");
        }
    }

    #[test]
    fn uncommitted_changes_stay_as_they_are() {
        let (mut machines, earlier, done) = Machines::with_earlier_work(PLAIN);
        let worktree = machines.worktree();
        let changes: [&dyn Fn(); 5] = [
            &|| fs::write(worktree.join("first"), "mine").expect("write"),
            &|| fs::write(worktree.join("new"), "mine").expect("write"),
            // Where the work that has arrived has a file, too.
            &|| fs::write(worktree.join("tests"), "mine").expect("write"),
            &|| {
                fs::write(worktree.join("feature"), "mine").expect("write");
                git(&worktree, &["add", "feature"]);
            },
            // Only the index has it.
            &|| {
                fs::write(worktree.join("feature"), "mine").expect("write");
                git(&worktree, &["add", "feature"]);
                fs::write(worktree.join("feature"), "half").expect("write");
            },
        ];
        for change in changes {
            change();
            let state = || {
                let status = git(&worktree, &["status", "--porcelain"]);
                let content = ["first", "new", "tests", "feature"]
                    .map(|name| fs::read_to_string(worktree.join(name)).ok());
                (status, content, git(&worktree, &["ls-files", "--stage"]))
            };
            let before = state();
            let refused = machines.take_in(&done, &message("m-1")).expect_err("dirty");

            let reason = refused.downcast_ref::<Refusal>();
            let is_expected = matches!(reason, Some(Refusal::UncommittedChanges { .. }));
            assert!(is_expected, "{refused:#}");
            assert_eq!(state(), before);
            assert_eq!(at(&machines.main, BRANCH), earlier);
            assert_eq!(machines.item().status, Status::InProgress);
            assert_eq!(machines.reports(), 1);
            git(&worktree, &["reset", "-q", "--hard"]);
            git(&worktree, &["clean", "-q", "-f"]);
        }
        machines.take_in(&done, &message("m-1")).expect("clean");
        machines.assert_in_review_at(&done);
    }

    #[test]
    fn an_interrupted_move_of_the_worktree_is_completed() {
        // Git writes the files, then the index, and moves the branch last.
        for index_is_written in [false, true] {
            let (mut machines, earlier, done) = Machines::with_earlier_work(PLAIN);
            let worktree = machines.worktree();
            if index_is_written {
                git(&worktree, &["checkout", &done, "--", "."]);
            } else {
                fs::write(worktree.join("tests"), "done").expect("write");
            }
            assert_ne!(git(&worktree, &["status", "--porcelain"]), "");
            assert_eq!(at(&worktree, "HEAD"), earlier);
            machines.take_in(&done, &message("m-1")).expect("take in");

            machines.assert_in_review_at(&done);
            assert_eq!(machines.reports(), 2);
        }
    }

    #[test]
    fn whatever_was_interrupted_is_completed_once() {
        let settings = format!("{SETTINGS}\n[worktree]\nsetup = \"echo setup >> $NOTES\"");
        let said = Said {
            follow_ups: &["The parser is slow"],
            ..ALL_PASSED
        };
        for steps in 0..=3 {
            let mut machines = Machines::new(&settings);
            commit(&machines.other, "feature", "done");
            let done = machines.send();
            let (main, worktree) = (machines.main.clone(), machines.worktree());
            if steps >= 1 {
                git(&main, &["branch", BRANCH, &done]);
            }
            if steps >= 2 {
                git(&main, &["worktree", "add", "-q", path(&worktree), BRANCH]);
                machines.record_worktree();
            }
            if steps >= 3 {
                // On record, but nobody was asked to review it.
                let board = machines.board.id;
                let follow_ups = said.follow_ups.iter().map(ToString::to_string);
                let report = IncomingReport {
                    message: said.message,
                    dispatch: &machines.dispatch,
                    report: NewReport {
                        summary: "It is done",
                        follow_ups: &follow_ups.collect::<Vec<_>>(),
                    },
                    checks: &[],
                };
                let recorded = machines.store.report_incoming(board, "S-1", report);
                recorded.expect("report");
                assert_eq!(machines.step(), None);
            }

            let assert_complete = |machines: &Machines| {
                machines.assert_in_review_at(&done);
                assert_eq!(machines.reports(), 1, "after {steps} steps");
                let follow_ups = machines.store.follow_ups(machines.board.id);
                assert_eq!(follow_ups.expect("query").len(), 1, "after {steps} steps");
            };
            machines.take_in(&done, &said).expect("take in");
            assert_complete(&machines);
            assert_eq!(machines.notes(), "setup\n");
            assert!(machines.step().is_some(), "after {steps} steps");

            // The other Machine has not heard that it has arrived.
            let step = machines.step();
            let again = machines.take_in(&done, &said).expect("again");
            assert_complete(&machines);
            assert!(again.review_notices.is_empty(), "{again:?}");
            assert_eq!((machines.notes().as_str(), machines.step()), ("", step));
        }
    }

    #[test]
    fn without_a_worktree_the_item_is_not_in_review() {
        let mut machines = Machines::new(SETTINGS);
        commit(&machines.other, "feature", "done");
        let done = machines.send();
        let herdr = TEST_HERDR_BIN.replace("/nonexistent/herdr".to_string());
        machines.take_in(&done, &ALL_PASSED).expect_err("no Herdr");
        assert_eq!(machines.item().status, Status::InProgress);
        assert_eq!(machines.reports(), 0);

        TEST_HERDR_BIN.set(herdr);
        machines.take_in(&done, &ALL_PASSED).expect("take in");
        machines.assert_in_review_at(&done);
        assert_eq!(machines.reports(), 1);
    }

    #[test]
    fn a_worktree_that_cannot_be_prepared_is_up_to_the_human() {
        let setup = "[worktree]\nsetup = \"echo no database; test -e $NOTES.ready\"";
        for settings in [SETTINGS, PLAIN] {
            let mut machines = Machines::new(&format!("{settings}\n{setup}"));
            commit(&machines.other, "feature", "done");
            let done = machines.send();
            let checked = settings == SETTINGS;
            let said = if checked { ALL_PASSED } else { NOTHING_CHECKED };
            let outcome = machines.take_in(&done, &said).expect("take in");

            machines.assert_in_review_at(&done);
            let notices = &outcome.review_notices;
            let [Notice::Stopped { why, .. }] = &notices[..] else {
                panic!("{notices:?}");
            };
            assert!(why.contains("could not be prepared"), "{why}");
            assert!(why.contains("no database"), "{why}");
            let reason = |machines: &Machines| {
                let (store, board, config) = (&machines.store, &machines.board, &machines.config);
                let current = auto_review::current(store, config, board).expect("query");
                current.into_values().next().and_then(|it| it.stop_cause)
            };
            assert_eq!(reason(&machines), Some(StopCause::NotPrepared));
            let turns = your_turns(&machines.store, &machines.board, &machines.config);
            assert!(turns.expect("query").contains("S-1"));

            // It still fails, which the human knows.
            let again = machines.take_in(&done, &said).expect("again");
            assert!(again.review_notices.is_empty(), "{again:?}");
            assert_eq!(reason(&machines), Some(StopCause::NotPrepared));

            fs::write(machines.dir.path().join("notes.ready"), "").expect("write");
            machines.take_in(&done, &said).expect("prepared");
            machines.assert_in_review_at(&done);
            assert_eq!(reason(&machines), None);
            assert_eq!(machines.step().is_some(), checked);
            assert_eq!(machines.reports(), 1);
        }
    }

    #[test]
    fn a_setup_command_that_changes_the_work_has_failed() {
        let settings = format!("{SETTINGS}\n[worktree]\nsetup = \"echo more >> feature\"");
        let mut machines = Machines::new(&settings);
        commit(&machines.other, "feature", "done");
        let done = machines.send();
        let outcome = machines.take_in(&done, &ALL_PASSED).expect("take in");

        assert_eq!(at(&machines.main, BRANCH), done);
        let notices = format!("{:?}", outcome.review_notices);
        assert!(notices.contains("uncommitted changes"), "{notices}");
        assert!(notices.contains("M feature"), "{notices}");
        assert_eq!(machines.step(), Some(AutoReviewStep::Stopped));
    }

    #[test]
    fn a_report_that_somebody_has_gone_on_from_changes_nothing() {
        let settings = format!("{PLAIN}\n[worktree]\nsetup = \"echo setup >> $NOTES; false\"");
        for settings in [PLAIN, &settings] {
            let mut machines = Machines::new(settings);
            commit(&machines.other, "feature", "done");
            let done = machines.send();
            machines.take_in(&done, &NOTHING_CHECKED).expect("take in");
            machines.notes();

            machines.move_to(Status::InProgress);
            let mine = commit(&machines.worktree(), "mine", "mine");
            for status in [Status::InProgress, Status::Review] {
                if machines.item().status != status {
                    machines.move_to(status);
                }
                machines.take_in(&done, &NOTHING_CHECKED).expect("again");
                assert_eq!(machines.item().status, status);
                assert_eq!(at(&machines.main, BRANCH), mine);
                assert_eq!((machines.notes().as_str(), machines.reports()), ("", 1));
            }
        }
    }

    #[test]
    fn what_cannot_be_reported_does_not_move_the_branch() {
        let mut machines = Machines::new(SETTINGS);
        let unknown = commit(&machines.other, "feature", "done");
        machines
            .take_in(&unknown, &ALL_PASSED)
            .expect_err("not here");
        assert_eq!(git(&machines.main, &["branch", "--list", BRANCH]), "");

        let done = machines.send();
        let blank = IncomingReport {
            message: "m-1",
            dispatch: &machines.dispatch,
            report: NewReport::from(" \n"),
            checks: &[],
        };
        let (store, board, config) = (&mut machines.store, &machines.board, &machines.config);
        take_in(store, board, config, "S-1", &done, blank).expect_err("no summary");
        assert_eq!(git(&machines.main, &["branch", "--list", BRANCH]), "");

        machines.take_in(&done, &ALL_PASSED).expect("take in");
        machines.run_steps();
        machines.finish_review(ReviewVerdict::Approved);
        machines.run_steps();
        commit(&machines.other, "feature", "one more thing");
        let more = machines.send();
        let refused = machines
            .take_in(&more, &message("m-2"))
            .expect_err("a Finalizer");
        let reason = refused.downcast_ref::<StoreError>();
        assert!(
            matches!(reason, Some(StoreError::BeingMerged { .. })),
            "{refused:#}"
        );
        machines.assert_in_review_at(&done);
    }

    #[test]
    fn what_was_taken_back_does_not_move_the_branch() {
        let mut machines = Machines::new(PLAIN);
        commit(&machines.other, "feature", "done");
        let done = machines.send();
        let key = ["S-1".to_string()];
        let taken_back = machines.store.take_back(machines.board.id, &key);
        taken_back.expect("take back");
        let refused = machines.take_in(&done, &message("m-1"));
        let refused = refused.expect_err("nobody waits for it");
        let reason = refused.downcast_ref::<StoreError>();
        assert!(
            matches!(reason, Some(StoreError::DispatchOver(_))),
            "{refused:#}"
        );
        assert_eq!(git(&machines.main, &["branch", "--list", BRANCH]), "");
        assert_eq!(machines.item().status, Status::Ready);
        assert_eq!(machines.reports(), 0);
    }

    #[test]
    fn only_one_process_takes_in_the_work_for_an_item() {
        let mut machines = Machines::new(PLAIN);
        commit(&machines.other, "feature", "done");
        let done = machines.send();
        let lock = format!("incoming-{}", machines.item().id);
        let held = Alive::hold(&machines.store, &lock).expect("lock");
        machines
            .take_in(&done, &NOTHING_CHECKED)
            .expect_err("taken");
        assert_eq!(machines.item().status, Status::InProgress);
        drop(held);
        machines.take_in(&done, &NOTHING_CHECKED).expect("free");
    }

    #[test]
    fn a_deleted_worktree_is_created_again_for_the_work_from_another_machine() {
        let mut machines = Machines::new(PLAIN);
        let worktree = machines.worktree();
        let main = machines.main.clone();
        git(
            &main,
            &["worktree", "add", "-q", "-b", BRANCH, path(&worktree)],
        );
        machines.record_worktree();
        fs::write(worktree.join("draft"), "wip").expect("write");
        fs::remove_dir_all(&worktree).expect("delete");
        commit(&machines.other, "feature", "done");
        let done = machines.send();

        let outcome = machines.take_in(&done, &message("m-1")).expect("take in");
        let warnings = Machines::warnings(&outcome);
        assert!(warnings.contains("uncommitted changes"), "{warnings}");
        assert!(warnings.contains("are gone"), "{warnings}");
        machines.assert_in_review_at(&done);
        assert!(worktree.is_dir());
        assert_eq!(git(&worktree, &["branch", "--show-current"]), BRANCH);
        assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), done);
        assert!(!worktree.join("draft").exists());
    }
}
