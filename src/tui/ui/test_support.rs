//! Fixtures shared by the store tests.

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::text::Line;

use crate::domain::ItemKind;
use crate::domain::{
    AutoReview, AutoReviewStep, EntryVerdict, FinalizeState, Item, ItemFinalize, ItemReview,
    ReviewState, Sprint, SprintState, Status,
};
use crate::tui::app::BoardView;

pub(super) fn sample_view() -> BoardView {
    let item = Item {
        id: 1,
        board_id: 1,
        key: "S-1".to_string(),
        kind: ItemKind::Task,
        title: "render the board".to_string(),
        description: Some("M1 read-only board".to_string()),
        acceptance: None,
        status: Status::Ready,
        priority: 2,
        points: Some(3),
        sprint_id: None,
        workspace_id: None,
        pane_id: None,
        tab_id: None,
        agent_name: Some("claude".to_string()),
        blocked_by: None,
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

    BoardView {
        board_name: "demo".to_string(),
        items: vec![item],
        status: "1 items".to_string(),
        herdr_version: "herdr 0.9.5".to_string(),
        ..BoardView::default()
    }
}

pub(super) fn auto_review(item_id: i64, step: AutoReviewStep) -> AutoReview {
    AutoReview {
        id: 1,
        item_id,
        step,
        requested_at: "2026-12-26T00:00:00Z".to_string(),
        commit: None,
        review_id: None,
        reason: None,
        stop_cause: None,
        note: None,
        opened_at: None,
        workspace_id: None,
        tab_id: Some("w9:t1".to_string()),
    }
}

pub(super) fn finished_review(state: ReviewState) -> ItemReview {
    ItemReview {
        id: 1,
        item_id: 1,
        reviewer_agent: "reviewer".to_string(),
        reviewer_pane: None,
        reviewer_workspace: None,
        reviewer_tab: None,
        token: String::new(),
        base_ref: None,
        head_ref: None,
        requested_at: "2026-12-10T00:00:00Z".to_string(),
        state,
        note: Some("missing tests".to_string()),
        finished_at: Some("2026-12-10T00:05:00Z".to_string()),
        dod: Vec::new(),
        criteria: Vec::new(),
    }
}

/// A review that found the first of two criteria met and the second one not.
pub(super) fn judged_review() -> ItemReview {
    let verdict = |text: &str, met: bool, note: Option<&str>| EntryVerdict {
        text: text.to_string(),
        met,
        note: note.map(str::to_string),
    };
    ItemReview {
        criteria: vec![
            verdict("are retried", true, None),
            verdict("are logged", false, Some("no size")),
        ],
        ..finished_review(ReviewState::Rejected)
    }
}

pub(super) fn card_text(lines: &[Line<'static>]) -> String {
    lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .map(|span| span.content.as_ref())
        .collect::<Vec<_>>()
        .join("")
}

pub(super) fn pending_finalize(item_id: i64) -> ItemFinalize {
    ItemFinalize {
        id: 1,
        item_id,
        agent: "finalize-s-1".to_string(),
        pane_id: None,
        workspace_id: None,
        tab_id: None,
        token: String::new(),
        base_ref: None,
        head_ref: None,
        worktree_path: None,
        source_checkout: None,
        requested_at: "2026-12-10T00:00:00Z".to_string(),
        state: FinalizeState::Pending,
        note: None,
        finished_at: None,
        merge_commit: None,
    }
}

/// X coordinate of `needle` in the rendered buffer, found by scanning rows.
pub(super) fn text_x(terminal: &Terminal<TestBackend>, needle: &str) -> u16 {
    let buffer = terminal.backend().buffer();
    let width = buffer.area.width as usize;
    for row in buffer.content().chunks(width) {
        let text: String = row.iter().map(|cell| cell.symbol()).collect();
        if let Some(byte_index) = text.find(needle) {
            return text[..byte_index].chars().count() as u16;
        }
    }
    panic!("{needle} was not rendered");
}

/// Whether `needle` appears in any buffer row in `[start_row, end_row)`.
pub(super) fn text_in_rows(
    terminal: &Terminal<TestBackend>,
    needle: &str,
    start_row: u16,
    end_row: u16,
) -> bool {
    let buffer = terminal.backend().buffer();
    let width = buffer.area.width as usize;
    buffer
        .content()
        .chunks(width)
        .enumerate()
        .filter(|(row, _)| {
            let row = *row as u16;
            (start_row..end_row).contains(&row)
        })
        .any(|(_, cells)| {
            let text: String = cells.iter().map(|cell| cell.symbol()).collect();
            text.contains(needle)
        })
}

pub(super) fn burndown_sprint() -> Sprint {
    Sprint {
        id: 1,
        board_id: 1,
        name: "sprint-1".to_string(),
        goal: None,
        starts_on: "2026-12-01".to_string(),
        ends_on: "2026-12-14".to_string(),
        state: SprintState::Active,
        velocity_points: None,
        created_at: "2026-12-01T00:00:00Z".to_string(),
        closed_at: None,
        requirements_path: None,
        capacity_points: Some(20),
        committed_points: None,
        goal_met: None,
        goal_note: None,
        goal_progress: None,
        cancel_reason: None,
        scope_added_points: None,
        scope_removed_points: None,
        review_held_at: None,
        retro_held_at: None,
    }
}
