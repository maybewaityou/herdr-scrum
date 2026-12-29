//! The WIP limits of a board (`[wip_limits]`): In Progress has one on each Machine, Review
//! has one for the whole board.

use crate::config::Config;
use crate::domain::{Board, Item, Message, Status};
use crate::store::{Store, StoreError};

/// More items than a limit allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExceededLimit {
    pub status: Status,
    /// The other Machine with too many items In Progress; `None` for this computer.
    pub machine: Option<String>,
    pub count: u32,
    pub limit: u32,
}

impl ExceededLimit {
    /// For whoever has just moved an item there.
    pub(super) fn warning(&self) -> Message {
        let [count, limit] = [self.count, self.limit].map(|number| number.to_string());
        if let Some(machine) = self.machine.clone() {
            let template = "In Progress has {} item(s) on {}; the WIP limit there is {}";
            return Message::new(template, [count, machine, limit]);
        }
        let template = if self.status == Status::Review {
            "Review has {} item(s); the WIP limit is {}"
        } else {
            "In Progress has {} item(s); the WIP limit is {}"
        };
        Message::new(template, [count, limit])
    }
}

/// How many items may be In Progress on this computer.
pub(super) fn limit_here(store: &Store, config: &Config) -> Result<Option<u32>, StoreError> {
    let hub = store.hub()?;
    let name = hub.as_ref().map(|hub| hub.name.as_str());
    Ok(config.wip_limits.in_progress_on(name))
}

/// The limits that the board exceeds: In Progress here, then on the other Machines by name,
/// then Review.
pub fn exceeded_limits(
    store: &Store,
    board: &Board,
    config: &Config,
) -> Result<Vec<ExceededLimit>, StoreError> {
    let mut exceeded = Vec::new();
    let mut check = |status, machine, count, limit: Option<u32>| {
        if let Some(limit) = limit.filter(|limit| count > *limit) {
            exceeded.push(ExceededLimit {
                status,
                machine,
                count,
                limit,
            });
        }
    };
    for (machine, count) in store.in_progress_by_machine(board.id)? {
        let limit = match &machine {
            Some(name) => config.wip_limits.in_progress_on(Some(name)),
            None => limit_here(store, config)?,
        };
        check(Status::InProgress, machine, count, limit);
    }
    let in_review = store.count_items_in_status(board.id, Status::Review)?;
    let limit = config.wip_limits.limit_for(Status::Review);
    check(Status::Review, None, in_review, limit);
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
    use crate::service::moves::tests::new_item;
    use crate::service::{MoveOptions, MoveOutcome, move_many, move_one};
    use crate::store::connect_to_sample_hub;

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
    fn a_move_warns_about_the_machines_of_its_items_only() {
        const OFFLINE: MoveOptions = MoveOptions {
            force: false,
            undo: false,
            skip_herdr: true,
            accepting: None,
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
}
