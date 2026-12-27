use anyhow::Context;

use crate::commands::context::{Ctx, look_up_board};
use crate::service::refresh_board_badges;
use crate::store::Store;

pub fn run(ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = look_up_board(&mut store, ctx)?.board;
    let count = refresh_board_badges(&store, &board, ctx.config.workspace_mode_for(&board.slug))?;
    println!("updated badges on {count} item(s)");
    Ok(())
}
