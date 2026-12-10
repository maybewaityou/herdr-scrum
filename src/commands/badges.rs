use anyhow::Context;

use crate::commands::context::resolve_board;
use crate::service::refresh_board_badges;
use crate::store::Store;

pub fn run(board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let count = refresh_board_badges(&store, &board)?;
    println!("updated badges on {count} item(s)");
    Ok(())
}
