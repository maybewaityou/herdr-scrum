use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "herdr-scrum",
    version,
    about = "A lightweight Scrum board for agent work"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Open the TUI board
    Board(BoardArgs),
    /// Print Herdr and plugin diagnostics
    Doctor,
    /// Startup hook used by the Herdr plugin manifest
    Startup,
}

#[derive(Debug, Args)]
#[allow(dead_code)] // board/placement are wired up in M1.
pub struct BoardArgs {
    /// Board slug or id (reserved for M1)
    #[arg(long)]
    pub board: Option<String>,

    /// Where Herdr should place the board pane (reserved for M1)
    #[arg(long, value_enum, default_value_t = Placement::Overlay)]
    pub placement: Placement,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Placement {
    Overlay,
    Split,
    Tab,
}
