//! `restore`: a new board from what `backup` has written.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;

use anyhow::Context;
use serde::Deserialize;

use crate::cli::RestoreArgs;
use crate::domain::{FollowUp, Item, ItemEvent, ProductGoal, Sprint};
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
    #[serde(default)]
    follow_ups: Vec<FollowUp>,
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
        follow_ups: backup.follow_ups,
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
                "follow_ups": payload.follow_ups.len(),
            });
            println!("{}", serde_json::to_string_pretty(&summary)?);
        } else {
            println!(
                "would restore {} sprint(s), {} item(s), {} event(s), {} dependency chain(s), {} follow-up(s) into board \"{}\"",
                payload.sprints.len(),
                payload.items.len(),
                event_count,
                dependency_count,
                payload.follow_ups.len(),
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
            "restored board \"{}\" ({} sprint(s), {} item(s), {} event(s), {} dependency chain(s), {} follow-up(s))",
            board.slug,
            sprints.len(),
            items.len(),
            event_count,
            dependency_count,
            payload.follow_ups.len()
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

    use crate::domain::{
        AgentStatus, Automation, Board, ItemKind, NewItem, Status, replaced_since_start,
    };
    use crate::service::flow;
    use crate::service::{build_backup, file_follow_up};
    use crate::store::{AgentStateUpdate, ItemEdit, NewReport, NewReview};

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
            difficulty: None,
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
            machine: None,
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
                    agent_kind: "claude",
                    instead_of: None,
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

    #[test]
    fn what_an_edit_has_replaced_survives_a_restore() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let key = in_progress(&mut store, &board);
        for (acceptance, caller) in [("- fast", HUMAN), ("- done", AGENT)] {
            let item = store.get_item(board.id, &key).unwrap().unwrap();
            let edit = ItemEdit {
                title: item.title,
                kind: item.kind,
                priority: item.priority,
                points: item.points,
                difficulty: None,
                description: None,
                acceptance: Some(acceptance.to_string()),
                labels: Vec::new(),
                external_ref: None,
                due_on: None,
                estimate_minutes: None,
                spent_minutes: None,
                machine: None,
            };
            store
                .update_item(board.id, &key, &edit, caller)
                .expect("edit");
        }
        let replaced = |store: &Store, board: &Board| {
            let item = store.get_item(board.id, &key).unwrap().unwrap();
            replaced_since_start(&store.events_for_item(item.id).unwrap(), &item)
        };
        let before = replaced(&store, &board);
        let texts: Vec<_> = before.iter().map(|it| it.before.as_deref()).collect();
        assert_eq!(texts, [None, Some("- fast")]);

        let backup = build_backup(&store, &board).expect("backup");
        let payload = parse_backup(&backup, "restored".to_string(), None).expect("parse");
        let restored = store.restore_board(&payload).expect("restore");
        assert_eq!(replaced(&store, &restored), before);
    }

    /// A backup from while an agent waited has the beginning of the wait, not its end.
    #[test]
    fn a_wait_open_in_a_backup_is_closed_by_restore() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let key = in_progress(&mut store, &board);
        store
            .move_item(board.id, &key, Status::Review)
            .expect("review");
        let live = [AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: None,
            status: AgentStatus::Blocked,
        }];
        store.apply_agent_states(board.id, &live).expect("sync");
        let waiting = store.get_item(board.id, &key).unwrap().unwrap();
        assert_eq!(
            (waiting.status, waiting.column()),
            (Status::Review, Status::Blocked)
        );

        let backup = build_backup(&store, &board).expect("backup");
        assert!(backup.contains("\"agent_waiting\""), "{backup}");
        assert!(!backup.contains("\"agent_wait_over\""), "{backup}");

        let restore = |store: &mut Store, raw: &str, slug: &str| {
            let payload = parse_backup(raw, slug.to_string(), None).expect("parse");
            store.restore_board(&payload).expect("restore")
        };
        let check = |store: &Store, restored: &Board| {
            let item = store
                .get_item(restored.id, &key)
                .expect("item")
                .expect("the item");
            assert_eq!(
                (item.status, item.column()),
                (Status::Review, Status::Review)
            );
            assert!(item.agent_wait().is_none());
            let events = store.events_for_item(item.id).expect("events");
            assert_eq!(
                events.last().map(|event| event.kind.as_str()),
                Some("agent_wait_over")
            );
            let items = store
                .list_items(
                    restored.id,
                    ItemFilter {
                        status: None,
                        sprint: SprintFilter::All,
                        include_archived: true,
                    },
                )
                .expect("items");
            let board_events = store.events_for_board(restored.id).expect("events");
            let found =
                flow::impediments(&items, &board_events, jiff::Timestamp::now(), None, None);
            assert_eq!(found.len(), 1, "{found:?}");
            assert!(found[0].to.is_some(), "the wait ended: {found:?}");
        };

        let restored = restore(&mut store, &backup, "restored");
        check(&store, &restored);

        // An older backup, without the fields that came later, restores the same way.
        let mut old: serde_json::Value = serde_json::from_str(&backup).expect("json");
        let fields = old.as_object_mut().expect("object");
        for field in [
            "events_by_human",
            "dependencies",
            "product_goals",
            "follow_ups",
        ] {
            fields.remove(field);
        }
        let restored = restore(&mut store, &old.to_string(), "old");
        check(&store, &restored);
    }

    #[test]
    fn follow_ups_survive_a_restore() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let key = in_progress(&mut store, &board);
        let follow_ups = ["no limit", "slow", "rename it"].map(str::to_string);
        let report = NewReport {
            summary: "done",
            follow_ups: &follow_ups,
        };
        store
            .report_completion(board.id, &key, report, AGENT)
            .expect("report");
        let ids = store.follow_ups(board.id).expect("follow-ups");
        file_follow_up(&mut store, &board, ids[0].id).expect("file");
        store
            .dismiss_follow_up(board.id, ids[1].id)
            .expect("dismiss");
        let without_ids = |store: &Store, board: &Board| {
            let follow_ups = store.follow_ups(board.id).expect("follow-ups");
            let without_id = |it: FollowUp| FollowUp { id: 0, ..it };
            follow_ups.into_iter().map(without_id).collect::<Vec<_>>()
        };

        let backup = build_backup(&store, &board).expect("backup");
        let payload = parse_backup(&backup, "restored".to_string(), None).expect("parse");
        let restored = store.restore_board(&payload).expect("restore");
        let kept = without_ids(&store, &restored);
        assert_eq!(kept, without_ids(&store, &board));
        let filed: Vec<_> = kept.iter().map(|it| it.filed_as.as_deref()).collect();
        assert_eq!(filed, [Some("S-2"), None, None]);
        // It still happens only once.
        let first = store.follow_ups(restored.id).expect("follow-ups")[0].id;
        file_follow_up(&mut store, &restored, first).expect_err("filed already");

        // A backup from before there were any has no such field.
        let json: serde_json::Value = serde_json::from_str(&backup).expect("json");
        let mut old = json.clone();
        let fields = old.as_object_mut().expect("object");
        assert!(fields.remove("follow_ups").is_some());
        let payload = parse_backup(&old.to_string(), "old".to_string(), None).expect("parse");
        let restored = store.restore_board(&payload).expect("restore");
        assert_eq!(store.follow_ups(restored.id).expect("follow-ups"), []);

        for (field, value, problem) in [
            ("item", "S-9", "S-9"),
            ("filed_as", "S-9", "S-9"),
            ("state", "open", "follow-up"),
        ] {
            let mut broken = json.clone();
            broken["follow_ups"][0][field] = value.into();
            let name = format!("broken-{field}");
            let payload = parse_backup(&broken.to_string(), name.clone(), None).expect("parse");
            let error = store.restore_board(&payload).expect_err(field).to_string();
            assert!(error.contains(problem), "{error}");
            assert!(store.board_by_slug(&name).expect("board").is_none());
        }
    }
}
