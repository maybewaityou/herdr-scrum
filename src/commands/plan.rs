//! `plan`: previewing a sprint plan in JSON, and starting or extending a sprint with it.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use jiff::ZonedDateTime;

use crate::cli::{PlanArgs, PlanMode};
use crate::commands::context::{Ctx, open_board};
use crate::commands::refusal::with_advice;
use crate::domain::{Board, Difficulty, Message, ShownItem};
use crate::service::{
    SprintPlan, guard_plan_machines, parse_plan, plan_warnings, requirements_doc_path,
    save_requirements_doc, validate_requirements_document,
};

pub fn run(args: PlanArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (mut store, board) = open_board(ctx, args.dry_run)?;
    let config = ctx.config;

    let text = read_plan(&args.from)?;
    let default_days = args.days.unwrap_or_else(|| config.sprint_days());
    let mut plan = parse_plan(&text, default_days)?;

    if let Some(days) = args.days {
        if !crate::domain::is_valid_sprint_length(days) {
            bail!(
                "sprint days must be 1..={}, got {days}",
                crate::domain::MAX_SPRINT_DAYS
            );
        }
        plan.days = days;
    }

    if let Some(path) = args.doc.as_deref() {
        if plan.requirements.is_some() {
            bail!(
                "the plan already contains a `requirements` document; use either `--doc` or the JSON field"
            );
        }
        let document = std::fs::read_to_string(path)
            .with_context(|| format!("read requirements document {path}"))?;
        plan.requirements = validate_requirements_document(&document)?;
        if plan.requirements.is_none() {
            bail!("requirements document {path} is empty");
        }
    }

    guard_plan_machines(&store, &board, config, &plan).map_err(with_advice)?;

    let active = store.current_sprint(board.id)?;
    match args.mode {
        PlanMode::New => {
            if let Some(active) = &active {
                bail!(
                    "{} is active on board {}; close it first, or use --mode append",
                    active.name,
                    board.slug
                );
            }
        }
        PlanMode::Append => {
            if args.name.is_some() || args.days.is_some() {
                bail!("--name and --days are not valid with --mode append");
            }
            let Some(active) = &active else {
                bail!("no active sprint on board {}; start one first", board.slug);
            };
            // It keeps its own, which the preview has to show.
            plan.goal.clone_from(&active.goal);
            if let Some(days) = active.total_days() {
                plan.days = u32::try_from(days)?;
            }
        }
    }

    let name = match args.mode {
        PlanMode::New => args
            .name
            .unwrap_or_else(|| format!("sprint-{}", ZonedDateTime::now().strftime("%Y-%m-%d"))),
        PlanMode::Append => active
            .as_ref()
            .map(|sprint| sprint.name.clone())
            .unwrap_or_default(),
    };

    let repo_root = board
        .repo_root
        .as_deref()
        .map(PathBuf::from)
        .filter(|path| path.is_dir());
    let already_linked = active
        .as_ref()
        .and_then(|sprint| sprint.requirements_path.as_deref())
        .is_some();

    let document_target = if plan.requirements.is_some() {
        match (args.mode, repo_root.as_deref()) {
            // Appending to a sprint that already has a document keeps it,
            // unless the caller explicitly passes a new --doc.
            (PlanMode::Append, _) if already_linked && args.doc.is_none() => None,
            (_, Some(root)) => Some(requirements_doc_path(root, &name)),
            (_, None) => bail!(
                "board {} has no repository root, so the requirements document cannot be saved",
                board.slug
            ),
        }
    } else {
        None
    };

    let document_label = document_target
        .as_deref()
        .map(|path| display_path(path, repo_root.as_deref()));
    let warnings = plan_warnings(&store, &board, config, &plan)?;

    if args.dry_run {
        print_preview(
            &board,
            args.mode,
            &name,
            &plan,
            &warnings,
            document_label.as_deref(),
            args.json,
        )?;
        return Ok(());
    }

    let document_path = match (document_target.as_deref(), repo_root.as_deref()) {
        (Some(_), Some(root)) => {
            let document = plan
                .requirements
                .as_deref()
                .expect("document target implies a requirements document");
            let path = save_requirements_doc(root, &name, document)?;
            Some(display_path(&path, Some(root)))
        }
        _ => None,
    };

    let new_items = plan.new_items();
    let reused = plan.reused_items();
    let planned = match args.mode {
        PlanMode::New => store.start_sprint_with_plan(
            board.id,
            &name,
            plan.days,
            plan.goal.as_deref(),
            &new_items,
            &reused,
        ),
        PlanMode::Append => store.append_items_to_sprint(board.id, &new_items, &reused),
    };
    let (sprint, created, reused) = planned.map_err(|error| with_advice(error.into()))?;
    // Reused backlog items keep their own row, so their goal flag is applied
    // after the plan lands.
    let mut reused = reused;
    for item in plan.items.iter().filter(|item| item.goal_item) {
        if let Some(key) = &item.existing_key {
            let updated = store.set_goal_item(board.id, key, true)?;
            if let Some(slot) = reused
                .iter_mut()
                .find(|candidate| candidate.key == updated.key)
            {
                *slot = updated;
            }
        }
    }
    let sprint = match document_path.as_deref() {
        Some(path) => store.set_sprint_requirements(board.id, sprint.id, Some(path))?,
        None => sprint,
    };

    if args.json {
        let payload = serde_json::json!({
            "mode": mode_label(args.mode),
            "sprint": &sprint,
            "items": created.iter().map(ShownItem).collect::<Vec<_>>(),
            "reused": reused.iter().map(ShownItem).collect::<Vec<_>>(),
            "requirements_path": document_path,
            "warnings": &warnings,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    for warning in &warnings {
        eprintln!("warning: {warning}");
    }

    match args.mode {
        PlanMode::New => println!(
            "started {}  {} -> {}  ({} days)",
            sprint.name, sprint.starts_on, sprint.ends_on, plan.days
        ),
        PlanMode::Append => println!(
            "updated {}  {} -> {}",
            sprint.name, sprint.starts_on, sprint.ends_on
        ),
    }
    if let Some(goal) = &sprint.goal {
        println!("goal: {goal}");
    }
    println!(
        "created {} item(s)  ({} points)",
        created.len(),
        created.iter().filter_map(|item| item.points).sum::<u32>()
    );
    let has_difficulty = created.iter().any(|item| item.difficulty.is_some());
    let difficulty_column = difficulty_column(has_difficulty);
    for item in &created {
        let machine = item.machine.as_deref();
        let machine = machine.map(|name| format!("  ▣ {name}"));
        println!(
            "  {:<6} {:<11} {:<4} {:<5} {}{}{}",
            item.key,
            item.kind.as_str(),
            item.priority_label(),
            item.points_label(),
            difficulty_column(item.difficulty.map(Difficulty::as_str)),
            item.title,
            machine.unwrap_or_default()
        );
    }
    if !reused.is_empty() {
        println!(
            "reused {} backlog item(s): {}",
            reused.len(),
            reused
                .iter()
                .map(|item| item.key.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if let Some(path) = document_path {
        println!("requirements: {path}");
    }

    Ok(())
}

fn read_plan(from: &str) -> anyhow::Result<String> {
    if from == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .context("read plan from stdin")?;
        return Ok(text);
    }

    std::fs::read_to_string(from).with_context(|| format!("read plan file {from}"))
}

/// What to print for an item, or as the heading. A plan that says nothing about how hard its
/// items are has no such column.
fn difficulty_column(is_shown: bool) -> impl Fn(Option<&str>) -> String {
    move |difficulty| match is_shown {
        true => format!("{:<6} ", difficulty.unwrap_or("-")),
        false => String::new(),
    }
}

fn mode_label(mode: PlanMode) -> &'static str {
    match mode {
        PlanMode::New => "new",
        PlanMode::Append => "append",
    }
}

fn print_preview(
    board: &Board,
    mode: PlanMode,
    name: &str,
    plan: &SprintPlan,
    warnings: &[Message],
    document: Option<&str>,
    json: bool,
) -> anyhow::Result<()> {
    if json {
        let items: Vec<_> = plan
            .items
            .iter()
            .map(|item| {
                let mut shown = serde_json::json!({
                    "kind": item.kind.as_str(),
                    "title": item.title,
                    "description": item.description,
                    "acceptance": item.acceptance,
                    "priority": item.priority,
                    "points": item.points,
                    "labels": item.labels,
                    "existing_key": item.existing_key,
                    "goal_item": item.goal_item,
                    "machine": item.machine,
                });
                if let Some(difficulty) = item.difficulty_label() {
                    shown["difficulty"] = difficulty.into();
                }
                shown
            })
            .collect();
        let payload = serde_json::json!({
            "dry_run": true,
            "mode": mode_label(mode),
            "board": board.slug,
            "sprint": {
                "name": name,
                "goal": plan.goal,
                "days": plan.days,
                "item_count": plan.items.len(),
                "total_points": plan.total_points(),
            },
            "items": items,
            "requirements_path": document,
            "warnings": warnings,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    println!("dry run · board {}", board.slug);
    match (mode, &plan.goal) {
        (PlanMode::Append, Some(goal)) => {
            println!("append to {}  goal: {goal}", name)
        }
        (PlanMode::Append, None) => println!("append to {name}"),
        (PlanMode::New, Some(goal)) => {
            println!("sprint {name}  {} days  goal: {goal}", plan.days)
        }
        (PlanMode::New, None) => println!("sprint {name}  {} days", plan.days),
    }
    println!(
        "items: {}  ({} points)",
        plan.items.len(),
        plan.total_points()
    );
    let has_difficulty = plan.items.iter().any(|item| item.difficulty.is_some());
    let difficulty_column = difficulty_column(has_difficulty);
    println!(
        "{:<3} {:<11} {:<4} {:<5} {}TITLE",
        "#",
        "KIND",
        "PRI",
        "PTS",
        difficulty_column(Some("DIFF"))
    );
    for (index, item) in plan.items.iter().enumerate() {
        let reuse = item
            .existing_key
            .as_deref()
            .map(|key| format!("  (reuse {key})"))
            .unwrap_or_default();
        let machine = item.machine.as_deref();
        let machine = machine.map(|name| format!("  ▣ {name}"));
        println!(
            "{:<3} {:<11} {:<4} {:<5} {}{}{}{}",
            index + 1,
            item.kind.as_str(),
            item.priority,
            item.points
                .map(|points| points.to_string())
                .unwrap_or_else(|| "-".to_string()),
            difficulty_column(item.difficulty_label()),
            item.title,
            reuse,
            machine.unwrap_or_default()
        );
    }
    for warning in warnings {
        println!("warning: {warning}");
    }
    if let Some(path) = document {
        println!("requirements: {path}");
    }
    println!("nothing written; re-run without --dry-run to create the sprint");

    Ok(())
}

fn display_path(path: &Path, root: Option<&Path>) -> String {
    root.and_then(|root| path.strip_prefix(root).ok())
        .unwrap_or(path)
        .display()
        .to_string()
}
