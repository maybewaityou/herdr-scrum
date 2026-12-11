use std::collections::HashMap;

use anyhow::{Context, anyhow};
use jiff::ZonedDateTime;

use crate::cli::{
    SprintArgs, SprintCloseArgs, SprintCommand, SprintCurrentArgs, SprintEditArgs,
    SprintScheduleArgs, SprintStartArgs,
};
use crate::commands::context::resolve_board;
use crate::config::Config;
use crate::domain::Status;
use crate::herdr::Herdr;
use crate::service::{clear_item_badges, refresh_workspace_summary, release_managed_tab};
use crate::store::{ItemFilter, SprintEdit, SprintFilter, Store};

pub fn run(args: SprintArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    match args.command {
        SprintCommand::Start(args) => start(args, board_arg),
        SprintCommand::Schedule(args) => schedule(args, board_arg),
        SprintCommand::Edit(args) => edit(args, board_arg),
        SprintCommand::Current(args) => current(args, board_arg),
        SprintCommand::Close(args) => close(args, board_arg),
    }
}

fn default_sprint_name() -> String {
    format!("sprint-{}", ZonedDateTime::now().strftime("%Y-%m-%d"))
}

fn start(args: SprintStartArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;

    let sprint = if let Some(planned) = args.from_planned {
        if args.name.is_some() || args.days.is_some() || args.goal.is_some() {
            return Err(anyhow!(
                "--from-planned cannot be combined with --name, --days or --goal"
            ));
        }
        store.start_planned_sprint(board.id, &planned)?
    } else {
        let config = Config::load();
        let days = args.days.unwrap_or_else(|| config.sprint_days());
        let name = args.name.unwrap_or_else(default_sprint_name);
        store.start_sprint(board.id, &name, days, args.goal.as_deref())?
    };
    let sprint = match args.capacity {
        Some(capacity) => store.set_sprint_capacity(board.id, sprint.id, Some(capacity))?,
        None => sprint,
    };

    if args.json {
        println!("{}", serde_json::to_string_pretty(&sprint)?);
    } else {
        let days = sprint.total_days().unwrap_or(0);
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

fn schedule(args: SprintScheduleArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let config = Config::load();
    let days = args.days.unwrap_or_else(|| config.sprint_days());
    let name = args.name.unwrap_or_else(default_sprint_name);

    let sprint = store.schedule_sprint(board.id, &name, days, args.goal.as_deref())?;
    let sprint = match args.capacity {
        Some(capacity) => store.set_sprint_capacity(board.id, sprint.id, Some(capacity))?,
        None => sprint,
    };

    if args.json {
        println!("{}", serde_json::to_string_pretty(&sprint)?);
    } else {
        let days = sprint.total_days().unwrap_or(0);
        println!(
            "planned {}  {} -> {}  ({} days)",
            sprint.name, sprint.starts_on, sprint.ends_on, days
        );
        if let Some(goal) = &sprint.goal {
            println!("goal: {goal}");
        }
    }

    Ok(())
}

fn edit(args: SprintEditArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    if args.name.is_none()
        && args.days.is_none()
        && args.goal.is_none()
        && !args.clear_goal
        && args.capacity.is_none()
        && !args.clear_capacity
    {
        return Err(anyhow!(
            "nothing to edit; pass --name, --days, --goal, --capacity or a --clear-* flag"
        ));
    }

    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let sprint = match &args.sprint {
        Some(name) => store
            .sprint_by_name(board.id, name)?
            .ok_or_else(|| anyhow!("sprint not found: {name}"))?,
        None => store
            .current_sprint(board.id)?
            .ok_or_else(|| anyhow!("no active sprint on board {}", board.slug))?,
    };

    let goal = if args.clear_goal {
        Some(None)
    } else {
        args.goal.map(Some)
    };
    let updated = store.update_sprint(
        board.id,
        sprint.id,
        &SprintEdit {
            name: args.name,
            days: args.days,
            goal,
        },
    )?;
    let updated = if args.clear_capacity {
        store.set_sprint_capacity(board.id, updated.id, None)?
    } else if let Some(capacity) = args.capacity {
        store.set_sprint_capacity(board.id, updated.id, Some(capacity))?
    } else {
        updated
    };

    if args.json {
        println!("{}", serde_json::to_string_pretty(&updated)?);
    } else {
        let days = updated.total_days().unwrap_or(0);
        println!(
            "edited {}  {} -> {}  ({} days)",
            updated.name, updated.starts_on, updated.ends_on, days
        );
        match &updated.goal {
            Some(goal) => println!("goal: {goal}"),
            None => println!("goal: (none)"),
        }
    }

    Ok(())
}

fn current(args: SprintCurrentArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let last_sprint = store.last_closed_sprint(board.id)?;
    let next_sprint = store.next_planned_sprint(board.id)?;
    let Some(sprint) = store.current_sprint(board.id)? else {
        if args.json {
            println!(
                "{}",
                serde_json::json!({
                    "sprint": null,
                    "last_sprint": last_sprint,
                    "next_sprint": next_sprint,
                })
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
            if let Some(next) = &next_sprint {
                print_next_planned(next);
            }
        }
        return Ok(());
    };

    let items = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::Current,
            include_archived: false,
        },
    )?;

    if args.json {
        let payload = serde_json::json!({
            "sprint": sprint,
            "items": items,
            "last_sprint": last_sprint,
            "next_sprint": next_sprint,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    let today = ZonedDateTime::now().date();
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
    if let Some(capacity) = sprint.capacity_points {
        println!("capacity: {capacity} points");
    }
    if let Some(last) = &last_sprint {
        println!(
            "last velocity: {} points ({})",
            last.velocity_points.unwrap_or(0),
            last.name
        );
    }
    if let Some(next) = &next_sprint {
        print_next_planned(next);
    }
    if let Some(days_left) = sprint.days_left(today)
        && days_left <= 1
    {
        println!(
            "warning: {} ends on {}; close it with `sprint close`",
            sprint.name, sprint.ends_on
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

fn print_next_planned(sprint: &crate::domain::Sprint) {
    let days = sprint
        .total_days()
        .map(|days| format!("{days} days"))
        .unwrap_or_else(|| "-".to_string());
    println!("next planned: {} ({days})", sprint.name);
}

fn close(args: SprintCloseArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let summary = store.close_sprint_with_goal(
        board.id,
        args.goal_met.map(Into::into),
        args.goal_note.as_deref(),
    )?;
    let progress = summary.sprint.goal_progress.unwrap_or_default();

    let herdr = Herdr::new();
    for item in &summary.carryover {
        // Best effort: closing a sprint must succeed even when Herdr is down.
        clear_item_badges(&herdr, &store, item);
        release_managed_tab(&herdr, &store, item);
    }
    refresh_workspace_summary(&herdr, &store, &board);

    if args.json {
        let mut payload = serde_json::to_value(&summary)?;
        payload["goal_progress"] = serde_json::to_value(progress)?;
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    println!(
        "closed {}  {} done item(s), {} points",
        summary.sprint.name, summary.done_count, summary.done_points
    );
    if let Some(goal) = &summary.sprint.goal {
        println!("sprint goal: {goal}");
    }
    if progress.total > 0 {
        println!("goal items:  {}/{} done", progress.done, progress.total);
    }
    match summary.sprint.goal_met {
        Some(outcome) => {
            let note = summary
                .sprint
                .goal_note
                .as_deref()
                .map(|note| format!(" — {note}"))
                .unwrap_or_default();
            println!("goal {}{note}", outcome.label());
        }
        None if summary.sprint.goal.is_some() => {
            let hint = progress
                .suggested_outcome()
                .map(|outcome| format!(" (goal items suggest `{outcome}`)"))
                .unwrap_or_default();
            println!("goal outcome not recorded; pass --goal-met yes|partial|no next time{hint}");
        }
        None => {}
    }
    if summary.carryover_keys.is_empty() {
        println!("no carryover");
    } else {
        println!(
            "returned {} unfinished item(s) to the backlog: {}",
            summary.carryover_count,
            summary.carryover_keys.join(", ")
        );
    }
    if summary.archived_count > 0 {
        println!(
            "kept {} archived item(s) archived ({} points)",
            summary.archived_count, summary.archived_points
        );
    }

    Ok(())
}
