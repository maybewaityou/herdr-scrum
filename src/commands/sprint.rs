//! `sprint`: starting, scheduling, editing, showing, closing and cancelling sprints, and the Sprint
//! Review.

use std::collections::HashMap;

use anyhow::{Context, anyhow};
use jiff::ZonedDateTime;

use crate::cli::{
    SprintArgs, SprintCancelArgs, SprintCloseArgs, SprintCommand, SprintCurrentArgs,
    SprintEditArgs, SprintReviewArgs, SprintScheduleArgs, SprintStartArgs,
};
use crate::commands::context::{Ctx, look_up_board, look_up_own_board, resolve_board};
use crate::commands::item::{Listed, Starts, warn_left_open};
use crate::domain::{Message, ShownItem, Status};
use crate::herdr::Herdr;
use crate::service::flow::EndedSprint;
use crate::service::sprint_events::{DocumentOutcome, event_sprint};
use crate::service::{flow, increment, refresh_workspace_summary, release_items};
use crate::store::{ItemFilter, SprintEdit, SprintFilter, Store};

pub fn run(args: SprintArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    match args.command {
        SprintCommand::Start(args) => start(args, ctx),
        SprintCommand::Schedule(args) => schedule(args, ctx),
        SprintCommand::Edit(args) => edit(args, ctx),
        SprintCommand::Current(args) => current(args, ctx),
        SprintCommand::Close(args) => close(args, ctx),
        SprintCommand::Review(args) => review(args, ctx),
        SprintCommand::Cancel(args) => cancel(args, ctx),
    }
}

fn cancel(args: SprintCancelArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let EndedSprint { summary, saved } = flow::cancel_sprint(&mut store, &board, &args.reason)?;
    release_carryover(
        &store,
        &board,
        &summary.carryover,
        ctx.config.workspace_mode_for(&board.slug),
    );

    if args.json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
        return Ok(());
    }
    println!(
        "cancelled {}: {}",
        summary.sprint.name,
        summary.sprint.cancel_reason.as_deref().unwrap_or("-")
    );
    if summary.carryover_keys.is_empty() {
        println!("no unfinished items");
    } else {
        println!(
            "returned {} unfinished item(s) to the backlog: {}",
            summary.carryover_count,
            summary.carryover_keys.join(", ")
        );
    }
    print_saved(&saved);
    if summary.done_count > 0 {
        println!(
            "{} done item(s) ({} points) stay with the sprint; a cancelled sprint is not counted in velocity",
            summary.done_count, summary.done_points
        );
    }
    Ok(())
}

/// What has become of the work on the items that were at other Machines.
fn print_saved(saved: &[(String, Message)]) {
    for (key, note) in saved {
        println!("{key}: {note}");
    }
}

/// Best effort: ending a sprint must succeed even when Herdr is down.
fn release_carryover(
    store: &Store,
    board: &crate::domain::Board,
    carryover: &[crate::domain::Item],
    mode: crate::config::WorkspaceMode,
) {
    let herdr = Herdr::new();
    warn_left_open(&release_items(&herdr, store, carryover, mode));
    refresh_workspace_summary(&herdr, store, board, mode);
}

fn review(args: SprintReviewArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (mut store, board) = if args.print && args.feedback.is_empty() {
        look_up_board(ctx)?
    } else {
        look_up_own_board(ctx)?
    };
    let config = ctx.config;
    let sprint = event_sprint(&store, board.id, args.sprint.as_deref())?;

    let mut written = None;
    let mut skipped = None;
    let (created, review) = if args.print {
        let created = increment::add_feedback_batch(&mut store, &board, &sprint, &args.feedback)?;
        let review = increment::build_sprint_review(&store, config, &board, &sprint)?;
        (created, review)
    } else {
        let path = match args.out.as_deref() {
            Some(path) => std::path::PathBuf::from(path),
            None => increment::review_doc_path(&board, &sprint).ok_or_else(|| {
                anyhow!(
                    "board {} has no repository root; pass --out or --print",
                    board.slug
                )
            })?,
        };
        let result = increment::write_sprint_review(
            &mut store,
            config,
            &board,
            &sprint,
            &args.feedback,
            &path,
            args.force,
        )?;
        match result.outcome {
            DocumentOutcome::Written => written = Some(path),
            DocumentOutcome::Kept => skipped = Some(path),
        }
        let review = increment::build_sprint_review(&store, config, &board, &sprint)?;
        (result.created, review)
    };

    if args.json {
        let mut payload = serde_json::to_value(&review)?;
        payload["created_feedback"] =
            serde_json::to_value(created.iter().map(ShownItem).collect::<Vec<_>>())?;
        payload["path"] =
            serde_json::json!(written.as_ref().map(|path| path.display().to_string()));
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }
    if args.print {
        print!("{}", increment::render_sprint_review_markdown(&review));
    }
    for item in &created {
        println!(
            "feedback {} added to the Product Backlog: {}",
            item.key, item.title
        );
    }
    println!(
        "increment: {} item(s), {} points; {} excluded by the Definition of Done",
        review.increment.len(),
        review.increment_points,
        review.excluded.len()
    );
    if let Some(path) = written {
        println!("wrote {}", path.display());
    }
    if let Some(path) = skipped {
        println!(
            "{} already exists; pass --force to regenerate it",
            path.display()
        );
    }
    Ok(())
}

fn default_sprint_name() -> String {
    format!("sprint-{}", ZonedDateTime::now().strftime("%Y-%m-%d"))
}

fn start(args: SprintStartArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;

    let sprint = if let Some(planned) = args.from_planned {
        if args.name.is_some() || args.days.is_some() || args.goal.is_some() {
            return Err(anyhow!(
                "--from-planned cannot be combined with --name, --days or --goal"
            ));
        }
        store.start_planned_sprint(board.id, &planned)?
    } else {
        let config = ctx.config;
        let days = args.days.unwrap_or_else(|| config.sprint_days());
        let name = args.name.unwrap_or_else(default_sprint_name);
        store.start_sprint(board.id, &name, days, args.goal.as_deref())?
    };
    let sprint = match args.capacity {
        Some(capacity) => store.set_sprint_capacity(board.id, sprint.id, Some(capacity))?,
        None => sprint,
    };
    let config = ctx.config;
    let forecast = flow::velocity_forecast(
        &store.list_sprints(board.id)?,
        config.sprint.forecast_sprints(),
    );
    let committed: u32 = store
        .list_items_for_sprint(board.id, sprint.id, false)?
        .iter()
        .filter(|item| item.status != Status::Cancelled)
        .filter_map(|item| item.points)
        .sum();

    if args.json {
        let mut payload = serde_json::to_value(&sprint)?;
        payload["forecast"] = serde_json::to_value(forecast)?;
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        let days = sprint.total_days().unwrap_or(0);
        println!(
            "started {}  {} -> {}  ({} days)",
            sprint.name, sprint.starts_on, sprint.ends_on, days
        );
        if let Some(goal) = &sprint.goal {
            println!("goal: {goal}");
        }
        print_forecast(forecast, sprint.capacity_points, committed);
    }

    Ok(())
}

/// Suggest a capacity from recent velocity and flag overcommitment.
fn print_forecast(forecast: Option<flow::VelocityForecast>, capacity: Option<u32>, committed: u32) {
    let Some(forecast) = forecast else {
        return;
    };
    println!(
        "forecast: {} points/sprint (last {} closed: {}–{})",
        forecast.average_points, forecast.sprints, forecast.min_points, forecast.max_points
    );
    match capacity {
        None => println!(
            "suggested capacity: {} (set it with `sprint edit --capacity {}`)",
            forecast.average_points, forecast.average_points
        ),
        Some(capacity) if capacity > forecast.max_points => {
            println!("note: capacity {capacity} is above every recent sprint's velocity")
        }
        Some(_) => {}
    }
    if committed > forecast.max_points {
        println!(
            "note: {committed} points are already planned, above every recent sprint's velocity"
        );
    }
}

fn schedule(args: SprintScheduleArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let config = ctx.config;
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

fn edit(args: SprintEditArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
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
    let board = resolve_board(&mut store, ctx)?.board;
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

fn current(args: SprintCurrentArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_board(ctx)?;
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
        let starts = Starts::of(&store, &board, ctx.config)?;
        let steps = store.steps(board.id)?;
        let payload = serde_json::json!({
            "sprint": sprint,
            "items": Listed::all(&items, &starts, &steps),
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
        *counts.entry(item.column()).or_default() += 1;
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

fn close(args: SprintCloseArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let goal_met = args.goal_met.map(Into::into);
    let EndedSprint { summary, saved } =
        flow::close_sprint(&mut store, &board, goal_met, args.goal_note.as_deref())?;
    let progress = summary.sprint.goal_progress.unwrap_or_default();
    let config = ctx.config;
    let tag = match increment::tag_increment(config, &board, &summary.sprint) {
        Ok(tag) => tag,
        Err(error) => {
            eprintln!("warning: increment tag: {error:#}");
            None
        }
    };

    release_carryover(
        &store,
        &board,
        &summary.carryover,
        ctx.config.workspace_mode_for(&board.slug),
    );

    if args.json {
        let mut payload = serde_json::to_value(&summary)?;
        payload["goal_progress"] = serde_json::to_value(progress)?;
        payload["tag"] = serde_json::json!(tag);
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
    if let Some(tag) = &tag {
        println!("tagged the increment as {tag}");
    }
    if progress.total > 0 {
        println!("goal items:  {}/{} done", progress.done, progress.total);
    }
    if summary.scope_added_points > 0 || summary.scope_removed_points > 0 {
        println!(
            "scope change: +{} / -{} points after the first day",
            summary.scope_added_points, summary.scope_removed_points
        );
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
    print_saved(&saved);
    if summary.archived_count > 0 {
        println!(
            "kept {} archived item(s) archived ({} points)",
            summary.archived_count, summary.archived_points
        );
    }

    Ok(())
}
