//! `backup`: a board with all that belongs to it, as JSON.

use std::path::Path;

use crate::cli::BackupArgs;
use crate::commands::context::{Ctx, look_up_board};
use crate::service::{build_backup, write_backup_to};

pub fn run(args: BackupArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_board(ctx)?;
    let text = build_backup(&store, &board)?;

    println!("{text}");
    if let Some(path) = args.out.as_deref() {
        write_backup_to(Path::new(path), &text)?;
        if !args.json {
            println!("wrote {path}");
        } else {
            eprintln!("wrote {path}");
        }
    }
    Ok(())
}
