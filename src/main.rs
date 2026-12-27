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
    // Load the plugin config once per operation and hand it down. Restore
    // needs none, and doctor loads it itself to report parse errors.
    let needs_config = !matches!(cli.command, cli::Command::Restore(_) | cli::Command::Doctor);
    let config = if needs_config {
        config::Config::load()
    } else {
        config::Config::default()
    };
    let ctx = commands::context::Ctx {
        board: cli.board.as_deref(),
        config: &config,
    };

    match cli.command {
        cli::Command::Board(args) => commands::board::run(args, ctx),
        cli::Command::Item(args) => commands::item::run(args, ctx),
        cli::Command::Sprint(args) => commands::sprint::run(args, ctx),
        cli::Command::Plan(args) => commands::plan::run(args, ctx),
        cli::Command::Requirements(args) => commands::requirements::run(args, ctx),
        cli::Command::Boards(args) => commands::boards::run(args, ctx),
        cli::Command::Standup(args) => commands::standup::run(args, ctx),
        cli::Command::Report(args) => commands::report::run(args, ctx),
        cli::Command::Retro(args) => commands::retro::run(args, ctx),
        cli::Command::Sync(args) => commands::sync::run(args, ctx),
        cli::Command::Badges => commands::badges::run(ctx),
        cli::Command::Export(args) => commands::export::run(args, ctx),
        cli::Command::Import(args) => commands::import::run(args, ctx),
        cli::Command::Backup(args) => commands::backup::run(args, ctx),
        cli::Command::Restore(args) => commands::restore::run(args),
        cli::Command::Doctor => commands::doctor::run(),
        cli::Command::Startup => commands::startup::run(&config),
        cli::Command::AgentEvent => commands::agent_event::run(&config),
    }
}
