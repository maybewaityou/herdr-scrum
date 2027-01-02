//! The WIP limits of a board (`[wip_limits]`): In Progress has one on each Machine, Review
//! has one for the whole board.

use std::collections::BTreeMap;

use crate::config::Config;
use crate::domain::{Board, Item, Message, Status};
use crate::store::{AtWork, Store, StoreError};

/// More items than a limit allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExceededLimit {
    pub status: Status,
    /// The other Machine with too many items at work or on their way; `None` for this computer.
    pub machine: Option<String>,
    pub count: u32,
    pub limit: u32,
    /// Whether `count` also includes items that have not started there yet: dispatched to that
    /// Machine, or being started here from the Start Queue.
    pub includes_dispatched: bool,
}

impl ExceededLimit {
    /// For whoever has just moved an item there.
    pub fn warning(&self) -> Message {
        super::warnings::wip_limit(
            self.status,
            self.machine.as_deref(),
            self.count,
            self.limit,
            self.includes_dispatched,
        )
    }
}

/// How many items may be In Progress on this computer.
pub(super) fn limit_here(store: &Store, config: &Config) -> Result<Option<u32>, StoreError> {
    let hub = store.hub()?;
    let name = hub.as_ref().map(|hub| hub.name.as_str());
    Ok(config.wip_limits.in_progress_on(name))
}

/// The limits that the board exceeds: In Progress here, then on the other Machines by name,
/// then Review. In Progress counts items that are [at work](crate::store::Store::at_work_by_machine):
/// In Progress, and those that will be in a moment.
pub fn exceeded_limits(
    store: &Store,
    board: &Board,
    config: &Config,
) -> Result<Vec<ExceededLimit>, StoreError> {
    let mut exceeded = Vec::new();
    let mut check = |status, machine, count, limit: Option<u32>, includes_dispatched| {
        if let Some(limit) = limit.filter(|limit| count > *limit) {
            exceeded.push(ExceededLimit {
                status,
                machine,
                count,
                limit,
                includes_dispatched,
            });
        }
    };
    for (machine, work) in store.at_work_by_machine(board.id)? {
        let limit = match &machine {
            Some(name) => config.wip_limits.in_progress_on(Some(name)),
            None => limit_here(store, config)?,
        };
        check(
            Status::InProgress,
            machine,
            work.count(),
            limit,
            work.includes_not_started(),
        );
    }
    let in_review = store.count_items_in_column(board.id, Status::Review)?;
    let limit = config.wip_limits.limit_for(Status::Review);
    check(Status::Review, None, in_review, limit, false);
    Ok(exceeded)
}

/// The In Progress limits that the `items` exceed after they were started or unblocked. The
/// count is the same as in [`exceeded_limits`]: items In Progress, and those that will be in a
/// moment, on this computer as well as on another Machine.
pub fn exceeded_by_work(
    store: &Store,
    board: &Board,
    config: &Config,
    items: &[Item],
) -> Result<Vec<ExceededLimit>, StoreError> {
    let mut machines: Vec<Option<String>> = Vec::new();
    for item in items {
        let machine = match item.machine.as_deref() {
            Some(name) if !store.is_this_machine(name)? => Some(name.to_string()),
            _ => None,
        };
        if !machines.contains(&machine) {
            machines.push(machine);
        }
    }
    // This computer first, then the other Machines by name, as in `exceeded_limits`.
    machines.sort();
    let at_work: BTreeMap<Option<String>, AtWork> = store.at_work_by_machine(board.id)?;
    let mut exceeded = Vec::new();
    for machine in machines {
        let work = at_work.get(&machine).copied().unwrap_or_default();
        let limit = match &machine {
            Some(name) => config.wip_limits.in_progress_on(Some(name)),
            None => limit_here(store, config)?,
        };
        if let Some(limit) = limit
            && work.count() > limit
        {
            exceeded.push(ExceededLimit {
                status: Status::InProgress,
                machine,
                count: work.count(),
                limit,
                includes_dispatched: work.includes_not_started(),
            });
        }
    }
    Ok(exceeded)
}

/// Those of them that the `items` have to do with, now that they were moved to `target`.
pub(super) fn exceeded_by_move(
    store: &Store,
    board: &Board,
    config: &Config,
    items: &[Item],
    target: Status,
) -> Result<Vec<ExceededLimit>, StoreError> {
    let mut machines = Vec::new();
    for item in items {
        machines.push(match item.machine.as_deref() {
            Some(name) if !store.is_this_machine(name)? => Some(name),
            _ => None,
        });
    }
    let mut exceeded = exceeded_limits(store, board, config)?;
    exceeded.retain(|over| {
        let is_there =
            over.status != Status::InProgress || machines.contains(&over.machine.as_deref());
        over.status == target && is_there
    });
    Ok(exceeded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::MachineRules;
    use crate::service::moves::tests::new_item;
    use crate::service::{MoveOptions, MoveOutcome, move_many, move_one, unblock_item};
    use crate::store::{NewQueuedStart, StartAt, connect_to_sample_hub};

    /// This computer is `mini`. In Progress are two of its items, one of which nobody has
    /// assigned, and three of `air`. One of each is in Review, and one of each in Ready:
    /// S-8 and S-9.
    fn demo() -> (Store, Board) {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None);
        let board = board.expect("board");
        connect_to_sample_hub(&mut store);
        for (machine, steps) in [
            (None, 2),
            (Some("mini"), 2),
            (Some("air"), 2),
            (Some("air"), 2),
            (Some("air"), 2),
            (Some("mini"), 3),
            (Some("air"), 3),
            (None, 1),
            (Some("air"), 1),
        ] {
            let mut new = new_item("work");
            new.machine = machine.map(str::to_string);
            let item = store.create_item(board.id, &new, None).expect("item");
            for status in &[Status::Ready, Status::InProgress, Status::Review][..steps] {
                store.move_item(board.id, &item.key, *status).expect("move");
            }
        }
        (store, board)
    }

    fn limits(toml: &str) -> Config {
        toml::from_str(&format!("[wip_limits]\n{toml}")).expect("config")
    }

    #[test]
    fn in_progress_has_a_limit_on_each_machine_and_review_on_the_board() {
        let (store, board) = demo();
        let exceeded = |toml: &str| -> Vec<String> {
            let exceeded = exceeded_limits(&store, &board, &limits(toml)).expect("limits");
            let short = |over: &ExceededLimit| {
                let machine = over.machine.as_deref().unwrap_or("here");
                let status = over.status.as_str();
                format!("{status} {machine} {}/{}", over.count, over.limit)
            };
            exceeded.iter().map(short).collect()
        };
        for (toml, expected) in [
            ("in_progress = 3\nreview = 2", &[][..]),
            ("in_progress = 2", &["in_progress air 3/2"]),
            (
                "in_progress = 1\nreview = 1",
                &[
                    "in_progress here 2/1",
                    "in_progress air 3/1",
                    "review here 2/1",
                ],
            ),
            (
                "in_progress = 1\nmachines.air = 3",
                &["in_progress here 2/1"],
            ),
            // This computer can have a number of its own as well.
            (
                "in_progress = 3\nmachines.mini = 1",
                &["in_progress here 2/1"],
            ),
            ("machines.air = 0", &["in_progress air 3/0"]),
        ] {
            assert_eq!(exceeded(toml), expected, "{toml}");
        }

        let here = |toml: &str| limit_here(&store, &limits(toml)).expect("limit");
        assert_eq!(here("in_progress = 3\nmachines.air = 1"), Some(3));
        assert_eq!(here("in_progress = 3\nmachines.mini = 1"), Some(1));
    }

    #[test]
    fn work_started_or_dispatched_counts_all_on_that_machine_once() {
        use crate::domain::dispatch::{NewDispatch, StartPayload};
        use crate::test_dispatch::TestDispatch;

        let send_to = |store: &mut Store, board: &Board, key: &str, machine: &str| {
            let start = TestDispatch {
                key: key.to_string(),
                ..TestDispatch::default()
            };
            let start: StartPayload = serde_json::from_value(start.start()).expect("a start");
            let dispatched = store.in_one_transaction(|handling| {
                handling.dispatch(NewDispatch {
                    board_id: board.id,
                    machine,
                    start: &start,
                    file: None,
                    replaces: None,
                    turn: None,
                })
            });
            dispatched.expect("dispatch");
        };

        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        connect_to_sample_hub(&mut store);
        store.share_board(board.id, "b_1").expect("share");
        // S-1 is In Progress here, S-2 on air. S-3 and S-4 are on their way to air, S-5 to
        // studio.
        let mut keys = Vec::new();
        for machine in [None, Some("air"), Some("air"), Some("air"), Some("studio")] {
            let mut new = new_item("work");
            new.machine = machine.map(str::to_string);
            let item = store.create_item(board.id, &new, None).expect("item");
            store
                .move_item(board.id, &item.key, Status::Ready)
                .expect("ready");
            keys.push(item.key);
        }
        for index in [0, 1] {
            store
                .move_item(board.id, &keys[index], Status::InProgress)
                .expect("in progress");
        }
        for (index, machine) in [(2, "air"), (3, "air"), (4, "studio")] {
            send_to(&mut store, &board, &keys[index], machine);
        }
        let warnings = |store: &Store, config: &Config, indices: &[usize]| -> Vec<String> {
            let items: Vec<Item> = indices
                .iter()
                .map(|&index| store.get_item(board.id, &keys[index]).unwrap().unwrap())
                .collect();
            let exceeded = exceeded_by_work(store, &board, config, &items).expect("limits");
            exceeded
                .iter()
                .map(ExceededLimit::warning)
                .map(|warning| warning.to_string())
                .collect()
        };

        // Air has S-2 In Progress and S-3, S-4 on their way: once for both items.
        let config = limits("in_progress = 5\nmachines.air = 2");
        let air = "air has 3 item(s) In Progress or on their way; the WIP limit there is 2";
        assert_eq!(warnings(&store, &config, &[2, 3]), [air]);
        assert_eq!(warnings(&store, &config, &[1]), [air]);
        // Studio is under its limit, and air is no news for its item.
        assert_eq!(warnings(&store, &config, &[4]), [""; 0]);
        // Here only what is In Progress counts, against the limit of this computer.
        let config = limits("in_progress = 0");
        assert_eq!(
            warnings(&store, &config, &[0]),
            ["In Progress has 1 item(s); the WIP limit is 0"]
        );
        // Without a limit there is nothing to say.
        let config = limits("in_progress = 5\nmachines.air = 5");
        assert_eq!(warnings(&store, &config, &[0, 1, 2, 3, 4]), [""; 0]);
    }

    #[test]
    fn a_move_warns_about_the_machines_of_its_items_only() {
        const OFFLINE: MoveOptions = MoveOptions {
            force: false,
            undo: false,
            skip_herdr: true,
            accepting: None,
            unreviewed: false,
            say_ahead: None,
        };
        let config = limits("in_progress = 1\nreview = 0\nmachines.air = 2");
        let here = "In Progress has 3 item(s); the WIP limit is 1";
        let on_air = "In Progress has 4 item(s) on air; the WIP limit there is 2";
        let texts = |outcome: MoveOutcome| -> Vec<String> {
            outcome.warnings.iter().map(Message::to_string).collect()
        };

        for (key, target, expected) in [
            ("S-8", Status::InProgress, here),
            ("S-9", Status::InProgress, on_air),
            (
                "S-3",
                Status::Review,
                "Review has 3 item(s); the WIP limit is 0",
            ),
        ] {
            let (mut store, board) = demo();
            let moved = move_one(&mut store, &board, &config, key, target, OFFLINE);
            assert_eq!(texts(moved.expect("move")), [expected]);
        }

        let (mut store, board) = demo();
        let both = ["S-9", "S-8"].map(str::to_string);
        let target = Status::InProgress;
        let moved = move_many(&mut store, &board, &config, &both, target, OFFLINE);
        assert_eq!(texts(moved.expect("move")), [here, on_air]);

        // What is too much on `air` already is no news for who starts something here.
        let (mut store, board) = demo();
        let config = limits("in_progress = 3\nmachines.air = 1");
        let moved = move_one(&mut store, &board, &config, "S-8", target, OFFLINE);
        assert_eq!(texts(moved.expect("move")), [""; 0]);
    }

    fn air_board() -> (Store, Board) {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        connect_to_sample_hub(&mut store);
        store.share_board(board.id, "b_1").expect("share");
        (store, board)
    }

    /// An item of `machine`, moved through `statuses`.
    fn item_on(
        store: &mut Store,
        board: &Board,
        machine: Option<&str>,
        statuses: &[Status],
    ) -> String {
        let mut new = new_item("work");
        new.machine = machine.map(str::to_string);
        let item = store.create_item(board.id, &new, None).expect("item");
        for status in statuses {
            store.move_item(board.id, &item.key, *status).expect("move");
        }
        item.key
    }

    /// Dispatch the Ready item `key` to `machine`, where its agent has not started yet.
    fn dispatch_to(store: &mut Store, board: &Board, key: &str, machine: &str) {
        use crate::domain::dispatch::{NewDispatch, StartPayload};
        use crate::test_dispatch::TestDispatch;

        let start = TestDispatch {
            key: key.to_string(),
            ..TestDispatch::default()
        };
        let start: StartPayload = serde_json::from_value(start.start()).expect("a start");
        let dispatched = store.in_one_transaction(|handling| {
            handling.dispatch(NewDispatch {
                board_id: board.id,
                machine,
                start: &start,
                file: None,
                replaces: None,
                turn: None,
            })
        });
        dispatched.expect("dispatch");
    }

    /// `air` has a limit of 2, two items In Progress and one dispatched there that has not
    /// started yet. Everywhere that counts, `air` counts 3 and says that the dispatched item
    /// is included.
    #[test]
    fn another_machine_counts_what_was_dispatched_to_it_everywhere() {
        const OFFLINE: MoveOptions = MoveOptions {
            force: false,
            undo: false,
            skip_herdr: true,
            accepting: None,
            unreviewed: false,
            say_ahead: None,
        };
        let config = limits("in_progress = 5\nmachines.air = 2");
        let air = "air has 3 item(s) In Progress or on their way; the WIP limit there is 2";
        let texts = |warnings: &[Message]| -> Vec<String> {
            warnings.iter().map(Message::to_string).collect()
        };

        let (mut store, board) = air_board();
        for _ in 0..2 {
            item_on(
                &mut store,
                &board,
                Some("air"),
                &[Status::Ready, Status::InProgress],
            );
        }
        let sent = item_on(&mut store, &board, Some("air"), &[Status::Ready]);
        dispatch_to(&mut store, &board, &sent, "air");
        let exceeded = exceeded_limits(&store, &board, &config).expect("limits");
        assert_eq!(exceeded.len(), 1);
        assert_eq!(
            (
                exceeded[0].machine.as_deref(),
                exceeded[0].count,
                exceeded[0].limit,
                exceeded[0].includes_dispatched,
            ),
            (Some("air"), 3, 2, true)
        );
        assert_eq!(exceeded[0].warning().to_string(), air);

        // What was started or unblocked on `air` warns with the same count.
        let item = store.get_item(board.id, &sent).unwrap().unwrap();
        let worked = exceeded_by_work(&store, &board, &config, &[item]).expect("limits");
        assert_eq!(worked, exceeded);

        // A move to In Progress counts one In Progress, one dispatched, and the moved one.
        let (mut store, board) = air_board();
        item_on(
            &mut store,
            &board,
            Some("air"),
            &[Status::Ready, Status::InProgress],
        );
        let sent = item_on(&mut store, &board, Some("air"), &[Status::Ready]);
        dispatch_to(&mut store, &board, &sent, "air");
        let waiting = item_on(&mut store, &board, Some("air"), &[Status::Ready]);
        let moved = move_one(
            &mut store,
            &board,
            &config,
            &waiting,
            Status::InProgress,
            OFFLINE,
        )
        .expect("move");
        assert_eq!(texts(&moved.warnings), [air]);

        // The same for the warning after a Rework, which goes through `exceeded_by_move`.
        let (mut store, board) = air_board();
        item_on(
            &mut store,
            &board,
            Some("air"),
            &[Status::Ready, Status::InProgress],
        );
        let sent = item_on(&mut store, &board, Some("air"), &[Status::Ready]);
        dispatch_to(&mut store, &board, &sent, "air");
        let returning = item_on(
            &mut store,
            &board,
            Some("air"),
            &[Status::Ready, Status::InProgress, Status::Review],
        );
        let before = store.get_item(board.id, &returning).unwrap().unwrap();
        store
            .move_items(
                board.id,
                std::slice::from_ref(&returning),
                Status::InProgress,
            )
            .expect("back to In Progress");
        let mut outcome = MoveOutcome::default();
        crate::service::moves::push_flow_warnings(
            &store,
            &board,
            &config,
            std::slice::from_ref(&before),
            Status::InProgress,
            &mut outcome,
        );
        assert_eq!(texts(&outcome.warnings), [air]);

        // And after an unblock: one In Progress, one blocked, and one dispatched before it.
        let (mut store, board) = air_board();
        item_on(
            &mut store,
            &board,
            Some("air"),
            &[Status::Ready, Status::InProgress],
        );
        let sent = item_on(&mut store, &board, Some("air"), &[Status::Ready]);
        dispatch_to(&mut store, &board, &sent, "air");
        let blocked = item_on(
            &mut store,
            &board,
            Some("air"),
            &[Status::Ready, Status::InProgress],
        );
        store
            .block_item(board.id, &blocked, None, None)
            .expect("block");
        let unblocked =
            unblock_item(&mut store, &board, &config, &blocked, None, None).expect("unblock");
        assert_eq!(texts(&unblocked.warnings), [air]);
    }

    /// An item that this computer's Start Queue is starting counts as well, and the warning
    /// says so; without one, it does not.
    #[test]
    fn what_is_starting_here_counts_as_well() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        item_on(
            &mut store,
            &board,
            None,
            &[Status::Ready, Status::InProgress],
        );
        let starting = item_on(&mut store, &board, None, &[Status::Ready]);
        let waiting = item_on(&mut store, &board, None, &[Status::Ready]);
        let request = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: Some(2),
        };
        let keys = [starting, waiting];
        let queued = store
            .queue_starts_at(
                board.id,
                &keys,
                StartAt::Assigned,
                &MachineRules::default(),
                request,
            )
            .expect("queue");
        assert!(queued[0].1.is_starting() && !queued[1].1.is_starting());

        let item = store.get_item(board.id, &keys[0]).unwrap().unwrap();
        let config = limits("in_progress = 1");
        let exceeded = exceeded_limits(&store, &board, &config).expect("limits");
        assert_eq!(exceeded.len(), 1);
        assert_eq!(
            (
                exceeded[0].machine.as_deref(),
                exceeded[0].count,
                exceeded[0].limit,
                exceeded[0].includes_dispatched,
            ),
            (None, 2, 1, true)
        );
        let warning =
            "In Progress has 2 item(s), including those still starting; the WIP limit is 1";
        assert_eq!(exceeded[0].warning().to_string(), warning);
        let worked =
            exceeded_by_work(&store, &board, &config, std::slice::from_ref(&item)).expect("limits");
        assert_eq!(
            texts(
                &worked
                    .iter()
                    .map(ExceededLimit::warning)
                    .collect::<Vec<_>>()
            ),
            [warning]
        );

        // Within the limit there is nothing to say.
        let within = limits("in_progress = 2");
        assert!(
            exceeded_limits(&store, &board, &within)
                .expect("limits")
                .is_empty()
        );

        // Once it is not being started any more, only what is In Progress counts, and the
        // warning does not say that anything has not started.
        store.release_start(queued[0].1.id).expect("release");
        let config = limits("in_progress = 0");
        let exceeded = exceeded_limits(&store, &board, &config).expect("limits");
        assert_eq!(
            (
                exceeded[0].count,
                exceeded[0].includes_dispatched,
                exceeded[0].warning().to_string(),
            ),
            (
                1,
                false,
                "In Progress has 1 item(s); the WIP limit is 0".to_string(),
            )
        );
    }

    fn texts(messages: &[Message]) -> Vec<String> {
        messages.iter().map(Message::to_string).collect()
    }
}
