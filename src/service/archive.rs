//! Archiving and restoring items one by one, with the tabs and badges that go with them.

use crate::config::Config;
use crate::domain::{Board, Item};
use crate::herdr::Herdr;
use crate::store::{Store, StoreError};

use super::badges::refresh_workspace_summary;
use super::release::{LeftOpen, release_item};
use super::worktree::mode_of_the_work_in;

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
    /// The item is archived now, with its link to a tab or agent cleared. `unlink_error`
    /// says why the link stayed when clearing it failed; the item is archived either way.
    Archived {
        item: Item,
        unlink_error: Option<StoreError>,
    },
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
/// An archived item releases its managed tab, then clears the link to it; when clearing
/// fails, the item stays archived and the result carries the error. `config` is that of
/// this computer; an item is released in the mode of its work. The board's badges are
/// refreshed at the end, also when some item failed.
pub fn archive_items(
    herdr: &Herdr,
    store: &mut Store,
    board: &Board,
    keys: &[String],
    action: ArchiveAction,
    config: &Config,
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
                let mode = mode_of_the_work_in(store, board, config, &before);
                release_item(herdr, store, &before, mode, &mut left_open);
                let mut unlink_error = None;
                if has_links(&item) {
                    // Best effort, as on the board: the item is archived already.
                    match store.unlink_item(board.id, &item.key) {
                        Ok(unlinked) => item = unlinked,
                        Err(error) => unlink_error = Some(error),
                    }
                }
                results.push(ArchiveResult::Archived { item, unlink_error });
            }
            Err(error) => results.push(ArchiveResult::Failed {
                key: key.clone(),
                restoring: false,
                error,
            }),
        }
    }
    refresh_workspace_summary(herdr, store, board, config.workspace_mode_for(&board.slug));
    ArchiveOutcome { results, left_open }
}

fn has_links(item: &Item) -> bool {
    item.workspace_id.is_some()
        || item.tab_id.is_some()
        || item.pane_id.is_some()
        || item.agent_name.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::NewItem;
    use crate::service::moves::tests::new_item;

    /// An item that still has a link when it is archived.
    fn linked_item(title: &str) -> NewItem {
        NewItem {
            agent_name: Some("dev".to_string()),
            ..new_item(title)
        }
    }

    #[test]
    fn a_failed_unlink_after_archiving_keeps_the_item_archived_and_is_reported() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let item = store
            .create_item(board.id, &linked_item("linked"), None)
            .expect("item");
        rusqlite::Connection::open(&path)
            .expect("database")
            .execute_batch(
                "CREATE TRIGGER refuse_unlink BEFORE UPDATE OF workspace_id ON item
                 BEGIN SELECT RAISE(ABORT, 'unlink refused'); END",
            )
            .expect("trigger");

        let config: Config = toml::from_str("workspace_mode = \"shared\"").expect("config");
        let outcome = archive_items(
            &Herdr::new(),
            &mut store,
            &board,
            std::slice::from_ref(&item.key),
            ArchiveAction::Archive,
            &config,
        );
        let [ArchiveResult::Archived { item, unlink_error }] = outcome.results.as_slice() else {
            panic!("{:?}", outcome.results);
        };
        assert!(item.archived_at.is_some(), "it stays archived");
        assert_eq!(item.agent_name.as_deref(), Some("dev"), "its link stayed");
        let error = unlink_error.as_ref().expect("the failure is reported");
        assert!(error.to_string().contains("unlink refused"), "{error}");
    }
}
