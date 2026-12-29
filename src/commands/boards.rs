use std::io::{IsTerminal, Write};

use anyhow::{Context, bail};
use jiff::ZonedDateTime;
use jiff::civil::Date;
use serde::Serialize;

use crate::cli::{
    BoardsArgs, BoardsCommand, BoardsDeleteArgs, BoardsRenameArgs, BoardsTargetArgs, GoalCommand,
};
use crate::commands::context::{Ctx, open_board, resolve_board};
use crate::commands::hub::{shared_json, timer_warning};
use crate::commands::refusal::with_advice;
use crate::config::{BackupConfig, Config};
use crate::domain::{Board, ProductGoal, ProductGoalState, SprintProgress};
use crate::output;
use crate::service::watch::BackgroundTimer;
use crate::service::{
    Backups, BoardOverview, automatic_backups, board_overview, delete_board, guard_unused,
    missing_repo, shared_boards, shell_quote,
};
use crate::store::{ItemFilter, SprintFilter, Store};
use crate::tui::ui::padded;

pub fn run(args: BoardsArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    match args.command {
        Some(BoardsCommand::Rename(rename)) => rename_board(rename, ctx),
        Some(BoardsCommand::Archive(target)) => set_archived(target, ctx, true),
        Some(BoardsCommand::Unarchive(target)) => set_archived(target, ctx, false),
        Some(BoardsCommand::Delete(args)) => delete(args).map_err(with_advice),
        Some(BoardsCommand::Share(target)) => share(target, ctx),
        Some(BoardsCommand::Unshare(target)) => unshare(target, ctx),
        Some(BoardsCommand::Goal(goal)) => product_goal(goal.command, ctx),
        None => list(args.json, args.archived, ctx.config),
    }
}

#[derive(Serialize)]
struct ListedBoard {
    #[serde(flatten)]
    board: Board,
    /// There is no directory at `repo_root` any more.
    repo_missing: bool,
    /// The active one.
    sprint: Option<ListedSprint>,
    in_progress: u32,
    blocked: u32,
    /// How many items wait for the human.
    your_turn: usize,
    /// `null` unless the board is shared with other machines.
    shared: Option<serde_json::Value>,
}

#[derive(Serialize)]
struct ListedSprint {
    name: String,
    starts_on: String,
    ends_on: String,
    days_left: Option<i64>,
    /// `null` within the timebox.
    days_overdue: Option<i64>,
    progress: SprintProgress,
}

impl ListedBoard {
    fn new(overview: BoardOverview, today: Date) -> Self {
        let sprint = overview.sprint.map(|(sprint, progress)| ListedSprint {
            days_left: sprint.days_left(today),
            days_overdue: sprint.days_overdue(today),
            name: sprint.name,
            starts_on: sprint.starts_on,
            ends_on: sprint.ends_on,
            progress,
        });
        Self {
            repo_missing: missing_repo(&overview.board).is_some(),
            board: overview.board,
            sprint,
            in_progress: overview.in_progress,
            blocked: overview.blocked,
            your_turn: overview.your_turns.len(),
            shared: overview.shared.as_ref().map(shared_json),
        }
    }

    /// Such as `your turn: 2 · 3 in progress · 1 blocked · sprint-4: 12/40pt, 5d left`, and
    /// `· shared` if it is.
    fn numbers(&self) -> String {
        let sprint = match &self.sprint {
            Some(sprint) => {
                let progress = match sprint.progress {
                    SprintProgress::Points { done, total } => format!("{done}/{total}pt"),
                    SprintProgress::Items { done, total } => format!("{done}/{total} items"),
                };
                let days = match (sprint.days_overdue, sprint.days_left) {
                    (Some(days), _) => format!(", overdue {days}d"),
                    (None, Some(days)) => format!(", {days}d left"),
                    (None, None) => String::new(),
                };
                format!("{}: {progress}{days}", sprint.name)
            }
            None => "no active sprint".to_string(),
        };
        let shared = match &self.shared {
            Some(shared) if shared["problem"].is_null() => " · shared",
            Some(_) => " · shared, WARNING: see `hub status`",
            None => "",
        };
        format!(
            "your turn: {} · {} in progress · {} blocked · {sprint}{shared}",
            self.your_turn, self.in_progress, self.blocked
        )
    }
}

fn list(json: bool, archived: bool, config: &Config) -> anyhow::Result<()> {
    let store = Store::open_default_for_reading().context("open scrum database")?;
    let today = ZonedDateTime::now().date();
    let boards = store.list_boards()?.into_iter();
    let boards: Vec<ListedBoard> = boards
        .filter(|board| board.archived_at.is_some() == archived)
        .map(|board| {
            let overview = board_overview(&store, config, board)?;
            Ok(ListedBoard::new(overview, today))
        })
        .collect::<anyhow::Result<_>>()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&boards)?);
        return Ok(());
    }

    if boards.is_empty() {
        if archived {
            println!("no archived boards");
        } else {
            println!("no boards");
        }
        return Ok(());
    }

    println!("{:<4} {:<24} {:<24} REPO", "ID", "SLUG", "NAME");
    for listed in boards {
        let board = &listed.board;
        println!(
            "{:<4} {} {} {}{}",
            board.id,
            padded(&board.slug, 24),
            padded(&board.name, 24),
            board.repo_root.as_deref().unwrap_or("-"),
            if listed.repo_missing {
                " (missing)"
            } else {
                ""
            }
        );
        println!("{:<4} {}", "", listed.numbers());
    }

    Ok(())
}

fn rename_board(args: BoardsRenameArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let board = store.rename_board(board.id, &args.name)?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&board)?);
    } else {
        println!("renamed board {} -> {}", board.slug, board.name);
    }

    Ok(())
}

/// The board that `slug` names, or that of the current repository.
fn target(store: &mut Store, slug: Option<&str>, ctx: Ctx<'_>) -> anyhow::Result<Board> {
    match slug {
        Some(value) => store
            .board_by_slug_or_id(value)?
            .ok_or_else(|| anyhow::anyhow!("board not found: {value}")),
        None => Ok(resolve_board(store, ctx)?.board),
    }
}

fn share(args: BoardsTargetArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = target(&mut store, args.slug.as_deref(), ctx)?;
    shared_boards::share(&mut store, &board, ctx.config)?;
    if args.json {
        let shared = store.shared_board(board.id)?;
        let shared = shared.as_ref().map(shared_json);
        println!("{}", serde_json::to_string_pretty(&shared)?);
    } else {
        println!("board {} is shared with your other machines", board.slug);
        println!(
            "the hub gets a copy whenever one of them has it open; `herdr-scrum boards unshare \
             {}` ends that",
            board.slug
        );
    }
    if let Some(warning) = timer_warning(&BackgroundTimer::new().status()) {
        eprintln!("warning: {warning}");
    }
    Ok(())
}

fn unshare(args: BoardsTargetArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = target(&mut store, args.slug.as_deref(), ctx)?;
    let was_shared = shared_boards::unshare(&mut store, &board)?;
    if args.json {
        println!(
            "{}",
            serde_json::json!({ "board": board.slug, "was_shared": was_shared })
        );
    } else if was_shared {
        println!(
            "board {} is not shared any more; the hub has deleted its copy",
            board.slug
        );
    } else {
        println!("board {} is not shared", board.slug);
    }
    Ok(())
}

fn set_archived(args: BoardsTargetArgs, ctx: Ctx<'_>, archive: bool) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = target(&mut store, args.slug.as_deref(), ctx)?;

    let board = if archive {
        store.archive_board(board.id)?
    } else {
        store.unarchive_board(board.id)?
    };

    if args.json {
        println!("{}", serde_json::to_string_pretty(&board)?);
    } else if archive {
        println!("board {} archived", board.slug);
    } else {
        println!("board {} unarchived", board.slug);
    }

    Ok(())
}

fn delete(args: BoardsDeleteArgs) -> anyhow::Result<()> {
    // Not the settings of `Ctx`: those are the defaults if the file cannot be read, and
    // then the board would be gone without the backup that the user counts on.
    let config = Config::try_load()
        .context("nothing was deleted, because the settings may name a directory for backups")?
        .backup;
    let mut store = Store::open_default().context("open scrum database")?;
    let board = board_to_delete(&store, &args.board)?;
    // Only to show them: the human may still go on with one before they answer.
    let texts: Vec<String> = guard_unused(&store, &board)?
        .iter()
        .filter_map(|text| Some(format!("{}: {}", text.what, text.shown_path()?)))
        .collect();

    let everything = ItemFilter {
        status: None,
        sprint: SprintFilter::All,
        include_archived: true,
    };
    let items = store.list_items(board.id, everything)?.len();
    let sprints = store.list_sprints(board.id)?.len();
    let contents = format!("{}, {}", counted(items, "item"), counted(sprints, "sprint"));
    let backups = if args.with_backups {
        Backups::Delete
    } else {
        Backups::Keep
    };
    let repo = board.repo_root.as_deref().unwrap_or("none");
    let missing = missing_repo(&board).map_or("", |_| " (missing)");
    // Not to stdout, which is for the result.
    eprintln!("board:      {} ({})", board.slug, board.name);
    eprintln!("repository: {repo}{missing}; its files and branches stay");
    eprintln!("contents:   {contents}");
    if !texts.is_empty() {
        let count = counted(texts.len(), "text");
        eprintln!("unsaved:    {count} that you wrote; deleted as well, and in no backup:");
        for text in texts {
            eprintln!("  - {text}");
        }
    }
    eprintln!("backup:     {}", backup_plan(&board, &config, backups)?);
    if !args.yes {
        confirm(&board)?;
    }

    let deleted = delete_board(&mut store, &board, &config, backups)?;
    if args.json {
        let summary = serde_json::json!({
            "board": board,
            "items": items,
            "sprints": sprints,
            "backup": deleted.backup,
            "deleted_backups": deleted.deleted_backups,
            "deleted_texts": deleted.deleted_texts,
        });
        println!("{}", serde_json::to_string_pretty(&summary)?);
        return Ok(());
    }
    println!("deleted board {} ({contents})", board.slug);
    if let Some(path) = deleted.backup {
        println!("backup: {}", path.display());
        println!(
            "to get it back: herdr-scrum restore --from {} --as-slug {}",
            shell_quote(&path.to_string_lossy()),
            board.slug
        );
    }
    if !deleted.deleted_texts.is_empty() {
        let count = counted(deleted.deleted_texts.len(), "unsaved text");
        println!("deleted {count}: {}", deleted.deleted_texts.join(", "));
    }
    if !deleted.deleted_backups.is_empty() {
        let count = counted(deleted.deleted_backups.len(), "automatic backup");
        println!("deleted {count}");
    }
    Ok(())
}

/// The board called `value`, which can be its slug or its id.
fn board_to_delete(store: &Store, value: &str) -> anyhow::Result<Board> {
    let board = store
        .board_by_slug_or_id(value)?
        .with_context(|| format!("board not found: {value}"))?;
    if board.slug != value
        && let Some(other) = store.board_by_slug(value)?
    {
        bail!(
            "{value} is the id of board {} and the slug of board {}; \
             give the slug of the first or the id of the second",
            board.slug,
            other.id
        );
    }
    Ok(board)
}

/// What happens to the backups of the board, and whether it can be restored.
fn backup_plan(board: &Board, config: &BackupConfig, backups: Backups) -> anyhow::Result<String> {
    Ok(match (backups, &config.dir) {
        (Backups::Keep, Some(dir)) => format!("written to {dir} first"),
        (Backups::Keep, None) => {
            "none, so the board CANNOT be restored; set `[backup] dir` to get one".to_string()
        }
        (Backups::Delete, _) => {
            let count = automatic_backups(board, config)?.len();
            let existing = counted(count, "automatic backup");
            format!("none will be left, {existing} included, so the board CANNOT be restored")
        }
    })
}

/// Have the human type the slug of the board.
fn confirm(board: &Board) -> anyhow::Result<()> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() || !output::stderr().is_terminal() {
        bail!("nothing was deleted: confirm it in a terminal, or pass --yes");
    }
    eprint!("Type {} to delete the board: ", board.slug);
    output::stderr().flush()?;
    let mut answer = String::new();
    stdin.read_line(&mut answer).context("read the answer")?;
    if answer.trim() != board.slug {
        bail!("nothing was deleted: that is not {}", board.slug);
    }
    Ok(())
}

/// Such as `1 item` or `2 items`.
fn counted(count: usize, what: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {what}{plural}")
}

fn product_goal(command: GoalCommand, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let only_reads = matches!(command, GoalCommand::Show(_));
    let (mut store, board) = open_board(ctx, only_reads)?;
    match command {
        GoalCommand::Set(args) => {
            let goal = store.set_product_goal(board.id, &args.text)?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&goal)?);
            } else {
                println!("Product Goal for {}: {}", board.slug, goal.text);
            }
        }
        GoalCommand::Show(args) => {
            let goals = store.product_goals(board.id)?;
            let active = goals
                .iter()
                .find(|goal| goal.state == ProductGoalState::Active);
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "active": active,
                        "history": goals
                            .iter()
                            .filter(|goal| goal.state != ProductGoalState::Active)
                            .collect::<Vec<_>>(),
                    }))?
                );
                return Ok(());
            }
            match active {
                Some(goal) => println!(
                    "Product Goal: {} (since {})",
                    goal.text,
                    day(&goal.created_at)
                ),
                None => println!("no active Product Goal; set one with `boards goal set \"...\"`"),
            }
            for goal in goals
                .iter()
                .filter(|goal| goal.state != ProductGoalState::Active)
            {
                print_closed_goal(goal);
            }
        }
        GoalCommand::Achieve(args) => close_goal(
            &mut store,
            &board,
            ProductGoalState::Achieved,
            args.note,
            args.json,
        )?,
        GoalCommand::Abandon(args) => close_goal(
            &mut store,
            &board,
            ProductGoalState::Abandoned,
            args.note,
            args.json,
        )?,
    }
    Ok(())
}

fn close_goal(
    store: &mut Store,
    board: &Board,
    state: ProductGoalState,
    note: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let goal = store.close_product_goal(board.id, state, note.as_deref())?;
    if json {
        println!("{}", serde_json::to_string_pretty(&goal)?);
    } else {
        println!("Product Goal {}: {}", goal.state, goal.text);
    }
    Ok(())
}

fn print_closed_goal(goal: &ProductGoal) {
    let note = goal
        .note
        .as_deref()
        .map(|note| format!(" — {note}"))
        .unwrap_or_default();
    println!(
        "  {} {} → {}: {}{note}",
        goal.state,
        day(&goal.created_at),
        goal.closed_at.as_deref().map(day).unwrap_or("-"),
        goal.text
    );
}

fn day(stamp: &str) -> &str {
    stamp.get(..10).unwrap_or(stamp)
}
