//! Deleting a board, by default with a last backup of it.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, bail};

use super::backup::{automatic_backups, back_up_now, remove_abandoned};
use super::unsaved::{HeldText, delete_form_drafts, hold_texts};
use crate::config::{BackupConfig, unsaved_dir};
use crate::domain::Board;
use crate::store::{Store, StoreError};

/// What becomes of the automatic backups of a board that is deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backups {
    /// They stay, and a last one is written first if there is a directory for it.
    Keep,
    /// They are deleted as well.
    Delete,
}

/// What went with a board that has been deleted, and its last backup.
#[derive(Debug, PartialEq, Eq)]
pub struct DeletedBoard {
    /// The one from right before. `None` if there is no directory for it, or it was not
    /// wanted.
    pub backup: Option<PathBuf>,
    pub deleted_backups: Vec<PathBuf>,
    /// What the texts were about that the human had written and could not save.
    pub deleted_texts: Vec<String>,
}

/// Refuse to delete a board while somebody works on it: on its items, or on a text in an
/// editor. Returns the texts that are deleted along with it. Nobody can edit them until
/// they are dropped.
pub fn guard_unused(store: &Store, board: &Board) -> anyhow::Result<Vec<HeldText>> {
    let mut in_use = match store.guard_board_unused(board) {
        Ok(()) => Vec::new(),
        Err(StoreError::BoardInUse { items, .. }) => items,
        Err(error) => return Err(error.into()),
    };
    let (texts, open) = hold_texts(&unsaved_dir(), store, board)?;
    in_use.extend(open.iter().map(|what| format!("{what}: open in an editor")));
    if in_use.is_empty() {
        return Ok(texts);
    }
    Err(StoreError::BoardInUse {
        board: board.slug.clone(),
        items: in_use,
    }
    .into())
}

/// Delete a board with all that belongs to it alone: its rows in the database, and the
/// texts that the human could not save. Its repository, its worktrees and what is open in
/// Herdr stay as they are.
pub fn delete_board(
    store: &mut Store,
    board: &Board,
    config: &BackupConfig,
    backups: Backups,
) -> anyhow::Result<DeletedBoard> {
    let (backup, texts) = loop {
        let version = store.data_version()?;
        let texts = guard_unused(store, board)?;
        let backup = match backups {
            Backups::Keep => back_up_now(store, board, config)?,
            Backups::Delete => None,
        };
        // If somebody has changed anything meanwhile, it may be missing in the backup.
        if store.delete_board(board, version)? {
            break (backup, texts);
        }
    };

    // Only now, because a board that was not deleted still needs the rest.
    let mut problems = Vec::new();
    let mut deleted_texts = Vec::new();
    for text in texts {
        let written = text.shown_path().map(|_| text.what.clone());
        match text.delete() {
            Ok(()) => deleted_texts.extend(written),
            Err(error) => problems.push(format!("{error:#}")),
        }
    }
    if let Err(error) = delete_form_drafts(&unsaved_dir(), board) {
        problems.push(format!("{error:#}"));
    }
    // Nobody needs one any more that another process is still writing.
    remove_abandoned(board, config, Duration::ZERO);
    let mut deleted_backups = Vec::new();
    if backups == Backups::Delete {
        let existing = automatic_backups(board, config)
            .with_context(|| format!("board {} is deleted, but not its backups", board.slug))?;
        for (path, _) in existing {
            match std::fs::remove_file(&path) {
                Ok(()) => deleted_backups.push(path),
                Err(error) => problems.push(format!("delete {}: {error}", path.display())),
            }
        }
    }
    if !problems.is_empty() {
        bail!(
            "board {} is deleted, but not all of its files:\n  - {}",
            board.slug,
            problems.join("\n  - ")
        );
    }
    Ok(DeletedBoard {
        backup,
        deleted_backups,
        deleted_texts,
    })
}
