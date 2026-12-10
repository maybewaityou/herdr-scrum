use anyhow::Context;

use crate::cli::BoardsArgs;
use crate::store::Store;

pub fn run(args: BoardsArgs) -> anyhow::Result<()> {
    let store = Store::open_default().context("open scrum database")?;
    let boards = store.list_boards()?;

    if args.json {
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
