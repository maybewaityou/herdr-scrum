//! The program `herdr-scrum`: it reads the settings and runs the subcommand that it was given.

// First, because the macros that it defines replace those of the standard library only in
// what comes after it.
#[macro_use]
mod output;

mod cli;
mod commands;
mod config;
mod domain;
mod herdr;
mod hub;
mod process;
mod process_list;
mod service;
mod signals;
mod store;
mod terminal;
#[cfg(test)]
mod test_dispatch;
#[cfg(test)]
mod test_fake;
#[cfg(test)]
mod test_hub;
#[cfg(debug_assertions)]
mod test_process;
#[cfg(test)]
mod test_script;
#[cfg(test)]
mod test_template;
mod tui;

use clap::Parser;

fn main() -> anyhow::Result<()> {
    let cli = cli::Cli::parse();
    #[cfg(debug_assertions)]
    test_process::end_with_test();
    output::finish(run(cli))
}

fn run(cli: cli::Cli) -> anyhow::Result<()> {
    // Load the plugin config once per operation and hand it down. Restore and hub
    // need none. Doctor, watch and config load it themselves, to report parse errors
    // instead of going on with the defaults.
    let needs_config = !matches!(
        cli.command,
        cli::Command::Restore(_)
            | cli::Command::Doctor
            | cli::Command::Watch(_)
            | cli::Command::Hub(_)
            | cli::Command::Config(_)
    );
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
        cli::Command::FollowUp(args) => commands::follow_up::run(args, ctx),
        cli::Command::Push(args) => commands::push::run(args, ctx),
        cli::Command::Sync(args) => commands::sync::run(args, ctx),
        cli::Command::Watch(args) => commands::watch::run(args),
        cli::Command::Hub(args) => commands::hub::run(args, ctx),
        cli::Command::Badges => commands::badges::run(ctx),
        cli::Command::Export(args) => commands::export::run(args, ctx),
        cli::Command::Import(args) => commands::import::run(args, ctx),
        cli::Command::Backup(args) => commands::backup::run(args, ctx),
        cli::Command::Restore(args) => commands::restore::run(args),
        cli::Command::Config(args) => commands::config::run(args, ctx.board),
        cli::Command::Doctor => commands::doctor::run(),
        cli::Command::Startup => commands::startup::run(&config),
        cli::Command::AgentEvent => commands::agent_event::run(&config),
    }
}
