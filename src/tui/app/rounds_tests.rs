//! Seeing and cancelling the review or merge that goes on for an item.

use crossterm::event::{KeyCode, KeyModifiers};

use super::App;
use super::test_support::*;
use crate::domain::{
    AutoReview, FinalizeState, ItemFinalize, ItemReview, ReviewState, ReviewVerdict, Status,
};
use crate::service::{Round, cancel_review};
use crate::store::{EntryVerdicts, FirstStep, NewFinalize, NewMerge, NewReview};
use crate::tui::ui;

const REVIEWER: &str = "review-demo-s-1";
const FINALIZER: &str = "finalize-demo-s-1";

/// S-1 is in Review and selected.
fn board() -> App {
    let mut app = test_app();
    app.store
        .create_item(app.board.id, &sample_new_item("work"), None)
        .expect("item");
    for status in [Status::Ready, Status::InProgress, Status::Review] {
        app.store
            .move_item(app.board.id, "S-1", status)
            .expect("move");
    }
    load_all_items(&mut app);
    app.select_item("S-1");
    app
}

fn start_review(app: &mut App, auto_review: Option<i64>) -> ItemReview {
    app.store
        .start_review(NewReview {
            auto_review,
            board_id: app.board.id,
            key: "S-1",
            reviewer_agent: REVIEWER,
            agent_kind: "claude",
            instead_of: None,
            reviewer_pane: Some("w9:p9"),
            reviewer_workspace: None,
            reviewer_tab: None,
            token: "t",
            base_ref: None,
            head_ref: None,
            commit: None,
            settled: &[],
        })
        .expect("start review")
}

fn start_merge(app: &mut App) -> ItemFinalize {
    app.store
        .start_finalize(NewFinalize {
            queued: None,
            board_id: app.board.id,
            key: "S-1",
            agent: FINALIZER,
            pane_id: Some("w9:p9"),
            workspace_id: None,
            tab_id: None,
            token: "t",
            base_ref: None,
            head_ref: None,
            worktree_path: None,
            source_checkout: None,
            auto_review: None,
            ahead: None,
        })
        .expect("start finalize")
}

fn approve(app: &mut App) {
    let board = app.board.id;
    let approved = ReviewVerdict::Approved;
    let verdicts = EntryVerdicts::default();
    app.store
        .finish_review(board, "S-1", approved, None, "t", false, verdicts)
        .expect("approve");
}

fn press(app: &mut App, keys: &str) {
    for key in keys.chars() {
        let code = match key {
            '⏎' => KeyCode::Enter,
            '⎋' => KeyCode::Esc,
            key => KeyCode::Char(key),
        };
        app.handle_key(code, KeyModifiers::NONE);
    }
}

fn review(app: &App, id: i64) -> ReviewState {
    app.store.review_by_id(id).unwrap().expect("review").state
}

fn merge(app: &App, id: i64) -> FinalizeState {
    let round = app.store.finalize_by_id(id).unwrap();
    round.expect("finalize").state
}

fn status(app: &App) -> Status {
    let item = app.store.get_item(app.board.id, "S-1").unwrap();
    item.expect("S-1").status
}

fn events(app: &App) -> Vec<String> {
    let item = app.store.get_item(app.board.id, "S-1").unwrap();
    let events = app.store.events_for_item(item.expect("S-1").id).unwrap();
    events.into_iter().map(|event| event.kind).collect()
}

#[test]
fn a_review_is_cancelled_after_a_question() {
    let mut app = board();
    let round = start_review(&mut app, None);

    press(&mut app, "v");
    let dialog = app.view.round_dialog.as_ref().expect("dialog");
    assert!(app.view.start_form.is_none() && !dialog.confirms);
    assert_eq!(dialog.round.agent(), REVIEWER);
    press(&mut app, "c");
    assert!(app.view.round_dialog.as_ref().unwrap().confirms);
    assert_eq!(review(&app, round.id), ReviewState::Pending);
    press(&mut app, "y");

    assert!(app.view.round_dialog.is_none());
    assert_eq!(app.view.status, "S-1: review cancelled; it stays in Review");
    assert!(!app.view.status_is_error && app.reload_requested);
    assert_eq!(app.pending_select.as_deref(), Some("S-1"));
    assert_eq!(review(&app, round.id), ReviewState::Cancelled);
    assert_eq!(status(&app), Status::Review);

    // It can be reviewed again, or accepted.
    press(&mut app, "v");
    assert!(app.view.start_form.is_some(), "{}", app.view.status);
    press(&mut app, "⎋d");
    assert!(app.view.pending_done.is_some(), "{}", app.view.status);
}

#[test]
fn a_merge_is_cancelled_after_a_question() {
    let mut app = board();
    let round = start_merge(&mut app);

    press(&mut app, "d");
    let dialog = app.view.round_dialog.as_ref().expect("dialog");
    assert!(app.view.pending_done.is_none() && !dialog.confirms);
    assert_eq!(dialog.round.agent(), FINALIZER);
    press(&mut app, "cy");

    assert!(app.view.round_dialog.is_none());
    assert_eq!(app.view.status, "S-1: merge cancelled; it stays in Review");
    assert_eq!(merge(&app, round.id), FinalizeState::Cancelled);
    assert_eq!(status(&app), Status::Review);

    press(&mut app, "d");
    assert!(app.view.pending_done.is_some(), "{}", app.view.status);
    press(&mut app, "⎋v");
    assert!(app.view.start_form.is_some(), "{}", app.view.status);
}

/// `d` and `y` is how an item is accepted, so that must not cancel its merge.
#[test]
fn no_other_keys_cancel_anything() {
    for keys in [
        "y", "⏎", "Y", "n", "c⏎", "c⎋y", "cny", "cc", "cf", "c⎋⎋", "q",
    ] {
        let mut app = board();
        let round = start_merge(&mut app);
        press(&mut app, "d");
        press(&mut app, keys);
        assert_eq!(merge(&app, round.id), FinalizeState::Pending, "{keys}");
        assert!(!app.should_quit, "{keys}");
    }

    let mut app = board();
    let round = start_review(&mut app, None);
    press(&mut app, "vy⏎⎋");
    assert!(app.view.round_dialog.is_none() && !app.should_quit);
    assert_eq!(app.view.status, "S-1: the review goes on");
    assert_eq!(review(&app, round.id), ReviewState::Pending);
}

/// Neither a round that has ended nor the one that has come after it is cancelled.
#[test]
fn a_round_that_ends_while_its_dialog_is_open_is_left_alone() {
    for reloads in [false, true] {
        let mut app = board();
        let round = start_review(&mut app, None);
        press(&mut app, "vc");
        approve(&mut app);
        let next = start_review(&mut app, None);
        let before = events(&app);
        if reloads {
            app.reload();
            let dialog = app.view.round_dialog.as_ref().expect("it stays open");
            assert!(!dialog.confirms && !dialog.round.is_open());
            // It has no more keys than the one that closes it.
            press(&mut app, "cfy⏎");
            assert!(app.view.round_dialog.is_some());
            press(&mut app, "⎋");
            assert!(app.view.round_dialog.is_none());
        } else {
            press(&mut app, "y");
            assert_eq!(
                app.view.status,
                "S-1: nothing was cancelled, the review was over already (agent approved)"
            );
        }
        assert!(!app.view.status_is_error, "{}", app.view.status);
        assert!(!app.should_quit);
        assert_eq!(review(&app, round.id), ReviewState::Approved);
        assert_eq!(review(&app, next.id), ReviewState::Pending);
        assert_eq!(events(&app), before);
    }
}

#[test]
fn a_merge_that_ends_while_its_dialog_is_open_is_left_alone() {
    let mut app = board();
    let round = start_merge(&mut app);
    press(&mut app, "dc");
    app.store
        .finish_finalize(app.board.id, "S-1", "t", None, None)
        .expect("merged");

    let chinese = ui::in_chinese(|| {
        press(&mut app, "y");
        app.view.status.to_string()
    });

    assert!(chinese.contains("S-1 的合并已经结束"), "{chinese}");
    assert!(!app.view.status_is_error);
    assert_eq!(merge(&app, round.id), FinalizeState::Completed);
    assert_eq!(status(&app), Status::Done);
}

/// S-1 is accepted while S-2 is being merged. Returns the merges of both.
fn in_the_queue(app: &mut App) -> (i64, i64) {
    let board = app.board.id;
    app.store
        .create_item(board, &sample_new_item("before it"), None)
        .expect("item");
    for status in [Status::Ready, Status::InProgress, Status::Review] {
        app.store.move_item(board, "S-2", status).expect("move");
    }
    let mut accept = |key: &str| {
        let request = NewMerge {
            board_id: board,
            key,
            base_ref: Some("main"),
            head_ref: Some("scrum/demo/item"),
            worktree_path: None,
            source_checkout: None,
            accepted_commit: None,
            auto_review: None,
            chosen_agent: None,
        };
        app.store.queue_finalize(request).expect("accept").id
    };
    let (merging, queued) = (accept("S-2"), accept("S-1"));
    app.store
        .start_finalize(NewFinalize {
            queued: Some(merging),
            board_id: board,
            key: "S-2",
            agent: "finalize-demo-s-2",
            pane_id: Some("w9:p8"),
            workspace_id: None,
            tab_id: None,
            token: "t",
            base_ref: Some("main"),
            head_ref: Some("scrum/demo/item"),
            worktree_path: None,
            source_checkout: None,
            auto_review: None,
            ahead: None,
        })
        .expect("start finalize");
    load_all_items(app);
    app.select_item("S-1");
    (merging, queued)
}

#[test]
fn a_queued_item_is_taken_out_of_the_queue_after_a_question() {
    let mut app = board();
    let (merging, queued) = in_the_queue(&mut app);

    press(&mut app, "d");
    let dialog = app.view.round_dialog.as_ref().expect("dialog");
    assert!(app.view.pending_done.is_none() && dialog.round.is_queued());
    // There is nobody to go to, and nothing is cancelled without the question.
    press(&mut app, "fy⎋");
    assert!(app.view.round_dialog.is_none() && !app.should_quit);
    assert_eq!(app.view.status, "S-1: it is still accepted");
    assert_eq!(merge(&app, queued), FinalizeState::Queued);

    press(&mut app, "dcy");
    assert!(app.view.round_dialog.is_none());
    assert_eq!(
        app.view.status,
        "S-1: taken out of the queue; it stays in Review"
    );
    assert!(!app.view.status_is_error && app.reload_requested);
    assert_eq!(merge(&app, queued), FinalizeState::Cancelled);
    assert_eq!(status(&app), Status::Review);
    assert_eq!(merge(&app, merging), FinalizeState::Pending);
    let finalizing = ["finalize_queued", "finalize_cancelled"];
    let mut events = events(&app);
    events.retain(|kind| kind.starts_with("finalize_"));
    assert_eq!(events, finalizing);
}

/// The question was about the queue, and now there is a merge.
#[test]
fn a_question_about_the_queue_ends_when_it_is_the_items_turn() {
    let mut app = board();
    let (merging, queued) = in_the_queue(&mut app);
    press(&mut app, "dc");
    app.store
        .cancel_finalize_round(merging, None)
        .expect("cancel S-2");
    assert!(app.store.claim_merge(queued).expect("claim"));
    app.refresh_round_dialog();
    let dialog = app.view.round_dialog.as_ref().expect("dialog");
    assert!(dialog.confirms, "it only gets its Finalizer now");
    app.store
        .start_finalize(NewFinalize {
            queued: Some(queued),
            board_id: app.board.id,
            key: "S-1",
            agent: FINALIZER,
            pane_id: Some("w9:p9"),
            workspace_id: None,
            tab_id: None,
            token: "t",
            base_ref: None,
            head_ref: Some("scrum/demo/item"),
            worktree_path: None,
            source_checkout: None,
            auto_review: None,
            ahead: None,
        })
        .expect("start finalize");
    app.refresh_round_dialog();
    let dialog = app.view.round_dialog.as_ref().expect("dialog");
    assert!(!dialog.confirms && dialog.round.is_open());
    assert_eq!(dialog.round.agent(), FINALIZER);
    press(&mut app, "y");
    assert_eq!(merge(&app, queued), FinalizeState::Pending);
}

/// The Developer Agent has the item again once its Reviewer is done.
#[test]
fn only_a_round_that_goes_on_leads_to_its_agent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let log = dir.path().join("log");
    herdr_running(
        dir.path(),
        &format!("echo \"$*\" >> '{}'; echo '{{}}'", log.display()),
    );
    let focused = || {
        let log = std::fs::read_to_string(&log).unwrap_or_default();
        log.contains(&format!("agent focus {REVIEWER}"))
    };
    let mut app = board();
    start_review(&mut app, None);
    press(&mut app, "v");
    approve(&mut app);
    press(&mut app, "f");
    let dialog = app.view.round_dialog.as_ref().expect("it stays open");
    assert!(!dialog.round.is_open() && !focused());
    press(&mut app, "⎋");

    let round = start_review(&mut app, None);
    press(&mut app, "vf");
    assert!(app.view.round_dialog.is_none(), "it covers the status");
    assert!(focused(), "{}", app.view.status);
    assert_eq!(review(&app, round.id), ReviewState::Pending);
}

/// S-1 with a Reviewer that Automatic Review has started.
fn under_automatic_review() -> (App, ItemReview) {
    let mut app = board();
    let item = app.store.get_item(app.board.id, "S-1").unwrap();
    let id = item.expect("S-1").id;
    let started = app.store.start_auto_review(id, None, FirstStep::Asking);
    let review = start_review(&mut app, Some(started.expect("automatic review").id));
    (app, review)
}

fn automatic(app: &App, round: &ItemReview) -> Option<AutoReview> {
    app.store.current_auto_review(round.item_id).unwrap()
}

/// All that others can see of a cancelled review.
fn left_behind(app: &App, round: &ItemReview) -> impl PartialEq + std::fmt::Debug {
    let review = app.store.review_by_id(round.id).unwrap().expect("review");
    let automatic = automatic(app, round).map(|it| it.step);
    let by_human = app.store.events_by_human(app.board.id).unwrap().len();
    (
        (review.state, review.note),
        automatic,
        events(app),
        by_human,
        status(app),
    )
}

#[test]
fn an_automatic_review_ends_as_it_does_on_the_command_line() {
    let (mut by_key, round) = under_automatic_review();
    assert!(automatic(&by_key, &round).is_some());
    press(&mut by_key, "vcy");

    let (mut by_command, other) = under_automatic_review();
    let (board, config) = (by_command.board.clone(), by_command.config.clone());
    cancel_review(&mut by_command.store, &board, &config, "S-1", None, None).expect("cancel");

    assert_eq!(automatic(&by_key, &round), None, "it is up to the human");
    let expected = left_behind(&by_command, &other);
    assert!(left_behind(&by_key, &round) == expected, "{expected:?}");
}

#[test]
fn whoever_is_in_the_way_can_be_seen_with_the_key_that_is_named() {
    let mut app = board();
    start_merge(&mut app);
    let english = "S-1 is being merged by finalize-demo-s-1; wait for the result, \
                   or press d to cancel the merge";
    for key in ["v", "w"] {
        app.view.clear_status();
        press(&mut app, key);
        assert!(app.view.start_form.is_none() && app.view.rework_form.is_none());
        assert_eq!(app.view.status, english, "{key}");
        assert!(app.view.status_is_error);
        app.view.clear_status();
        ui::in_chinese(|| press(&mut app, key));
        assert_eq!(
            app.view.status,
            "S-1 正由收尾 Agent finalize-demo-s-1 合并；请等待结果，或按 d 取消合并"
        );
    }
    press(&mut app, "d");
    let dialog = app.view.round_dialog.as_ref().expect("dialog");
    assert!(matches!(dialog.round, Round::Merge(_)));
}
