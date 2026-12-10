use anyhow::Context;

use crate::cli::{BoardsArgs, BoardsCommand, BoardsRenameArgs, BoardsTargetArgs};
use crate::commands::context::resolve_board;
use crate::domain::Board;
use crate::store::Store;

pub fn run(args: BoardsArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    match args.command {
        Some(BoardsCommand::Rename(rename)) => rename_board(rename, board_arg),
        Some(BoardsCommand::Archive(target)) => set_archived(target, board_arg, true),
        Some(BoardsCommand::Unarchive(target)) => set_archived(target, board_arg, false),
        None => list(args.json, args.archived),
    }
}

fn list(json: bool, archived: bool) -> anyhow::Result<()> {
    let store = Store::open_default().context("open scrum database")?;
    let boards: Vec<Board> = store
        .list_boards()?
        .into_iter()
        .filter(|board| board.archived_at.is_some() == archived)
        .collect();

    if json {
        println!("{}", serde_json::to_string_pretty(&boards)?);
        return Ok(());
    }

    if boards.is_empty() {
        if archived {
            println!("no archived boards");
        } else {
            println!("no boards");
        }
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

fn set_archived(
    args: BoardsTargetArgs,
    board_arg: Option<&str>,
    archive: bool,
) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = match args.slug.as_deref() {
        Some(value) => store
            .board_by_slug_or_id(value)?
            .ok_or_else(|| anyhow::anyhow!("board not found: {value}"))?,
        None => resolve_board(&mut store, board_arg)?.board,
    };

    let board = if archive {
        store.archive_board(board.id)?
    } else {
        store.unarchive_board(board.id)?
    };

    if args.json {
        println!("{}", serde_json::to_string_pretty(&board)?);
    } else if archive {
        println!("board {} archived", board.slug);
    } else {
        println!("board {} unarchived", board.slug);
    }

    Ok(())
}
