use std::collections::BTreeMap;
use std::io::Read;

use anyhow::Context;
use serde::Deserialize;

use crate::cli::RestoreArgs;
use crate::domain::{Item, ItemEvent, ProductGoal, Sprint};
use crate::store::{ItemDependency, ItemFilter, RestorePayload, SprintFilter, Store, StoreError};

#[derive(Debug, Deserialize)]
struct BackupFile {
    backup_version: u32,
    board: BackupBoard,
    sprints: Vec<Sprint>,
    items: Vec<Item>,
    #[serde(default)]
    events: BTreeMap<String, Vec<ItemEvent>>,
    #[serde(default)]
    dependencies: Vec<ItemDependency>,
    #[serde(default)]
    product_goals: Vec<ProductGoal>,
}

#[derive(Debug, Deserialize)]
struct BackupBoard {
    name: String,
    #[serde(default)]
    repo_root: Option<String>,
}

pub fn run(args: RestoreArgs) -> anyhow::Result<()> {
    let raw = read_backup(&args.from)?;
    let backup: BackupFile = serde_json::from_str(&raw).context("parse backup JSON")?;
    if backup.backup_version != 1 {
        return Err(StoreError::UnsupportedBackupVersion(backup.backup_version).into());
    }

    let payload = RestorePayload {
        board_slug: args.as_slug,
        board_name: backup.board.name,
        board_repo_root: args.repo_root.or(backup.board.repo_root),
        sprints: backup.sprints,
        items: backup.items,
        events: backup.events,
        dependencies: backup.dependencies,
        product_goals: backup.product_goals,
    };

    let mut store = Store::open_default().context("open scrum database")?;
    let event_count: usize = payload.events.values().map(Vec::len).sum();
    let dependency_count = payload.dependencies.len();

    if args.dry_run {
        store.validate_restore(&payload)?;
        if args.json {
            let summary = serde_json::json!({
                "dry_run": true,
                "board_slug": payload.board_slug,
                "sprints": payload.sprints.len(),
                "items": payload.items.len(),
                "events": event_count,
                "dependencies": dependency_count,
            });
            println!("{}", serde_json::to_string_pretty(&summary)?);
        } else {
            println!(
                "would restore {} sprint(s), {} item(s), {} event(s), {} dependency chain(s) into board \"{}\"",
                payload.sprints.len(),
                payload.items.len(),
                event_count,
                dependency_count,
                payload.board_slug
            );
        }
        return Ok(());
    }

    let board = store.restore_board(&payload)?;
    let sprints = store.list_sprints(board.id)?;
    let items = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: true,
        },
    )?;

    if args.json {
        let summary = serde_json::json!({
            "board": &board,
            "sprints": &sprints,
            "items": &items,
        });
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        println!(
            "restored board \"{}\" ({} sprint(s), {} item(s), {} event(s), {} dependency chain(s))",
            board.slug,
            sprints.len(),
            items.len(),
            event_count,
            dependency_count
        );
    }

    Ok(())
}

fn read_backup(path: &str) -> anyhow::Result<String> {
    if path == "-" {
        let mut raw = String::new();
        std::io::stdin()
            .read_to_string(&mut raw)
            .context("read backup from stdin")?;
        Ok(raw)
    } else {
        std::fs::read_to_string(path).with_context(|| format!("read {path}"))
    }
}
