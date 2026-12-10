use crate::domain::{Board, Item};
use crate::herdr::Herdr;
use crate::store::{ItemFilter, SprintFilter, Store};

pub const BADGE_KEYS: [&str; 5] = [
    "scrum_key",
    "scrum_status",
    "scrum_agent",
    "scrum_points",
    "scrum_sprint",
];

pub fn refresh_board_badges(store: &Store, board: &Board) -> anyhow::Result<usize> {
    let items = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::All,
        },
    )?;
    let herdr = Herdr::new();
    let mut count = 0;

    for item in &items {
        if item.workspace_id.is_none() {
            continue;
        }
        refresh_item_badges(&herdr, item);
        count += 1;
    }

    Ok(count)
}

pub fn refresh_all_badges(store: &Store) -> anyhow::Result<usize> {
    let boards = store.list_boards()?;
    let mut count = 0;
    for board in &boards {
        count += refresh_board_badges(store, board)?;
    }
    Ok(count)
}

/// Refresh badges after a move that may have dropped the workspace/pane link.
/// The old target must be cleared explicitly, otherwise its badges linger
/// until the metadata TTL expires.
pub fn refresh_after_link_change(herdr: &Herdr, before: &Item, after: &Item) {
    if before.workspace_id != after.workspace_id || before.pane_id != after.pane_id {
        clear_item_badges(herdr, before);
    }
    refresh_item_badges(herdr, after);
}

pub fn refresh_item_badges(herdr: &Herdr, item: &Item) {
    let tokens = badge_tokens(item);
    let refs: Vec<(&str, &str)> = tokens
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();

    if let Some(workspace_id) = item.workspace_id.as_deref() {
        let _ = herdr.workspace_report_metadata(workspace_id, &refs);
    }
    if let Some(pane_id) = item.pane_id.as_deref() {
        let _ = herdr.pane_report_metadata(pane_id, &refs);
    }
}

pub fn clear_item_badges(herdr: &Herdr, item: &Item) {
    if let Some(workspace_id) = item.workspace_id.as_deref() {
        let _ = herdr.workspace_clear_metadata(workspace_id, &BADGE_KEYS);
    }
    if let Some(pane_id) = item.pane_id.as_deref() {
        let _ = herdr.pane_clear_metadata(pane_id, &BADGE_KEYS);
    }
}

fn badge_tokens(item: &Item) -> Vec<(String, String)> {
    vec![
        ("scrum_key".to_string(), item.key.clone()),
        ("scrum_status".to_string(), item.status.as_str().to_string()),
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
