use anyhow::Context;
use chrono::{SecondsFormat, Utc};
use serde::Serialize;

use crate::cli::BackupArgs;
use crate::commands::context::resolve_board;
use crate::domain::{Item, ItemEvent, Sprint};
use crate::store::{ItemDependency, ItemFilter, SprintFilter, Store};

#[derive(Serialize)]
struct BoardHeader<'a> {
    slug: &'a str,
    name: &'a str,
    repo_root: Option<&'a str>,
}

#[derive(Serialize)]
struct Backup<'a> {
    backup_version: u32,
    exported_at: String,
    board: BoardHeader<'a>,
    sprints: Vec<Sprint>,
    items: Vec<Item>,
    /// events keyed by item key
    events: std::collections::BTreeMap<String, Vec<ItemEvent>>,
    dependencies: Vec<ItemDependency>,
}

pub fn run(args: BackupArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;

    let sprints = store.list_sprints(board.id)?;
    let items = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            // A backup must preserve archived items too.
            include_archived: true,
        },
    )?;
    let by_id = store.events_for_board(board.id)?;
    let dependencies = store.list_dependencies(board.id)?;

    let mut events = std::collections::BTreeMap::new();
    for item in &items {
        events.insert(
            item.key.clone(),
            by_id.get(&item.id).cloned().unwrap_or_default(),
        );
    }

    let payload = Backup {
        backup_version: 1,
        exported_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        board: BoardHeader {
            slug: &board.slug,
            name: &board.name,
            repo_root: board.repo_root.as_deref(),
        },
        sprints,
        items,
        events,
        dependencies,
    };

    let text = serde_json::to_string_pretty(&payload)?;
    println!("{text}");
    if let Some(path) = args.out.as_deref() {
        std::fs::write(path, &text).with_context(|| format!("write {path}"))?;
        if !args.json {
            println!("wrote {path}");
        } else {
            eprintln!("wrote {path}");
        }
    }
    Ok(())
}
