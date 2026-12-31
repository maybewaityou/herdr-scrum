//! `item review test` and `item finalize test`.

use std::os::unix::process::ExitStatusExt;

use anyhow::Context;

use crate::cli::AgentTestArgs;
use crate::commands::context::{Ctx, resolve_board};
use crate::service::agent_tests;
use crate::store::{Store, Tester};

/// It prints nothing of its own and ends like the command, which could as well be run without it.
pub fn run(args: AgentTestArgs, tester: Tester, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let (key, token, command) = (&args.key, &args.token, &args.command);
    let status = agent_tests::run(&mut store, &board, ctx.config, tester, key, token, command)?;
    if status.success() {
        return Ok(());
    }
    // As a shell says it.
    let killed = status.signal().map(|signal| 128 + signal);
    std::process::exit(status.code().or(killed).unwrap_or(1));
}
