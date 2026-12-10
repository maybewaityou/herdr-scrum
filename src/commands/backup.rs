use anyhow::Context;

use crate::cli::BackupArgs;
use crate::commands::context::resolve_board;
use crate::service::build_backup;
use crate::store::Store;

pub fn run(args: BackupArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let text = build_backup(&store, &board)?;

    println!("{text}");
    if let Some(path) = args.out.as_deref() {
        std::fs::write(path, &text).with_context(|| format!("write {path}"))?;
        if !args.json {
            println!("wrote {path}");
        } else {
            eprintln!("wrote {path}");
        }
    }
    Ok(())
}
