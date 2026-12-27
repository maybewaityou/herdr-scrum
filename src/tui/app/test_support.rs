//! Fixtures shared by the store tests.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{self};
use std::time::Instant;

use super::App;
use super::view::{BoardColumn, BoardView};
use crate::config::{Config, TEST_HERDR_BIN};
use crate::domain::{Item, ItemEvent, ItemKind, NewItem, Status};
use crate::herdr::Herdr;
use crate::service::{EditedText, StartOutcome};
use crate::store::{ItemFilter, SprintFilter, Store};
use crate::test_script::write_script;

pub(super) fn status_columns(statuses: &[Status]) -> Vec<BoardColumn> {
    statuses.iter().copied().map(BoardColumn::Status).collect()
}

pub(in crate::tui) fn test_app() -> App {
    let mut store = Store::open_in_memory().expect("in-memory store");
    let board = store
        .get_or_create_board("demo", "Demo", None)
        .expect("board");
    let (start_tx, start_rx) = mpsc::channel();
    let (planner_tx, planner_rx) = mpsc::channel();
    App {
        view: BoardView {
            board_name: board.name.clone(),
            ..BoardView::default()
        },
        store,
        board,
        config: Config::default(),
        config_path: None,
        should_quit: false,
        reload_requested: false,
        edit_requested: None,
        long_text_request: None,
        pending_select: None,
        last_move: None,
        starting: HashMap::new(),
        start_tx,
        start_rx,
        planner_tx,
        planner_rx,
        waiting_reports: Vec::new(),
        start_report: Default::default(),
        rework_drafts: HashMap::new(),
        prompt_drafts: HashMap::new(),
        retro_work: HashMap::new(),
        detail_stamp: None,
        last_refresh: Instant::now(),
        data_version: None,
        running_build: None,
    }
}

/// A Herdr whose only agent, in `pane`, has this status. The current thread uses
/// it from now on.
pub(super) fn herdr_listing(dir: &Path, pane: &str, status: &str) -> Herdr {
    let list = serde_json::json!({ "result": { "agents": [{
        "agent": "claude", "name": "dev", "pane_id": pane, "agent_status": status,
    }]}});
    herdr_running(dir, &format!("echo '{list}'"))
}

/// A Herdr that runs `script` for every call. The current thread uses it from now
/// on.
pub(super) fn herdr_running(dir: &Path, script: &str) -> Herdr {
    let path = dir.join("herdr");
    write_script(&path, format!("#!/bin/sh\n{script}\n"));
    TEST_HERDR_BIN.set(path.to_string_lossy().into_owned());
    Herdr::new()
}

pub(super) fn blocked_view() -> BoardView {
    let item = Item {
        id: 7,
        board_id: 1,
        key: "S-7".to_string(),
        kind: ItemKind::Task,
        title: "block me".to_string(),
        description: Some("a description".to_string()),
        acceptance: None,
        status: Status::Blocked,
        priority: 2,
        points: Some(3),
        sprint_id: None,
        workspace_id: None,
        pane_id: None,
        tab_id: None,
        agent_name: None,
        blocked_by: Some(crate::domain::BlockedBy::Human),
        labels: vec!["tui".to_string()],
        external_ref: None,
        created_at: "2026-12-10T00:00:00Z".to_string(),
        updated_at: "2026-12-10T00:00:00Z".to_string(),
        completed_at: None,
        archived_at: None,
        rank: 0,
        parent_id: None,
        due_on: None,
        estimate_minutes: None,
        spent_minutes: None,
        awaiting_agent_work: false,
        base_branch: None,
        goal_item: false,
    };

    let events = vec![
        ItemEvent {
            id: 1,
            item_id: 7,
            at: "2026-12-10T00:00:00Z".to_string(),
            kind: "created".to_string(),
            from_status: None,
            to_status: Some(Status::Backlog),
            // Created events duplicate the title, so they are hidden.
            note: Some("block me".to_string()),
        },
        ItemEvent {
            id: 2,
            item_id: 7,
            at: "2026-12-10T00:01:00Z".to_string(),
            kind: "blocked".to_string(),
            from_status: Some(Status::InProgress),
            to_status: Some(Status::Blocked),
            note: Some("need API key".to_string()),
        },
    ];

    let mut events_by_item = HashMap::new();
    events_by_item.insert(7, events);

    BoardView {
        selected_col: 3, // Blocked
        items: vec![item],
        events: events_by_item,
        ..BoardView::default()
    }
}

pub(super) fn detail_test_item(app: &mut App) -> Item {
    app.store
        .create_item(
            app.board.id,
            &NewItem {
                kind: ItemKind::Task,
                title: "review me".to_string(),
                description: None,
                acceptance: None,
                priority: 3,
                points: None,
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
            },
            None,
        )
        .expect("item")
}

pub(super) fn sample_new_item(title: &str) -> NewItem {
    NewItem {
        kind: ItemKind::Task,
        title: title.to_string(),
        description: None,
        acceptance: None,
        priority: 3,
        points: Some(3),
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
    }
}

/// What an editor that did not fail leaves.
pub(super) fn edited(text: &str) -> EditedText {
    EditedText {
        text: text.to_string(),
        failure: None,
    }
}

pub(super) fn load_all_items(app: &mut App) {
    app.view.items = app
        .store
        .list_items(
            app.board.id,
            ItemFilter {
                status: None,
                sprint: SprintFilter::All,
                include_archived: false,
            },
        )
        .expect("items");
}

pub(super) fn outcome(key: &str) -> StartOutcome {
    StartOutcome {
        key: key.to_string(),
        workspace_id: Some("w9".to_string()),
        tab_id: Some("w9:t2".to_string()),
        pane_id: Some("w9:p1".to_string()),
        agent_name: "scrum-s-1".to_string(),
        workspace_label: "demo · scrum".to_string(),
        tab_label: "[S-1] task".to_string(),
        workspace_mode: "shared".to_string(),
        branch: None,
        base_branch: None,
        worktree_path: None,
        setup: None,
        prompt: "do the work".to_string(),
        agent_args: Vec::new(),
        dry_run: false,
        prompt_error: None,
        warning: None,
        left_open: Default::default(),
    }
}
