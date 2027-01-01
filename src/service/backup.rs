//! Writing backups of a board, on request and by itself from time to time, and deleting the old
//! ones.

use std::collections::BTreeMap;
use std::fs::Permissions;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Context;
use jiff::Timestamp;
use serde::Serialize;

use crate::config::BackupConfig;
use crate::domain::{Board, FollowUp, Item, ItemEvent, ProductGoal, Sprint, SprintSnapshot};
use crate::store::{ItemDependency, ItemFilter, SprintFilter, Store, StoreError};

/// The end of the name of a backup that is still being written. What is between the name that it
/// will have and this tells two processes apart that write at the same time.
const PARTIAL: &str = ".tmp";

/// How many random alphanumeric characters `tempfile` puts between the name of a backup and
/// `.tmp`.
const RANDOM_CHARS: usize = 6;

/// How old one is that nobody writes any more. Writing takes seconds at most.
const ABANDONED_AFTER: Duration = Duration::from_secs(10 * 60);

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
    /// The burndowns of the sprints.
    sprint_snapshots: Vec<SprintSnapshot>,
    items: Vec<Item>,
    /// events keyed by item key
    events: BTreeMap<String, Vec<ItemEvent>>,
    /// ids of the events that are what the human did
    events_by_human: Vec<i64>,
    /// ids of the sprints that items have joined or left, keyed by the ids of the events that
    /// say so
    event_sprints: BTreeMap<i64, i64>,
    dependencies: Vec<ItemDependency>,
    /// Active and historical Product Goals, newest first.
    product_goals: Vec<ProductGoal>,
    /// Those that the human has dealt with as well, oldest first.
    follow_ups: Vec<FollowUp>,
}

/// Serialize a self-describing board backup, as the board is at one moment. What it leaves out is
/// in `LEFT_OUT` of the tests of `restore`, which fail if something new is neither there nor here.
pub fn build_backup(store: &Store, board: &Board) -> anyhow::Result<String> {
    let backup = store.at_one_moment(|store| read_board(store, board))?;
    Ok(serde_json::to_string_pretty(&backup)?)
}

fn read_board<'a>(store: &Store, board: &'a Board) -> Result<Backup<'a>, StoreError> {
    let items = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: true,
        },
    )?;
    let mut by_id = store.events_for_board(board.id)?;
    let events = items
        .iter()
        .map(|item| (item.key.clone(), by_id.remove(&item.id).unwrap_or_default()))
        .collect();
    Ok(Backup {
        backup_version: 1,
        exported_at: Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
        board: BoardHeader {
            slug: &board.slug,
            name: &board.name,
            repo_root: board.repo_root.as_deref(),
        },
        sprints: store.list_sprints(board.id)?,
        sprint_snapshots: store.snapshots_of_board(board.id)?,
        items,
        events,
        events_by_human: store.events_by_human(board.id)?,
        event_sprints: store.event_sprints(board.id)?,
        dependencies: store.list_dependencies(board.id)?,
        product_goals: store.product_goals(board.id)?,
        follow_ups: store.follow_ups(board.id)?,
    })
}

/// Write a backup to `path` such as `--out` names. When it is a regular file or does not exist
/// yet, it is there as a whole or not at all, whatever ends this process or the computer
/// meanwhile: the text goes into a temporary file beside it, which is renamed over it. A
/// symbolic link, pipe or device is written through directly, since a rename would replace the
/// link or device itself. An existing file keeps its permissions.
pub fn write_backup_to(path: &Path, text: &str) -> anyhow::Result<()> {
    let existing = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Some(metadata.permissions()),
        Ok(_) => {
            std::fs::write(path, text).with_context(|| format!("write {}", path.display()))?;
            return Ok(());
        }
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error).with_context(|| format!("write {}", path.display())),
    };
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "backup".to_string());
    remove_abandoned_files(
        dir,
        |candidate| is_partial_of(candidate, &name),
        ABANDONED_AFTER,
    );
    let write = || -> std::io::Result<()> {
        // It is deleted again if anything fails from here on.
        let mut file = tempfile::Builder::new()
            .prefix(&format!("{name}."))
            .suffix(PARTIAL)
            .rand_bytes(RANDOM_CHARS)
            // Like any other file, and not only for the user.
            .permissions(Permissions::from_mode(0o666))
            .tempfile_in(dir)?;
        if let Some(permissions) = existing {
            file.as_file().set_permissions(permissions)?;
        }
        file.write_all(text.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(path).map_err(|error| error.error)?;
        Ok(())
    };
    write().with_context(|| format!("write {}", path.display()))
}

/// Write a backup to `dir`. Under `name`, it is there as a whole or not at all, whatever ends
/// this process or the computer meanwhile.
fn write_backup(store: &Store, board: &Board, dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let text = build_backup(store, board)?;
    let path = dir.join(name);
    let write = || {
        // It is deleted again if anything fails from here on.
        let mut file = tempfile::Builder::new()
            .prefix(&format!("{name}."))
            .suffix(PARTIAL)
            // Like any other file, and not only for the user.
            .permissions(Permissions::from_mode(0o666))
            .tempfile_in(dir)?;
        file.write_all(text.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(&path).map_err(|error| error.error)
    };
    write().with_context(|| format!("write {}", path.display()))?;
    Ok(path)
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
    remove_abandoned(board, config, ABANDONED_AFTER);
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
    let path = write_backup(store, board, dir, &format!("{prefix}{stamp}.json"))?;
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
    let prefix = prefix(board);
    match matching_files(dir, |name| is_backup(name, &prefix)) {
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

/// Whether `name` is that of a backup that [`write_backup`] has not finished.
fn is_partial(name: &str, prefix: &str) -> bool {
    let unique = name.strip_suffix(PARTIAL);
    let backup = unique.and_then(|name| name.rsplit_once('.'));
    backup.is_some_and(|(backup, _)| is_backup(backup, prefix))
}

/// Whether `name` is that of a temporary file that [`write_backup_to`] writes for the backup
/// named `target`: its name, a dot, [`RANDOM_CHARS`] alphanumeric characters and [`PARTIAL`].
fn is_partial_of(name: &str, target: &str) -> bool {
    let Some(rest) = name.strip_prefix(&format!("{target}.")) else {
        return false;
    };
    let Some(random) = rest.strip_suffix(PARTIAL) else {
        return false;
    };
    random.len() == RANDOM_CHARS && random.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Delete what processes have left behind that were killed while they wrote a backup of the board,
/// if nobody has written to it for `age`. They are no backups, so failing to is no reason to go
/// without one.
pub(super) fn remove_abandoned(board: &Board, config: &BackupConfig, age: Duration) {
    let Some(dir) = config.dir.as_deref().map(Path::new) else {
        return;
    };
    let prefix = prefix(board);
    remove_abandoned_files(dir, |name| is_partial(name, &prefix), age);
}

/// Delete the files in `dir` whose names match that nobody has written to for `age`.
fn remove_abandoned_files(dir: &Path, matches: impl Fn(&str) -> bool, age: Duration) {
    let partial = matching_files(dir, matches);
    for (path, modified) in partial.unwrap_or_default() {
        if modified.elapsed().is_ok_and(|elapsed| elapsed >= age) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The files in `dir` whose names match, and when they were written.
fn matching_files(
    dir: &Path,
    matches: impl Fn(&str) -> bool,
) -> std::io::Result<Vec<(PathBuf, SystemTime)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !path.is_file() || !matches(name) {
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
    let mut files = matching_files(dir, |name| is_backup(name, prefix))?;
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

    use std::collections::HashSet;

    use crate::domain::{ItemKind, NewItem};

    fn new_item() -> NewItem {
        NewItem {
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
        }
    }

    fn fixture() -> (Store, Board) {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        store
            .create_item(board.id, &new_item(), None)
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

    /// Another process can add items, and what one of them waits for, between two queries.
    #[test]
    fn a_backup_is_of_one_moment() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut other = Store::open(&path).expect("open");
        let board = other.get_or_create_board("demo", "Demo", None);
        let board = board.expect("board");
        let store = Store::open(&path).expect("open again");
        std::thread::scope(|scope| {
            let others = scope.spawn(|| {
                for _ in 0..40 {
                    let mut add = || {
                        let item = other.create_item(board.id, &new_item(), None);
                        item.expect("item").key
                    };
                    let (first, second) = (add(), add());
                    let depend = other.add_dependency(board.id, &first, &second);
                    depend.expect("dependency");
                }
            });
            while !others.is_finished() {
                let backup = build_backup(&store, &board).expect("backup");
                let backup: serde_json::Value = serde_json::from_str(&backup).expect("json");
                let items = backup["items"].as_array().expect("items");
                let keys: HashSet<_> = items.iter().map(|item| &item["key"]).collect();
                for dependency in backup["dependencies"].as_array().expect("dependencies") {
                    for key in [&dependency["blocker_key"], &dependency["blocked_key"]] {
                        assert!(keys.contains(key), "{key} is not in the backup");
                    }
                }
            }
        });
    }

    fn names(dir: &Path) -> Vec<String> {
        let entries = std::fs::read_dir(dir).expect("the directory");
        let name = |entry: std::io::Result<std::fs::DirEntry>| entry.expect("entry").file_name();
        let names = entries.map(|entry| name(entry).into_string().expect("UTF-8"));
        names.collect()
    }

    #[test]
    fn a_backup_that_cannot_be_finished_leaves_nothing_behind() {
        let (store, board) = fixture();
        let dir = tempfile::tempdir().expect("tempdir");
        // A directory in its place: all is written by then.
        let name = "board-demo-20260101-000000.json";
        std::fs::create_dir(dir.path().join(name)).expect("obstacle");

        let error = write_backup(&store, &board, dir.path(), name).expect_err("no room");

        assert!(format!("{error:#}").contains(name), "{error:#}");
        assert_eq!(names(dir.path()), [name]);
    }

    #[test]
    fn write_backup_to_replaces_a_file_and_writes_through_a_link() {
        let dir = tempfile::tempdir().expect("tempdir");
        let created = dir.path().join("new.json");
        write_backup_to(&created, "first").expect("new file");
        assert_eq!(std::fs::read_to_string(&created).expect("read"), "first");

        std::fs::set_permissions(&created, Permissions::from_mode(0o600)).expect("mode");
        write_backup_to(&created, "second").expect("replace");
        assert_eq!(std::fs::read_to_string(&created).expect("read"), "second");
        let mode = std::fs::metadata(&created)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(names(dir.path()), ["new.json"]);

        // A symbolic link stays a link, and the file it points at gets the text.
        let target = dir.path().join("target.json");
        std::fs::write(&target, "old").expect("target");
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        write_backup_to(&link, "through").expect("write through link");
        let file_type = std::fs::symlink_metadata(&link).expect("link").file_type();
        assert!(file_type.is_symlink());
        assert_eq!(
            std::fs::read_to_string(&target).expect("read target"),
            "through"
        );

        // A directory is written through as well, which fails as it did before.
        let error = write_backup_to(dir.path(), "nope").expect_err("a directory");
        assert!(format!("{error:#}").contains("write"), "{error:#}");
        assert!(dir.path().is_dir());
    }

    /// What a process killed while it wrote a backup to `--out` leaves beside the target is
    /// deleted by the next write to it, once nobody can be writing it any more. Other files
    /// stay, also those whose names only look like a temporary file of `tempfile`.
    #[test]
    fn an_unfinished_backup_out_is_deleted_by_the_next_write() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("my.backup.json");
        let abandoned = "my.backup.json.aB3dE6.tmp";
        let recent = "my.backup.json.Zx9Yw8.tmp";
        let kept = [
            recent,
            "my.backup.json.tmp",
            "my.backup.json.aB3dE.tmp",
            "my.backup.json.aB3dE67.tmp",
            "my.backup.json.aB3d-6.tmp",
            "other.json.aB3dE6.tmp",
            "my.backup.json.aB3dE6.tmp.bak",
        ];
        for name in std::iter::once(abandoned).chain(kept) {
            std::fs::write(dir.path().join(name), "half").expect("write");
        }
        let long_ago = SystemTime::now() - ABANDONED_AFTER - Duration::from_secs(1);
        for name in [
            abandoned, kept[1], kept[2], kept[3], kept[4], kept[5], kept[6],
        ] {
            let path = dir.path().join(name);
            let file = std::fs::File::options().append(true).open(path);
            file.and_then(|file| file.set_modified(long_ago))
                .expect("make it older");
        }

        write_backup_to(&target, "whole").expect("write");

        assert_eq!(std::fs::read_to_string(&target).expect("read"), "whole");
        let left: HashSet<String> = names(dir.path()).into_iter().collect();
        let expected: HashSet<String> = std::iter::once("my.backup.json".to_string())
            .chain(kept.iter().map(|name| (*name).to_string()))
            .collect();
        assert_eq!(left, expected);
    }

    /// What is left behind by a process that was killed does not count as a backup, and the
    /// next ones delete it once nobody can be writing it any more.
    #[test]
    fn unfinished_backups_are_ignored_and_deleted_later() {
        let (store, board) = fixture();
        let dir = tempfile::tempdir().expect("tempdir");
        let config = BackupConfig {
            dir: Some(dir.path().display().to_string()),
            interval_hours: Some(1),
            keep: Some(1),
        };
        let [new, old, of_another] = [
            "board-demo-20270101-000000.json.aB3dE6.tmp",
            "board-demo-20270101-000001.json.Xy12zW.tmp",
            "board-demo-2-20270101-000000.json.aB3dE6.tmp",
        ];
        for name in [new, old, of_another] {
            std::fs::write(dir.path().join(name), "{").expect("half a backup");
        }
        let make_old = |name: &str| {
            let path = dir.path().join(name);
            let file = std::fs::File::options().append(true).open(path);
            let long_ago = SystemTime::now() - ABANDONED_AFTER;
            file.and_then(|file| file.set_modified(long_ago))
                .expect("make it older");
        };
        make_old(old);
        make_old(of_another);

        let written = auto_backup(&store, &board, &config).expect("backup");

        let written = written.expect("the unfinished ones are no backups");
        let count = automatic_backups(&board, &config).expect("list").len();
        assert_eq!(count, 1);
        let left: HashSet<String> = names(dir.path()).into_iter().collect();
        let name = written.file_name().and_then(|name| name.to_str());
        let expected = [name.expect("a name"), new, of_another];
        assert_eq!(left, expected.map(String::from).into());
        // Also while no new backup is due.
        make_old(new);
        let again = auto_backup(&store, &board, &config).expect("backup");
        assert_eq!(again, None);
        assert!(!names(dir.path()).iter().any(|name| name == new));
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
        let is_backup = |name: &str| is_backup(name, "board-demo-");
        let remaining = matching_files(dir.path(), is_backup).expect("list");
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
        let is_backup = |name: &str| is_backup(name, "board-demo-");
        let found = matching_files(dir.path(), is_backup).expect("list");
        assert_eq!(found.len(), 1);
        prune_backups(dir.path(), "board-demo-", 0).expect("prune");
        for name in others {
            assert!(dir.path().join(name).exists(), "{name}");
        }
    }
}
