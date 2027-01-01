//! The badges with which Herdr shows the items of a board on its workspaces and panes.

use crate::config::{Config, WorkspaceMode};
use crate::domain::{Board, Item, Status};
use crate::herdr::Herdr;
use crate::store::{ItemFilter, SprintFilter, Store};

use super::tips::Tips;
use super::worktree::modes_without_the_branch;

pub const BADGE_KEYS: [&str; 5] = [
    "scrum_key",
    "scrum_status",
    "scrum_agent",
    "scrum_points",
    "scrum_sprint",
];

/// `config` is that of this computer; each item gets the badges of the work that is on its
/// branch, also when the board's `workspace_mode` has changed since (see
/// [`super::worktree::mode_of_the_work`]).
pub fn refresh_board_badges(
    store: &Store,
    board: &Board,
    config: &Config,
) -> anyhow::Result<usize> {
    let items = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: false,
        },
    )?;
    let herdr = Herdr::new();
    let board = store
        .board_by_id(board.id)?
        .unwrap_or_else(|| board.clone());
    let shared_workspace = board.workspace_id.as_deref();
    let linked: Vec<Item> = items
        .iter()
        .filter(|item| {
            (item.workspace_id.is_some() || item.pane_id.is_some()) && is_here(store, item)
        })
        .cloned()
        .collect();
    let otherwise = modes_without_the_branch(store, &board, config, &linked);
    let base = config.base_branch_for(&board.slug);
    let tips = Tips::of(&board, &linked, base.as_deref());
    let mut count = 0;

    for item in &linked {
        let without = otherwise[&item.id];
        let item_mode = match &tips {
            Some(tips) => tips.mode_of_the_work(&board, item, without),
            None => without,
        };
        refresh_item_badges_in_mode(&herdr, item, item_mode);
        count += 1;
    }

    let has_shared_items = shared_workspace.is_some_and(|shared| {
        items
            .iter()
            .any(|item| item.workspace_id.as_deref() == Some(shared))
    });
    if config.workspace_mode_for(&board.slug) == WorkspaceMode::Shared || has_shared_items {
        refresh_shared_summary(&herdr, &board, &items);
    }

    Ok(count)
}

/// Refresh only the board-level summary written to the shared workspace.
/// Called after moves, blocks and unlinks so the counts stay current.
/// Does nothing unless `mode` (the configured mode, or the effective one
/// after a worktree fallback) is shared.
pub fn refresh_workspace_summary(herdr: &Herdr, store: &Store, board: &Board, mode: WorkspaceMode) {
    if mode != WorkspaceMode::Shared {
        return;
    }
    let Ok(items) = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: false,
        },
    ) else {
        return;
    };
    let board = store
        .board_by_id(board.id)
        .ok()
        .flatten()
        .unwrap_or_else(|| board.clone());
    refresh_shared_summary(herdr, &board, &items);
}

pub fn refresh_all_badges(store: &Store, config: &Config) -> anyhow::Result<usize> {
    let boards = store.list_boards()?;
    let mut count = 0;
    for board in &boards {
        count += refresh_board_badges(store, board, config)?;
    }
    Ok(count)
}

/// Whether the ids of an item are those of this Herdr session. In another one,
/// badges would end up on somebody else's pane or workspace.
fn is_here(store: &Store, item: &Item) -> bool {
    store.is_in_this_session(item.id).unwrap_or(false)
}

/// Workspace mode an item actually runs in.
///
/// A worktree start on a non-Git board falls back to the board's shared
/// workspace, and items started before a mode change keep their old target,
/// so the `configured` mode of the item (see
/// [`crate::config::Config::workspace_mode_of`]) alone is not enough: an item linked to
/// the board's shared workspace is a shared item.
pub fn item_workspace_mode(store: &Store, item: &Item, configured: WorkspaceMode) -> WorkspaceMode {
    if configured == WorkspaceMode::Shared || item.workspace_id.is_none() || !is_here(store, item) {
        return configured;
    }
    let shared = store
        .board_by_id(item.board_id)
        .ok()
        .flatten()
        .and_then(|board| board.workspace_id);
    mode_for_workspace(shared.as_deref(), item, configured)
}

fn mode_for_workspace(
    shared_workspace: Option<&str>,
    item: &Item,
    configured: WorkspaceMode,
) -> WorkspaceMode {
    match shared_workspace {
        Some(shared) if item.workspace_id.as_deref() == Some(shared) => WorkspaceMode::Shared,
        _ => configured,
    }
}

/// Refresh badges after a move that may have dropped the workspace/pane link.
/// The old target must be cleared explicitly, otherwise its badges linger
/// until the metadata TTL expires.
pub fn refresh_after_link_change(
    herdr: &Herdr,
    store: &Store,
    before: &Item,
    after: &Item,
    configured: WorkspaceMode,
) {
    if !is_here(store, before) {
        return;
    }
    let mode = item_workspace_mode(store, before, configured);

    if before.pane_id != after.pane_id {
        clear_pane_badges(herdr, before);
    }
    if mode.is_dedicated() && before.workspace_id != after.workspace_id {
        clear_workspace_badges(herdr, before);
    }
    refresh_item_badges_in_mode(herdr, after, mode);
}

pub fn refresh_item_badges(herdr: &Herdr, store: &Store, item: &Item, configured: WorkspaceMode) {
    if !is_here(store, item) {
        return;
    }
    let mode = item_workspace_mode(store, item, configured);
    refresh_item_badges_in_mode(herdr, item, mode);
}

/// For an item that is known to be in this Herdr session.
pub(super) fn refresh_item_badges_in_mode(herdr: &Herdr, item: &Item, mode: WorkspaceMode) {
    let tokens = badge_tokens(item);

    if let Some(pane_id) = item.pane_id.as_deref() {
        let _ = herdr.pane_report_metadata(pane_id, &token_refs(&tokens));
    }
    // In shared mode the workspace badge is a board summary, so individual
    // items must not overwrite it with their own state.
    if mode.is_dedicated()
        && let Some(workspace_id) = item.workspace_id.as_deref()
    {
        let _ = herdr.workspace_report_metadata(workspace_id, &token_refs(&tokens));
    }
}

pub(super) fn clear_item_badges(
    herdr: &Herdr,
    store: &Store,
    item: &Item,
    configured: WorkspaceMode,
) {
    if !is_here(store, item) {
        return;
    }
    let mode = item_workspace_mode(store, item, configured);
    clear_pane_badges(herdr, item);
    if mode.is_dedicated() {
        clear_workspace_badges(herdr, item);
    }
}

fn clear_pane_badges(herdr: &Herdr, item: &Item) {
    if let Some(pane_id) = item.pane_id.as_deref() {
        let _ = herdr.pane_clear_metadata(pane_id, &BADGE_KEYS);
    }
}

fn clear_workspace_badges(herdr: &Herdr, item: &Item) {
    if let Some(workspace_id) = item.workspace_id.as_deref() {
        let _ = herdr.workspace_clear_metadata(workspace_id, &BADGE_KEYS);
    }
}

fn refresh_shared_summary(herdr: &Herdr, board: &Board, items: &[Item]) {
    let Some(workspace_id) = board.workspace_id.as_deref() else {
        return;
    };

    let linked = items
        .iter()
        .filter(|item| item.workspace_id.is_some() || item.pane_id.is_some())
        .count();
    let working = items
        .iter()
        .filter(|item| item.column() == Status::InProgress)
        .count();
    let blocked = items
        .iter()
        .filter(|item| item.column() == Status::Blocked)
        .count();
    let review = items
        .iter()
        .filter(|item| item.column() == Status::Review)
        .count();

    let tokens = [
        ("scrum_items".to_string(), linked.to_string()),
        ("scrum_working".to_string(), working.to_string()),
        ("scrum_blocked".to_string(), blocked.to_string()),
        ("scrum_review".to_string(), review.to_string()),
    ];
    let _ = herdr.workspace_report_metadata(workspace_id, &token_refs(&tokens));
}

fn token_refs(tokens: &[(String, String)]) -> Vec<(&str, &str)> {
    tokens
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

fn badge_tokens(item: &Item) -> Vec<(String, String)> {
    vec![
        ("scrum_key".to_string(), item.key.clone()),
        (
            "scrum_status".to_string(),
            item.column().as_str().to_string(),
        ),
        (
            "scrum_agent".to_string(),
            item.agent_name.clone().unwrap_or_else(|| "-".to_string()),
        ),
        (
            "scrum_points".to_string(),
            item.points
                .map(|points| points.to_string())
                .unwrap_or_else(|| "-".to_string()),
        ),
        (
            "scrum_sprint".to_string(),
            item.sprint_id
                .map(|id| id.to_string())
                .unwrap_or_else(|| "-".to_string()),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ItemKind, NewItem};

    fn linked_item(store: &mut Store, board: &Board, workspace: &str) -> Item {
        let item = store
            .create_item(
                board.id,
                &NewItem {
                    kind: ItemKind::Task,
                    title: "linked".to_string(),
                    description: None,
                    acceptance: None,
                    priority: 3,
                    points: None,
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
        store
            .link_item(board.id, &item.key, Some(workspace), None, None, None)
            .expect("link")
    }

    #[test]
    fn items_in_the_boards_shared_workspace_are_shared_whatever_the_config_says() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        store
            .set_board_workspace(board.id, Some("w-shared"))
            .expect("claim");
        // Worktree configured, but the start fell back to the shared workspace.
        let fallback = linked_item(&mut store, &board, "w-shared");
        let dedicated = linked_item(&mut store, &board, "w-own");

        assert_eq!(
            item_workspace_mode(&store, &fallback, WorkspaceMode::Worktree),
            WorkspaceMode::Shared
        );
        assert_eq!(
            item_workspace_mode(&store, &dedicated, WorkspaceMode::Worktree),
            WorkspaceMode::Worktree
        );
        assert_eq!(
            item_workspace_mode(&store, &dedicated, WorkspaceMode::PerItem),
            WorkspaceMode::PerItem
        );
        assert_eq!(
            item_workspace_mode(&store, &dedicated, WorkspaceMode::Shared),
            WorkspaceMode::Shared
        );
    }
}
