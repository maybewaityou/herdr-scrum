use std::collections::HashMap;

use anyhow::Context;
use chrono::Local;

use crate::cli::{SprintArgs, SprintCloseArgs, SprintCommand, SprintCurrentArgs, SprintStartArgs};
use crate::commands::context::resolve_board;
use crate::config::Config;
use crate::domain::Status;
use crate::herdr::Herdr;
use crate::service::{clear_item_badges, refresh_workspace_summary, release_managed_tab};
use crate::store::{ItemFilter, SprintFilter, Store};

pub fn run(args: SprintArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    match args.command {
        SprintCommand::Start(args) => start(args, board_arg),
        SprintCommand::Current(args) => current(args, board_arg),
        SprintCommand::Close(args) => close(args, board_arg),
    }
}

fn start(args: SprintStartArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let config = Config::load();
    let days = args.days.unwrap_or_else(|| config.sprint_days());
    let name = args
        .name
        .unwrap_or_else(|| format!("sprint-{}", Local::now().format("%Y-%m-%d")));

    let sprint = store.start_sprint(board.id, &name, days, args.goal.as_deref())?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&sprint)?);
    } else {
        println!(
            "started {}  {} -> {}  ({} days)",
            sprint.name, sprint.starts_on, sprint.ends_on, days
        );
        if let Some(goal) = &sprint.goal {
            println!("goal: {goal}");
        }
    }

    Ok(())
}

fn current(args: SprintCurrentArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let last_sprint = store.last_closed_sprint(board.id)?;
    let Some(sprint) = store.current_sprint(board.id)? else {
        if args.json {
            println!(
                "{}",
                serde_json::json!({ "sprint": null, "last_sprint": last_sprint })
            );
        } else {
            println!("no active sprint on board {}", board.slug);
            if let Some(last) = &last_sprint {
                println!(
                    "last velocity: {} points ({})",
                    last.velocity_points.unwrap_or(0),
                    last.name
                );
            }
        }
        return Ok(());
    };

    let items = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::Current,
        },
    )?;

    if args.json {
        let payload = serde_json::json!({
            "sprint": sprint,
            "items": items,
            "last_sprint": last_sprint,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    let today = Local::now().date_naive();
    let days_left = sprint
        .days_left(today)
        .map(|days| format!("{days} days left"))
        .unwrap_or_else(|| "-".to_string());
    let total_days = sprint
        .total_days()
        .map(|days| format!("{days} days"))
        .unwrap_or_else(|| "-".to_string());
    println!(
        "{}  {} -> {}  ({total_days}, {days_left})",
        sprint.name, sprint.starts_on, sprint.ends_on
    );
    if let Some(goal) = &sprint.goal {
        println!("goal: {goal}");
    }
    if let Some(last) = &last_sprint {
        println!(
            "last velocity: {} points ({})",
            last.velocity_points.unwrap_or(0),
            last.name
        );
    }

    let mut counts: HashMap<Status, usize> = HashMap::new();
    for item in &items {
        *counts.entry(item.status).or_default() += 1;
    }
    let summary = Status::BOARD
        .iter()
        .map(|status| {
            format!(
                "{} {}",
                status.label(),
                counts.get(status).copied().unwrap_or(0)
            )
        })
        .collect::<Vec<_>>()
        .join("  ·  ");
    println!("items: {}  ({summary})", items.len());

    Ok(())
}

fn close(args: SprintCloseArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let summary = store.close_sprint(board.id)?;

    let herdr = Herdr::new();
    for item in &summary.carryover {
        // Best effort: closing a sprint must succeed even when Herdr is down.
        clear_item_badges(&herdr, item);
        release_managed_tab(&herdr, item);
    }
    refresh_workspace_summary(&herdr, &store, &board);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
        return Ok(());
    }

    println!(
        "closed {}  {} done item(s), {} points",
        summary.sprint.name, summary.done_count, summary.done_points
    );
    if summary.carryover_keys.is_empty() {
        println!("no carryover");
    } else {
        println!(
            "returned {} unfinished item(s) to the backlog: {}",
            summary.carryover_count,
            summary.carryover_keys.join(", ")
        );
    }

    Ok(())
}
