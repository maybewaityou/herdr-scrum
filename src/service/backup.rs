//! Writing backups of a board, on request and by itself from time to time, and deleting the old
//! ones.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Context;
use jiff::Timestamp;
use serde::Serialize;

use crate::config::BackupConfig;
use crate::domain::{Board, FollowUp, Item, ItemEvent, ProductGoal, Sprint};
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
    events: BTreeMap<String, Vec<ItemEvent>>,
    /// ids of the events that are what the human did
    events_by_human: Vec<i64>,
    dependencies: Vec<ItemDependency>,
    /// Active and historical Product Goals, newest first.
    product_goals: Vec<ProductGoal>,
    /// Those that the human has dealt with as well, oldest first.
    follow_ups: Vec<FollowUp>,
}

/// Serialize a complete, self-describing board backup.
pub fn build_backup(store: &Store, board: &Board) -> anyhow::Result<String> {
    let sprints = store.list_sprints(board.id)?;
    let items = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: true,
        },
    )?;
    let by_id = store.events_for_board(board.id)?;
    let mut events = BTreeMap::new();
    for item in &items {
        events.insert(
            item.key.clone(),
            by_id.get(&item.id).cloned().unwrap_or_default(),
        );
    }
    let events_by_human = store.events_by_human(board.id)?;
    let dependencies = store.list_dependencies(board.id)?;
    let product_goals = store.product_goals(board.id)?;
    let follow_ups = store.follow_ups(board.id)?;

    let payload = Backup {
        backup_version: 1,
        exported_at: Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
        board: BoardHeader {
            slug: &board.slug,
            name: &board.name,
            repo_root: board.repo_root.as_deref(),
        },
        sprints,
        items,
        events,
        events_by_human,
        dependencies,
        product_goals,
        follow_ups,
    };
    Ok(serde_json::to_string_pretty(&payload)?)
}

pub fn write_backup(store: &Store, board: &Board, path: &Path) -> anyhow::Result<()> {
    let text = build_backup(store, board)?;
    std::fs::write(path, text).with_context(|| format!("write {}", path.display()))
}

/// Write a backup when the configured interval has elapsed.
///
/// Returns the path when a backup was written, `None` when backups are
/// disabled or the newest file is still recent. Old backups beyond `keep` are
/// pruned after a successful write.
pub fn auto_backup(
    store: &Store,
    board: &Board,
    config: &BackupConfig,
) -> anyhow::Result<Option<PathBuf>> {
    let newest = automatic_backups(board, config)?
        .into_iter()
        .map(|(_, modified)| modified)
        .max();
    if let Some(modified) = newest {
        let interval = Duration::from_secs(config.interval_hours().saturating_mul(3600));
        if modified
            .elapsed()
            .map(|elapsed| elapsed < interval)
            .unwrap_or(true)
        {
            return Ok(None);
        }
    }
    // Another process may have deleted the board that this one still works on.
    if !store.has_board(board)? {
        return Ok(None);
    }
    back_up_now(store, board, config)
}

/// Write an automatic backup however recent the last one is, and prune the old ones.
/// `None` when backups are disabled.
pub(super) fn back_up_now(
    store: &Store,
    board: &Board,
    config: &BackupConfig,
) -> anyhow::Result<Option<PathBuf>> {
    let Some(dir) = config.dir.as_deref().map(Path::new) else {
        return Ok(None);
    };
    std::fs::create_dir_all(dir).with_context(|| format!("create backup dir {}", dir.display()))?;
    let prefix = prefix(board);
    let stamp = Timestamp::now().strftime("%Y%m%d-%H%M%S");
    let path = dir.join(format!("{prefix}{stamp}.json"));
    write_backup(store, board, &path)?;
    prune_backups(dir, &prefix, config.keep())?;
    Ok(Some(path))
}

/// The automatic backups of a board and when they were written, in no order.
pub fn automatic_backups(
    board: &Board,
    config: &BackupConfig,
) -> anyhow::Result<Vec<(PathBuf, SystemTime)>> {
    let Some(dir) = config.dir.as_deref().map(Path::new) else {
        return Ok(Vec::new());
    };
    match matching_backups(dir, &prefix(board)) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        found => found.with_context(|| format!("read backup dir {}", dir.display())),
    }
}

fn prefix(board: &Board) -> String {
    format!("board-{}-", board.slug)
}

/// Whether `name` is `prefix` and a time, as [`auto_backup`] writes it. More than that
/// belongs to a board whose slug starts the same, such as `api-2` next to `api`.
fn is_backup(name: &str, prefix: &str) -> bool {
    let stamp = name
        .strip_prefix(prefix)
        .and_then(|rest| rest.strip_suffix(".json"));
    stamp.is_some_and(|stamp| jiff::civil::DateTime::strptime("%Y%m%d-%H%M%S", stamp).is_ok())
}

fn matching_backups(dir: &Path, prefix: &str) -> std::io::Result<Vec<(PathBuf, SystemTime)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !path.is_file() || !is_backup(name, prefix) {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        files.push((path, modified));
    }
    Ok(files)
}

fn prune_backups(dir: &Path, prefix: &str, keep: usize) -> anyhow::Result<()> {
    let mut files = matching_backups(dir, prefix)?;
    if files.len() <= keep {
        return Ok(());
    }
    files.sort_by_key(|(_, modified)| *modified);
    let remove = files.len() - keep;
    for (path, _) in files.into_iter().take(remove) {
        std::fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ItemKind, NewItem};

    fn fixture() -> (Store, Board) {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        store
            .create_item(
                board.id,
                &NewItem {
                    kind: ItemKind::Task,
                    title: "backup me".to_string(),
                    description: None,
                    acceptance: None,
                    priority: 3,
                    points: Some(2),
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
                },
                None,
            )
            .expect("item");
        (store, board)
    }

    #[test]
    fn writes_a_backup_and_respects_the_interval() {
        let (store, board) = fixture();
        let dir = tempfile::tempdir().expect("tempdir");
        let config = BackupConfig {
            dir: Some(dir.path().display().to_string()),
            interval_hours: Some(1),
            keep: Some(3),
        };

        let path = auto_backup(&store, &board, &config)
            .expect("backup")
            .expect("written");
        let text = std::fs::read_to_string(&path).expect("read");
        let value: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["backup_version"], 1);
        assert_eq!(value["items"].as_array().expect("items").len(), 1);

        assert!(
            auto_backup(&store, &board, &config)
                .expect("second")
                .is_none(),
            "the interval has not elapsed"
        );
    }

    #[test]
    fn a_deleted_board_is_not_backed_up_any_more() {
        let (mut store, board) = fixture();
        let dir = tempfile::tempdir().expect("tempdir");
        let config = BackupConfig {
            dir: Some(dir.path().display().to_string()),
            ..BackupConfig::default()
        };
        let version = store.data_version().expect("version");
        assert!(store.delete_board(&board, version).expect("delete"));
        assert_eq!(auto_backup(&store, &board, &config).expect("gone"), None);

        // The new one has the id of the old one.
        let new = store.get_or_create_board("new", "New", None).expect("new");
        assert_eq!(new.id, board.id);
        assert_eq!(auto_backup(&store, &board, &config).expect("gone"), None);
        assert!(
            auto_backup(&store, &new, &config)
                .expect("backup")
                .is_some()
        );
    }

    #[test]
    fn prunes_old_backups() {
        let dir = tempfile::tempdir().expect("tempdir");
        for day in ["01", "02", "03"] {
            std::fs::write(
                dir.path()
                    .join(format!("board-demo-202601{day}-000000.json")),
                "{}",
            )
            .expect("file");
        }
        prune_backups(dir.path(), "board-demo-", 2).expect("prune");
        let remaining = matching_backups(dir.path(), "board-demo-").expect("list");
        assert_eq!(remaining.len(), 2);
    }

    #[test]
    fn a_board_leaves_the_backups_of_similar_slugs_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let others = [
            "board-demo-2-20260101-000000.json",
            "board-demo-20260101-20260101-000000.json",
            "board-demo-notes.json",
        ];
        for name in others.iter().chain(&["board-demo-20260102-000000.json"]) {
            std::fs::write(dir.path().join(name), "{}").expect("file");
        }
        assert_eq!(
            matching_backups(dir.path(), "board-demo-")
                .expect("list")
                .len(),
            1
        );
        prune_backups(dir.path(), "board-demo-", 0).expect("prune");
        for name in others {
            assert!(dir.path().join(name).exists(), "{name}");
        }
    }
}
