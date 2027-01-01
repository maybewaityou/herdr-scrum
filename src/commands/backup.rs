//! `backup`: a board with all that belongs to it, as JSON.

use anyhow::Context;

use crate::cli::BackupArgs;
use crate::commands::context::{Ctx, look_up_board};
use crate::service::build_backup;

pub fn run(args: BackupArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_board(ctx)?;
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
