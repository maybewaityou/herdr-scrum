//! `badges`: refreshing what Herdr shows about the items of a board on its workspaces and panes.

use crate::commands::context::{Ctx, look_up_own_board};
use crate::service::refresh_board_badges;

pub fn run(ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_own_board(ctx)?;
    let count = refresh_board_badges(&store, &board, ctx.config.workspace_mode_for(&board.slug))?;
    println!("updated badges on {count} item(s)");
    Ok(())
}
