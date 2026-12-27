//! The board's pane in Herdr: at most one per board.

use std::fs::File;
use std::path::Path;

use anyhow::Context;

use crate::config;
use crate::domain::Board;
use crate::herdr::Herdr;

/// Pane token that holds the slug of the board shown in the pane.
///
/// Herdr does not say which panes belong to a plugin. The title "Scrum" would
/// be a poor substitute: after a Herdr restart it still names the pane, which
/// then runs a plain shell. The token is gone by then.
const BOARD_TOKEN: &str = "scrum_board";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardPane {
    Opened(String),
    Focused(String),
}

/// Show `board` in Herdr: focus the pane that already shows it, wherever that
/// is, or open one over the current pane.
pub fn show_board_pane(herdr: &Herdr, board: &Board, cwd: &Path) -> anyhow::Result<BoardPane> {
    // Herdr runs an action on every key press, so two of them can overlap.
    // The second must not look for a pane before the first has tagged its own.
    let lock_path = config::plugin_state_dir().join("board-pane.lock");
    let lock = File::create(&lock_path)
        .with_context(|| format!("create lock file {}", lock_path.display()))?;
    lock.lock().context("lock the board pane")?;

    let panes = herdr.panes().context("look for an open board pane")?.panes;
    for pane in panes {
        if pane.tokens.get(BOARD_TOKEN) != Some(&board.slug) {
            continue;
        }
        // It can close between the list and this call; then open a new one.
        if herdr.plugin_pane_focus(&pane.pane_id).is_ok() {
            // Focus alone leaves the board at half size once the tab has lost
            // its zoom. Best effort: it is usable at any size.
            let _ = herdr.pane_zoom(&pane.pane_id);
            return Ok(BoardPane::Focused(pane.pane_id));
        }
    }

    let pane_id = herdr
        .plugin_pane_open("board", cwd, &[])
        .context("open the board pane")?
        .plugin_pane
        .pane
        .pane_id;
    herdr
        .pane_set_token(&pane_id, BOARD_TOKEN, &board.slug)
        .with_context(|| format!("mark {pane_id} as the board pane"))?;
    Ok(BoardPane::Opened(pane_id))
}
