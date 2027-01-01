//! Relations between items: the parent/child hierarchy and blocking
//! dependencies.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::error::StoreError;
use super::items::{ITEM_COLUMNS, ITEM_COLUMNS_QUALIFIED, map_item, query_item};
use super::{Store, now_rfc3339};
use crate::domain::{Item, UnmergedWork};

/// A static blocker -> blocked relationship between two items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemDependency {
    pub blocker_key: String,
    pub blocked_key: String,
}

/// See [`Store::open_blockers`].
pub(super) fn open_blockers(conn: &Connection, item: &Item) -> Result<Vec<Item>, StoreError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {ITEM_COLUMNS_QUALIFIED} FROM item
         JOIN item_dependency dep ON dep.blocker_id = item.id
         WHERE item.board_id = ?1 AND dep.blocked_id = ?2
           AND item.status NOT IN ('done', 'cancelled')
           AND item.archived_at IS NULL
         ORDER BY item.priority ASC, item.rank ASC, item.id ASC"
    ))?;
    let rows = stmt.query_map(params![item.board_id, item.id], map_item)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// What [`Store::record_unmerged`] has taken down last, in the order of [`open_blockers`].
fn recorded_unmerged(conn: &Connection, blocked: &Item) -> Result<Vec<UnmergedWork>, StoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT item.key, dep.unmerged_branch, dep.unmerged_base FROM item
         JOIN item_dependency dep ON dep.blocker_id = item.id
         WHERE dep.blocked_id = ?1 AND dep.unmerged_branch IS NOT NULL
         ORDER BY item.priority ASC, item.rank ASC, item.id ASC",
    )?;
    let rows = stmt.query_map([blocked.id], |row| {
        Ok(UnmergedWork {
            item: row.get(0)?,
            branch: row.get(1)?,
            base_branch: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Refuse to have `item` accepted without a human while it has open blockers.
pub(super) fn guard_dependencies(conn: &Connection, item: &Item) -> Result<(), StoreError> {
    let blockers = open_blockers(conn, item)?;
    if blockers.is_empty() {
        return Ok(());
    }
    let keys: Vec<&str> = blockers.iter().map(|item| item.key.as_str()).collect();
    Err(StoreError::OpenDependencies(keys.join(", ")))
}

/// True when making `parent_id` the parent of `item_id` would close a cycle,
/// i.e. walking up from the prospective parent reaches the item.
fn parent_would_cycle(
    tx: &rusqlite::Transaction<'_>,
    board_id: i64,
    item_id: i64,
    parent_id: i64,
) -> Result<bool, StoreError> {
    let mut current = Some(parent_id);
    let mut seen = HashSet::new();
    while let Some(id) = current {
        if id == item_id || !seen.insert(id) {
            return Ok(true);
        }
        current = tx
            .query_row(
                "SELECT parent_id FROM item WHERE board_id = ?1 AND id = ?2",
                params![board_id, id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten();
    }
    Ok(false)
}

/// What would keep a dependency from being added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencyRule {
    /// The item would wait for itself.
    SelfDependency,
    /// The blocker already waits, directly or through other items, for the blocked one.
    Cycle,
}

/// What is wrong with making `blocked` wait for `blocker` next to the dependencies
/// `edges`, each `(blocker, blocked)`, or `None` if the two may be added.
///
/// The store checks the dependencies of `item depend` and of a sprint plan with this.
pub fn dependency_rule<N>(edges: &[(N, N)], blocker: &N, blocked: &N) -> Option<DependencyRule>
where
    N: std::hash::Hash + Eq,
{
    if blocker == blocked {
        return Some(DependencyRule::SelfDependency);
    }

    let mut adjacency: HashMap<&N, Vec<&N>> = HashMap::new();
    for (from, to) in edges {
        adjacency.entry(from).or_default().push(to);
    }

    let mut stack = vec![blocked];
    let mut seen: HashSet<&N> = HashSet::new();
    while let Some(node) = stack.pop() {
        if node == blocker {
            return Some(DependencyRule::Cycle);
        }
        if !seen.insert(node) {
            continue;
        }
        if let Some(next) = adjacency.get(node) {
            stack.extend(next.iter().copied());
        }
    }
    None
}

/// The dependencies of a board, each `(blocker id, blocked id)`.
fn dependency_edges(
    tx: &rusqlite::Transaction<'_>,
    board_id: i64,
) -> Result<Vec<(i64, i64)>, StoreError> {
    let mut stmt = tx.prepare(
        "SELECT dep.blocker_id, dep.blocked_id
         FROM item_dependency dep
         JOIN item blocker ON blocker.id = dep.blocker_id
         WHERE blocker.board_id = ?1",
    )?;
    let rows = stmt.query_map([board_id], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Mark `blocked_key` as waiting on `blocker_key` inside `tx`.
///
/// Adding a dependency that is there already does nothing. Self-dependencies and cycles
/// are refused with the rules of [`dependency_rule`], and the blocked item records a
/// `dependency_added` event.
pub(super) fn insert_dependency_in_tx(
    tx: &rusqlite::Transaction<'_>,
    board_id: i64,
    blocked_key: &str,
    blocker_key: &str,
    now: &str,
) -> Result<(), StoreError> {
    let blocked = query_item(tx, board_id, blocked_key)?
        .ok_or_else(|| StoreError::ItemNotFound(blocked_key.to_string()))?;
    let blocker = query_item(tx, board_id, blocker_key)?
        .ok_or_else(|| StoreError::ItemNotFound(blocker_key.to_string()))?;

    let exists: i64 = tx.query_row(
        "SELECT COUNT(*) FROM item_dependency WHERE blocker_id = ?1 AND blocked_id = ?2",
        params![blocker.id, blocked.id],
        |row| row.get(0),
    )?;
    if exists > 0 {
        return Ok(());
    }

    let edges = dependency_edges(tx, board_id)?;
    match dependency_rule(&edges, &blocker.id, &blocked.id) {
        Some(DependencyRule::SelfDependency) => {
            return Err(StoreError::DependencySelf(blocked.key));
        }
        Some(DependencyRule::Cycle) => {
            return Err(StoreError::DependencyCycle(blocker.key, blocked.key));
        }
        None => {}
    }

    tx.execute(
        "INSERT INTO item_dependency (blocker_id, blocked_id, created_at)
         VALUES (?1, ?2, ?3)",
        params![blocker.id, blocked.id, now],
    )?;
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
        params![
            blocked.id,
            now,
            "dependency_added",
            format!("blocked by {}", blocker.key)
        ],
    )?;
    Ok(())
}

/// See [`Store::set_parent`].
pub(super) fn set_parent_in_tx(
    tx: &rusqlite::Transaction<'_>,
    board_id: i64,
    key: &str,
    parent_key: Option<&str>,
) -> Result<(), StoreError> {
    let item =
        query_item(tx, board_id, key)?.ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;

    let parent_id = match parent_key {
        Some(parent_key) => {
            let parent = query_item(tx, board_id, parent_key)?
                .ok_or_else(|| StoreError::ItemNotFound(parent_key.to_string()))?;
            if parent.id == item.id {
                return Err(StoreError::ParentSelf(item.key));
            }
            if parent_would_cycle(tx, board_id, item.id, parent.id)? {
                return Err(StoreError::ParentCycle(item.key, parent.key));
            }
            Some(parent.id)
        }
        None => None,
    };
    if item.parent_id == parent_id {
        return Ok(());
    }

    tx.execute(
        "UPDATE item SET parent_id = ?1 WHERE id = ?2",
        params![parent_id, item.id],
    )?;
    let note = match parent_key {
        Some(parent) => format!("parent {parent}"),
        None => "parent cleared".to_string(),
    };
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, 'parent_changed', ?3)",
        params![item.id, now_rfc3339(), note],
    )?;
    Ok(())
}

impl Store {
    /// Set or clear an item's parent. Any item may be a parent; cycles and
    /// self-parenting are rejected.
    pub fn set_parent(
        &mut self,
        board_id: i64,
        key: &str,
        parent_key: Option<&str>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        set_parent_in_tx(&tx, board_id, key, parent_key)?;
        tx.commit()?;

        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn children_of(&self, board_id: i64, key: &str) -> Result<Vec<Item>, StoreError> {
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {ITEM_COLUMNS} FROM item
             WHERE board_id = ?1 AND parent_id = ?2 AND archived_at IS NULL
             ORDER BY priority ASC, rank ASC, id ASC"
        ))?;
        let rows = stmt.query_map(params![board_id, item.id], map_item)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The parent and direct children of one item.
    pub fn hierarchy_for_item(
        &self,
        board_id: i64,
        key: &str,
    ) -> Result<(Option<Item>, Vec<Item>), StoreError> {
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let parent = match item.parent_id {
            Some(parent_id) => self.get_item_by_id(board_id, parent_id)?,
            None => None,
        };
        let children = self.children_of(board_id, key)?;
        Ok((parent, children))
    }

    /// All dependencies on the board, expressed with item keys.
    pub fn list_dependencies(&self, board_id: i64) -> Result<Vec<ItemDependency>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT blocker.key, blocked.key
             FROM item_dependency dep
             JOIN item blocker ON blocker.id = dep.blocker_id
             JOIN item blocked ON blocked.id = dep.blocked_id
             WHERE blocker.board_id = ?1 AND blocked.board_id = ?1
             ORDER BY blocker.key, blocked.key",
        )?;
        let rows = stmt.query_map([board_id], |row| {
            Ok(ItemDependency {
                blocker_key: row.get(0)?,
                blocked_key: row.get(1)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from)
    }

    /// Dependencies as `blocked item id -> blocker item ids`, for the TUI.
    pub fn dependencies_for_board(
        &self,
        board_id: i64,
    ) -> Result<HashMap<i64, Vec<i64>>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT dep.blocked_id, dep.blocker_id
             FROM item_dependency dep
             JOIN item blocked ON blocked.id = dep.blocked_id
             WHERE blocked.board_id = ?1
             ORDER BY dep.blocker_id",
        )?;
        let rows = stmt.query_map([board_id], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut dependencies: HashMap<i64, Vec<i64>> = HashMap::new();
        for row in rows {
            let (blocked_id, blocker_id) = row?;
            dependencies.entry(blocked_id).or_default().push(blocker_id);
        }
        Ok(dependencies)
    }

    /// Items this item waits on, and items that wait on this item.
    pub fn dependencies_for_item(
        &self,
        board_id: i64,
        key: &str,
    ) -> Result<(Vec<Item>, Vec<Item>), StoreError> {
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;

        let blocked_by = {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT {ITEM_COLUMNS_QUALIFIED} FROM item
                 JOIN item_dependency dep ON dep.blocker_id = item.id
                 WHERE item.board_id = ?1 AND dep.blocked_id = ?2
                 ORDER BY item.priority ASC, item.rank ASC, item.id ASC"
            ))?;
            let rows = stmt.query_map(params![board_id, item.id], map_item)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let blocks = {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT {ITEM_COLUMNS_QUALIFIED} FROM item
                 JOIN item_dependency dep ON dep.blocked_id = item.id
                 WHERE item.board_id = ?1 AND dep.blocker_id = ?2
                 ORDER BY item.priority ASC, item.rank ASC, item.id ASC"
            ))?;
            let rows = stmt.query_map(params![board_id, item.id], map_item)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        Ok((blocked_by, blocks))
    }

    /// Blockers that are not Done or Cancelled yet.
    pub fn open_blockers(&self, board_id: i64, key: &str) -> Result<Vec<Item>, StoreError> {
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        open_blockers(&self.conn, &item)
    }

    /// Ready items whose blockers are all Done or Cancelled.
    pub fn list_ready_items(&self, board_id: i64) -> Result<Vec<Item>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {ITEM_COLUMNS} FROM item
             WHERE board_id = ?1 AND status = 'ready' AND archived_at IS NULL
               AND NOT EXISTS (
                 SELECT 1 FROM item_dependency dep
                 JOIN item blocker ON blocker.id = dep.blocker_id
                 WHERE dep.blocked_id = item.id
                   AND blocker.status NOT IN ('done', 'cancelled')
                   AND blocker.archived_at IS NULL
               )
             ORDER BY priority ASC, rank ASC, id ASC"
        ))?;
        let rows = stmt.query_map([board_id], map_item)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Mark `blocked_key` as waiting on `blocker_key`.
    ///
    /// Adding an existing dependency is a no-op. Self-dependencies and cycles
    /// are rejected, and the blocked item records a `dependency_added` event.
    pub fn add_dependency(
        &mut self,
        board_id: i64,
        blocked_key: &str,
        blocker_key: &str,
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        let now = now_rfc3339();
        insert_dependency_in_tx(&tx, board_id, blocked_key, blocker_key, &now)?;
        tx.commit()?;
        Ok(())
    }

    /// Take down which work that `blocked` depends on is not merged yet: that of the dependencies
    /// in `unmerged`, and of no other. The Start Queue holds the item back for those that are Done.
    pub fn record_unmerged(
        &mut self,
        blocked: &Item,
        unmerged: &[UnmergedWork],
    ) -> Result<(), StoreError> {
        // Every sync says so, and all open boards load everything again after a change.
        if recorded_unmerged(&self.conn, blocked)? == unmerged {
            return Ok(());
        }
        let tx = self.write_tx()?;
        tx.execute(
            "UPDATE item_dependency SET unmerged_branch = NULL, unmerged_base = NULL
             WHERE blocked_id = ?1",
            [blocked.id],
        )?;
        for work in unmerged {
            tx.execute(
                "UPDATE item_dependency SET unmerged_branch = ?1, unmerged_base = ?2
                 WHERE blocked_id = ?3
                   AND blocker_id = (SELECT id FROM item WHERE board_id = ?4 AND key = ?5)",
                params![
                    work.branch,
                    work.base_branch,
                    blocked.id,
                    blocked.board_id,
                    work.item
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove_dependency(
        &mut self,
        board_id: i64,
        blocked_key: &str,
        blocker_key: &str,
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        let blocked = query_item(&tx, board_id, blocked_key)?
            .ok_or_else(|| StoreError::ItemNotFound(blocked_key.to_string()))?;
        let blocker = query_item(&tx, board_id, blocker_key)?
            .ok_or_else(|| StoreError::ItemNotFound(blocker_key.to_string()))?;

        let removed = tx.execute(
            "DELETE FROM item_dependency WHERE blocker_id = ?1 AND blocked_id = ?2",
            params![blocker.id, blocked.id],
        )?;
        if removed == 0 {
            return Err(StoreError::DependencyNotFound(blocked.key, blocker.key));
        }

        let now = now_rfc3339();
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
            params![
                blocked.id,
                now,
                "dependency_removed",
                format!("no longer blocked by {}", blocker.key)
            ],
        )?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::Status;
    use crate::store::sqlite::error::StoreError;
    use crate::store::sqlite::test_support::*;

    #[test]
    fn adds_removes_and_reports_dependencies() {
        let mut store = store();
        let board = board(&mut store);
        let blocker = store
            .create_item(board.id, &new_item("blocker", Some(3)), None)
            .expect("blocker");
        let blocked = store
            .create_item(board.id, &new_item("blocked", Some(2)), None)
            .expect("blocked");

        store
            .add_dependency(board.id, &blocked.key, &blocker.key)
            .expect("add");
        store
            .add_dependency(board.id, &blocked.key, &blocker.key)
            .expect("idempotent add");

        assert_eq!(
            store.list_dependencies(board.id).expect("deps"),
            vec![ItemDependency {
                blocker_key: blocker.key.clone(),
                blocked_key: blocked.key.clone(),
            }]
        );
        let (blocked_by, _) = store
            .dependencies_for_item(board.id, &blocked.key)
            .expect("blocked by");
        assert_eq!(blocked_by[0].key, blocker.key);
        let (_, blocks) = store
            .dependencies_for_item(board.id, &blocker.key)
            .expect("blocks");
        assert_eq!(blocks[0].key, blocked.key);
        let open = store
            .open_blockers(board.id, &blocked.key)
            .expect("open blockers");
        assert_eq!(open[0].key, blocker.key);

        let events = store.events_for_item(blocked.id).expect("events");
        assert!(events.iter().any(|event| event.kind == "dependency_added"
            && event.note.as_deref() == Some("blocked by S-1")));

        store
            .remove_dependency(board.id, &blocked.key, &blocker.key)
            .expect("remove");
        assert!(store.list_dependencies(board.id).expect("deps").is_empty());
        assert!(
            store
                .open_blockers(board.id, &blocked.key)
                .expect("open")
                .is_empty()
        );
        assert!(matches!(
            store.remove_dependency(board.id, &blocked.key, &blocker.key),
            Err(StoreError::DependencyNotFound(_, _))
        ));
    }

    #[test]
    fn rejects_self_dependencies_and_cycles() {
        let mut store = store();
        let board = board(&mut store);
        let first = store
            .create_item(board.id, &new_item("first", None), None)
            .expect("first");
        let second = store
            .create_item(board.id, &new_item("second", None), None)
            .expect("second");

        assert!(matches!(
            store.add_dependency(board.id, &first.key, &first.key),
            Err(StoreError::DependencySelf(_))
        ));

        store
            .add_dependency(board.id, &second.key, &first.key)
            .expect("first blocks second");
        assert!(matches!(
            store.add_dependency(board.id, &first.key, &second.key),
            Err(StoreError::DependencyCycle(_, _))
        ));
        assert_eq!(
            store.list_dependencies(board.id).expect("deps").len(),
            1,
            "a rejected dependency must not be inserted"
        );
    }

    #[test]
    fn ready_items_skip_open_blockers() {
        let mut store = store();
        let board = board(&mut store);
        let blocker = store
            .create_item(board.id, &new_item("blocker", Some(3)), None)
            .expect("blocker");
        let blocked = store
            .create_item(board.id, &new_item("blocked", Some(2)), None)
            .expect("blocked");
        for key in [&blocker.key, &blocked.key] {
            store
                .move_item(board.id, key, Status::Ready)
                .expect("ready");
        }
        store
            .add_dependency(board.id, &blocked.key, &blocker.key)
            .expect("depend");

        let ready = store.list_ready_items(board.id).expect("ready");
        assert_eq!(
            ready
                .iter()
                .map(|item| item.key.as_str())
                .collect::<Vec<_>>(),
            vec![blocker.key.as_str()]
        );

        for status in [Status::InProgress, Status::Review, Status::Done] {
            store
                .move_item(board.id, &blocker.key, status)
                .expect("finish blocker");
        }
        let ready = store.list_ready_items(board.id).expect("ready");
        assert!(
            ready.iter().any(|item| item.key == blocked.key),
            "a finished blocker unblocks the item"
        );
    }

    #[test]
    fn archived_blockers_do_not_block_ready_items() {
        let mut store = store();
        let board = board(&mut store);
        let blocker = store
            .create_item(board.id, &new_item("blocker", None), None)
            .expect("blocker");
        let blocked = store
            .create_item(board.id, &new_item("blocked", None), None)
            .expect("blocked");
        for key in [&blocker.key, &blocked.key] {
            store
                .move_item(board.id, key, Status::Ready)
                .expect("ready");
        }
        store
            .add_dependency(board.id, &blocked.key, &blocker.key)
            .expect("depend");

        assert!(
            !store
                .list_ready_items(board.id)
                .unwrap()
                .iter()
                .any(|item| item.key == blocked.key)
        );
        store
            .archive_item(board.id, &blocker.key)
            .expect("archive blocker");
        assert!(
            store
                .list_ready_items(board.id)
                .unwrap()
                .iter()
                .any(|item| item.key == blocked.key),
            "an archived blocker no longer blocks"
        );
        assert!(
            store
                .open_blockers(board.id, &blocked.key)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn sets_clears_and_reports_parents() {
        let mut store = store();
        let board = board(&mut store);
        let parent = store
            .create_item(board.id, &new_item("parent", None), None)
            .expect("parent");
        let child = store
            .create_item(board.id, &new_item("child", None), None)
            .expect("child");

        let updated = store
            .set_parent(board.id, &child.key, Some(&parent.key))
            .expect("set parent");
        assert_eq!(updated.parent_id, Some(parent.id));

        let (found_parent, children) = store
            .hierarchy_for_item(board.id, &child.key)
            .expect("hierarchy");
        assert_eq!(found_parent.expect("parent").key, parent.key);
        assert!(children.is_empty());
        assert_eq!(
            store.children_of(board.id, &parent.key).expect("children")[0].key,
            child.key
        );
        assert!(
            store
                .events_for_item(child.id)
                .expect("events")
                .iter()
                .any(|event| event.kind == "parent_changed")
        );

        let cleared = store.set_parent(board.id, &child.key, None).expect("clear");
        assert_eq!(cleared.parent_id, None);
    }

    #[test]
    fn rejects_self_and_cyclic_parents() {
        let mut store = store();
        let board = board(&mut store);
        let first = store
            .create_item(board.id, &new_item("first", None), None)
            .expect("first");
        let second = store
            .create_item(board.id, &new_item("second", None), None)
            .expect("second");
        let third = store
            .create_item(board.id, &new_item("third", None), None)
            .expect("third");

        assert!(matches!(
            store.set_parent(board.id, &first.key, Some(&first.key)),
            Err(StoreError::ParentSelf(_))
        ));
        store
            .set_parent(board.id, &second.key, Some(&first.key))
            .expect("second under first");
        store
            .set_parent(board.id, &third.key, Some(&second.key))
            .expect("third under second");
        assert!(matches!(
            store.set_parent(board.id, &first.key, Some(&third.key)),
            Err(StoreError::ParentCycle(_, _))
        ));
        assert_eq!(
            store
                .get_item(board.id, &first.key)
                .expect("get")
                .expect("item")
                .parent_id,
            None,
            "a rejected parent change must not be stored"
        );
    }
}
