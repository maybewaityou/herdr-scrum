//! The command line: every subcommand with its arguments and help, as `clap` parses them.

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::domain::{Difficulty, ItemKind, Status, Steps, machine_name};
use crate::store::SprintFilter;

/// The version and the commit of this build, such as `0.3.0 (6f2e672)`; see `build.rs`.
pub const VERSION: &str = env!("HERDR_SCRUM_VERSION");

#[derive(Debug, Parser)]
#[command(
    name = "herdr-scrum",
    version = VERSION,
    about = "A lightweight Scrum board for agent work"
)]
pub struct Cli {
    /// Board slug or numeric id (defaults to the current workspace's repo)
    #[arg(long, global = true)]
    pub board: Option<String>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Open the TUI board
    Board(BoardArgs),
    /// Create, inspect and move work items
    Item(ItemArgs),
    /// Start, inspect and close sprints
    Sprint(SprintArgs),
    /// Preview or create a sprint and its items from a JSON plan
    Plan(PlanArgs),
    /// List or show saved requirements documents
    Requirements(RequirementsArgs),
    /// List known boards
    Boards(BoardsArgs),
    /// Generate a daily standup report
    Standup(StandupArgs),
    /// Record snapshots and render sprint burndown reports
    Report(ReportArgs),
    /// Hold a Sprint Retrospective and track its action items
    Retro(RetroArgs),
    /// List what agents left for later, and decide what becomes of it
    FollowUp(FollowUpArgs),
    /// Push what is merged into the Base Branch, after one confirmation by the human
    Push(PushArgs),
    /// Sync linked herdr agent states into item statuses
    Sync(SyncArgs),
    /// Let launchd or systemd sync all boards every minute and run the Facilitator
    Watch(WatchArgs),
    /// Connect this computer to a hub, and manage the machines that share it
    Hub(HubArgs),
    /// Refresh workspace/pane metadata badges
    Badges,
    /// Export the board as Markdown, JSON, CSV or HTML
    Export(ExportArgs),
    /// Import items from GitHub issues or a Markdown checklist
    Import(ImportArgs),
    /// Write a versioned board backup as JSON
    Backup(BackupArgs),
    /// Restore a backup into a fresh board
    Restore(RestoreArgs),
    /// Show every setting with its value, or a template to copy settings from
    Config(ConfigArgs),
    /// Print Herdr and plugin diagnostics
    Doctor,
    /// Startup hook used by the Herdr plugin manifest
    Startup,
    /// Event hook used by the Herdr plugin manifest when an agent's status changes
    AgentEvent,
}

#[derive(Debug, Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub command: ConfigCommand,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// List the settings: what each can be, its default, its value now and where that is set
    ///
    /// Without --board, the values are those for all boards.
    List(ConfigListArgs),
    /// Print what a new config.toml starts with, to copy from it
    Template,
}

#[derive(Debug, Args)]
pub struct ConfigListArgs {
    /// Only this section or setting, such as `machines` or `review.auto`
    pub name: Option<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct RequirementsArgs {
    #[command(subcommand)]
    pub command: RequirementsCommand,
}

#[derive(Debug, Subcommand)]
pub enum RequirementsCommand {
    /// List saved documents for the current board's repository
    List(RequirementsListArgs),
    /// Print one saved document
    Show(RequirementsShowArgs),
}

#[derive(Debug, Args)]
pub struct RequirementsListArgs {
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct RequirementsShowArgs {
    /// File stem or file name, for example sprint-2026-12-10
    pub name: String,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct PlanArgs {
    /// JSON plan file, or `-` to read from stdin
    #[arg(long, value_name = "FILE")]
    pub from: String,

    /// Markdown requirements document to save under docs/requirements/
    #[arg(long, value_name = "FILE")]
    pub doc: Option<String>,

    /// Sprint name (default: sprint-YYYY-MM-DD)
    #[arg(long)]
    pub name: Option<String>,

    /// Sprint length in days (overrides the plan's `days`)
    #[arg(long)]
    pub days: Option<u32>,

    /// Create a new sprint (default) or append to the active sprint
    #[arg(long, value_enum, default_value_t = PlanMode::New)]
    pub mode: PlanMode,

    /// Validate and print the plan without writing anything
    #[arg(long)]
    pub dry_run: bool,

    /// Print machine-readable output
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemArgs {
    #[command(subcommand)]
    pub command: ItemCommand,
}

#[derive(Debug, Subcommand)]
pub enum ItemCommand {
    /// Create a work item
    New(ItemNewArgs),
    /// List work items
    List(ItemListArgs),
    /// Show one work item and its events
    Show(ItemShowArgs),
    /// Move a work item to another status
    Move(ItemMoveArgs),
    /// Start a Ready item as a Herdr tab/workspace + agent
    Start(ItemStartArgs),
    /// Take items out of the start queue (`item start --queue`), also while the agent
    /// is being started. They stay Ready, and assigned to their machine
    Unqueue(ItemUnqueueArgs),
    /// Start an item whose turn it is in the start queue; run by the tab opened for it
    #[command(hide = true)]
    StartQueued(ItemStartQueuedArgs),
    /// End the programs that an agent has left running; run by whatever closes its pane
    #[command(hide = true)]
    EndLeftovers(ItemEndLeftoversArgs),
    /// Take in what another machine has done for an item, or prepare its worktree again
    ///
    /// Herdr Scrum does that by itself once a Completion Report has arrived. Use this after you
    /// have seen to what kept it from doing so.
    TakeIn(ItemTakeInArgs),
    /// Request, record or inspect an independent agent review
    Review(ItemReviewArgs),
    /// Run the Definition of Done checks of an item that is In Progress or in Review
    Check(ItemCheckArgs),
    /// Run a command that the item's agent waits for in the background, so that the board does not
    /// take the agent for stopped
    Test(ItemTestArgs),
    /// Merge, clean up and accept a Review item into Done
    Finalize(ItemFinalizeArgs),
    /// Return a Review item to In Progress and tell its agent why
    Rework(ItemReworkArgs),
    /// Send a prompt to the item's linked agent
    Prompt(ItemPromptArgs),
    /// Jump in Herdr to the agent working on an item, or to its tab,
    /// workspace or worktree when that agent is not running
    Focus(ItemFocusArgs),
    /// Link an item to an existing workspace/pane/agent
    Link(ItemLinkArgs),
    /// Clear an item's workspace/pane/agent link
    Unlink(ItemUnlinkArgs),
    /// Take items back from the machines that work on them; they are Ready then
    #[command(
        after_help = "It works while the other machine is offline as well: that one stops \
                            its agent once it hears of it. Commits that it has not sent back \
                            stay there, on the branch of the item."
    )]
    TakeBack(ItemTakeBackArgs),
    /// Edit item fields, or open $EDITOR when no flags are given
    Edit(ItemEditArgs),
    /// Mark an item blocked
    Block(ItemBlockArgs),
    /// Move a blocked item back to In Progress
    Unblock(ItemUnblockArgs),
    /// Say how many steps of the work on an item are done, and how many there are
    ///
    /// For the agent that works on it, as often as it likes: the board shows the last report,
    /// and the history of the item does not have any. Only for an item In Progress. A new
    /// round of work begins without steps.
    Steps(ItemStepsArgs),
    /// Mark an item as waiting on another item
    Depend(ItemDependArgs),
    /// Remove an item dependency
    Undepend(ItemDependArgs),
    /// Hide an item from normal lists without deleting it
    Archive(ItemArchiveArgs),
    /// Restore an archived item
    Unarchive(ItemArchiveArgs),
    /// Move an item to the top or next to another item in its group
    Rank(ItemRankArgs),
    /// Copy or move an item to another board
    Transfer(ItemTransferArgs),
    /// Ask the planner backend to complete acceptance criteria, points and a split
    Refine(ItemRefineArgs),
    /// Collect independent point estimates from several planner sessions
    Estimate(ItemEstimateArgs),
}

#[derive(Debug, Args)]
pub struct ItemRefineArgs {
    /// Item key, for example S-12
    pub key: String,

    /// Use this refinement JSON (or `-` for stdin) instead of asking the planner; the saved
    /// output of `--json` works as it is
    #[arg(long, value_name = "FILE")]
    pub from: Option<String>,

    /// Write the refinement without asking
    #[arg(long)]
    pub apply: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemEstimateArgs {
    /// Item key, for example S-12
    pub key: String,

    /// Number of independent estimators (1..=7)
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u8).range(1..=7))]
    pub runs: u8,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemNewArgs {
    /// Item title
    pub title: String,

    /// What kind of work it is; `feature` is the same as `story`, and `fix` as `bug`
    #[arg(long, value_enum, default_value_t = KindArg::Task)]
    pub kind: KindArg,

    /// Story points
    #[arg(long)]
    pub points: Option<u32>,

    /// How hard it is to get right, which is not how much work it is
    #[arg(long, value_enum)]
    pub difficulty: Option<DifficultyArg>,

    /// Description
    #[arg(long, alias = "description", allow_hyphen_values = true)]
    pub desc: Option<String>,

    /// Acceptance criteria. A Reviewer judges each list item (`- ...`) on its
    /// own, or the whole text if it has no list
    #[arg(long, alias = "acceptance", allow_hyphen_values = true)]
    pub accept: Option<String>,

    /// Priority, 1 (highest) to 5 (lowest)
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u8).range(1..=5))]
    pub priority: u8,

    /// Label (repeatable)
    #[arg(long = "label")]
    pub labels: Vec<String>,

    /// External reference, for example github:owner/repo#123
    #[arg(long = "external-ref")]
    pub external_ref: Option<String>,

    /// Parent item key (epic/subtask)
    #[arg(long)]
    pub parent: Option<String>,

    /// Due date (YYYY-MM-DD)
    #[arg(long)]
    pub due: Option<String>,

    /// Estimate in minutes
    #[arg(long)]
    pub estimate: Option<u32>,

    /// Time spent so far, in minutes
    #[arg(long)]
    pub spent: Option<u32>,

    /// Mark the item as directly serving the Sprint Goal
    #[arg(long)]
    pub goal_item: bool,

    /// Machine to assign the item to: at most 32 lowercase letters, digits and hyphens
    #[arg(long, value_name = "NAME", value_parser = machine_name, conflicts_with = "from_context")]
    pub machine: Option<String>,

    /// Assign the item to the active sprint (default: auto)
    #[arg(long, value_enum, default_value_t = SprintArg::Auto)]
    pub sprint: SprintArg,

    /// Fill workspace/pane/agent from HERDR_PLUGIN_CONTEXT_JSON
    #[arg(long)]
    pub from_context: bool,

    /// Print the created item as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemListArgs {
    #[arg(long, value_enum)]
    pub status: Option<StatusArg>,

    #[arg(long, value_enum, default_value_t = SprintFilterArg::All)]
    pub sprint: SprintFilterArg,

    /// Only Ready items that are free to be worked on here: their blockers are all Done,
    /// Cancelled or archived, and they are neither in the start queue nor assigned to
    /// another machine. With --machine, those of that machine
    #[arg(long)]
    pub ready: bool,

    /// Include soft-archived items
    #[arg(long)]
    pub include_archived: bool,

    /// Only this kind; `feature` is the same as `story`, and `fix` as `bug`
    #[arg(long, value_enum)]
    pub kind: Option<KindArg>,

    /// Only items carrying this label (repeatable, all must match)
    #[arg(long = "label")]
    pub labels: Vec<String>,

    /// Only this priority (1..=5)
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=5))]
    pub priority: Option<u8>,

    /// Only this difficulty. An item without one counts as medium
    #[arg(long, value_enum)]
    pub difficulty: Option<DifficultyArg>,

    /// Only items assigned to this machine
    #[arg(long, value_name = "NAME", value_parser = machine_name)]
    pub machine: Option<String>,

    /// Match key, title, description, acceptance, external ref or labels
    #[arg(long)]
    pub text: Option<String>,

    /// At most this many items
    #[arg(long)]
    pub limit: Option<usize>,

    /// Only items whose due date is before today
    #[arg(long)]
    pub overdue: bool,

    /// Only items that miss a Definition of Ready rule
    #[arg(long)]
    pub not_ready: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemShowArgs {
    /// Item key, for example S-12
    pub key: String,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemMoveArgs {
    /// Item key (single-item form), for example S-12
    pub key: Option<String>,

    /// Target status (single-item form)
    #[arg(value_enum)]
    pub status: Option<StatusArg>,

    /// Bulk target status; use with repeated --key
    #[arg(long, value_enum, value_name = "STATUS")]
    pub to: Option<StatusArg>,

    /// Bulk item key (repeatable, requires --to)
    #[arg(long = "key", value_name = "KEY")]
    pub keys: Vec<String>,

    /// Move to In Progress even when blockers are still open
    #[arg(long)]
    pub force: bool,

    /// Completion Report: what was done on the item. Only with `KEY review`;
    /// an item that is already in Review gets the new report
    #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
    pub summary: Option<String>,

    /// Read the Completion Report from a file, or from stdin with `-`
    #[arg(long, value_name = "FILE", conflicts_with = "summary")]
    pub summary_file: Option<String>,

    /// Something worth handling later that does not stand in the way of accepting
    /// the item (repeatable). Only with a Completion Report
    #[arg(long = "follow-up", value_name = "TEXT", allow_hyphen_values = true)]
    pub follow_ups: Vec<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct BoardArgs {
    /// Show the board in a Herdr overlay pane; focus the pane if the board is
    /// already open in one
    #[arg(long)]
    pub overlay: bool,
}

#[derive(Debug, Args)]
pub struct ItemStartArgs {
    /// Item keys, for example S-12 S-13; each item gets its own agent
    #[arg(required = true, value_name = "KEY")]
    pub keys: Vec<String>,

    /// Assign the items to this machine and start them there, through the hub.
    /// Without it, each item starts on the machine that it is assigned to
    #[arg(long, value_name = "NAME", value_parser = machine_name)]
    pub on: Option<String>,

    /// Herdr agent kind (default: config, then claude)
    #[arg(long)]
    pub agent: Option<String>,

    /// Native argument passed to the agent binary (repeatable; may start with `-`).
    /// Replaces all that `agent_args` and `extra_agent_args` in the config have for its kind.
    #[arg(long = "agent-arg", value_name = "ARG", allow_hyphen_values = true)]
    pub agent_args: Vec<String>,

    /// Print the workspace/agent plan and prompt without changing anything
    #[arg(long)]
    pub dry_run: bool,

    /// Start even when blockers are still open
    #[arg(long)]
    pub force: bool,

    /// Start what can start now, and each of the others by itself once its
    /// blockers are Done and In Progress has room on its machine
    /// (`[wip_limits] in_progress`). A machine that is offline is waited for.
    /// Items without a machine start here, unless the config has a priority for
    /// machines or excludes this one: then the queue chooses a machine for them
    #[arg(long, conflicts_with = "force")]
    pub queue: bool,

    /// Have the queue choose the machine of each item: the first by priority that
    /// is online and has room. Items that are assigned to one are not any more
    #[arg(long, requires = "queue", conflicts_with = "on")]
    pub anywhere: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemUnqueueArgs {
    /// Item keys, for example S-12 S-13
    #[arg(required = true, value_name = "KEY")]
    pub keys: Vec<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemStartQueuedArgs {
    /// Item key, for example S-12
    pub key: String,

    /// The entry in the start queue that the tab was opened for
    #[arg(long)]
    pub id: i64,
}

#[derive(Debug, Args)]
pub struct ItemEndLeftoversArgs {
    /// Item key, for example S-12
    pub key: String,

    /// Which programs, as JSON
    pub programs: String,
}

#[derive(Debug, Args)]
pub struct ItemTakeInArgs {
    /// Item key, for example S-12
    pub key: String,

    /// The attempt that the tab was opened for
    #[arg(long, hide = true)]
    pub attempt: Option<i64>,
}

#[derive(Debug, Args)]
pub struct ItemReviewArgs {
    #[command(subcommand)]
    pub command: ReviewCommand,
}

#[derive(Debug, Subcommand)]
pub enum ReviewCommand {
    /// Start an independent reviewer agent for an item in Review
    Start(ReviewStartArgs),
    /// Run a test for the review, so that the board knows that its reviewer waits for it
    Test(AgentTestArgs),
    /// Record the reviewer's verdict (requires the token from the prompt)
    Finish(ReviewFinishArgs),
    /// Cancel the pending review round
    Cancel(ReviewCancelArgs),
    /// Show review rounds for an item
    Show(ReviewShowArgs),
    /// Do the next step of an Automatic Review; run by the tab opened for it
    #[command(hide = true)]
    Continue(ReviewContinueArgs),
}

#[derive(Debug, Args)]
pub struct ReviewStartArgs {
    /// Item key, for example S-12
    pub key: String,

    /// Herdr agent kind (default: config, then claude)
    #[arg(long)]
    pub agent: Option<String>,

    /// Native argument passed to the agent binary (repeatable; may start with `-`).
    #[arg(long = "agent-arg", value_name = "ARG", allow_hyphen_values = true)]
    pub agent_args: Vec<String>,

    /// Print the reviewer brief without starting an agent
    #[arg(long)]
    pub dry_run: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ReviewFinishArgs {
    /// Item key, for example S-12
    pub key: String,

    /// Reviewer verdict
    #[arg(long, value_enum)]
    pub verdict: ReviewVerdictArg,

    /// Evidence or reason shown in the item history
    #[arg(long)]
    pub note: Option<String>,

    /// One-time token printed in the reviewer's brief
    #[arg(long)]
    pub token: String,

    /// Verdict on each acceptance criterion, by its number in the brief or its
    /// text, for example '[{"index":1,"met":true,"note":"tested by hand"}]'.
    /// An approval needs all of them met
    #[arg(long, value_name = "JSON")]
    pub criteria_json: Option<String>,

    /// Per-entry Definition of Done verdicts, for example
    /// '[{"text":"Tests pass","met":true,"note":"cargo test ok"}]'
    #[arg(long, value_name = "JSON")]
    pub dod_json: Option<String>,

    /// Something worth handling later that does not stand in the way of this
    /// approval (repeatable). Not with a rejection
    #[arg(long = "follow-up", value_name = "TEXT", allow_hyphen_values = true)]
    pub follow_ups: Vec<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ReviewCancelArgs {
    /// Item key, for example S-12
    pub key: String,

    /// Why the review was cancelled
    #[arg(long)]
    pub note: Option<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ReviewShowArgs {
    /// Item key, for example S-12
    pub key: String,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ReviewContinueArgs {
    /// Item key, for example S-12
    pub key: String,

    /// The Automatic Review the tab was opened for
    #[arg(long)]
    pub id: i64,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ReviewVerdictArg {
    Approved,
    Rejected,
}

#[derive(Debug, Args)]
pub struct ItemFinalizeArgs {
    #[command(subcommand)]
    pub command: FinalizeCommand,
}

#[derive(Debug, Subcommand)]
pub enum FinalizeCommand {
    /// Accept an item in Review and start its finalizer agent, or queue it if another
    /// item of the board is being merged
    Start(FinalizeStartArgs),
    /// Run a test of the merge, so that the board knows that its finalizer waits for it
    Test(AgentTestArgs),
    /// Merge the tested work, clean up, and move the item to Done. One that is prepared ahead
    /// is merged by itself once the item before it is
    Finish(FinalizeFinishArgs),
    /// Record a failed finalize and leave the item in Review
    Fail(FinalizeFailArgs),
    /// Cancel the pending finalize, or take a queued item out of the merge queue
    Cancel(FinalizeCancelArgs),
    /// Show finalize rounds for an item, and its place in the merge queue
    Show(FinalizeShowArgs),
    /// Start the finalizer of an item whose turn it is; run by the tab opened for it
    #[command(hide = true)]
    Continue(FinalizeContinueArgs),
    /// Start the finalizer that prepares the next item ahead; run by the tab opened for it
    #[command(hide = true)]
    Prepare(FinalizePrepareArgs),
    /// Delete the files of checkouts in which items were prepared ahead, and that nobody needs any
    /// more; this computer does it by itself
    #[command(hide = true)]
    CleanUp,
}

#[derive(Debug, Args)]
pub struct FinalizeStartArgs {
    /// Item key, for example S-12
    pub key: String,

    /// Herdr agent kind (default: `[finalize] agent`)
    #[arg(long)]
    pub agent: Option<String>,

    /// Native argument passed to the agent binary (repeatable; may start with `-`)
    #[arg(long = "agent-arg", value_name = "ARG", allow_hyphen_values = true)]
    pub agent_args: Vec<String>,

    /// Print the finalizer brief without starting an agent
    #[arg(long)]
    pub dry_run: bool,

    #[arg(long)]
    pub json: bool,
}

// Without a doc comment, which would end up in the help of both commands.
#[derive(Debug, Args)]
pub struct AgentTestArgs {
    /// Item key, for example S-12
    pub key: String,

    /// One-time token printed in the brief
    #[arg(long)]
    pub token: String,

    /// The test command and its arguments, after `--`; its exit code is passed on
    #[arg(last = true, required = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

#[derive(Debug, Args)]
pub struct FinalizeFinishArgs {
    /// Item key, for example S-12
    pub key: String,

    /// What the finalizer merged and verified
    #[arg(long)]
    pub note: Option<String>,

    /// One-time token printed in the finalizer's brief
    #[arg(long)]
    pub token: String,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct FinalizeFailArgs {
    /// Item key, for example S-12
    pub key: String,

    /// Why the merge or checks failed
    #[arg(long)]
    pub note: Option<String>,

    /// The item cannot be merged without a change to its code; needs --note.
    /// Automatic Review returns an item that it accepted for Rework
    #[arg(long, requires = "note")]
    pub needs_rework: bool,

    /// One-time token printed in the finalizer's brief
    #[arg(long)]
    pub token: String,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct FinalizeCancelArgs {
    /// Item key, for example S-12
    pub key: String,

    /// Why the finalize was cancelled
    #[arg(long)]
    pub note: Option<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct FinalizeShowArgs {
    /// Item key, for example S-12
    pub key: String,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct FinalizeContinueArgs {
    /// Item key, for example S-12
    pub key: String,

    /// The finalize round the tab was opened for
    #[arg(long)]
    pub id: i64,
}

#[derive(Debug, Args)]
pub struct FinalizePrepareArgs {
    /// Item key, for example S-12
    pub key: String,

    /// What the tab was opened for
    #[arg(long)]
    pub id: i64,
}

#[derive(Debug, Args)]
pub struct ItemReworkArgs {
    /// Item key, for example S-12
    pub key: String,

    /// What has to change (omit when using --from-file)
    pub reason: Option<String>,

    /// Read the reason from a file, or `-` to read stdin
    #[arg(long, value_name = "FILE")]
    pub from_file: Option<String>,

    /// Kind of the new agent, if the linked one is gone (default: config, then claude)
    #[arg(long)]
    pub agent: Option<String>,

    /// Native argument for a new agent (repeatable; may start with `-`).
    /// Replaces all that `agent_args` and `extra_agent_args` in the config have for its kind.
    #[arg(long = "agent-arg", value_name = "ARG", allow_hyphen_values = true)]
    pub agent_args: Vec<String>,

    /// Return the item even when blockers are still open
    #[arg(long)]
    pub force: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemPromptArgs {
    /// Item key, for example S-12
    pub key: String,

    /// Message to send (omit when using --from-file)
    pub message: Option<String>,

    /// Read the message from a file, or `-` to read stdin
    #[arg(long, value_name = "FILE")]
    pub from_file: Option<String>,

    /// After sending, record the agent's recent output (default 40 lines)
    #[arg(
        long,
        num_args = 0..=1,
        default_missing_value = "40",
        value_name = "LINES"
    )]
    pub capture: Option<u32>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemCheckArgs {
    /// Item key, for example S-12
    pub key: String,

    /// The check round this run belongs to (passed by Automatic Review)
    #[arg(long, hide = true, value_name = "ID")]
    pub round: Option<i64>,

    /// Run every check even after one fails, so that one run shows all failures
    #[arg(long)]
    pub all: bool,

    /// Print the results as JSON; the output of the checks goes to stderr
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemTestArgs {
    /// Item key, for example S-12
    pub key: String,

    /// The command and its arguments, after `--`; its output and exit code are passed on
    #[arg(last = true, required = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

#[derive(Debug, Args)]
pub struct ItemFocusArgs {
    /// Item key, for example S-12
    pub key: String,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemLinkArgs {
    /// Item key, for example S-12
    pub key: String,

    #[arg(long)]
    pub workspace: Option<String>,

    #[arg(long)]
    pub pane: Option<String>,

    #[arg(long)]
    pub tab: Option<String>,

    #[arg(long)]
    pub agent: Option<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemUnlinkArgs {
    /// Item key, for example S-12
    pub key: String,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemTakeBackArgs {
    /// Item keys, for example S-12 S-13; if one cannot be taken back, none is
    #[arg(required = true, value_name = "KEY")]
    pub keys: Vec<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemEditArgs {
    /// Item key, for example S-12
    pub key: String,

    #[arg(long)]
    pub title: Option<String>,

    /// What kind of work it is; `feature` is the same as `story`, and `fix` as `bug`
    #[arg(long, value_enum)]
    pub kind: Option<KindArg>,

    #[arg(long, conflicts_with = "clear_points")]
    pub points: Option<u32>,

    #[arg(long)]
    pub clear_points: bool,

    /// How hard it is to get right, which is not how much work it is
    #[arg(long, value_enum, conflicts_with = "clear_difficulty")]
    pub difficulty: Option<DifficultyArg>,

    /// Say nothing about the difficulty any more
    #[arg(long)]
    pub clear_difficulty: bool,

    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=5))]
    pub priority: Option<u8>,

    #[arg(
        long,
        alias = "description",
        allow_hyphen_values = true,
        conflicts_with = "clear_desc"
    )]
    pub desc: Option<String>,

    #[arg(long)]
    pub clear_desc: bool,

    #[arg(
        long,
        alias = "acceptance",
        allow_hyphen_values = true,
        conflicts_with = "clear_accept"
    )]
    pub accept: Option<String>,

    #[arg(long)]
    pub clear_accept: bool,

    #[arg(long = "label", conflicts_with = "clear_labels")]
    pub labels: Vec<String>,

    #[arg(long)]
    pub clear_labels: bool,

    /// External reference, for example github:owner/repo#123
    #[arg(long = "external-ref", conflicts_with = "clear_external_ref")]
    pub external_ref: Option<String>,

    /// Clear the external reference
    #[arg(long)]
    pub clear_external_ref: bool,

    /// Set the parent item key
    #[arg(long, conflicts_with = "clear_parent")]
    pub parent: Option<String>,

    /// Clear the parent
    #[arg(long)]
    pub clear_parent: bool,

    /// Due date (YYYY-MM-DD)
    #[arg(long, conflicts_with = "clear_due")]
    pub due: Option<String>,

    /// Clear the due date
    #[arg(long)]
    pub clear_due: bool,

    /// Estimate in minutes
    #[arg(long, conflicts_with = "clear_estimate")]
    pub estimate: Option<u32>,

    /// Clear the estimate
    #[arg(long)]
    pub clear_estimate: bool,

    /// Time spent so far, in minutes
    #[arg(long, conflicts_with = "clear_spent")]
    pub spent: Option<u32>,

    /// Clear the time spent
    #[arg(long)]
    pub clear_spent: bool,

    /// Machine to assign the item to: at most 32 lowercase letters, digits and hyphens
    #[arg(
        long,
        value_name = "NAME",
        value_parser = machine_name,
        conflicts_with = "clear_machine"
    )]
    pub machine: Option<String>,

    /// Assign the item to no machine any more
    #[arg(long)]
    pub clear_machine: bool,

    /// Record the branch this item's work starts from and is merged into
    #[arg(long, value_name = "BRANCH", conflicts_with = "clear_base_branch")]
    pub base_branch: Option<String>,

    /// Forget the item's recorded Base Branch, so the setting applies again
    #[arg(long)]
    pub clear_base_branch: bool,

    /// Mark the item as directly serving the Sprint Goal
    #[arg(long, conflicts_with = "no_goal_item")]
    pub goal_item: bool,

    /// Mark the item as not serving the Sprint Goal
    #[arg(long)]
    pub no_goal_item: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemBlockArgs {
    /// Item key, for example S-12
    pub key: String,

    #[arg(long, allow_hyphen_values = true)]
    pub reason: Option<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemStepsArgs {
    /// Item key, for example S-12
    pub key: String,

    /// For example 2/5; 0/5 says how many there are before the first one is done. At most
    /// 99, and both numbers may change later
    #[arg(value_name = "DONE/TOTAL", value_parser = str::parse::<Steps>)]
    pub steps: Steps,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemTransferArgs {
    /// Item key, for example S-12
    pub key: String,

    /// Target board slug or id
    #[arg(long = "to-board", value_name = "BOARD")]
    pub to_board: String,

    /// Copy instead of moving (the source item stays visible)
    #[arg(long)]
    pub copy: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemRankArgs {
    /// Item key, for example S-12
    pub key: String,

    /// Place the item immediately after this key
    #[arg(long, conflicts_with = "top")]
    pub after: Option<String>,

    /// Place the item first in its status + priority group
    #[arg(long)]
    pub top: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemArchiveArgs {
    /// Item key, for example S-12
    pub key: String,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemDependArgs {
    /// Item that is blocked
    pub key: String,

    /// Item it waits on
    #[arg(long = "on")]
    pub on: String,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ItemUnblockArgs {
    /// Item key, for example S-12
    pub key: String,

    #[arg(long)]
    pub note: Option<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct StandupArgs {
    /// Lookback window: positive 24h, 7d, 90m, or an RFC3339 timestamp in the past (default: 24h)
    #[arg(long, allow_hyphen_values = true)]
    pub since: Option<String>,

    /// Also write the Markdown report to this file
    #[arg(long)]
    pub out: Option<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ReportArgs {
    #[command(subcommand)]
    pub command: ReportCommand,
}

#[derive(Debug, Subcommand)]
pub enum ReportCommand {
    /// Record today's remaining/done points for the active sprint
    Snapshot(ReportSnapshotArgs),
    /// Render a sprint burndown as Markdown or JSON
    Burndown(ReportBurndownArgs),
    /// Show a sprint's cumulative flow (status counts per day)
    Cfd(ReportBurndownArgs),
    /// Show velocity for recent closed sprints
    Velocity(ReportVelocityArgs),
    /// Show lead and cycle times for Done items
    Cycle(ReportCycleArgs),
    /// List in-flight items by how long they have sat in their status
    Aging(ReportAgingArgs),
    /// List blocked periods with reasons and durations
    Impediments(ReportImpedimentsArgs),
    /// Show how long the stages of completed items took, by machine and merge capacity
    Flow(ReportFlowArgs),
}

#[derive(Debug, Args)]
pub struct ReportFlowArgs {
    /// Sprint name (default: the active sprint, then the most recently closed)
    #[arg(long, value_name = "NAME")]
    pub sprint: Option<String>,

    #[arg(long, value_enum, default_value_t = ReportFormat::Md)]
    pub format: ReportFormat,

    /// Write the report to a file instead of stdout
    #[arg(long)]
    pub out: Option<String>,
}

#[derive(Debug, Args)]
pub struct ReportAgingArgs {
    /// Flag items older than this many hours in their status (default 48)
    #[arg(long, default_value_t = 48, allow_hyphen_values = true)]
    pub hours: i64,

    /// Only list flagged items
    #[arg(long)]
    pub stale: bool,

    #[arg(long, value_enum, default_value_t = ReportFormat::Md)]
    pub format: ReportFormat,

    #[arg(long)]
    pub out: Option<String>,
}

#[derive(Debug, Args)]
pub struct ReportImpedimentsArgs {
    /// Limit to this sprint's dates (default: the whole board history)
    #[arg(long, value_name = "NAME")]
    pub sprint: Option<String>,

    #[arg(long, value_enum, default_value_t = ReportFormat::Md)]
    pub format: ReportFormat,

    #[arg(long)]
    pub out: Option<String>,
}

#[derive(Debug, Args)]
pub struct ReportVelocityArgs {
    /// How many closed sprints to include (default 5)
    #[arg(long, default_value_t = 5)]
    pub last: usize,

    #[arg(long, value_enum, default_value_t = ReportFormat::Md)]
    pub format: ReportFormat,

    #[arg(long)]
    pub out: Option<String>,
}

#[derive(Debug, Args)]
pub struct ReportCycleArgs {
    #[arg(long, value_enum, default_value_t = ReportFormat::Md)]
    pub format: ReportFormat,

    #[arg(long)]
    pub out: Option<String>,
}

#[derive(Debug, Args)]
pub struct ReportSnapshotArgs {
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ReportBurndownArgs {
    /// Sprint name (default: the active sprint, then the most recently closed)
    #[arg(long)]
    pub sprint: Option<String>,

    #[arg(long, value_enum, default_value_t = ReportFormat::Md)]
    pub format: ReportFormat,

    /// Write the report to a file instead of stdout
    #[arg(long)]
    pub out: Option<String>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ReportFormat {
    Md,
    Json,
}

#[derive(Debug, Args)]
pub struct FollowUpArgs {
    #[command(subcommand)]
    pub command: FollowUpCommand,
}

#[derive(Debug, Subcommand)]
pub enum FollowUpCommand {
    /// List the follow-ups that nobody has decided about yet
    List(FollowUpListArgs),
    /// Put a follow-up into the Product Backlog as an item of its own
    File(FollowUpDecideArgs),
    /// Mark a follow-up as not to be done; it can still be filed later
    Dismiss(FollowUpDecideArgs),
}

#[derive(Debug, Args)]
pub struct FollowUpListArgs {
    /// Include those that were filed or dismissed
    #[arg(long)]
    pub all: bool,

    /// Only those found on this item, for example S-12
    #[arg(long, value_name = "KEY")]
    pub item: Option<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct FollowUpDecideArgs {
    /// Number of the follow-up, as `follow-up list` and `item show` print it
    pub id: i64,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct RetroArgs {
    #[command(subcommand)]
    pub command: RetroCommand,
}

#[derive(Debug, Subcommand)]
pub enum RetroCommand {
    /// Write a sprint's Retrospective: its data and the notes on it
    Write(RetroWriteArgs),
    /// Record a retrospective action item as an `improvement` backlog item
    AddAction(RetroAddActionArgs),
    /// List retrospective action items (open ones by default)
    Actions(RetroActionsArgs),
}

#[derive(Debug, Args)]
pub struct RetroAddActionArgs {
    /// What the team will change
    pub text: String,

    /// Sprint whose retrospective produced the action (default: the active
    /// sprint, then the most recently closed)
    #[arg(long)]
    pub sprint: Option<String>,

    /// Priority, 1 (highest) to 5 (lowest)
    #[arg(
        long,
        default_value_t = crate::service::retro::ACTION_PRIORITY,
        value_parser = clap::value_parser!(u8).range(1..=5)
    )]
    pub priority: u8,

    #[arg(long)]
    pub points: Option<u32>,

    /// How to tell the improvement worked
    #[arg(long, alias = "acceptance", allow_hyphen_values = true)]
    pub accept: Option<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct RetroActionsArgs {
    /// Include finished and cancelled actions
    #[arg(long)]
    pub all: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct RetroWriteArgs {
    /// Sprint name (default: the active sprint, then the most recently closed)
    #[arg(long)]
    pub sprint: Option<String>,

    /// Output path (default: `docs/retro/<sprint-name>.md` in the repository)
    #[arg(long)]
    pub out: Option<String>,

    /// Let the planner draft the notes, then edit them in $VISUAL / $EDITOR
    /// before anything is written. Without a terminal, or with --json, the
    /// draft is only printed
    #[arg(long)]
    pub draft: bool,

    /// Take the notes from this Markdown file (`-` for stdin), in the format
    /// that --draft prints. Actions marked `[x]` go to the Product Backlog
    #[arg(long, value_name = "FILE", conflicts_with = "draft")]
    pub from: Option<String>,

    /// Overwrite an existing file
    #[arg(long)]
    pub force: bool,

    /// Open the file in $VISUAL / $EDITOR after writing (requires a terminal)
    #[arg(long)]
    pub edit: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ExportArgs {
    #[arg(long, value_enum, default_value_t = ExportFormat::Md)]
    pub format: ExportFormat,

    /// Write the export to this file
    #[arg(long)]
    pub out: Option<String>,

    /// Include event history (JSON only)
    #[arg(long)]
    pub include_events: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ExportFormat {
    Md,
    Json,
    Csv,
    Html,
}

#[derive(Debug, Args)]
pub struct ImportArgs {
    #[command(subcommand)]
    pub command: ImportCommand,
}

#[derive(Debug, Subcommand)]
pub enum ImportCommand {
    /// Import open issues from a GitHub repository via `gh`
    Github(ImportGithubArgs),
    /// Import unchecked items from a Markdown checklist
    Markdown(ImportMarkdownArgs),
}

#[derive(Debug, Args)]
pub struct ImportGithubArgs {
    /// Repository as owner/name
    #[arg(long)]
    pub repo: String,

    /// Only issues with this label
    #[arg(long)]
    pub label: Option<String>,

    #[arg(long, value_enum, default_value_t = ImportState::Open)]
    pub state: ImportState,

    /// Maximum number of issues to fetch
    #[arg(long, default_value_t = 100)]
    pub limit: u32,

    /// Sprint assignment for imported items
    #[arg(long, value_enum, default_value_t = SprintArg::Backlog)]
    pub sprint: SprintArg,

    /// Validate and print without writing
    #[arg(long)]
    pub dry_run: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ImportMarkdownArgs {
    /// Checklist file, or `-` to read stdin
    #[arg(long, value_name = "FILE")]
    pub from: String,

    /// Sprint assignment for imported items
    #[arg(long, value_enum, default_value_t = SprintArg::Backlog)]
    pub sprint: SprintArg,

    /// Validate and print without writing
    #[arg(long)]
    pub dry_run: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ImportState {
    Open,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PlanMode {
    New,
    Append,
}

#[derive(Debug, Args)]
pub struct BackupArgs {
    /// Write the backup to this file (stdout when omitted)
    #[arg(long)]
    pub out: Option<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct RestoreArgs {
    /// Backup JSON file, or `-` to read from stdin
    #[arg(long, value_name = "FILE")]
    pub from: String,

    /// Slug for the new board (must not already exist)
    #[arg(long, value_name = "SLUG")]
    pub as_slug: String,

    /// Override the backup's repo_root
    #[arg(long, value_name = "PATH")]
    pub repo_root: Option<String>,

    /// Validate the backup and print counts without writing
    #[arg(long)]
    pub dry_run: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct WatchArgs {
    #[command(subcommand)]
    pub command: WatchCommand,
}

#[derive(Debug, Subcommand)]
pub enum WatchCommand {
    /// Install the background timer, and the live connection if there is a hub; plugin
    /// updates keep both
    Install,
    /// Stop and remove the background timer and the live connection
    Uninstall,
    /// Show whether the background timer works and when it last ran
    Status(WatchStatusArgs),
    /// Sync all boards once; the background timer runs this
    Run,
}

#[derive(Debug, Args)]
pub struct WatchStatusArgs {
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct HubArgs {
    #[command(subcommand)]
    pub command: HubCommand,
}

#[derive(Debug, Subcommand)]
pub enum HubCommand {
    /// Connect this computer with a connection code
    Connect(HubConnectArgs),
    /// Ask the hub now, and list its machines
    Status(HubStatusArgs),
    /// How a machine is shown on the board: set its alias and its colour, or see what they are
    Machine(HubMachineArgs),
    /// Make the connection code of another computer; it is shown only once
    Invite(HubNameArgs),
    /// Have the hub accept nothing any more from another machine
    Revoke(HubNameArgs),
    /// Take a machine out for a while: it gets no new items, and what is not finished there goes on
    /// elsewhere; without a name it is this computer, which waits until it can be disconnected
    Away(HubAwayArgs),
    /// Say that a machine that was away gets items again; without a name it is this computer
    Back(HubBackArgs),
    /// Forget the hub, with the token and the key of this computer
    Disconnect(HubDisconnectArgs),
    /// Have the base branches here follow those of the main machines now; this computer does it
    /// by itself as well
    Follow(HubFollowArgs),
    /// Remove what finished items of other machines have left here; this computer does it by
    /// itself
    #[command(hide = true)]
    CleanUp,
    /// Look how far the agents of items from other machines have come, and write that to their
    /// main machines; this computer does it by itself
    #[command(hide = true)]
    TellProgress,
    /// Keep the commits of what other machines have written about their items; this computer does
    /// it by itself
    #[command(hide = true)]
    KeepProgress,
    /// Begin the rework of an item that its main machine has returned to this computer, which
    /// does it by itself
    #[command(hide = true)]
    Rework(HubReworkArgs),
    /// Stay connected to the hub; launchd or systemd runs this
    Run,
    /// Hand what has arrived from the main machine to the agent of an item
    #[command(hide = true)]
    Deliver(HubDeliverArgs),
    /// Have Herdr show the agents that other machines have asked for
    #[command(hide = true)]
    ShowAgent,
    /// Make the changes to the boards here that other machines have asked for
    #[command(hide = true)]
    MakeChanges,
}

#[derive(Debug, Args)]
pub struct HubDeliverArgs {
    /// The id of the item in the database
    pub item: i64,
}

#[derive(Debug, Args)]
pub struct HubConnectArgs {
    // Not checked here: the error would repeat the code.
    /// The connection code, or `-` to read it from stdin, which keeps it out of the shell
    /// history
    pub code: String,
}

#[derive(Debug, Args)]
pub struct HubDisconnectArgs {
    /// Give up the items that this computer has from other machines: stop their agents and
    /// keep their branches. For when their main machine or the hub is gone for good
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args)]
pub struct HubStatusArgs {
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct HubMachineArgs {
    // Not checked here: who writes an alias instead gets a list of the names.
    /// Name of the machine at the hub, not its alias
    pub name: String,
    /// What the board calls it from now on, such as "Mac M6": up to 20 columns
    #[arg(long, conflicts_with = "clear_alias")]
    pub alias: Option<String>,
    /// Have the board show its name again
    #[arg(long)]
    pub clear_alias: bool,
    /// Its colour on the board: a name such as violet, or "#rrggbb"
    #[arg(long, conflicts_with = "clear_color")]
    pub color: Option<String>,
    /// Have the board choose its colour again
    #[arg(long)]
    pub clear_color: bool,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct HubFollowArgs {
    /// Slug of a joined board (default: all of them)
    pub board: Option<String>,
}

#[derive(Debug, Args)]
pub struct HubReworkArgs {
    /// Number of the dispatch that brought the item here
    pub dispatch: String,
}

#[derive(Debug, Args)]
pub struct HubNameArgs {
    /// Name of the machine: up to 32 lowercase letters, digits or hyphens
    #[arg(value_parser = machine_name)]
    pub name: String,
}

#[derive(Debug, Args)]
pub struct HubAwayArgs {
    /// Name of the machine, on the main machine of its items; this computer if there is none
    #[arg(value_parser = machine_name)]
    pub name: Option<String>,

    /// Leave there what it is at work on; it only gets nothing new
    #[arg(long)]
    pub keep: bool,

    /// Do not ask before items go on elsewhere
    #[arg(long)]
    pub yes: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct HubBackArgs {
    /// Name of the machine, on the main machine of its items; this computer if there is none
    #[arg(value_parser = machine_name)]
    pub name: Option<String>,

    #[arg(long)]
    pub json: bool,
}

/// Push what is merged into the Base Branch, after one confirmation by the human
///
/// It shows the commits and the items first, and then pushes exactly those to the remote that the
/// settings of Git name. It never forces a push. Agents run this only if the user has asked for
/// it, also with --yes.
#[derive(Debug, Args)]
pub struct PushArgs {
    /// Only show what would be pushed, and where to
    #[arg(long, conflicts_with = "yes")]
    pub dry_run: bool,

    /// Do not ask; for an agent, only if the user has asked for this push
    #[arg(long)]
    pub yes: bool,

    /// Push what the user has confirmed on the board on the screen, which starts this
    #[arg(long, hide = true, conflicts_with_all = ["dry_run", "yes", "json"])]
    pub confirmed: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Default, Args)]
pub struct SyncArgs {
    /// Keep syncing on an interval until interrupted, or until the board is deleted
    #[arg(long)]
    pub watch: bool,

    /// Watch interval: 1s, 10s, 1m (default 10s, minimum 1s, maximum 1h)
    #[arg(long, value_name = "DURATION")]
    pub interval: Option<String>,

    /// Send a desktop notification when an item needs you, as
    /// `[notifications] enabled` does
    #[arg(long)]
    pub notify: bool,

    /// Record recent agent output for items whose status changed
    #[arg(long)]
    pub capture: bool,

    /// Sync every board instead of the current one
    #[arg(long)]
    pub all_boards: bool,

    /// Stop after this many polls (for tests)
    #[arg(long, hide = true, value_name = "N", requires = "watch")]
    pub polls: Option<u32>,

    /// Wait this long before syncing; used for a sync after checks or tests have ended
    #[arg(long, hide = true, value_name = "MS")]
    pub after_ms: Option<u64>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct SprintArgs {
    #[command(subcommand)]
    pub command: SprintCommand,
}

#[derive(Debug, Subcommand)]
pub enum SprintCommand {
    /// Start a new sprint, or activate a planned one
    Start(SprintStartArgs),
    /// Create a planned sprint without activating it
    Schedule(SprintScheduleArgs),
    /// Edit the active (or a named planned) sprint
    Edit(SprintEditArgs),
    /// Show the active sprint
    Current(SprintCurrentArgs),
    /// Close the active sprint and return unfinished items to the backlog
    Close(SprintCloseArgs),
    /// Sprint Review: write the Increment summary and record feedback
    Review(SprintReviewArgs),
    /// Cancel the active sprint (its goal became obsolete); not counted in velocity
    Cancel(SprintCancelArgs),
}

#[derive(Debug, Args)]
pub struct SprintCancelArgs {
    /// Why the sprint is cancelled
    #[arg(long)]
    pub reason: String,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct SprintReviewArgs {
    /// Sprint to review (default: the active sprint, else the last closed one)
    #[arg(long, value_name = "NAME")]
    pub sprint: Option<String>,

    /// Feedback to add to the Product Backlog (repeatable)
    #[arg(long, value_name = "TEXT")]
    pub feedback: Vec<String>,

    /// Write to this path instead of `docs/review/<sprint>.md`
    #[arg(long)]
    pub out: Option<String>,

    /// Print the Markdown instead of writing a file; the review does not count
    /// as held then
    #[arg(long, conflicts_with = "out")]
    pub print: bool,

    /// Overwrite an existing review document
    #[arg(long)]
    pub force: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct SprintStartArgs {
    /// Sprint name (default: sprint-YYYY-MM-DD)
    #[arg(long)]
    pub name: Option<String>,

    /// Sprint length in days (default: config, then 14)
    #[arg(long)]
    pub days: Option<u32>,

    #[arg(long)]
    pub goal: Option<String>,

    /// Capacity in story points
    #[arg(long)]
    pub capacity: Option<u32>,

    /// Activate this planned sprint instead of creating a new one
    #[arg(long, value_name = "NAME")]
    pub from_planned: Option<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct SprintScheduleArgs {
    /// Planned sprint name (default: sprint-YYYY-MM-DD)
    #[arg(long)]
    pub name: Option<String>,

    /// Sprint length in days (default: config, then 14)
    #[arg(long)]
    pub days: Option<u32>,

    #[arg(long)]
    pub goal: Option<String>,

    /// Capacity in story points
    #[arg(long)]
    pub capacity: Option<u32>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct SprintEditArgs {
    /// Planned sprint to edit (default: the active sprint)
    #[arg(long, value_name = "NAME")]
    pub sprint: Option<String>,

    /// New sprint name
    #[arg(long)]
    pub name: Option<String>,

    /// New length in days, counted from the sprint's start date
    #[arg(long)]
    pub days: Option<u32>,

    /// New goal
    #[arg(long, conflicts_with = "clear_goal")]
    pub goal: Option<String>,

    /// Remove the goal
    #[arg(long)]
    pub clear_goal: bool,

    /// Capacity in story points
    #[arg(long, conflicts_with = "clear_capacity")]
    pub capacity: Option<u32>,

    /// Remove the capacity
    #[arg(long)]
    pub clear_capacity: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct SprintCurrentArgs {
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct SprintCloseArgs {
    /// Whether the Sprint Goal was met
    #[arg(long, value_enum)]
    pub goal_met: Option<GoalMetArg>,

    /// Short explanation of the Sprint Goal outcome
    #[arg(long, requires = "goal_met")]
    pub goal_note: Option<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum GoalMetArg {
    Yes,
    Partial,
    No,
}

impl From<GoalMetArg> for crate::domain::GoalOutcome {
    fn from(value: GoalMetArg) -> Self {
        match value {
            GoalMetArg::Yes => crate::domain::GoalOutcome::Yes,
            GoalMetArg::Partial => crate::domain::GoalOutcome::Partial,
            GoalMetArg::No => crate::domain::GoalOutcome::No,
        }
    }
}

#[derive(Debug, Args)]
pub struct BoardsArgs {
    #[arg(long)]
    pub json: bool,

    /// List archived boards instead of active ones
    #[arg(long)]
    pub archived: bool,

    #[command(subcommand)]
    pub command: Option<BoardsCommand>,
}

#[derive(Debug, Subcommand)]
pub enum BoardsCommand {
    /// Rename a board's display name (the slug stays the same)
    Rename(BoardsRenameArgs),
    /// Hide a board from repository auto-resolution
    Archive(BoardsTargetArgs),
    /// Restore an archived board
    Unarchive(BoardsTargetArgs),
    /// Delete a board and its data, after a last backup if `[backup] dir` is set
    Delete(BoardsDeleteArgs),
    /// Show a board on your other machines too, through the hub
    Share(BoardsTargetArgs),
    /// Stop that, and have the hub delete its copy of the board
    Unshare(BoardsTargetArgs),
    /// Show the board of another machine in this repository, read-only and always up to date
    Join(BoardsJoinArgs),
    /// Stop that, and show what this computer had here before
    Leave(BoardsTargetArgs),
    /// Product Goal of the current board
    Goal(BoardsGoalArgs),
}

#[derive(Debug, Args)]
pub struct BoardsGoalArgs {
    #[command(subcommand)]
    pub command: GoalCommand,
}

#[derive(Debug, Subcommand)]
pub enum GoalCommand {
    /// Set the Product Goal (fails while another goal is active)
    Set(GoalSetArgs),
    /// Show the active Product Goal and its history
    Show(GoalShowArgs),
    /// Mark the active Product Goal achieved
    Achieve(GoalCloseArgs),
    /// Abandon the active Product Goal
    Abandon(GoalCloseArgs),
}

#[derive(Debug, Args)]
pub struct GoalSetArgs {
    /// The Product Goal
    pub text: String,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct GoalShowArgs {
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct GoalCloseArgs {
    /// Why the goal ended
    #[arg(long)]
    pub note: Option<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct BoardsTargetArgs {
    /// Board slug or id (default: the current board)
    pub slug: Option<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct BoardsJoinArgs {
    /// Slug of the shared board (default: the one whose repository this is a clone of)
    pub slug: Option<String>,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct BoardsDeleteArgs {
    /// Board slug or id. There is no default
    #[arg(value_name = "SLUG|ID")]
    pub board: String,

    /// Do not ask for confirmation
    #[arg(long)]
    pub yes: bool,

    /// Write no last backup, and delete the automatic backups of the board as well
    #[arg(long)]
    pub with_backups: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct BoardsRenameArgs {
    /// New display name
    pub name: String,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum KindArg {
    #[value(alias = "feature")]
    Story,
    Task,
    #[value(alias = "fix")]
    Bug,
    Infra,
    Spike,
    Improvement,
}

impl From<KindArg> for ItemKind {
    fn from(value: KindArg) -> Self {
        match value {
            KindArg::Story => ItemKind::Story,
            KindArg::Task => ItemKind::Task,
            KindArg::Bug => ItemKind::Bug,
            KindArg::Infra => ItemKind::Infra,
            KindArg::Spike => ItemKind::Spike,
            KindArg::Improvement => ItemKind::Improvement,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum DifficultyArg {
    Easy,
    Medium,
    Hard,
}

impl From<DifficultyArg> for Difficulty {
    fn from(value: DifficultyArg) -> Self {
        match value {
            DifficultyArg::Easy => Self::Easy,
            DifficultyArg::Medium => Self::Medium,
            DifficultyArg::Hard => Self::Hard,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum StatusArg {
    Backlog,
    Ready,
    #[value(name = "in-progress")]
    InProgress,
    Blocked,
    Review,
    Done,
    Cancelled,
}

impl From<StatusArg> for Status {
    fn from(value: StatusArg) -> Self {
        match value {
            StatusArg::Backlog => Status::Backlog,
            StatusArg::Ready => Status::Ready,
            StatusArg::InProgress => Status::InProgress,
            StatusArg::Blocked => Status::Blocked,
            StatusArg::Review => Status::Review,
            StatusArg::Done => Status::Done,
            StatusArg::Cancelled => Status::Cancelled,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SprintArg {
    Auto,
    Current,
    Backlog,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SprintFilterArg {
    All,
    Current,
    Backlog,
}

impl From<SprintFilterArg> for SprintFilter {
    fn from(value: SprintFilterArg) -> Self {
        match value {
            SprintFilterArg::All => SprintFilter::All,
            SprintFilterArg::Current => SprintFilter::Current,
            SprintFilterArg::Backlog => SprintFilter::Backlog,
        }
    }
}
