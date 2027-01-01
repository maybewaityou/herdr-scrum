//! `restore`: a new board from what `backup` has written.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;

use anyhow::Context;
use serde::Deserialize;

use crate::cli::RestoreArgs;
use crate::domain::{FollowUp, Item, ItemEvent, ProductGoal, Sprint, SprintSnapshot};
use crate::store::{ItemDependency, ItemFilter, RestorePayload, SprintFilter, Store, StoreError};

#[derive(Debug, Deserialize)]
struct BackupFile {
    backup_version: u32,
    board: BackupBoard,
    sprints: Vec<Sprint>,
    #[serde(default)]
    sprint_snapshots: Vec<SprintSnapshot>,
    items: Vec<Item>,
    #[serde(default)]
    events: BTreeMap<String, Vec<ItemEvent>>,
    #[serde(default)]
    events_by_human: Option<HashSet<i64>>,
    #[serde(default)]
    event_sprints: BTreeMap<i64, i64>,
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
        sprint_snapshots: backup.sprint_snapshots,
        items: backup.items,
        events: backup.events,
        events_by_human: backup.events_by_human,
        event_sprints: backup.event_sprints,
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

    use std::collections::BTreeSet;
    use std::path::Path;

    use crate::domain::{
        AgentStatus, Automation, Board, ItemKind, NewItem, Status, replaced_since_start,
    };
    use crate::service::flow;
    use crate::service::{build_backup, file_follow_up};
    use crate::store::{
        AgentStateUpdate, ItemEdit, NewReport, NewReview, StoredColumn, board_with_every_column,
        columns_of_board,
    };

    /// What a restored board does not have, although it belongs to a board: whole tables, and
    /// columns of the others. The user reads in `docs/commands.md`, under "Backup and restore",
    /// what of it they can notice.
    const LEFT_OUT: &[&str] = &[
        // It is a new board, in use from now on, and nobody has opened a workspace for it.
        "board.slug",
        "board.created_at",
        "board.archived_at",
        "board.workspace_id",
        "board_workspace",
        "facilitator_mark",
        // Where agents work in Herdr, how they are and how far they have come. None of them
        // works on the restored items.
        "item.workspace_id",
        "item.pane_id",
        "item.tab_id",
        "item.agent_name",
        "item.awaiting_agent_work",
        "item.agent_waiting_since",
        "item_steps",
        "seen_agent",
        "shown_agent",
        "queued_start",
        "finalizer_test",
        // Checks, reviews and merges. The history says how they ended.
        "item_check",
        "item_review",
        "auto_review",
        "item_finalize",
        "merge_ahead",
        // What the board has to do with other Machines. See also v43 of the schema.
        "item.branch",
        "shared_board",
        "joined_board",
        "dispatch",
        "hand_over",
        "received_dispatch",
        "received_prompt",
        "report_attempt",
        "saved_progress",
        "sent_progress",
        "progress_message",
        // Nobody is notified of what is long past: it counts as announced when it happened.
        "item_event.announced_at",
        // The rest of what `item_event.payload_json` keeps, besides the scope of a sprint, the
        // kind of a Rework and the text an edit has replaced: the results of checks, the links
        // to Herdr and the agent kinds, and what came from or went to other Machines. The
        // history still has the events themselves.
        "item_event.payload_json.rework_requested.commit",
        "item_event.payload_json.dod_checked.[].text",
        "item_event.payload_json.dod_checked.[].command",
        "item_event.payload_json.dod_checked.[].passed",
        "item_event.payload_json.dod_checked.[].exit_code",
        "item_event.payload_json.dod_checked.[].output",
        "item_event.payload_json.dod_checked.[].commit",
        "item_event.payload_json.dod_checked.[].machine",
        "item_event.payload_json.created.herdr_socket",
        "item_event.payload_json.started.herdr_socket",
        "item_event.payload_json.started.agent_kind",
        "item_event.payload_json.linked.herdr_socket",
        "item_event.payload_json.linked.agent_kind",
        "item_event.payload_json.review_requested.agent_kind",
        "item_event.payload_json.agent_sync.agent_status",
        "item_event.payload_json.agent_sync.machine",
        "item_event.payload_json.agent_waiting.agent_status",
        "item_event.payload_json.agent_waiting.role",
        "item_event.payload_json.agent_waiting.from",
        "item_event.payload_json.agent_waiting.to",
        "item_event.payload_json.agent_waiting.machine",
        "item_event.payload_json.agent_wait_over.agent_status",
        "item_event.payload_json.agent_wait_over.role",
        "item_event.payload_json.agent_wait_over.from",
        "item_event.payload_json.agent_wait_over.to",
        "item_event.payload_json.agent_wait_over.machine",
        "item_event.payload_json.completion_reported.message",
        "item_event.payload_json.completion_reported.settled",
        "item_event.payload_json.prompted.message",
        "item_event.payload_json.prompted.machine",
        "item_event.payload_json.prompted.text",
        "item_event.payload_json.prompt_not_delivered.message",
        "item_event.payload_json.blocked.machine",
        // Nothing reads since when one item waits for another, and Git knows the branches.
        "item_dependency.created_at",
        "item_dependency.unmerged_branch",
        "item_dependency.unmerged_base",
    ];

    const AGENT: Option<&str> = Some("w9:p1");
    const HUMAN: Option<&str> = None;

    fn new_item() -> NewItem {
        NewItem {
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
        }
    }

    /// An item in progress, with an agent in the pane `AGENT`.
    fn in_progress(store: &mut Store, board: &Board) -> String {
        let item = store.create_item(board.id, &new_item(), None);
        let key = item.expect("item").key;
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

    fn restore(store: &mut Store, backup: &str, slug: &str) -> Board {
        let payload = parse_backup(backup, slug.to_string(), None).expect("parse");
        store.restore_board(&payload).expect("restore")
    }

    /// A new table or column fails this test until somebody has decided whether a backup has it.
    #[test]
    fn a_restored_board_has_all_but_what_is_left_out_on_purpose() {
        let mut store = Store::open_in_memory().expect("store");
        // The ids of the restored board are others than those of the first one.
        board_with_every_column(&mut store, "other");
        let board = board_with_every_column(&mut store, "demo");
        let backup = build_backup(&store, &board).expect("backup");
        let restored = restore(&mut store, &backup, "restored");

        let mut before = columns_of_board(&store, &board);
        let mut after = columns_of_board(&store, &restored);
        let events = before["item_event.kind"].values.len();
        let mut payload_fields: Vec<String> = before
            .keys()
            .chain(after.keys())
            .filter(|name| name.starts_with("item_event.payload_json."))
            .cloned()
            .collect();
        payload_fields.extend(
            LEFT_OUT
                .iter()
                .filter(|name| name.starts_with("item_event.payload_json."))
                .map(|name| (*name).to_string()),
        );
        payload_fields.sort();
        payload_fields.dedup();
        for name in payload_fields {
            let missing = || StoredColumn {
                default: "NULL".to_string(),
                values: vec!["NULL".to_string(); events],
            };
            before.entry(name.clone()).or_insert_with(missing);
            after.entry(name).or_insert_with(missing);
        }
        let mut left_out = HashSet::new();
        for (name, StoredColumn { default, values }) in before {
            let table = name.split('.').next().expect("a table");
            let after = match after.remove(&name) {
                Some(column) => column.values,
                // A table or column that is not in the restored schema at all.
                None => Vec::new(),
            };
            if LEFT_OUT.contains(&table) {
                left_out.insert(table.to_string());
                assert!(!values.is_empty(), "no row in {table}");
                assert_eq!(
                    after, [""; 0],
                    "{name} is in `LEFT_OUT`, but it is restored"
                );
                continue;
            }
            assert!(
                values.iter().any(|value| *value != default),
                "`board_with_every_column` has only the default in {name}: give it a value, and \
                 add the column to the backup, or to `LEFT_OUT` if a restored board can do \
                 without it"
            );
            if LEFT_OUT.contains(&name.as_str()) {
                assert_ne!(after, values, "{name} is in `LEFT_OUT`, but it is restored");
                left_out.insert(name);
            } else {
                assert_eq!(
                    after, values,
                    "{name} is not as before: add it to the backup"
                );
            }
        }
        let gone: Vec<_> = LEFT_OUT
            .iter()
            .filter(|it| !left_out.contains(**it))
            .collect();
        assert!(gone.is_empty(), "not in the schema any more: {gone:?}");
    }

    /// A file's production code, without its `#[cfg(test)] mod` at the end.
    fn production_source(path: &Path) -> String {
        let source = std::fs::read_to_string(path).expect("source");
        match source.find("#[cfg(test)]\nmod ") {
            Some(at) => source[..at].to_string(),
            None => source,
        }
    }

    fn around(source: &str, at: usize, before: usize, after: usize) -> &str {
        let mut start = at.saturating_sub(before);
        while !source.is_char_boundary(start) {
            start -= 1;
        }
        let mut end = (at + after).min(source.len());
        while !source.is_char_boundary(end) {
            end += 1;
        }
        &source[start..end]
    }

    /// The source near every occurrence of `needle`.
    fn windows<'a>(source: &'a str, needle: &str, radius: usize) -> Vec<&'a str> {
        source
            .match_indices(needle)
            .map(|(at, _)| around(source, at, radius, radius + needle.len()))
            .collect()
    }

    /// The source after every function whose name contains `part`.
    fn function_windows<'a>(source: &'a str, part: &str, after: usize) -> Vec<&'a str> {
        let mut found = Vec::new();
        for (at, _) in source.match_indices("fn ") {
            let rest = &source[at + 3..];
            let name = match rest.find('(') {
                Some(end) => &rest[..end],
                None => rest,
            };
            if name.contains(part) {
                found.push(around(source, at, 0, after));
            }
        }
        found
    }

    /// The public fields of a struct in the source.
    fn struct_fields(source: &str, name: &str, keys: &mut BTreeSet<String>) {
        let needle = format!("pub struct {name} {{");
        let at = source
            .find(&needle)
            .unwrap_or_else(|| panic!("no struct {name}"));
        let body = &source[at + needle.len()..];
        let end = body.find("\n}").expect("the end of the struct");
        for line in body[..end].lines() {
            let Some(rest) = line.trim().strip_prefix("pub ") else {
                continue;
            };
            if let Some(field) = rest.split(':').next().map(str::trim)
                && !field.is_empty()
            {
                keys.insert(field.to_string());
            }
        }
    }

    /// The JSON keys that a piece of source writes into an event payload.
    fn payload_keys_in(snippet: &str, keys: &mut BTreeSet<String>) {
        // SQL: json_object('key', ...)
        let object = "json_object('";
        for (at, _) in snippet.match_indices(object) {
            let rest = &snippet[at + object.len()..];
            let key: String = rest
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_')
                .collect();
            if !key.is_empty() {
                keys.insert(key);
            }
        }
        // SQL: '$.key' or '$.before.key'
        for (at, _) in snippet.match_indices("'$.") {
            let rest = &snippet[at + 3..];
            let path: String = rest
                .chars()
                .take_while(|c| {
                    c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_' || *c == '.'
                })
                .collect();
            if let Some(key) = path.rsplit('.').next().filter(|it| !it.is_empty()) {
                keys.insert(key.to_string());
            }
        }
        // Rust: "key": in a JSON object
        let bytes = snippet.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            if bytes[at] == b'"' {
                let start = at + 1;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_lowercase()
                        || bytes[end].is_ascii_digit()
                        || bytes[end] == b'_')
                {
                    end += 1;
                }
                if end > start && end < bytes.len() && bytes[end] == b'"' {
                    let mut after = end + 1;
                    while after < bytes.len() && bytes[after].is_ascii_whitespace() {
                        after += 1;
                    }
                    if after < bytes.len() && bytes[after] == b':' {
                        keys.insert(snippet[start..end].to_string());
                    }
                    at = end + 1;
                    continue;
                }
            }
            at += 1;
        }
        // Rust: payload["key"] = ... and payload.insert("key", ...)
        for needle in ["payload[\"", "payload.insert(\""] {
            for (at, _) in snippet.match_indices(needle) {
                let rest = &snippet[at + needle.len()..];
                let Some(quote) = rest.find('"') else {
                    continue;
                };
                let key = &rest[..quote];
                if key.is_empty()
                    || !key
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                {
                    continue;
                }
                if needle == "payload[\"" && !rest[quote + 1..].trim_start().starts_with('=') {
                    continue;
                }
                keys.insert(key.to_string());
            }
        }
    }

    /// A new kind of content in `item_event.payload_json` fails this test until
    /// `board_with_every_column` gives it a value and somebody has decided whether a backup
    /// keeps it: to add it to the backup, or to `LEFT_OUT` when a restored board can do
    /// without it.
    #[test]
    fn every_payload_field_in_the_store_source_is_covered_by_the_backup_test() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut keys = BTreeSet::new();
        let store = root.join("src/store/sqlite");
        for entry in std::fs::read_dir(&store).expect("store modules") {
            let path = entry.expect("entry").path();
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            if !name.ends_with(".rs") || matches!(name, "test_support.rs" | "restore.rs") {
                continue;
            }
            let source = production_source(&path);
            for snippet in windows(&source, "payload_json", 800) {
                payload_keys_in(snippet, &mut keys);
            }
            for snippet in function_windows(&source, "payload", 1500) {
                payload_keys_in(snippet, &mut keys);
            }
        }
        for file in [
            "src/domain/edit.rs",
            "src/domain/dod.rs",
            "src/domain/rework.rs",
        ] {
            let source = production_source(&root.join(file));
            for snippet in windows(&source, "payload_json", 800) {
                payload_keys_in(snippet, &mut keys);
            }
            for snippet in function_windows(&source, "payload", 1500) {
                payload_keys_in(snippet, &mut keys);
            }
        }
        struct_fields(
            &production_source(&root.join("src/domain/dod.rs")),
            "DodCheckResult",
            &mut keys,
        );
        struct_fields(
            &production_source(&root.join("src/domain/rework.rs")),
            "ReworkDetail",
            &mut keys,
        );

        let mut store = Store::open_in_memory().expect("store");
        let board = board_with_every_column(&mut store, "demo");
        let covered: BTreeSet<String> = columns_of_board(&store, &board)
            .keys()
            .filter_map(|name| name.strip_prefix("item_event.payload_json."))
            .flat_map(|rest| rest.split('.'))
            .map(|part| part.trim_matches(|c| c == '[' || c == ']'))
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect();
        let missing: Vec<_> = keys.difference(&covered).cloned().collect();
        assert!(
            missing.is_empty(),
            "item_event.payload_json has {missing:?} in the store source, but \
             `board_with_every_column` has no value for them: give them one there, and add them \
             to the backup or to `LEFT_OUT`"
        );
        assert!(
            keys.len() >= 15,
            "the scan found only {} payload fields",
            keys.len()
        );
    }

    #[test]
    fn closing_a_restored_sprint_records_the_same_changes_of_its_scope() {
        let mut store = Store::open_in_memory().expect("store");
        let other = store.get_or_create_board("other", "Other", None);
        let other = other.expect("another board").id;
        store
            .start_sprint(other, "s1", 7, None)
            .expect("another sprint");
        let board = store.get_or_create_board("demo", "Demo", None);
        let board = board.expect("board");
        let sprint = store.start_sprint(board.id, "s1", 7, None).expect("sprint");
        let add = |store: &mut Store, points| {
            let new = NewItem {
                points: Some(points),
                ..new_item()
            };
            let item = store.create_item(board.id, &new, Some(sprint.id));
            item.expect("item").key
        };
        add(&mut store, 3);
        let dropped = add(&mut store, 2);
        store
            .backdate_sprint(sprint.id, "2026-01-01", "2026-01-07")
            .expect("backdate");
        add(&mut store, 5);
        store
            .set_item_sprint(board.id, &dropped, None)
            .expect("take out");

        let backup = build_backup(&store, &board).expect("backup");
        let restored = restore(&mut store, &backup, "restored");
        let changes = [board, restored].map(|board| {
            let closed = store.close_sprint(board.id).expect("close");
            (closed.scope_added_points, closed.scope_removed_points)
        });
        assert_eq!(changes, [(5, 2); 2]);
    }

    /// Nothing in the database keeps an event from naming a sprint that is not there.
    #[test]
    fn a_sprint_of_an_event_that_is_not_in_the_backup_does_not_matter() {
        let mut store = Store::open_in_memory().expect("store");
        let board = board_with_every_column(&mut store, "demo");
        let backup = build_backup(&store, &board).expect("backup");
        let mut backup: serde_json::Value = serde_json::from_str(&backup).expect("json");
        let sprints = backup["event_sprints"].as_object_mut().expect("sprints");
        assert_eq!(sprints.len(), 2);
        sprints.values_mut().for_each(|sprint| *sprint = 999.into());

        let restored = restore(&mut store, &backup.to_string(), "restored");

        assert_eq!(
            store.event_sprints(restored.id).expect("none"),
            BTreeMap::new()
        );
    }

    #[test]
    fn snapshots_that_cannot_be_right_are_refused() {
        let mut store = Store::open_in_memory().expect("store");
        let board = board_with_every_column(&mut store, "demo");
        let backup = build_backup(&store, &board).expect("backup");
        let backup: serde_json::Value = serde_json::from_str(&backup).expect("json");
        let snapshot = &backup["sprint_snapshots"][0];
        let mut unknown = snapshot.clone();
        unknown["sprint_id"] = 999.into();
        for (wrong, problem) in [
            (snapshot.clone(), "two burndown"),
            (unknown, "sprint id 999"),
        ] {
            let mut backup = backup.clone();
            let snapshots = backup["sprint_snapshots"].as_array_mut();
            snapshots.expect("snapshots").push(wrong);
            let payload = parse_backup(&backup.to_string(), "wrong".to_string(), None);
            let refused = store.restore_board(&payload.expect("parse"));
            let error = refused.expect_err(problem).to_string();
            assert!(error.contains(problem), "{error}");
            assert!(store.board_by_slug("wrong").expect("board").is_none());
        }
    }

    /// Both are from real programs: release 0.3.0, and the last version without burndowns.
    #[test]
    fn backups_from_older_versions_are_restored() {
        for (slug, backup) in [
            (
                "release",
                include_str!("../../tests/fixtures/backup-0.3.0.json"),
            ),
            (
                "later",
                include_str!("../../tests/fixtures/backup-without-burndown.json"),
            ),
        ] {
            let mut store = Store::open_in_memory().expect("store");
            let board = restore(&mut store, backup, slug);

            let sprints = store.list_sprints(board.id).expect("sprints");
            let names: Vec<_> = sprints.iter().map(|sprint| sprint.name.as_str()).collect();
            assert_eq!(names, ["s2", "s1"], "the newest first");
            for sprint in &sprints {
                let snapshots = store.list_snapshots(sprint.id).expect("snapshots");
                assert!(snapshots.is_empty());
            }
            let goals = store.product_goals(board.id).expect("goals");
            assert_eq!(goals[0].text, "A demo that works");
            let blocked = store.get_item(board.id, "S-3").expect("item");
            assert_eq!(blocked.expect("S-3").status, Status::Blocked);
            let closed = store.close_sprint(board.id).expect("close");
            assert_eq!(closed.carryover_keys, ["S-3"]);
            let events = store.events_for_board(board.id).expect("events");
            assert_eq!(events.len(), 3);
        }
    }

    #[test]
    fn what_an_edit_has_replaced_survives_a_restore() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let key = in_progress(&mut store, &board);
        for (acceptance, caller) in [("- fast", HUMAN), ("- done", AGENT)] {
            let edit = ItemEdit {
                acceptance: Some(Some(acceptance.to_string())),
                ..ItemEdit::default()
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
            "event_sprints",
            "sprint_snapshots",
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
            let name = format!("broken-{}", field.replace('_', "-"));
            let payload = parse_backup(&broken.to_string(), name.clone(), None).expect("parse");
            let error = store.restore_board(&payload).expect_err(field).to_string();
            assert!(error.contains(problem), "{error}");
            assert!(store.board_by_slug(&name).expect("board").is_none());
        }
    }
}
