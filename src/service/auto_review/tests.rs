//! Tests for the settle grace of a Reviewer in Automatic Review.

use super::*;
use crate::domain::{AgentStatus, ItemKind, NewItem, Status};
use crate::herdr::Herdr;
use crate::store::{AgentStateUpdate, NewReview, NextStep};

const PANE: &str = "w10:p1";
const REVIEWER: &str = "review-demo-s-1";

/// S-1 in Review, whose Automatic Review waits for a Reviewer at rest.
struct Reviewing {
    store: Store,
    board: Board,
    config: Config,
    item: Item,
    opened: Timestamp,
}

impl Reviewing {
    fn new() -> Self {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let mut config = Config::default();
        config.review.auto = Some(true);
        let new = NewItem {
            kind: ItemKind::Task,
            title: "review me".to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: Some(1),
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
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            store.move_item(board.id, &item.key, status).expect("move");
        }
        let auto = store
            .start_auto_review(item.id, None, FirstStep::Asking)
            .expect("automatic review");
        store
            .start_review(NewReview {
                auto_review: Some(auto.id),
                board_id: board.id,
                key: &item.key,
                reviewer_agent: REVIEWER,
                agent_kind: "claude",
                instead_of: None,
                reviewer_pane: Some(PANE),
                reviewer_workspace: None,
                reviewer_tab: None,
                token: "token",
                base_ref: None,
                head_ref: None,
                commit: None,
                settled: &[],
            })
            .expect("review round");
        store
            .step_auto_review(&auto, NextStep::Reviewing { commit: None }, true)
            .expect("start reviewing");
        let review = store
            .current_auto_review(item.id)
            .expect("look up")
            .expect("automatic review");
        assert_eq!(review.step, AutoReviewStep::Reviewing);
        let opened = review
            .opened_at
            .as_deref()
            .expect("opened at")
            .parse::<Timestamp>()
            .expect("time");
        Self {
            store,
            board,
            config,
            item,
            opened,
        }
    }

    fn agents(&self, status: AgentStatus) -> Vec<AgentStateUpdate> {
        vec![AgentStateUpdate {
            pane_id: Some(PANE.to_string()),
            agent_name: Some(REVIEWER.to_string()),
            status,
        }]
    }

    fn step(&self) -> AutoReviewStep {
        self.store
            .current_auto_review(self.item.id)
            .expect("look up")
            .expect("automatic review")
            .step
    }
}

/// The test sets the times, so no grace has to pass.
#[test]
fn grace_ending_between_the_judgment_and_the_wait_is_looked_at_again_at_once() {
    let mut case = Reviewing::new();
    let agents = case.agents(AgentStatus::Done);
    let herdr = Herdr::new();
    let deadline = case.opened + review_settle_grace();
    let before = deadline - SignedDuration::from_secs(1);
    let after = deadline + SignedDuration::from_secs(1);

    // The first look is still inside the grace: nothing is decided yet, and the wait is
    // the time that is left.
    let progress = advance_at(
        &mut case.store,
        &herdr,
        &case.board,
        &case.config,
        &agents,
        before,
    )
    .expect("advance");
    assert!(progress.notices.is_empty(), "{:?}", progress.notices);
    assert_eq!(case.step(), AutoReviewStep::Reviewing);
    let wait = reviewer_settles_in(
        &case.store,
        &case.config,
        &case.board,
        PANE,
        &agents,
        before,
    )
    .expect("settle time");
    assert_eq!(
        wait.and_then(|wait| wait.wait()),
        Some(SignedDuration::from_secs(1))
    );

    // The grace ends before the wait is worked out: it must look again at once, not stop
    // looking until the next sync.
    let wait = reviewer_settles_in(&case.store, &case.config, &case.board, PANE, &agents, after)
        .expect("settle time");
    assert_eq!(
        wait.and_then(|wait| wait.wait()),
        Some(SignedDuration::ZERO)
    );

    // That next look decides, and tells the human.
    let progress = advance_at(
        &mut case.store,
        &herdr,
        &case.board,
        &case.config,
        &agents,
        after,
    )
    .expect("advance again");
    let [Notice::Stopped { key, why }] = progress.notices.as_slice() else {
        panic!(
            "expected one notice that it stopped, got {:?}",
            progress.notices
        );
    };
    assert_eq!(key, &case.item.key);
    assert_eq!(why, "review-demo-s-1 ended without a verdict");
}

/// Once the Reviewer has really stopped and the board has acted on it, there is nothing left
/// to look at.
#[test]
fn a_review_that_has_stopped_does_not_look_again() {
    let mut case = Reviewing::new();
    let agents = case.agents(AgentStatus::Idle);
    let herdr = Herdr::new();
    let after = case.opened + review_settle_grace() + SignedDuration::from_secs(1);

    let progress = advance_at(
        &mut case.store,
        &herdr,
        &case.board,
        &case.config,
        &agents,
        after,
    )
    .expect("advance");
    assert!(
        matches!(progress.notices.as_slice(), [Notice::Stopped { .. }]),
        "{:?}",
        progress.notices
    );
    assert_eq!(case.step(), AutoReviewStep::Stopped);

    for later in [after, after + SignedDuration::from_secs(60)] {
        let wait =
            reviewer_settles_in(&case.store, &case.config, &case.board, PANE, &agents, later)
                .expect("settle time");
        assert_eq!(wait, None, "a stopped review must not be looked at again");
    }
}

/// A Reviewer that was started before the process died was recorded as a round; the next sync
/// goes on with it instead of taking the step for interrupted.
#[test]
fn a_reviewer_started_before_the_step_was_recorded_is_waited_for() {
    use crate::domain::ReviewState;

    let dir = tempfile::tempdir().expect("tempdir");
    let mut store = Store::open(&dir.path().join("scrum.db")).expect("store");
    let board = store
        .get_or_create_board("demo", "Demo", None)
        .expect("board");
    let mut config = Config::default();
    config.review.auto = Some(true);
    let new = NewItem {
        kind: ItemKind::Task,
        title: "review me".to_string(),
        description: None,
        acceptance: None,
        priority: 3,
        points: Some(1),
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
    for status in [Status::Ready, Status::InProgress, Status::Review] {
        store.move_item(board.id, &item.key, status).expect("move");
    }
    let auto = store
        .start_auto_review(item.id, Some("abc"), FirstStep::Asking)
        .expect("automatic review");
    let claimed = store
        .current_auto_review(item.id)
        .expect("look up")
        .expect("automatic review");
    assert!(store.claim_auto_review(&claimed).expect("claim"));
    // The process records the Reviewer and then dies before it says that it is reviewing.
    let round = store
        .start_review(NewReview {
            auto_review: Some(auto.id),
            board_id: board.id,
            key: &item.key,
            reviewer_agent: REVIEWER,
            agent_kind: "claude",
            instead_of: None,
            reviewer_pane: Some(PANE),
            reviewer_workspace: None,
            reviewer_tab: None,
            token: "token",
            base_ref: None,
            head_ref: None,
            commit: Some("abc"),
            settled: &[],
        })
        .expect("review round");
    let lock = store
        .path()
        .expect("a file")
        .with_extension(format!("auto-{}.lock", auto.id));
    std::fs::write(&lock, "").expect("the lock that a killed process leaves");

    let progress = advance_at(
        &mut store,
        &Herdr::new(),
        &board,
        &config,
        &[],
        Timestamp::now(),
    )
    .expect("advance");
    let now = store
        .current_auto_review(item.id)
        .expect("look up")
        .expect("automatic review");
    assert_eq!(now.step, AutoReviewStep::Reviewing, "{now:?}");
    assert_eq!(now.commit.as_deref(), Some("abc"));
    assert_eq!(
        store.review_by_id(round.id).unwrap().unwrap().state,
        ReviewState::Pending
    );
    assert!(progress.notices.is_empty(), "{:?}", progress.notices);
}

/// A report that an agent sends while the Finalizer of an accepted item is at work is only a
/// correction of the report; it does not start another Automatic Review next to the merge.
#[test]
fn a_report_while_a_finalizer_is_at_work_does_not_start_an_automatic_review() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut store = Store::open_in_memory().expect("store");
    let board = store
        .get_or_create_board("demo", "Demo", Some(dir.path()))
        .expect("board");
    let mut config = Config::default();
    config.review.auto = Some(true);
    let item = store
        .create_item(
            board.id,
            &NewItem {
                kind: ItemKind::Task,
                title: "being merged".to_string(),
                description: None,
                acceptance: None,
                priority: 3,
                points: Some(1),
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
            },
            None,
        )
        .expect("item");
    for status in [Status::Ready, Status::InProgress, Status::Review] {
        store.move_item(board.id, &item.key, status).expect("move");
    }
    store
        .start_finalize(crate::store::NewFinalize {
            queued: None,
            board_id: board.id,
            key: &item.key,
            agent: "finalize-demo-s-1",
            pane_id: None,
            workspace_id: None,
            tab_id: None,
            token: "finalize-token",
            base_ref: Some("main"),
            head_ref: Some("scrum/demo/s-1"),
            worktree_path: None,
            source_checkout: None,
            auto_review: None,
            ahead: None,
        })
        .expect("finalize");
    let item = store.get_item(board.id, &item.key).unwrap().unwrap();

    let notice = request(&mut store, &board, &config, &item).expect("report");
    assert!(notice.is_none(), "{notice:?}");
    let review = store.current_auto_review(item.id).expect("look up");
    assert!(review.is_none(), "{review:?}");
}

/// The Reviewer records its verdict and the process is killed before it can go on with it;
/// the next sync finds the verdict and goes on.
#[test]
fn a_verdict_recorded_before_the_process_was_killed_still_counts() {
    let mut case = Reviewing::new();
    let agents = case.agents(AgentStatus::Idle);
    let after = case.opened + review_settle_grace() + SignedDuration::from_secs(1);
    advance_at(
        &mut case.store,
        &Herdr::new(),
        &case.board,
        &case.config,
        &agents,
        after,
    )
    .expect("advance");
    assert_eq!(case.step(), AutoReviewStep::Stopped);

    let round = case
        .store
        .current_review(case.item.id)
        .expect("look up")
        .expect("review round");
    case.store
        .finish_review(
            case.board.id,
            &case.item.key,
            crate::domain::ReviewVerdict::Approved,
            Some("fine"),
            &round.token,
            false,
            crate::store::EntryVerdicts::default(),
        )
        .expect("verdict");

    // Nobody ran what follows from the verdict, as the process was killed.
    advance_at(
        &mut case.store,
        &Herdr::new(),
        &case.board,
        &case.config,
        &agents,
        after + SignedDuration::from_secs(1),
    )
    .expect("advance again");
    let now = case
        .store
        .current_auto_review(case.item.id)
        .expect("look up")
        .expect("automatic review");
    assert_eq!(now.step, AutoReviewStep::Approved, "{now:?}");
}
