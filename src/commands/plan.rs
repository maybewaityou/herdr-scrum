use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use chrono::Local;

use crate::cli::PlanArgs;
use crate::commands::context::resolve_board;
use crate::config::Config;
use crate::domain::Board;
use crate::service::{
    SprintPlan, parse_plan, requirements_doc_path, save_requirements_doc,
    validate_requirements_document,
};
use crate::store::Store;

pub fn run(args: PlanArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let config = Config::load();

    let text = read_plan(&args.from)?;
    let default_days = args.days.unwrap_or_else(|| config.sprint_days());
    let mut plan = parse_plan(&text, default_days)?;

    if let Some(days) = args.days {
        if !(1..=90).contains(&days) {
            bail!("sprint days must be 1..=90, got {days}");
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

    let name = args
        .name
        .unwrap_or_else(|| format!("sprint-{}", Local::now().format("%Y-%m-%d")));

    if let Some(active) = store.current_sprint(board.id)? {
        bail!(
            "{} is active on board {}; close it first",
            active.name,
            board.slug
        );
    }

    let repo_root = board
        .repo_root
        .as_deref()
        .map(PathBuf::from)
        .filter(|path| path.is_dir());

    let document_target = match (&plan.requirements, repo_root.as_deref()) {
        (Some(_), Some(root)) => Some(requirements_doc_path(root, &name)),
        (Some(_), None) => bail!(
            "board {} has no repository root, so the requirements document cannot be saved",
            board.slug
        ),
        (None, _) => None,
    };

    let document_label = document_target
        .as_deref()
        .map(|path| display_path(path, repo_root.as_deref()));

    if args.dry_run {
        print_preview(&board, &name, &plan, document_label.as_deref(), args.json)?;
        return Ok(());
    }

    let document_path = match (plan.requirements.as_deref(), repo_root.as_deref()) {
        (Some(document), Some(root)) => {
            let path = save_requirements_doc(root, &name, document)?;
            Some(display_path(&path, Some(root)))
        }
        (None, _) => None,
        (Some(_), None) => unreachable!("checked above"),
    };

    let items: Vec<_> = plan.items.iter().map(|item| item.to_new_item()).collect();
    let (sprint, created) =
        store.start_sprint_with_items(board.id, &name, plan.days, plan.goal.as_deref(), &items)?;

    if args.json {
        let payload = serde_json::json!({
            "sprint": &sprint,
            "items": &created,
            "requirements_path": document_path,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    println!(
        "started {}  {} -> {}  ({} days)",
        sprint.name, sprint.starts_on, sprint.ends_on, plan.days
    );
    if let Some(goal) = &sprint.goal {
        println!("goal: {goal}");
    }
    println!(
        "created {} item(s)  ({} points)",
        created.len(),
        plan.total_points()
    );
    for item in &created {
        println!(
            "  {:<6} {:<8} {:<4} {:<5} {}",
            item.key,
            item.kind.as_str(),
            item.priority_label(),
            item.points_label(),
            item.title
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

fn print_preview(
    board: &Board,
    name: &str,
    plan: &SprintPlan,
    document: Option<&str>,
    json: bool,
) -> anyhow::Result<()> {
    if json {
        let items: Vec<_> = plan
            .items
            .iter()
            .map(|item| {
                serde_json::json!({
                    "kind": item.kind.as_str(),
                    "title": item.title,
                    "description": item.description,
                    "acceptance": item.acceptance,
                    "priority": item.priority,
                    "points": item.points,
                    "labels": item.labels,
                })
            })
            .collect();
        let payload = serde_json::json!({
            "dry_run": true,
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
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    println!("dry run · board {}", board.slug);
    match &plan.goal {
        Some(goal) => println!("sprint {name}  {} days  goal: {goal}", plan.days),
        None => println!("sprint {name}  {} days", plan.days),
    }
    println!(
        "items: {}  ({} points)",
        plan.items.len(),
        plan.total_points()
    );
    println!("{:<3} {:<8} {:<4} {:<5} TITLE", "#", "KIND", "PRI", "PTS");
    for (index, item) in plan.items.iter().enumerate() {
        println!(
            "{:<3} {:<8} {:<4} {:<5} {}",
            index + 1,
            item.kind.as_str(),
            item.priority,
            item.points
                .map(|points| points.to_string())
                .unwrap_or_else(|| "-".to_string()),
            item.title
        );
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
