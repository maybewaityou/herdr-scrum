//! Tests for the settle grace of a Reviewer in Automatic Review, and for what is left of a
//! process that was killed while it started one.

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
        let mut case = Self::asking(Store::open_in_memory().expect("store"));
        let auto = case.review();
        case.start_reviewer(&auto);
        let store = &mut case.store;
        store
            .step_auto_review(&auto, NextStep::Reviewing { commit: None }, true)
            .expect("start reviewing");
        let review = case.review();
        assert_eq!(review.step, AutoReviewStep::Reviewing);
        let opened = review.opened_at.as_deref().expect("opened at");
        case.opened = opened.parse::<Timestamp>().expect("time");
        case
    }

    /// The same before it has a Reviewer.
    fn asking(mut store: Store) -> Self {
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
        store
            .start_auto_review(item.id, None, FirstStep::Asking)
            .expect("automatic review");
        Self {
            store,
            board,
            config,
            item,
            opened: Timestamp::now(),
        }
    }

    fn start_reviewer(&mut self, auto: &AutoReview) {
        self.store
            .start_review(NewReview {
                auto_review: Some(auto.id),
                board_id: self.board.id,
                key: &self.item.key,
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
    }

    fn agents(&self, status: AgentStatus) -> Vec<AgentStateUpdate> {
        vec![AgentStateUpdate {
            pane_id: Some(PANE.to_string()),
            agent_name: Some(REVIEWER.to_string()),
            status,
        }]
    }

    fn review(&self) -> AutoReview {
        let review = self.store.current_auto_review(self.item.id);
        review.expect("look up").expect("automatic review")
    }

    fn step(&self) -> AutoReviewStep {
        self.review().step
    }
}

/// Without readable settings Automatic Review waits, and does not stop the round or start
/// anything from the previous settings.
#[test]
fn automatic_review_does_nothing_without_readable_settings() {
    let mut case = Reviewing::new();
    case.config.settings_unreadable = true;
    let agents = case.agents(AgentStatus::Done);
    let herdr = Herdr::new();
    let now = case.opened + review_settle_grace() + SignedDuration::from_secs(1);
    let progress = advance_at(
        &mut case.store,
        &herdr,
        &case.board,
        &case.config,
        &agents,
        now,
    )
    .expect("advance");
    assert!(progress.notices.is_empty(), "{:?}", progress.notices);
    assert_eq!(case.step(), AutoReviewStep::Reviewing);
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

/// A Reviewer that was there before another one was to be asked is not that other one. A process
/// that lives sees to all of that itself.
#[test]
fn only_the_reviewer_of_a_process_that_was_killed_is_taken_up() {
    for (is_alive, is_over, expected) in [
        (false, false, AutoReviewStep::Reviewing),
        (false, true, AutoReviewStep::Stopped),
        (true, false, AutoReviewStep::Asking),
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Store::open(&dir.path().join("scrum.db")).expect("store");
        let mut case = Reviewing::asking(store);
        let claimed = case.store.claim_auto_review(&case.review());
        assert!(claimed.expect("claim"));
        let auto = case.review();
        let lock = lock_name(auto.id);
        // The system releases the lock of a process that is killed, and the file stays.
        let held = Alive::hold(&case.store, &lock).expect("lock");
        let held = match is_alive {
            true => Some(held),
            false => {
                drop(held);
                let file = dir.path().join(format!("scrum.{lock}.lock"));
                std::fs::write(file, "").expect("leave the file");
                None
            }
        };
        case.start_reviewer(&auto);
        if is_over {
            let (board, key) = (case.board.id, &case.item.key);
            let cancelled = case.store.cancel_review(board, key, None, None);
            cancelled.expect("cancel");
        }

        let agents = case.agents(AgentStatus::Working);
        let herdr = Herdr::new();
        let (store, board) = (&mut case.store, &case.board);
        let now = Timestamp::now();
        advance_at(store, &herdr, board, &case.config, &agents, now).expect("advance");
        assert_eq!(case.step(), expected, "alive: {is_alive}, over: {is_over}");
        drop(held);
    }
}
