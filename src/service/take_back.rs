//! Taking items back from other Machines (ADR 0005), and why this computer cannot end its
//! connection to the others before that.
//!
//! The Main Machine decides alone and at once, whether or not the other one can be reached. What
//! that one does when it hears of it is in `messages::stop`.

use std::collections::BTreeMap;

use anyhow::bail;
use jiff::{SignedDuration, Timestamp};

use super::auto_review::Progress;
use super::badges::refresh_workspace_summary;
use super::live_connection;
use super::queue;
use super::start::worktree_branch;
use crate::config::Config;
use crate::domain::{Board, Item, Message, Presence, Status};
use crate::herdr::Herdr;
use crate::store::{ItemElsewhere, Store, StoreError};

/// An item that is at another Machine, and what taking it back comes to.
#[derive(Debug, Clone)]
pub struct TakeBack {
    pub item: Item,
    pub machine: String,
    pub presence: Presence,
    /// The branch of the item, which has the same name on both computers.
    pub branch: String,
    /// Whether commits have come back from there.
    pub has_reported: bool,
}

impl TakeBack {
    /// `None` if the item is not at another Machine.
    pub fn of(store: &Store, board: &Board, item: &Item) -> Result<Option<Self>, StoreError> {
        let Some(dispatch) = store.open_dispatch(item.id)? else {
            return Ok(None);
        };
        let presence = store.hub()?.map_or(Presence::Unknown, |hub| {
            hub.presence(&dispatch.machine, Timestamp::now())
        });
        Ok(Some(Self {
            branch: worktree_branch(board, item),
            item: item.clone(),
            machine: dispatch.machine,
            presence,
            has_reported: dispatch.reported_at.is_some(),
        }))
    }

    /// What the human has to know before they do it, one sentence or two for each point.
    /// `lasted` puts a duration into words.
    pub fn consequences(&self, lasted: impl Fn(SignedDuration) -> String) -> Vec<Message> {
        let Self {
            item,
            machine,
            branch,
            ..
        } = self;
        let is_online = self.presence == Presence::Online;
        let there = match self.presence {
            Presence::Online => Message::new(
                match item.status {
                    Status::Ready => "{} is online, and the agent there is about to start.",
                    Status::Blocked => "{} is online, and the agent there is blocked.",
                    Status::Review => "{} is online, and the agent there has ended its work.",
                    _ => "{} is online, and the agent there is at work.",
                },
                [machine.clone()],
            ),
            Presence::Offline(time) => Message::new(
                "{} has been offline for {}. Whether the agent there is still at work is unknown.",
                [machine.clone(), lasted(time)],
            ),
            _ => Message::new(
                "Whether {} is online and the agent there is still at work is unknown.",
                [machine.clone()],
            ),
        };
        let agent = if is_online {
            Message::new(
                "The agent is stopped. Its worktree and its branch stay on {}.",
                [machine.clone()],
            )
        } else {
            Message::new(
                "Once {} hears of this, it stops the agent. The worktree and the branch stay \
                 there. What the agent reports until then has no effect any more.",
                [machine.clone()],
            )
        };
        let commits = Message::new(
            if self.has_reported {
                "Commits since the last report have not come back. They stay on {}, on the \
                 branch {}. Those that were reported are on this computer too."
            } else {
                "No commits have come back so far. They stay on {}, on the branch {}."
            },
            [machine.clone(), branch.clone()],
        );
        let item = Message::new(
            if item.status == Status::Review {
                "{} leaves Review for Ready. If its result is good, accept it instead."
            } else {
                "{} goes back to Ready. It can then be started here or on another machine."
            },
            [item.key.clone()],
        );
        vec![there, agent, commits, item]
    }
}

/// Items that were just taken back.
#[derive(Debug)]
pub struct TakenBack {
    /// As they are now.
    pub items: Vec<Item>,
    /// How each of them was before.
    pub from: Vec<TakeBack>,
    /// Others may have waited for room in In Progress.
    pub progress: Progress,
}

/// Take items back from the Machines that they are at, all of them or none. They are Ready
/// then, and not assigned. This does not wait for the other Machines, which may be Offline.
pub fn take_back(
    store: &mut Store,
    board: &Board,
    config: &Config,
    keys: &[String],
) -> anyhow::Result<TakenBack> {
    let mut from = Vec::new();
    for key in keys {
        let item = store
            .get_item(board.id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.clone()))?;
        let there = TakeBack::of(store, board, &item)?;
        from.push(there.ok_or(StoreError::NotDispatched(item.key))?);
    }
    let items = store.take_back(board.id, keys)?;
    live_connection::wake(store);
    let mode = config.workspace_mode_for(&board.slug);
    refresh_workspace_summary(&Herdr::new(), store, board, mode);
    let progress = queue::go_on(store, board, config);
    Ok(TakenBack {
        items,
        from,
        progress,
    })
}

/// Refuse something after which other Machines do not hear from this computer any more, while
/// they have items of it: those would stay In Progress and wait for reports that never come.
/// `refused` says what is not possible, and `is_affected` which items count.
pub(super) fn guard_nothing_elsewhere(
    store: &Store,
    refused: &str,
    is_affected: impl Fn(&ItemElsewhere) -> bool,
) -> anyhow::Result<()> {
    let mut boards: BTreeMap<String, Vec<ItemElsewhere>> = BTreeMap::new();
    for there in store.items_elsewhere()?.into_iter().filter(is_affected) {
        boards.entry(there.board.clone()).or_default().push(there);
    }
    if boards.is_empty() {
        return Ok(());
    }
    let (mut items, mut commands) = (String::new(), String::new());
    for (board, there) in &boards {
        let each = there.iter().map(|there| {
            let (item, dispatch) = (&there.item, &there.dispatch);
            format!(
                "{} ({}, on {})",
                item.key,
                item.status.label(),
                dispatch.machine
            )
        });
        items += &format!("\n  {board}: {}", each.collect::<Vec<_>>().join(", "));
        commands += &command(board, there.iter().map(|there| &*there.item.key));
    }
    bail!(
        "{refused}, because these items are at another machine:{items}\n\
         take them back first, or accept those whose work is good:{commands}"
    )
}

/// The same while this computer has items of other Machines, on all boards or only on the one
/// that the Hub calls `board`.
pub(super) fn guard_nothing_here(
    store: &Store,
    refused: &str,
    board: Option<&str>,
) -> anyhow::Result<()> {
    let mut boards: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut machines: BTreeMap<String, String> = BTreeMap::new();
    let joined = store.joined_boards()?;
    for received in store.open_received()? {
        if board.is_some_and(|board| board != received.board) {
            continue;
        }
        let place = joined.iter().find(|joined| joined.hub_id == received.board);
        let slug = place.map_or(&received.board, |joined| &joined.slug);
        let machine = match place {
            Some(joined) => Some(joined.main_machine.clone()),
            None => store.machine_name(&received.main_machine)?,
        };
        machines.insert(slug.clone(), machine.unwrap_or(received.main_machine));
        let keys = boards.entry(slug.clone()).or_default();
        keys.push(received.start.key);
    }
    if boards.is_empty() {
        return Ok(());
    }
    let mut items = String::new();
    for (board, keys) in &boards {
        let on_main_machine = command(board, keys.iter().map(String::as_str));
        items += &format!(
            "\n  {board}: {}; take them back on {}:{on_main_machine}",
            keys.join(", "),
            machines[board]
        );
    }
    bail!(
        "{refused}, because this computer has items of another machine:{items}\n\
         if that machine or the hub is gone for good, `herdr-scrum hub disconnect --force` stops \
         the agents of these items and keeps their branches"
    )
}

/// The command that takes back these items, on a line of its own.
fn command<'a>(board: &str, keys: impl Iterator<Item = &'a str>) -> String {
    let keys: Vec<&str> = keys.collect();
    format!(
        "\n    herdr-scrum --board {board} item take-back {}",
        keys.join(" ")
    )
}

#[cfg(test)]
pub mod tests {
    use super::*;

    use crate::service::moves::tests::new_item;
    use crate::store::dispatched_to_mini;

    impl TakeBack {
        /// `item` is at `mini`, as far as this computer knows.
        pub fn sample(item: Item, presence: Presence, has_reported: bool) -> Self {
            Self {
                item,
                machine: "mini".to_string(),
                presence,
                branch: "scrum/demo/s-1".to_string(),
                has_reported,
            }
        }
    }

    fn consequences(status: Status, presence: Presence, has_reported: bool) -> Vec<String> {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None);
        let board = board.expect("board").id;
        let new = new_item("work");
        let item = store.create_item(board, &new, None).expect("item");
        let there = TakeBack::sample(Item { status, ..item }, presence, has_reported);
        let points = there.consequences(|time| format!("{}m", time.as_mins()));
        points.iter().map(Message::to_string).collect()
    }

    #[test]
    fn the_human_reads_whether_the_machine_is_online_and_where_the_commits_stay() {
        assert_eq!(
            consequences(Status::InProgress, Presence::Online, false),
            [
                "mini is online, and the agent there is at work.",
                "The agent is stopped. Its worktree and its branch stay on mini.",
                "No commits have come back so far. They stay on mini, on the branch scrum/demo/s-1.",
                "S-1 goes back to Ready. It can then be started here or on another machine.",
            ]
        );
        let offline = Presence::Offline(SignedDuration::from_mins(12));
        assert_eq!(
            consequences(Status::Review, offline, true),
            [
                "mini has been offline for 12m. Whether the agent there is still at work is \
                 unknown.",
                "Once mini hears of this, it stops the agent. The worktree and the branch stay \
                 there. What the agent reports until then has no effect any more.",
                "Commits since the last report have not come back. They stay on mini, on the \
                 branch scrum/demo/s-1. Those that were reported are on this computer too.",
                "S-1 leaves Review for Ready. If its result is good, accept it instead.",
            ]
        );
        // The Hub was not reached for a while, or has forgotten the machine.
        for presence in [Presence::Unknown, Presence::NotRegistered] {
            let points = consequences(Status::Blocked, presence, false);
            assert!(points[0].contains("is unknown"), "{points:?}");
            assert!(points[1].starts_with("Once mini hears"), "{points:?}");
        }
    }

    #[test]
    fn only_an_item_at_another_machine_can_be_taken_back() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None);
        let board = board.expect("board");
        let dispatch = dispatched_to_mini(&mut store, &board);
        let item = store.get_item(board.id, &dispatch.key).expect("look up");
        let there = TakeBack::of(&store, &board, &item.expect("the item"));
        let there = there.expect("look up").expect("at mini");
        assert_eq!(
            (there.machine.as_str(), there.presence, there.has_reported),
            ("mini", Presence::NeverConnected, false)
        );
        assert_eq!(
            there.branch,
            format!("scrum/demo/{}", dispatch.key.to_lowercase())
        );

        let config = Config::default();
        let keys = [dispatch.key];
        let taken = take_back(&mut store, &board, &config, &keys).expect("take back");
        assert_eq!(taken.items[0].status, Status::Ready);
        assert_eq!(taken.from[0].item.status, Status::InProgress);
        let there = TakeBack::of(&store, &board, &taken.items[0]);
        assert!(there.expect("look up").is_none());
        let again = take_back(&mut store, &board, &config, &keys).expect_err("again");
        assert_eq!(
            again.to_string(),
            format!("{} is not at another machine", keys[0])
        );
        let unknown = take_back(&mut store, &board, &config, &["S-99".to_string()]);
        assert!(unknown.expect_err("unknown").to_string().contains("S-99"));
    }
}
