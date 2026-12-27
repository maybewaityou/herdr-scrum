use std::collections::{BTreeMap, HashSet};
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
    events_by_human: Option<HashSet<i64>>,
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

/// The board in the backup `raw`, to be restored as `slug`.
fn parse_backup(
    raw: &str,
    slug: String,
    repo_root: Option<String>,
) -> anyhow::Result<RestorePayload> {
    let backup: BackupFile = serde_json::from_str(raw).context("parse backup JSON")?;
    if backup.backup_version != 1 {
        return Err(StoreError::UnsupportedBackupVersion(backup.backup_version).into());
    }
    Ok(RestorePayload {
        board_slug: slug,
        board_name: backup.board.name,
        board_repo_root: repo_root.or(backup.board.repo_root),
        sprints: backup.sprints,
        items: backup.items,
        events: backup.events,
        events_by_human: backup.events_by_human,
        dependencies: backup.dependencies,
        product_goals: backup.product_goals,
    })
}

pub fn run(args: RestoreArgs) -> anyhow::Result<()> {
    let raw = read_backup(&args.from)?;
    let payload = parse_backup(&raw, args.as_slug, args.repo_root)?;

    let store = if args.dry_run {
        Store::open_default_for_reading()
    } else {
        Store::open_default()
    };
    let mut store = store.context("open scrum database")?;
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

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{Automation, Board, ItemKind, NewItem, Status};
    use crate::service::build_backup;
    use crate::store::NewReview;

    const AGENT: Option<&str> = Some("w9:p1");
    const HUMAN: Option<&str> = None;

    /// An item in progress, with an agent in the pane `AGENT`.
    fn in_progress(store: &mut Store, board: &Board) -> String {
        let new = NewItem {
            kind: ItemKind::Task,
            title: "work".to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: None,
            labels: Vec::new(),
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
        };
        let key = store.create_item(board.id, &new, None).expect("item").key;
        store
            .move_item(board.id, &key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(board.id, &key, "w9", "w9:p1", None, "agent")
            .expect("start");
        key
    }

    fn your_turns(store: &Store, board: &Board) -> Vec<String> {
        let turns = store.your_turns(board.id, Automation::default());
        let mut keys: Vec<String> = turns.expect("turns").into_iter().collect();
        keys.sort();
        keys
    }

    #[test]
    fn whose_turn_it_is_survives_a_restore() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let id = board.id;
        for caller in [HUMAN, AGENT] {
            let key = in_progress(&mut store, &board);
            store.block_item(id, &key, None, caller).expect("block");
        }
        for caller in [HUMAN, AGENT] {
            let key = in_progress(&mut store, &board);
            store
                .report_completion(id, &key, "done", caller)
                .expect("report");
        }
        let alone = in_progress(&mut store, &board);
        store.unlink_item(id, &alone).expect("unlink");
        store
            .report_completion(id, &alone, "done", HUMAN)
            .expect("report");
        for caller in [HUMAN, AGENT] {
            let key = in_progress(&mut store, &board);
            store
                .report_completion(id, &key, "done", caller)
                .expect("report");
            store
                .start_review(NewReview {
                    board_id: id,
                    key: &key,
                    reviewer_agent: "reviewer",
                    reviewer_pane: None,
                    reviewer_workspace: None,
                    reviewer_tab: None,
                    token: "token",
                    base_ref: None,
                    head_ref: None,
                    commit: None,
                    auto_review: None,
                    settled: &[],
                })
                .expect("review");
            store.cancel_review(id, &key, None, HUMAN).expect("cancel");
        }
        assert_eq!(your_turns(&store, &board), ["S-2", "S-4", "S-7"]);

        let backup = build_backup(&store, &board).expect("backup");
        let payload = parse_backup(&backup, "restored".to_string(), None).expect("parse");
        let restored = store.restore_board(&payload).expect("restore");
        assert_eq!(your_turns(&store, &restored), ["S-2", "S-4", "S-7"]);

        // A backup from an earlier version does not tell who blocked an item or
        // reported it. A block counts as the human's, and a report as that of the
        // agent if there was one.
        let mut old: serde_json::Value = serde_json::from_str(&backup).expect("json");
        let marks = old
            .as_object_mut()
            .expect("object")
            .remove("events_by_human");
        assert!(marks.is_some());
        let payload = parse_backup(&old.to_string(), "old".to_string(), None).expect("parse");
        let restored = store.restore_board(&payload).expect("restore");
        assert_eq!(your_turns(&store, &restored), ["S-3", "S-4", "S-6", "S-7"]);
    }
}
