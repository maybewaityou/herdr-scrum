//! Deleting a board, by default with a last backup of it.

use std::path::PathBuf;

use anyhow::{Context, bail};

use super::backup::{automatic_backups, back_up_now};
use crate::config::BackupConfig;
use crate::domain::Board;
use crate::store::Store;

/// What becomes of the automatic backups of a board that is deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backups {
    /// They stay, and a last one is written first if there is a directory for it.
    Keep,
    /// They are deleted as well.
    Delete,
}

/// The backups of a board that has been deleted.
#[derive(Debug, PartialEq, Eq)]
pub struct DeletedBoard {
    /// The one from right before. `None` if there is no directory for it, or it was not
    /// wanted.
    pub backup: Option<PathBuf>,
    pub deleted_backups: Vec<PathBuf>,
}

/// Delete a board with all that belongs to it alone in the database. Its repository, its
/// worktrees and what is open in Herdr stay as they are.
pub fn delete_board(
    store: &mut Store,
    board: &Board,
    config: &BackupConfig,
    backups: Backups,
) -> anyhow::Result<DeletedBoard> {
    let backup = loop {
        let version = store.data_version()?;
        store.guard_board_unused(board)?;
        let backup = match backups {
            Backups::Keep => back_up_now(store, board, config)?,
            Backups::Delete => None,
        };
        // If somebody has changed anything meanwhile, it may be missing in the backup.
        if store.delete_board(board, version)? {
            break backup;
        }
    };

    let mut deleted_backups = Vec::new();
    let mut problems = Vec::new();
    if backups == Backups::Delete {
        // Only now, because a board that was not deleted still needs them.
        let existing = automatic_backups(board, config)
            .with_context(|| format!("board {} is deleted, but not its backups", board.slug))?;
        for (path, _) in existing {
            match std::fs::remove_file(&path) {
                Ok(()) => deleted_backups.push(path),
                Err(error) => problems.push(format!("{}: {error}", path.display())),
            }
        }
    }
    if !problems.is_empty() {
        bail!(
            "board {} is deleted, but not all of its backups:\n  - {}",
            board.slug,
            problems.join("\n  - ")
        );
    }
    Ok(DeletedBoard {
        backup,
        deleted_backups,
    })
}
