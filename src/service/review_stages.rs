//! How an item in Review stands with its checks, its review and its merge, for the progress bar
//! on its card, its details and `item show`.

use super::auto_review::is_on;
use super::diff::is_elsewhere;
use super::dod::{PassedChecks, work_commit};
use super::worktree::mode_of_the_work_in;
use crate::config::Config;
use crate::domain::{
    Board, Item, ItemFinalize, ReviewProgress, ReviewStages, ReviewState, StageState, StopCause,
};
use crate::store::Store;

/// Only what is about this time in Review counts, as for the card and the details. Whether the
/// work is still at the commits that the stages have passed with is up to whoever asks Git.
///
/// Without a `config` the board is that of another Machine, and nobody here knows its settings.
/// The stages are then those with which somebody has begun.
pub fn review_stages(
    store: &Store,
    config: Option<&Config>,
    board: &Board,
    item: &Item,
) -> anyhow::Result<ReviewStages> {
    let finalize = store.current_finalize(item.id)?;
    Ok(ReviewStages {
        checks: checks(store, config, board, item)?,
        review: review(store, config, board, item)?,
        is_accepted: finalize.as_ref().is_some_and(ItemFinalize::is_open),
    })
}

/// How far an item is with [`review_stages`] by now, as the board shows it. `None` if it is not
/// in Review.
///
/// This asks Git for the commit that the work is at, unless that is at another Machine. Git can
/// take as long as it likes, so the TUI asks it in a thread of its own instead.
pub fn review_progress(
    store: &Store,
    config: Option<&Config>,
    board: &Board,
    item: &Item,
) -> anyhow::Result<Option<ReviewProgress>> {
    if !item.is_in_review() {
        return Ok(None);
    }
    let stages = review_stages(store, config, board, item)?;
    let dispatch = store.open_dispatch(item.id)?;
    let config = config.filter(|_| !dispatch.as_ref().is_some_and(is_elsewhere));
    let now = config.and_then(|config| {
        work_commit(board, item, mode_of_the_work_in(store, board, config, item))
    });
    Ok(Some(stages.at(now.as_deref())))
}

fn checks(
    store: &Store,
    config: Option<&Config>,
    board: &Board,
    item: &Item,
) -> anyhow::Result<Option<StageState>> {
    let round = store.current_check(item.id)?;
    // The agent has often run them before its report, and the Done gate does so without a round.
    let (there_are, passed) = match config.map(|config| config.dod_for(&board.slug)) {
        Some(dod) => {
            let passed = PassedChecks::in_last_run(store, &dod.items, item)?;
            (dod.gate_active(), passed.map(|passed| passed.commit))
        }
        None => {
            let last = store.latest_dod_check_since_rework(item.id)?;
            let there_are = round.is_some() || last.is_some();
            let last = last.unwrap_or_default();
            let commit = last.first().and_then(|result| result.commit.clone());
            let passed = commit.filter(|_| last.iter().all(|result| result.passed));
            (there_are, passed)
        }
    };
    if !there_are {
        return Ok(None);
    }
    let of_round = round.as_ref().map(StageState::from);
    Ok(Some(match (of_round, passed) {
        (Some(StageState::UnderWay), _) => StageState::UnderWay,
        (_, Some(commit)) => StageState::Passed(Some(commit)),
        // It counts for this time in Review, although nobody can say for which commit.
        (Some(StageState::Passed(None)), None) => StageState::Passed(None),
        _ => StageState::Open,
    }))
}

fn review(
    store: &Store,
    config: Option<&Config>,
    board: &Board,
    item: &Item,
) -> anyhow::Result<Option<StageState>> {
    // A cancelled one says nothing, and nobody goes on with it.
    let round = store.current_review(item.id)?;
    if let Some(round) = round.filter(|round| round.state != ReviewState::Cancelled) {
        return Ok(Some(StageState::from(&round)));
    }
    let is_automatic = match config {
        // What another Machine has dispatched to this computer is judged there.
        Some(config) => is_on(config, board) && !store.is_received(item.id)?,
        None => {
            let review = store.current_auto_review(item.id)?;
            review.is_some_and(|review| review.stop_cause != Some(StopCause::NotPrepared))
        }
    };
    Ok(is_automatic.then_some(StageState::Open))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{DodCheckResult, ReviewVerdict, Status};
    use crate::service::bundle::tests::{commit, git, identify, path};
    use crate::service::moves::tests::new_item;
    use crate::store::{
        EntryVerdicts, FirstStep, NewFinalize, NewReview, dispatched_to_mini, received_from_mac,
    };

    const CHECK: &str = "[dod]\nitems = [{ text = \"tests pass\", check = \"make test\" }]\n";
    const AUTOMATIC: &str = "[review]\nauto = true\n";

    /// S-1, which its agent has just reported, on a board with these settings.
    struct Desk {
        store: Store,
        config: Config,
        board: Board,
        key: String,
    }

    impl Desk {
        fn new(settings: &str) -> Self {
            let mut store = Store::open_in_memory().expect("store");
            let board = store.get_or_create_board("demo", "Demo", None);
            let board = board.expect("board");
            let item = store.create_item(board.id, &new_item("work"), None);
            let mut desk = Self {
                store,
                config: toml::from_str(settings).expect("config"),
                board,
                key: item.expect("item").key,
            };
            desk.move_to(Status::Ready);
            desk.move_to(Status::InProgress);
            desk.report();
            desk
        }

        fn move_to(&mut self, status: Status) {
            let moved = self.store.move_item(self.board.id, &self.key, status);
            moved.expect("move");
        }

        fn report(&mut self) {
            let (board, key) = (self.board.id, &self.key);
            let reported = self.store.report_completion(board, key, "done", None);
            reported.expect("report");
        }

        fn item(&self) -> Item {
            let item = self.store.get_item(self.board.id, &self.key);
            item.expect("look up").expect("S-1")
        }

        /// Run the checks with `item check` on this commit.
        fn check(&mut self, passed: bool, commit: Option<&str>) {
            let (board, store) = (self.board.id, &mut self.store);
            let round = store.request_check_by_hand(board, &self.key, None);
            let round = round.expect("ask for the checks");
            assert!(store.begin_check(round.id).expect("begin"));
            let result = DodCheckResult {
                text: "tests pass".to_string(),
                command: "make test".to_string(),
                passed,
                exit_code: None,
                output: String::new(),
                commit: commit.map(str::to_string),
                machine: None,
            };
            assert!(store.finish_check(&round, &[result], 0).expect("finish"));
        }

        fn ask_for_review(&mut self, commit: Option<&str>) {
            let review = NewReview {
                board_id: self.board.id,
                key: &self.key,
                reviewer_agent: "reviewer",
                agent_kind: "claude",
                instead_of: None,
                reviewer_pane: None,
                reviewer_workspace: None,
                reviewer_tab: None,
                token: "t",
                base_ref: None,
                head_ref: None,
                commit,
                auto_review: None,
                settled: &[],
            };
            self.store.start_review(review).expect("review");
        }

        fn review(&mut self, verdict: ReviewVerdict, commit: Option<&str>) {
            self.ask_for_review(commit);
            let (board, key, entries) = (self.board.id, &self.key, EntryVerdicts::default());
            let finished = self
                .store
                .finish_review(board, key, verdict, None, "t", false, entries);
            finished.expect("verdict");
        }

        fn start_merge(&mut self) {
            let finalize = NewFinalize {
                queued: None,
                board_id: self.board.id,
                key: &self.key,
                agent: "finalizer",
                pane_id: None,
                workspace_id: None,
                tab_id: None,
                token: "t",
                base_ref: Some("main"),
                head_ref: Some("scrum/demo/s-1"),
                worktree_path: None,
                source_checkout: None,
                auto_review: None,
                ahead: None,
            };
            self.store.start_finalize(finalize).expect("merge");
        }

        fn stages(&self, config: Option<&Config>) -> ReviewStages {
            let stages = review_stages(&self.store, config, &self.board, &self.item());
            stages.expect("stages")
        }

        /// Such as `1/3 review` while the work is at the commit `now`.
        fn shown(&self, now: Option<&str>) -> String {
            shown(&self.stages(Some(&self.config)), now)
        }

        /// What `item show` says, which asks Git where the work is.
        fn told(&self, config: Option<&Config>) -> Option<String> {
            let progress = review_progress(&self.store, config, &self.board, &self.item());
            Some(progress.expect("progress")?.standing().to_string())
        }
    }

    fn shown(stages: &ReviewStages, now: Option<&str>) -> String {
        let next = stages.next(now).label();
        format!("{}/{} {next}", stages.passed(now), stages.total())
    }

    #[test]
    fn a_board_has_the_stages_that_its_settings_lead_to() {
        const LAST: &str = "acceptance and merge";
        let both = format!("{CHECK}{AUTOMATIC}");
        let after_checks = format!("1/2 {LAST}");
        let after_both = format!("2/3 {LAST}");
        let nothing = format!("0/1 {LAST}");
        for commit in [Some("a"), None] {
            for (settings, [reported, checked, approved]) in [
                (both.as_str(), ["0/3 checks", "1/3 review", &after_both]),
                (CHECK, ["0/2 checks", &after_checks, &after_both]),
                (AUTOMATIC, ["0/2 review", "0/2 review", &after_checks]),
                ("", [&nothing, &nothing, &after_checks]),
                // Entries that nobody can run, and those that the board never runs.
                (
                    "[dod]\nitems = [{ text = \"documented\" }]\n",
                    [&nothing, &nothing, &after_checks],
                ),
                (
                    &format!("{CHECK}enforce = \"off\"\n"),
                    [&nothing, &nothing, &after_checks],
                ),
            ] {
                let mut desk = Desk::new(settings);
                assert_eq!(desk.shown(commit), reported, "{settings}");
                if settings.contains("check =") && !settings.contains("off") {
                    desk.check(true, commit);
                }
                assert_eq!(desk.shown(commit), checked, "{settings}");
                // Without Automatic Review the human asks for this one.
                desk.review(ReviewVerdict::Approved, commit);
                assert_eq!(desk.shown(commit), approved, "{settings}");
            }
        }
    }

    #[test]
    fn a_review_that_a_human_asks_for_is_a_stage_until_it_is_cancelled() {
        let mut desk = Desk::new(CHECK);
        desk.check(true, Some("a"));
        desk.ask_for_review(Some("a"));
        assert_eq!(desk.shown(Some("a")), "1/3 review");
        let (board, key) = (desk.board.id, desk.key.clone());
        let cancelled = desk.store.cancel_review(board, &key, None, None);
        cancelled.expect("cancel");
        assert_eq!(desk.shown(Some("a")), "1/2 acceptance and merge");
    }

    #[test]
    fn what_has_failed_is_not_done() {
        let now = Some("a");
        let mut desk = Desk::new(&format!("{CHECK}{AUTOMATIC}"));
        desk.check(false, now);
        assert_eq!(desk.shown(now), "0/3 checks");
        // The board may only warn of that, and go on.
        desk.ask_for_review(now);
        assert_eq!(desk.shown(now), "0/3 review");

        let mut desk = Desk::new(&format!("{CHECK}{AUTOMATIC}"));
        desk.check(true, now);
        desk.review(ReviewVerdict::Rejected, now);
        assert_eq!(desk.shown(now), "1/3 review");
        desk.review(ReviewVerdict::Approved, now);
        desk.start_merge();
        let failed = desk
            .store
            .fail_finalize(desk.board.id, &desk.key, "t", None);
        failed.expect("fail");
        assert_eq!(desk.shown(now), "2/3 acceptance and merge");
    }

    #[test]
    fn an_item_begins_anew_each_time_it_comes_to_review() {
        let now = Some("a");
        let mut desk = Desk::new(&format!("{CHECK}{AUTOMATIC}"));
        desk.check(true, now);
        desk.review(ReviewVerdict::Approved, now);
        assert_eq!(desk.shown(now), "2/3 acceptance and merge");
        for way in [Status::InProgress, Status::Blocked] {
            desk.move_to(way);
            desk.report();
            // Although nothing has been committed since.
            assert_eq!(desk.shown(now), "0/3 checks", "{way}");
            desk.check(true, now);
            assert_eq!(desk.shown(now), "1/3 review", "{way}");
        }
    }

    #[test]
    fn what_the_agent_has_checked_before_its_report_counts_for_that_commit() {
        let mut desk = Desk::new(CHECK);
        desk.move_to(Status::InProgress);
        desk.check(true, Some("b"));
        desk.report();
        let round = desk.store.current_check(desk.item().id);
        assert_eq!(round.expect("look up"), None);
        assert_eq!(desk.shown(Some("b")), "1/2 acceptance and merge");
        assert_eq!(desk.shown(Some("c")), "0/2 checks");

        // The board knows no commit for these, and one may have followed.
        desk.move_to(Status::InProgress);
        desk.check(true, None);
        desk.report();
        assert_eq!(desk.shown(Some("b")), "0/2 checks");
        assert_eq!(desk.shown(None), "0/2 checks");
    }

    #[test]
    fn a_new_commit_undoes_the_checks_and_the_review() {
        let mut desk = Desk::new(&format!("{CHECK}{AUTOMATIC}"));
        desk.check(true, Some("a"));
        desk.review(ReviewVerdict::Approved, Some("a"));
        assert_eq!(desk.shown(Some("a")), "2/3 acceptance and merge");
        assert_eq!(desk.shown(Some("b")), "0/3 checks");
        desk.check(true, Some("b"));
        assert_eq!(desk.shown(Some("b")), "1/3 review");
        // The settings ask for something else now, which has not run yet.
        let other = CHECK.replace("make test", "make all");
        desk.config = toml::from_str(&other).expect("config");
        assert_eq!(desk.shown(Some("b")), "0/3 checks");
    }

    #[test]
    fn the_commits_of_a_finalizer_undo_nothing() {
        let mut desk = Desk::new(&format!("{CHECK}{AUTOMATIC}"));
        desk.check(true, Some("a"));
        desk.review(ReviewVerdict::Approved, Some("a"));
        desk.start_merge();
        assert_eq!(desk.shown(Some("merged")), "2/3 acceptance and merge");
    }

    #[test]
    fn the_commit_that_counts_is_the_one_of_the_work_if_it_is_here() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        identify(repo);
        commit(repo, "base");
        let on_branch = |desk: &Desk, name: &str| {
            let branch = format!("scrum/demo/{}", desk.key.to_lowercase());
            git(repo, &["checkout", "-q", "-B", &branch]);
            commit(repo, name)
        };
        let settings = format!("workspace_mode = \"worktree\"\n{CHECK}");
        let (checked, open) = ("1/2 · next: acceptance and merge", "0/2 · next: checks");

        let mut desk = Desk::new(&settings);
        desk.board.repo_root = Some(path(repo).to_string());
        let first = on_branch(&desk, "first");
        desk.check(true, Some(&first));
        let told = |desk: &Desk| desk.told(Some(&desk.config));
        assert_eq!(told(&desk).as_deref(), Some(checked));
        on_branch(&desk, "second");
        assert_eq!(told(&desk).as_deref(), Some(open));
        // The commits here say nothing about the board of another Machine.
        assert_eq!(desk.told(None).as_deref(), Some(checked));
        desk.move_to(Status::InProgress);
        assert_eq!(told(&desk), None);

        // Nor do they about work that is still at another Machine.
        let dispatch = dispatched_to_mini(&mut desk.store, &desk.board);
        desk.key = dispatch.key;
        on_branch(&desk, "from before");
        desk.move_to(Status::Review);
        desk.check(true, Some("there"));
        assert_eq!(told(&desk).as_deref(), Some(checked));
        let reported = desk
            .store
            .in_one_transaction(|handling| handling.dispatch_reported(&dispatch.id));
        reported.expect("report");
        assert_eq!(told(&desk).as_deref(), Some(open));
    }

    #[test]
    fn an_item_from_another_machine_is_not_reviewed_here() {
        let mut desk = Desk::new(AUTOMATIC);
        desk.key = received_from_mac(&mut desk.store, &desk.board).key;
        desk.move_to(Status::Review);
        assert_eq!(desk.shown(None), "0/1 acceptance and merge");
    }

    #[test]
    fn the_board_of_another_machine_has_the_stages_that_have_begun_there() {
        let elsewhere = |desk: &Desk| shown(&desk.stages(None), None);
        let mut desk = Desk::new("");
        assert_eq!(elsewhere(&desk), "0/1 acceptance and merge");
        let first = FirstStep::Checking { commit: Some("a") };
        let item = desk.item().id;
        let begun = desk.store.start_auto_review(item, Some("a"), first);
        begun.expect("begin");
        assert_eq!(elsewhere(&desk), "0/3 checks");
        desk.check(false, Some("a"));
        assert_eq!(elsewhere(&desk), "0/3 checks");
        desk.check(true, Some("a"));
        assert_eq!(elsewhere(&desk), "1/3 review");
        desk.review(ReviewVerdict::Approved, Some("a"));
        assert_eq!(elsewhere(&desk), "2/3 acceptance and merge");
    }
}
