//! Archiving and restoring items one by one, with the tabs and badges that go with them.

use crate::config::WorkspaceMode;
use crate::domain::{Board, Item};
use crate::herdr::Herdr;
use crate::store::{Store, StoreError};

use super::badges::refresh_workspace_summary;
use super::release::{LeftOpen, release_item};

/// Which way a batch of keys goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveAction {
    /// Archive every item. An item that is archived already stays so.
    Archive,
    /// Restore every item. An item that is not archived stays so.
    Restore,
    /// Restore archived items and archive the others, as `A` on the board does.
    Toggle,
}

/// What became of one item of a batch.
#[derive(Debug)]
pub enum ArchiveResult {
    /// The item is archived now, with its link to a tab or agent cleared.
    Archived { item: Item },
    /// The item is visible again; `from_closed_sprint` says whether it came back to the
    /// backlog instead of the closed sprint it was archived in.
    Restored {
        item: Item,
        from_closed_sprint: bool,
    },
    /// Why an item stayed as it was. The other items of the batch are not affected.
    Failed {
        key: String,
        restoring: bool,
        error: StoreError,
    },
}

/// What a batch of archive or restore came to.
#[derive(Debug)]
pub struct ArchiveOutcome {
    pub results: Vec<ArchiveResult>,
    /// The items whose tabs stay open in another Herdr session.
    pub left_open: LeftOpen,
}

/// Archive or restore each of `keys`, one by one, so that one that fails does not stop
/// the others.
///
/// An archived item releases its managed tab, then clears the link to it, and the board's
/// badges are refreshed at the end, also when some item failed.
pub fn archive_items(
    herdr: &Herdr,
    store: &mut Store,
    board: &Board,
    keys: &[String],
    action: ArchiveAction,
    configured: WorkspaceMode,
) -> ArchiveOutcome {
    let mut results = Vec::with_capacity(keys.len());
    let mut left_open = LeftOpen::default();
    for key in keys {
        let before = match store.get_item(board.id, key) {
            Ok(Some(item)) => item,
            Ok(None) => {
                results.push(ArchiveResult::Failed {
                    key: key.clone(),
                    restoring: action == ArchiveAction::Restore,
                    error: StoreError::ItemNotFound(key.clone()),
                });
                continue;
            }
            Err(error) => {
                results.push(ArchiveResult::Failed {
                    key: key.clone(),
                    restoring: action == ArchiveAction::Restore,
                    error,
                });
                continue;
            }
        };
        let restore = match action {
            ArchiveAction::Archive => false,
            ArchiveAction::Restore => true,
            ArchiveAction::Toggle => before.archived_at.is_some(),
        };
        if restore {
            match store.unarchive_item(board.id, key) {
                Ok(item) => {
                    // In-flight work from a closed sprint is carried over to the
                    // backlog on restore; say so, because it will not reappear where
                    // it was archived.
                    let from_closed_sprint = item.sprint_id != before.sprint_id;
                    results.push(ArchiveResult::Restored {
                        item,
                        from_closed_sprint,
                    });
                }
                Err(error) => results.push(ArchiveResult::Failed {
                    key: key.clone(),
                    restoring: true,
                    error,
                }),
            }
            continue;
        }
        match store.archive_item(board.id, key) {
            Ok(mut item) => {
                let mode = configured.for_item(&before);
                release_item(herdr, store, &before, mode, &mut left_open);
                if has_links(&item) {
                    // Best effort, as on the board: the item is archived already.
                    if let Ok(unlinked) = store.unlink_item(board.id, &item.key) {
                        item = unlinked;
                    }
                }
                results.push(ArchiveResult::Archived { item });
            }
            Err(error) => results.push(ArchiveResult::Failed {
                key: key.clone(),
                restoring: false,
                error,
            }),
        }
    }
    refresh_workspace_summary(herdr, store, board, configured);
    ArchiveOutcome { results, left_open }
}

fn has_links(item: &Item) -> bool {
    item.workspace_id.is_some()
        || item.tab_id.is_some()
        || item.pane_id.is_some()
        || item.agent_name.is_some()
}
