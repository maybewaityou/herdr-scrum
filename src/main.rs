mod cli;
mod commands;
mod config;
mod domain;
mod herdr;
mod service;
mod store;
mod tui;

use clap::Parser;

fn main() -> anyhow::Result<()> {
    let cli = cli::Cli::parse();
    let board = cli.board.as_deref();

    match cli.command {
        cli::Command::Board => commands::board::run(board),
        cli::Command::Item(args) => commands::item::run(args, board),
        cli::Command::Sprint(args) => commands::sprint::run(args, board),
        cli::Command::Plan(args) => commands::plan::run(args, board),
        cli::Command::Requirements(args) => commands::requirements::run(args, board),
        cli::Command::Boards(args) => commands::boards::run(args, board),
        cli::Command::Standup(args) => commands::standup::run(args, board),
        cli::Command::Report(args) => commands::report::run(args, board),
        cli::Command::Retro(args) => commands::retro::run(args, board),
        cli::Command::Sync(args) => commands::sync::run(args, board),
        cli::Command::Badges => commands::badges::run(board),
        cli::Command::Export(args) => commands::export::run(args, board),
        cli::Command::Import(args) => commands::import::run(args, board),
        cli::Command::Backup(args) => commands::backup::run(args, board),
        cli::Command::Restore(args) => commands::restore::run(args),
        cli::Command::Doctor => commands::doctor::run(),
        cli::Command::Startup => commands::startup::run(),
    }
}
