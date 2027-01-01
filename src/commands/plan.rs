//! `plan`: previewing a sprint plan in JSON, and starting or extending a sprint with it.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use jiff::ZonedDateTime;

use crate::cli::{PlanArgs, PlanMode};
use crate::commands::context::{Ctx, open_board};
use crate::commands::refusal::with_advice;
use crate::domain::{Board, Difficulty, Item, Message, ShownItem, Status};
use crate::service::{
    AcceptedPlan, PlanTarget, SprintPlan, accept_plan, check_plan_reuse, guard_plan_machines,
    parse_plan, plan_warnings, requirements_doc_path, resolve_plan_dependencies,
    resolve_plan_points, validate_requirements_document,
};
use crate::store::{Store, StoreError};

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
    resolve_plan_dependencies(&store, &board, &plan).map_err(with_advice)?;
    check_plan_reuse(&store, &board, &plan).map_err(with_advice)?;
    let resolved_points =
        resolve_plan_points(&store, &board, &plan).map_err(|error| with_advice(error.into()))?;
    plan.resolved_points = Some(resolved_points);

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
        PlanMode::New => {
            let name = args
                .name
                .unwrap_or_else(|| format!("sprint-{}", ZonedDateTime::now().strftime("%Y-%m-%d")));
            store.validate_new_sprint_name(board.id, &name)?
        }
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
    guard_reused_items(&store, &board, &plan).map_err(with_advice)?;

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

    let document_root = document_target.as_deref().map(|_| {
        repo_root
            .as_deref()
            .expect("document target implies a repository root")
    });
    let target = match args.mode {
        PlanMode::New => PlanTarget::New,
        PlanMode::Append => PlanTarget::Append,
    };
    let AcceptedPlan {
        sprint,
        created,
        reused,
        requirements_path: document_path,
    } = accept_plan(&mut store, &board, &plan, target, &name, document_root)
        .map_err(with_advice)?;

    let dependencies = if plan_uses_dependencies(&plan) {
        Some(dependencies_of_items(
            &store,
            &board,
            created.iter().chain(reused.iter()),
        )?)
    } else {
        None
    };

    if args.json {
        let items = created
            .iter()
            .map(|item| shown_item(item, dependencies.as_ref()))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let reused_items = reused
            .iter()
            .map(|item| shown_item(item, dependencies.as_ref()))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let payload = serde_json::json!({
            "mode": mode_label(args.mode),
            "sprint": &sprint,
            "items": items,
            "reused": reused_items,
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
        let depends = dependencies
            .as_ref()
            .and_then(|dependencies| dependencies.get(&item.key))
            .map(|keys| format!("  depends on {}", keys.join(", ")))
            .unwrap_or_default();
        println!(
            "  {:<6} {:<11} {:<4} {:<5} {}{}{}{}",
            item.key,
            item.kind.as_str(),
            item.priority_label(),
            item.points_label(),
            difficulty_column(item.difficulty.map(Difficulty::as_str)),
            item.title,
            depends,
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

/// Refuse the reuse keys that [`Store::write_sprint_plan`] would refuse, so that a dry run
/// validates a plan as applying it does.
fn guard_reused_items(store: &Store, board: &Board, plan: &SprintPlan) -> anyhow::Result<()> {
    for reused in plan.reused_items() {
        let key = reused.key.trim();
        let Some(item) = store.get_item(board.id, key)? else {
            return Err(StoreError::ItemNotFound(key.to_string()).into());
        };
        if matches!(item.status, Status::Done | Status::Cancelled) {
            return Err(StoreError::ItemNotPlannable(item.status).into());
        }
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
            .enumerate()
            .map(|(index, item)| {
                let mut shown = serde_json::json!({
                    "kind": item.kind.as_str(),
                    "title": item.title,
                    "description": item.description,
                    "acceptance": item.acceptance,
                    "priority": item.priority,
                    "points": plan.points_of(index),
                    "labels": item.labels,
                    "existing_key": item.existing_key,
                    "goal_item": item.goal_item,
                    "machine": item.machine,
                });
                if let Some(ignored) = plan.ignored_points(index) {
                    shown["ignored_points"] = ignored.into();
                }
                if let Some(difficulty) = item.difficulty_label() {
                    shown["difficulty"] = difficulty.into();
                }
                if let Some(id) = &item.id {
                    shown["id"] = id.clone().into();
                }
                if !item.depends_on.is_empty() {
                    shown["depends_on"] = serde_json::json!(item.depends_on);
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
        let id = item
            .id
            .as_deref()
            .map(|id| format!("  id {id}"))
            .unwrap_or_default();
        let depends = if item.depends_on.is_empty() {
            String::new()
        } else {
            format!("  depends on {}", item.depends_on.join(", "))
        };
        let machine = item.machine.as_deref();
        let machine = machine.map(|name| format!("  ▣ {name}"));
        println!(
            "{:<3} {:<11} {:<4} {:<5} {}{}{}{}{}{}",
            index + 1,
            item.kind.as_str(),
            item.priority,
            plan.points_of(index)
                .map(|points| points.to_string())
                .unwrap_or_else(|| "-".to_string()),
            difficulty_column(item.difficulty_label()),
            item.title,
            reuse,
            id,
            depends,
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

/// Whether the plan names any dependency of an item.
fn plan_uses_dependencies(plan: &SprintPlan) -> bool {
    plan.items.iter().any(|item| !item.depends_on.is_empty())
}

/// What each item that waits for something depends on, by its key.
fn dependencies_of_items<'a>(
    store: &Store,
    board: &Board,
    items: impl IntoIterator<Item = &'a Item>,
) -> anyhow::Result<HashMap<String, Vec<String>>> {
    let mut dependencies = HashMap::new();
    for item in items {
        let (blocked_by, _) = store.dependencies_for_item(board.id, &item.key)?;
        if !blocked_by.is_empty() {
            dependencies.insert(
                item.key.clone(),
                blocked_by.into_iter().map(|blocker| blocker.key).collect(),
            );
        }
    }
    Ok(dependencies)
}

/// An item as `item show --json` prints it, with what it waits for when the plan wrote any.
fn shown_item(
    item: &Item,
    dependencies: Option<&HashMap<String, Vec<String>>>,
) -> anyhow::Result<serde_json::Value> {
    let mut shown = serde_json::to_value(ShownItem(item))?;
    if let Some(keys) = dependencies.and_then(|dependencies| dependencies.get(&item.key)) {
        shown["depends_on"] = serde_json::json!(keys);
    }
    Ok(shown)
}
