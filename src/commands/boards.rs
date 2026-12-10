use anyhow::Context;

use crate::cli::{BoardsArgs, BoardsCommand, BoardsRenameArgs};
use crate::commands::context::resolve_board;
use crate::store::Store;

pub fn run(args: BoardsArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    match args.command {
        Some(BoardsCommand::Rename(rename)) => rename_board(rename, board_arg),
        None => list(args.json),
    }
}

fn list(json: bool) -> anyhow::Result<()> {
    let store = Store::open_default().context("open scrum database")?;
    let boards = store.list_boards()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&boards)?);
        return Ok(());
    }

    if boards.is_empty() {
        println!("no boards");
        return Ok(());
    }

    println!("{:<4} {:<24} {:<24} REPO", "ID", "SLUG", "NAME");
    for board in boards {
        println!(
            "{:<4} {:<24} {:<24} {}",
            board.id,
            board.slug,
            board.name,
            board.repo_root.unwrap_or_else(|| "-".to_string())
        );
    }

    Ok(())
}

fn rename_board(args: BoardsRenameArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let board = store.rename_board(board.id, &args.name)?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&board)?);
    } else {
        println!("renamed board {} -> {}", board.slug, board.name);
    }

    Ok(())
}
