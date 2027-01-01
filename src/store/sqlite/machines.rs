//! Which Machine the items of a board are assigned to.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use rusqlite::{Connection, OptionalExtension, params};

use super::dispatches::guard_not_dispatched;
use super::error::StoreError;
use super::hub::hub_link;
use super::items::query_item;
use super::sprint_plan::ReusedItem;
use super::start_queue::guard_not_queued;
use super::started_here::is_started_here;
use super::{Store, now_rfc3339};
use crate::domain::{EventKind, HubLink, Item, Message, NewItem, event_note, machine_name};

/// Whether items can be assigned to `name`: with a connection to the Hub only if it has a
/// Machine with that name.
///
/// An assignment from before that, or to a Machine that was revoked since, stays as it is.
fn guard_registered(hub: Option<&HubLink>, name: &str) -> Result<(), StoreError> {
    let Some(hub) = hub.filter(|hub| hub.machine(name).is_none()) else {
        return Ok(());
    };
    let registered = hub.machines.iter().map(|machine| machine.name.clone());
    Err(StoreError::MachineNotRegistered {
        name: name.to_string(),
        registered: registered.collect(),
    })
}

/// [`guard_registered`] for items that are about to be created.
pub(super) fn guard_new_items<'a>(
    conn: &Connection,
    machines: impl Iterator<Item = Option<&'a str>>,
) -> Result<(), StoreError> {
    let hub = hub_link(conn)?;
    for name in machines.flatten() {
        guard_registered(hub.as_ref(), name)?;
    }
    Ok(())
}

/// Assign `item` to `machine`, or to none, as somebody has said, and record that in its history.
///
/// So nobody may call this only to leave the item where it is: if it has its Machine because it was
/// [started here](super::started_here), it is assigned to that from then on.
pub(super) fn assign_in_tx(
    tx: &rusqlite::Transaction<'_>,
    item: &Item,
    machine: Option<&str>,
    now: &str,
) -> Result<(), StoreError> {
    if let Some(machine) = assign(tx, item, machine, now)? {
        let from = item.machine.as_deref();
        let from = from.filter(|from| machine.as_deref() != Some(from));
        record_assignment(tx, item.id, from, machine.as_deref(), now)?;
    }
    Ok(())
}

/// The same for an item that the Start Queue has chosen `machine` for.
pub(super) fn assign_chosen(
    tx: &rusqlite::Transaction<'_>,
    item: &Item,
    machine: &str,
    now: &str,
) -> Result<(), StoreError> {
    if assign(tx, item, Some(machine), now)?.is_some() {
        record_choice(tx, item.id, machine, now)?;
    }
    Ok(())
}

/// Returns to what the item is assigned now, or `None` if that was so before.
fn assign(
    tx: &rusqlite::Transaction<'_>,
    item: &Item,
    machine: Option<&str>,
    now: &str,
) -> Result<Option<Option<String>>, StoreError> {
    let machine = machine.map(machine_name).transpose()?;
    if item.machine == machine && !is_started_here(tx, item)? {
        return Ok(None);
    }
    // Its agent is at the Machine that the item is assigned to.
    guard_not_dispatched(tx, item)?;
    let hub = hub_link(tx)?;
    if let Some(name) = &machine {
        guard_registered(hub.as_ref(), name)?;
    }
    let is_elsewhere = |name: &String| !hub.as_ref().is_some_and(|hub| hub.is_this(name));
    if item.machine.as_ref().is_some_and(is_elsewhere) {
        // The human has queued it to be done there.
        guard_not_queued(tx, item)?;
    }
    if machine.as_ref().is_some_and(is_elsewhere) {
        // The board would name a Machine on which nobody works on the item.
        guard_not_queued(tx, item)?;
        if let Some(agent) = item.linked_to() {
            return Err(StoreError::WorkedOnHere {
                key: item.key.clone(),
                agent: agent.to_string(),
            });
        }
    }
    tx.execute(
        "UPDATE item SET machine = ?1, updated_at = ?2 WHERE id = ?3",
        params![machine, now, item.id],
    )?;
    Ok(Some(machine))
}

/// Record that the Start Queue has chosen `machine` for the item `id`. It may do so several times
/// until an agent has started on this computer, and the history says it once.
pub(super) fn record_choice(
    tx: &rusqlite::Transaction<'_>,
    id: i64,
    machine: &str,
    now: &str,
) -> Result<(), StoreError> {
    let note = Message::new(event_note::CHOSEN, [machine.to_string()]).to_string();
    let last = "SELECT kind = 'machine_changed' AND note IS ?2
                FROM item_event WHERE item_id = ?1 ORDER BY id DESC LIMIT 1";
    let last = tx.query_row(last, params![id, note], |row| row.get(0));
    if !last.optional()?.unwrap_or(false) {
        record_machine(tx, id, &note, now)?;
    }
    Ok(())
}

/// Record that the item `id`, which was assigned to `from`, now is to `to`.
pub(super) fn record_assignment(
    tx: &rusqlite::Transaction<'_>,
    id: i64,
    from: Option<&str>,
    to: Option<&str>,
    now: &str,
) -> Result<(), StoreError> {
    let note = match (from, to) {
        (None, None) => return Ok(()),
        (None, Some(to)) => Message::new(event_note::ASSIGNED, [to.to_string()]),
        (Some(from), Some(to)) => {
            Message::new(event_note::REASSIGNED, [from, to].map(str::to_string))
        }
        (Some(from), None) => Message::new(event_note::UNASSIGNED, [from.to_string()]),
    };
    record_machine(tx, id, &note.to_string(), now)
}

/// Record what the `note` says about the Machine of the item `id`.
pub(super) fn record_machine(
    tx: &rusqlite::Transaction<'_>,
    id: i64,
    note: &str,
    now: &str,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, note)
         VALUES (?1, ?2, 'machine_changed', ?3)",
        params![id, now, note],
    )?;
    Ok(())
}

/// How many items of a board are at work on one Machine: those In Progress there, and those
/// that will be in a moment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AtWork {
    /// Items In Progress there.
    pub in_progress: u32,
    /// Items that are about to be In Progress there: dispatched there and not started yet, or
    /// being started here from the Start Queue.
    pub on_their_way: u32,
}

impl AtWork {
    /// All items that take up room there.
    pub fn count(self) -> u32 {
        self.in_progress + self.on_their_way
    }

    /// Whether the count includes items that have not started there yet.
    pub fn includes_not_started(self) -> bool {
        self.on_their_way > 0
    }
}

/// SQL: one row per Machine with how many items of the board `?1` are at work there, in the
/// columns `machine`, `in_progress` and `on_their_way`. `machine` is NULL for this computer,
/// which also counts the items that nobody has assigned and those whose agent the Start Queue
/// is starting. On another Machine, items count that were dispatched there and have not
/// started yet. Archived items count nowhere.
pub(super) const AT_WORK_ROWS: &str = "SELECT
        CASE WHEN i.machine IS NULL OR i.machine = (SELECT name FROM hub) THEN NULL
             ELSE i.machine END AS machine,
        SUM(CASE WHEN i.status = 'in_progress' THEN 1 ELSE 0 END) AS in_progress,
        SUM(CASE WHEN i.status = 'in_progress' THEN 0 ELSE 1 END) AS on_their_way
    FROM item i
    WHERE i.board_id = ?1 AND i.archived_at IS NULL
      AND (i.status = 'in_progress'
           OR EXISTS (SELECT 1 FROM dispatch d
                      WHERE d.item_id = i.id AND d.ended_at IS NULL AND d.started_at IS NULL
                        AND i.machine IS NOT NULL
                        AND i.machine IS NOT (SELECT name FROM hub))
           OR EXISTS (SELECT 1 FROM queued_start s
                      WHERE s.item_id = i.id AND s.state = 'queued'
                        AND s.opened_at IS NOT NULL
                        AND (i.machine IS NULL OR i.machine = (SELECT name FROM hub))))
    GROUP BY 1";

/// See [`Store::at_work_by_machine`].
pub(super) fn at_work_by_machine(
    conn: &Connection,
    board_id: i64,
) -> Result<BTreeMap<Option<String>, AtWork>, StoreError> {
    let query = format!("SELECT machine, in_progress, on_their_way FROM ({AT_WORK_ROWS})");
    let mut stmt = conn.prepare_cached(&query)?;
    let rows = stmt.query_map([board_id], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            AtWork {
                in_progress: row.get(1)?,
                on_their_way: row.get(2)?,
            },
        ))
    })?;
    let mut counts = BTreeMap::new();
    for row in rows {
        let (machine, work) = row?;
        counts.insert(machine, work);
    }
    Ok(counts)
}

impl Store {
    /// Assign the items to `machine`, or to none: all of them, or none if one is refused.
    pub fn assign_items(
        &mut self,
        board_id: i64,
        keys: &[String],
        machine: Option<&str>,
    ) -> Result<(), StoreError> {
        let now = now_rfc3339();
        let tx = self.write_tx()?;
        for key in keys {
            let item = query_item(&tx, board_id, key)?
                .ok_or_else(|| StoreError::ItemNotFound(key.clone()))?;
            assign_in_tx(&tx, &item, machine, &now)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Whether the items of a plan can go to the Machines that it names, before anything of
    /// it is written.
    pub fn guard_plan_machines(
        &self,
        board_id: i64,
        new: &[NewItem],
        reused: &[ReusedItem],
    ) -> Result<(), StoreError> {
        let mut names: Vec<_> = new.iter().map(|item| item.machine.clone()).collect();
        for ReusedItem { key, machine, .. } in reused {
            let item = self.get_item(board_id, key)?;
            // An assignment that stays as it is.
            if item.is_none_or(|item| item.machine != *machine) {
                names.push(machine.clone());
            }
        }
        guard_new_items(&self.conn, names.iter().map(Option::as_deref))
    }

    /// How many items of the board are at work on each Machine, without archived ones. `None`
    /// stands for this computer, where also those are that nobody has assigned and those whose
    /// agent the Start Queue is starting. On another Machine, items count as well that were
    /// dispatched there and have not started yet.
    pub fn at_work_by_machine(
        &self,
        board_id: i64,
    ) -> Result<BTreeMap<Option<String>, AtWork>, StoreError> {
        at_work_by_machine(&self.conn, board_id)
    }

    /// The keys of the items that are [being worked on](Item::is_being_worked_on) on each
    /// Machine that has any, or that were dispatched there and are about to be.
    pub fn work_by_machine(
        &self,
        board_id: i64,
    ) -> Result<BTreeMap<String, Vec<String>>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT machine, key FROM item
             WHERE board_id = ?1 AND machine IS NOT NULL AND archived_at IS NULL
               AND (status IN ('in_progress', 'blocked')
                    OR EXISTS (SELECT 1 FROM dispatch d
                               WHERE d.item_id = item.id AND d.ended_at IS NULL
                                 AND d.started_at IS NULL))
             ORDER BY id",
        )?;
        let rows = stmt.query_map([board_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let mut work: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for row in rows {
            let (machine, key) = row?;
            work.entry(machine).or_default().push(key);
        }
        Ok(work)
    }

    /// The Machines that items of the board are assigned to, archived items included.
    pub fn assigned_machines(&self, board_id: i64) -> Result<BTreeSet<String>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT machine FROM item WHERE board_id = ?1 AND machine IS NOT NULL",
        )?;
        let names = stmt.query_map([board_id], |row| row.get(0))?;
        Ok(names.collect::<rusqlite::Result<_>>()?)
    }

    /// The Machines to choose from for an item: those that the Hub knows, or without a
    /// connection to it those that the board has or had.
    pub fn known_machines(&self, board_id: i64) -> Result<BTreeSet<String>, StoreError> {
        if let Some(hub) = self.hub()? {
            let machines = hub.machines.into_iter();
            return Ok(machines.map(|machine| machine.name).collect());
        }
        let mut names = self.assigned_machines(board_id)?;
        let kind = EventKind::MachineChanged;
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT e.note FROM item_event e JOIN item i ON i.id = e.item_id
             WHERE i.board_id = ?1 AND e.kind = ?2 AND e.note IS NOT NULL",
        )?;
        let notes = stmt.query_map(params![board_id, kind.as_str()], |row| {
            row.get::<_, String>(0)
        })?;
        let notes = notes.collect::<rusqlite::Result<HashSet<_>>>()?;
        let notes = notes.iter().filter_map(|note| kind.read_note(note));
        let values = notes.flat_map(|note| note.values);
        names.extend(values.map(|value| value.to_string()));
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{DomainError, ItemKind, Status};
    use crate::store::sqlite::test_support::*;
    use crate::store::{ItemEdit, NewQueuedStart};

    fn keys(keys: &[&str]) -> Vec<String> {
        keys.iter().map(ToString::to_string).collect()
    }

    fn machine(store: &Store, board_id: i64, key: &str) -> Option<String> {
        let item = store.get_item(board_id, key).expect("get").expect("item");
        item.machine
    }

    /// What the history of an item says about its Machine.
    fn history(store: &Store, board_id: i64, key: &str) -> Vec<String> {
        let item = store.get_item(board_id, key).expect("get").expect("item");
        let events = store.events_for_item(item.id).expect("events").into_iter();
        let events = events.filter(|event| event.is(EventKind::MachineChanged));
        events.filter_map(|event| event.note).collect()
    }

    fn names(names: BTreeSet<String>) -> Vec<String> {
        names.into_iter().collect()
    }

    #[test]
    fn the_history_has_every_assignment() {
        let mut store = store();
        let board = board(&mut store);
        let mut new = new_item("work", None);
        store.create_item(board.id, &new, None).expect("item");
        new.machine = Some("air".to_string());
        store.create_item(board.id, &new, None).expect("item");
        let both = keys(&["S-1", "S-2"]);

        assert_eq!(history(&store, board.id, "S-1"), [""; 0]);
        assert_eq!(history(&store, board.id, "S-2"), ["assigned to air"]);

        for machine in [Some("mini"), Some("mini"), None, None] {
            store.assign_items(board.id, &both, machine).expect("both");
        }
        assert_eq!(
            history(&store, board.id, "S-1"),
            ["assigned to mini", "no longer assigned to mini"]
        );
        assert_eq!(
            history(&store, board.id, "S-2"),
            [
                "assigned to air",
                "reassigned from air to mini",
                "no longer assigned to mini"
            ]
        );
    }

    #[test]
    fn one_refusal_leaves_all_items_as_they_are() {
        let mut store = store();
        let board = board(&mut store);
        for title in ["one", "two"] {
            let new = new_item(title, None);
            store.create_item(board.id, &new, None).expect("item");
        }

        let unknown = store.assign_items(board.id, &keys(&["S-1", "S-9"]), Some("mini"));
        assert!(matches!(unknown, Err(StoreError::ItemNotFound(key)) if key == "S-9"));
        let invalid = store.assign_items(board.id, &keys(&["S-1", "S-2"]), Some("Mini"));
        let rule = DomainError::InvalidMachineName;
        assert!(matches!(invalid, Err(StoreError::Domain(error)) if error == rule));
        assert_eq!(machine(&store, board.id, "S-1"), None);

        let mut new = new_item("three", None);
        new.machine = Some("mac mini".to_string());
        let invalid = store.create_item(board.id, &new, None);
        assert!(matches!(invalid, Err(StoreError::Domain(_))));
    }

    /// The card would say `▣ mini` while an agent works on the item here.
    #[test]
    fn an_item_that_is_worked_on_here_is_not_assigned() {
        let mut store = store();
        let board = board(&mut store);
        let key = ready_item(&mut store, board.id);
        let one = keys(&[&key]);

        let request = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: None,
        };
        store.queue_starts(board.id, &one, request).expect("queue");
        let queued = store.assign_items(board.id, &one, Some("mini"));
        assert!(matches!(queued, Err(StoreError::WaitsToBeStarted { .. })));

        let item = store.get_item(board.id, &key).expect("get").expect("item");
        let queued = store.queued_start(&item).expect("queue").expect("queued");
        store.unqueue_start(queued.id, None).expect("unqueue");
        store
            .start_item_link(board.id, &key, "w1", "w1:p1", None, "dev")
            .expect("start");
        let started = store.assign_items(board.id, &one, Some("mini"));
        assert!(matches!(started, Err(StoreError::WorkedOnHere { agent, .. }) if agent == "dev"));
        assert_eq!(machine(&store, board.id, &key), None);

        // Its work here is over once it is Ready again.
        store
            .move_item(board.id, &key, Status::Ready)
            .expect("ready");
        store
            .assign_items(board.id, &one, Some("mini"))
            .expect("assign");
        // To cancel it is always possible, also if somebody has linked an agent by hand.
        store
            .link_item(board.id, &key, None, Some("w1:p2"), None, None)
            .expect("link");
        store.assign_items(board.id, &one, None).expect("cancel");
    }

    #[test]
    fn a_board_knows_the_machines_that_it_had() {
        let mut store = store();
        let board = board(&mut store);
        let other = store.get_or_create_board("other", "Other", None).unwrap();
        for title in ["one", "two"] {
            let new = new_item(title, None);
            store.create_item(board.id, &new, None).expect("item");
        }
        assert!(store.known_machines(board.id).unwrap().is_empty());

        for (key, machine) in [("S-1", "vps"), ("S-1", "mini"), ("S-2", "air")] {
            let key = keys(&[key]);
            store.assign_items(board.id, &key, Some(machine)).unwrap();
        }
        store.archive_item(board.id, "S-2").expect("archive");
        let assigned = names(store.assigned_machines(board.id).unwrap());
        assert_eq!(assigned, ["air", "mini"], "an archived item keeps its own");
        let known = names(store.known_machines(board.id).unwrap());
        assert_eq!(known, ["air", "mini", "vps"]);
        assert!(store.known_machines(other.id).unwrap().is_empty());
    }

    #[test]
    fn a_machine_works_on_what_is_in_progress_or_blocked() {
        let mut store = store();
        let board = board(&mut store);
        let other = store.get_or_create_board("other", "Other", None).unwrap();
        let mut expected: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for machine in [Some("mini"), Some("air"), None, Some("mini")] {
            for status in Status::ALL {
                let mut new = new_item("work", None);
                new.machine = machine.map(str::to_string);
                let item = store.create_item(board.id, &new, None).expect("item");
                store
                    .conn
                    .execute(
                        "UPDATE item SET status = ?1 WHERE id = ?2",
                        params![status.as_str(), item.id],
                    )
                    .expect("status");
                let item = store.get_item(board.id, &item.key).unwrap().unwrap();
                if let Some(name) = item.machine.clone().filter(|_| item.is_being_worked_on()) {
                    expected.entry(name).or_default().push(item.key);
                }
            }
        }
        let work = store.work_by_machine(board.id).expect("work");
        assert_eq!(work, expected);
        assert_eq!(work["mini"].len(), 4);
        assert!(store.work_by_machine(other.id).expect("work").is_empty());

        for key in &work["air"] {
            store.archive_item(board.id, key).expect("archive");
        }
        let work = store.work_by_machine(board.id).expect("work");
        assert_eq!(work.keys().collect::<Vec<_>>(), ["mini"]);
    }

    #[test]
    fn a_plan_assigns_the_items_that_it_takes_from_the_backlog() {
        let mut store = store();
        let board = board(&mut store);
        for machine in [None, Some("air"), Some("air")] {
            let mut new = new_item("work", None);
            new.machine = machine.map(str::to_string);
            store.create_item(board.id, &new, None).expect("item");
        }
        let reuse = |key: &str, machine: Option<&str>| ReusedItem {
            key: key.to_string(),
            machine: machine.map(str::to_string),
            difficulty: None,
        };
        let mut new = new_item("new", None);
        new.machine = Some("vps".to_string());

        // Nothing of a plan is left behind if an item cannot be assigned.
        store
            .link_item(board.id, "S-1", None, Some("w1:p1"), None, None)
            .expect("link");
        let plan = [
            reuse("S-1", Some("mini")),
            reuse("S-2", Some("mini")),
            reuse("S-3", None),
        ];
        let new = [new];
        let refused = store.start_sprint_with_plan(board.id, "s1", 7, None, &new, &plan);
        assert!(matches!(refused, Err(StoreError::WorkedOnHere { .. })));
        assert!(store.list_sprints(board.id).expect("sprints").is_empty());

        store.unlink_item(board.id, "S-1").expect("unlink");
        let (_, created, reused) = store
            .start_sprint_with_plan(board.id, "s1", 7, None, &new, &plan)
            .expect("plan");
        let machines = |items: &[Item]| -> Vec<Option<String>> {
            items.iter().map(|item| item.machine.clone()).collect()
        };
        let named = |name: &str| Some(name.to_string());
        assert_eq!(machines(&created), [named("vps")]);
        assert_eq!(
            machines(&reused),
            [named("mini"), named("mini"), named("air")]
        );
        let created = &created[0].key;
        assert_eq!(history(&store, board.id, created), ["assigned to vps"]);
        assert_eq!(history(&store, board.id, "S-1"), ["assigned to mini"]);
    }

    fn is_not_registered<T>(result: Result<T, StoreError>, expected: &str) -> bool {
        matches!(result, Err(StoreError::MachineNotRegistered { name, registered })
            if name == expected && registered == ["air", "mini", "studio", "vps"])
    }

    #[test]
    fn with_a_hub_only_its_machines_get_items() {
        let mut store = store();
        let board = board(&mut store);
        let assigned_to = |name: &str| NewItem {
            machine: Some(name.to_string()),
            ..new_item("work", None)
        };
        for name in ["old", "older"] {
            store
                .create_item(board.id, &assigned_to(name), None)
                .expect("item");
        }
        connect_to_sample_hub(&mut store);
        let known = names(store.known_machines(board.id).unwrap());
        assert_eq!(known, ["air", "mini", "studio", "vps"]);

        let refused = store.create_item(board.id, &assigned_to("new"), None);
        assert!(is_not_registered(refused, "new"));
        let both = keys(&["S-1", "S-2"]);
        // One of them has it already, the other one does not.
        let refused = store.assign_items(board.id, &both, Some("old"));
        assert!(is_not_registered(refused, "old"));
        let edit = ItemEdit {
            title: "work".to_string(),
            kind: ItemKind::Task,
            priority: 2,
            points: None,
            difficulty: None,
            description: None,
            acceptance: None,
            labels: Vec::new(),
            external_ref: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            machine: Some(Some("new".to_string())),
        };
        let refused = store.update_item(board.id, "S-1", &edit, None);
        assert!(is_not_registered(refused, "new"));

        let reuse = |machine: &str| ReusedItem {
            key: "S-1".to_string(),
            machine: Some(machine.to_string()),
            difficulty: None,
        };
        for (new, reused, name) in [
            (vec![assigned_to("new")], vec![], "new"),
            (vec![assigned_to("air")], vec![reuse("new")], "new"),
        ] {
            let refused = store.guard_plan_machines(board.id, &new, &reused);
            assert!(is_not_registered(refused, name));
            let refused = store.start_sprint_with_plan(board.id, "s1", 7, None, &new, &reused);
            assert!(is_not_registered(refused, name));
        }
        assert!(store.list_sprints(board.id).expect("sprints").is_empty());

        // What is assigned to such a name stays so, and does not keep a plan from it.
        assert_eq!(machine(&store, board.id, "S-1").as_deref(), Some("old"));
        assert_eq!(machine(&store, board.id, "S-2").as_deref(), Some("older"));
        let one = keys(&["S-1"]);
        store
            .assign_items(board.id, &one, Some("old"))
            .expect("the same");
        let (new, reused) = ([assigned_to("air")], [reuse("old")]);
        store
            .guard_plan_machines(board.id, &new, &reused)
            .expect("a plan");
        store
            .start_sprint_with_plan(board.id, "s1", 7, None, &new, &reused)
            .expect("plan");
        store
            .assign_items(board.id, &both, Some("vps"))
            .expect("assign");

        store.forget_hub().expect("disconnect");
        store
            .assign_items(board.id, &both, Some("new"))
            .expect("any name, as before");
    }

    /// Its name says where the work goes on, and that is here.
    #[test]
    fn an_item_that_is_worked_on_here_is_assigned_to_this_computer_only() {
        let mut store = store();
        let board = board(&mut store);
        let [queued, linked] = [(); 2].map(|()| ready_item(&mut store, board.id));
        let request = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: None,
        };
        store
            .queue_starts(board.id, std::slice::from_ref(&queued), request)
            .expect("queue");
        store
            .start_item_link(board.id, &linked, "w1", "w1:p1", None, "dev")
            .expect("start");
        connect_to_sample_hub(&mut store);

        let both = [queued.clone(), linked.clone()];
        for key in &both {
            let one = std::slice::from_ref(key);
            let refused = store.assign_items(board.id, one, Some("air"));
            assert!(matches!(
                refused,
                Err(StoreError::WaitsToBeStarted { .. } | StoreError::WorkedOnHere { .. })
            ));
        }
        store
            .assign_items(board.id, &both, Some("mini"))
            .expect("this computer");
        assert_eq!(machine(&store, board.id, &queued).as_deref(), Some("mini"));
        assert_eq!(machine(&store, board.id, &linked).as_deref(), Some("mini"));
    }

    #[test]
    fn a_transferred_item_stays_assigned() {
        let mut store = store();
        let board = board(&mut store);
        let other = store.get_or_create_board("other", "Other", None).unwrap();
        let mut new = new_item("work", None);
        new.machine = Some("mini".to_string());
        let item = store.create_item(board.id, &new, None).expect("item");

        for copy in [true, false] {
            let there = store
                .transfer_item(board.id, other.id, &item.key, copy)
                .expect("transfer");
            assert_eq!(there.machine.as_deref(), Some("mini"));
            assert_eq!(history(&store, other.id, &there.key), ["assigned to mini"]);
        }
    }

    #[test]
    fn the_items_of_an_older_database_are_not_assigned() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let board = board(&mut store);
        let new = new_item("work", None);
        store.create_item(board.id, &new, None).expect("item");
        // As v34 left it.
        store
            .conn
            .execute_batch("ALTER TABLE item DROP COLUMN machine; PRAGMA user_version = 34;")
            .expect("v34");
        drop(store);

        let mut store = Store::open(&path).expect("upgrade");
        assert_eq!(machine(&store, board.id, "S-1"), None);
        assert!(store.assigned_machines(board.id).unwrap().is_empty());
        store
            .assign_items(board.id, &keys(&["S-1"]), Some("mini"))
            .expect("assign");
        assert_eq!(machine(&store, board.id, "S-1").as_deref(), Some("mini"));
    }
    #[test]
    fn an_item_of_an_older_database_goes_by_its_board() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let board = board(&mut store);
        let new = new_item("work", None);
        store.create_item(board.id, &new, None).expect("item");
        // As v37 left it.
        store
            .conn
            .execute_batch(
                "ALTER TABLE item DROP COLUMN always_worktree; PRAGMA user_version = 37;",
            )
            .expect("v37");
        drop(store);

        let mut store = Store::open(&path).expect("upgrade");
        let item = store.get_item(board.id, "S-1").unwrap().expect("S-1");
        assert!(!item.always_worktree);
        for always_worktree in [true, false] {
            let item = store.set_always_worktree(board.id, "S-1", always_worktree);
            assert_eq!(item.expect("mark").always_worktree, always_worktree);
        }
        let unknown = store.set_always_worktree(board.id, "S-2", true);
        assert!(matches!(unknown, Err(StoreError::ItemNotFound(_))));
    }
}
