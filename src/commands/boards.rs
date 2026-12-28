use anyhow::Context;
use jiff::ZonedDateTime;
use jiff::civil::Date;
use serde::Serialize;

use crate::cli::{BoardsArgs, BoardsCommand, BoardsRenameArgs, BoardsTargetArgs, GoalCommand};
use crate::commands::context::{Ctx, open_board, resolve_board};
use crate::config::Config;
use crate::domain::{Board, ProductGoal, ProductGoalState, SprintProgress};
use crate::service::{BoardOverview, board_overview, missing_repo};
use crate::store::Store;
use crate::tui::ui::padded;

pub fn run(args: BoardsArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    match args.command {
        Some(BoardsCommand::Rename(rename)) => rename_board(rename, ctx),
        Some(BoardsCommand::Archive(target)) => set_archived(target, ctx, true),
        Some(BoardsCommand::Unarchive(target)) => set_archived(target, ctx, false),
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
        }
    }

    /// Such as `your turn: 2 · 3 in progress · 1 blocked · sprint-4: 12/40pt, 5d left`.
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
        format!(
            "your turn: {} · {} in progress · {} blocked · {sprint}",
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

fn set_archived(args: BoardsTargetArgs, ctx: Ctx<'_>, archive: bool) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = match args.slug.as_deref() {
        Some(value) => store
            .board_by_slug_or_id(value)?
            .ok_or_else(|| anyhow::anyhow!("board not found: {value}"))?,
        None => resolve_board(&mut store, ctx)?.board,
    };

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
