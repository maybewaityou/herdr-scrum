//! Of what kind the agent on a card is, from a real database: also once its pane is closed,
//! which leaves Herdr with nothing to say about it.

use std::path::Path;

use jiff::Timestamp;

use super::App;
use super::test_support::*;
use crate::config::Config;
use crate::domain::agent_message::ToldStatus;
use crate::domain::dispatch::{NewDispatch, StartPayload};
use crate::domain::{ReworkBy, Status};
use crate::store::{
    NewAgentLink, NewReview, NewRework, Store, connect_to_sample_hub, link_in_session,
};
use crate::test_dispatch::TestDispatch;

const PANE: &str = "w9:p1";

/// The board as a new process shows it.
fn open(dir: &Path) -> App {
    let mut store = Store::open(&dir.join("scrum.db")).expect("open the database");
    let board = store.get_or_create_board("demo", "Demo", None);
    let mut app = App::for_board(store, board.expect("board"), Config::default());
    // All frames are of the same moment, when a card has only just set out.
    app.view.animations = false;
    app.reload();
    app
}

/// Every pane has been closed.
fn close_panes(dir: &Path) {
    herdr_running(dir, r#"echo '{"result":{"agents":[]}}'"#);
}

fn agent(kind: &str) -> NewAgentLink<'_> {
    NewAgentLink {
        workspace_id: "w9",
        tab_id: None,
        pane_id: PANE,
        agent_name: "dev",
        kind,
        agent_session: None,
    }
}

/// S-1 is In Progress, and its agent of this kind is in [`PANE`].
fn board(dir: &Path, kind: &str) -> App {
    close_panes(dir);
    let mut app = open(dir);
    start(&mut app, kind);
    app
}

fn start(app: &mut App, kind: &str) {
    let board = app.board.id;
    let item = app.store.create_item(board, &sample_new_item("work"), None);
    item.expect("item");
    move_to(app, Status::Ready);
    let started = app.store.start_item(board, "S-1", agent(kind));
    started.expect("start");
}

fn move_to(app: &mut App, status: Status) {
    let moved = app.store.move_item(app.board.id, "S-1", status);
    moved.expect("move");
}

#[track_caller]
fn assert_shown(app: &mut App, text: &str) {
    app.reload();
    let screen = shown(app);
    // To the border of the column: nothing follows on this line.
    let is_there = screen.split('│').any(|part| part.trim() == text);
    assert!(is_there, "{text}: {screen}");
}

#[test]
fn a_card_in_review_names_its_agent_after_the_pane_is_closed_and_the_board_opened_again() {
    let dir = tempfile::tempdir().expect("dir");
    let mut app = board(dir.path(), "codex");
    // What was started counts, whatever is in the pane by now.
    herdr_listing(dir.path(), PANE, "working");
    assert_shown(&mut app, "⬡ codex · working");
    move_to(&mut app, Status::Review);
    drop(app);

    close_panes(dir.path());
    assert_shown(&mut open(dir.path()), "⬡ codex");
}

#[test]
fn a_card_names_the_agent_that_was_started_last() {
    let dir = tempfile::tempdir().expect("dir");
    let mut app = board(dir.path(), "codex");
    move_to(&mut app, Status::Review);
    let rework = NewRework {
        by: ReworkBy::Human,
        reason: "no tests",
        commit: None,
        unmerged_base: None,
        kind: None,
        agent_kind: None,
    };
    let board = app.board.id;
    let returned = app
        .store
        .rework_item(board, "S-1", rework, Some(agent("omp")));
    returned.expect("rework");
    assert_shown(&mut app, "Ω omp");

    move_to(&mut app, Status::Ready);
    let started = app.store.start_item(board, "S-1", agent("gemini"));
    started.expect("start");
    assert_shown(&mut app, "✦ gemini");
}

#[test]
fn an_agent_without_a_record_is_what_herdr_says() {
    let dir = tempfile::tempdir().expect("dir");
    let mut app = board(dir.path(), "codex");
    let id = app.store.get_item(app.board.id, "S-1");
    let id = id.expect("look up").expect("S-1").id;
    link_in_session(&app.store, id, None);
    herdr_listing(dir.path(), PANE, "working");
    assert_shown(&mut app, "✳ claude · working");

    // By hand, it can only be another agent.
    let linked = app
        .store
        .link_item(app.board.id, "S-1", None, Some("w9:p2"), None, None);
    linked.expect("link");
    herdr_listing(dir.path(), "w9:p2", "blocked");
    assert_shown(&mut app, "✳ claude · blocked");

    let nameless = r#"{"pane_id":"w9:p2","agent_status":"working"}"#;
    herdr_running(
        dir.path(),
        &format!(r#"echo '{{"result":{{"agents":[{nameless}]}}}}'"#),
    );
    assert_shown(&mut app, "● working");
    // Its link is about another Herdr session, where the pane is not this one.
    link_in_session(&app.store, id, Some("/sessions/other/herdr.sock"));
    herdr_listing(dir.path(), "w9:p2", "working");
    app.reload();
    assert!(!shown(&app).contains("claude"), "{}", shown(&app));
}

/// What an agent waits for is its own work, so the card and the details do not call it idle.
#[test]
fn an_agent_that_waits_for_its_own_command_is_at_work() {
    let dir = tempfile::tempdir().expect("dir");
    herdr_listing(dir.path(), PANE, "idle");
    // No process can hold a lock for a database in memory, so none counts as killed.
    let mut app = test_app();
    app.view.animations = false;
    start(&mut app, "claude");
    assert_shown(&mut app, "✳ claude · idle");

    let test = app.store.new_item_test(app.board.id, "S-1").expect("ask");
    let test = test.expect("a test");
    app.store.begin_agent_test(test).expect("begin");
    assert_shown(&mut app, "✳ claude · working");
    assert!(!shown(&app).contains("idle"), "{}", shown(&app));
    app.store.end_agent_test(test).expect("end");
    assert_shown(&mut app, "✳ claude · idle");
}

#[test]
fn a_card_names_the_reviewer_next_to_the_agent_that_did_the_work() {
    let dir = tempfile::tempdir().expect("dir");
    let mut app = board(dir.path(), "codex");
    move_to(&mut app, Status::Review);
    let review = app.store.start_review(NewReview {
        auto_review: None,
        board_id: app.board.id,
        key: "S-1",
        reviewer_agent: "review-s-1",
        agent_kind: "pi",
        instead_of: None,
        reviewer_pane: Some("w9:p9"),
        reviewer_workspace: None,
        reviewer_tab: None,
        token: "t",
        base_ref: None,
        head_ref: None,
        commit: None,
        settled: &[],
    });
    let review = review.expect("review").id;
    assert_shown(&mut app, "⬡ codex");
    assert_shown(&mut app, "π pi · reviewing");

    app.store.abandon_review(review, "enough").expect("cancel");
    assert_shown(&mut app, "⬡ codex");
    assert!(!shown(&app).contains("π pi"), "{}", shown(&app));
}

#[test]
fn an_item_at_another_machine_has_the_agent_that_it_was_dispatched_with() {
    let dir = tempfile::tempdir().expect("dir");
    close_panes(dir.path());
    let mut app = open(dir.path());
    let board = app.board.id;
    connect_to_sample_hub(&mut app.store);
    app.store.share_board(board, "b_1").expect("share");
    let item = app.store.create_item(board, &sample_new_item("work"), None);
    item.expect("item");
    move_to(&mut app, Status::Ready);

    let mut start = TestDispatch::default().start();
    start["agent"] = "codex".into();
    let start: StartPayload = serde_json::from_value(start).expect("a start");
    let new = NewDispatch {
        board_id: board,
        machine: "air",
        start: &start,
        file: None,
        replaces: None,
        turn: None,
    };
    let dispatched = app.store.in_one_transaction(|handling| {
        let dispatched = handling.dispatch(new)?;
        handling.record_dispatch(&dispatched, &start)?;
        handling.agent_has_started(&dispatched, "dev")?;
        Ok(dispatched)
    });
    let dispatched = dispatched.expect("dispatch");
    assert_shown(&mut app, "⬡ codex");
    let told = app.store.in_one_transaction(|handling| {
        handling.agent_is(&dispatched, ToldStatus::Working, Timestamp::now())
    });
    told.expect("told");
    assert_shown(&mut app, "⬡ codex · working");
}
