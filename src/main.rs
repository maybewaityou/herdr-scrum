mod cli;
mod commands;
mod config;
mod herdr;
mod tui;

use clap::Parser;

fn main() -> anyhow::Result<()> {
    let cli = cli::Cli::parse();

    match cli.command {
        cli::Command::Board(args) => commands::board::run(args),
        cli::Command::Doctor => commands::doctor::run(),
        cli::Command::Startup => commands::startup::run(),
    }
}
