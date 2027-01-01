//! Taking items back from other Machines (ADR 0005), and why this computer cannot end its
//! connection to the others before that.
//!
//! The Main Machine decides alone and at once, whether or not the other one can be reached. What
//! that one does when it hears of it is in `messages::stop`. The work that is saved on this
//! computer gets on the branch of the item, see `saved_progress`.

use std::collections::BTreeMap;

use anyhow::bail;
use jiff::{SignedDuration, Timestamp};

use super::auto_review::Progress;
use super::badges::refresh_workspace_summary;
use super::finished_elsewhere::{self, Cleaned};
use super::live_connection;
use super::messages::stop::{NotStopped, board_slug, stop_agent};
use super::queue;
use super::saved_progress;
use super::start::worktree_branch;
use crate::config::Config;
use crate::domain::dispatch::SavedProgress;
use crate::domain::{Board, Item, JoinedBoard, Message, Presence, Status};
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
    /// Whether a Completion Report has come from there.
    pub has_reported: bool,
    /// What has come from there since then.
    pub saved: Option<SavedProgress>,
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
            saved: store.saved_progress(item.id)?,
        }))
    }

    /// What the human has to know before they do it, one sentence or two for each point.
    /// `lasted` puts a duration into words, and `local` a time.
    pub fn consequences(
        &self,
        lasted: impl Fn(SignedDuration) -> String,
        local: impl Fn(Timestamp) -> String,
    ) -> Vec<Message> {
        let Self {
            item,
            machine,
            branch,
            ..
        } = self;
        let is_online = self.presence == Presence::Online;
        let there = match self.presence {
            Presence::Online => Message::new(
                match item.column() {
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
        let here = match &self.saved {
            Some(saved) if saved.changes.is_some() => Message::new(
                "What the agent had done by {} is on this computer, with what was not committed \
                 then.",
                [local(saved.at)],
            ),
            Some(saved) if saved.changes_left_out => Message::new(
                "What the agent had committed by {} is on this computer. What was not committed \
                 was too large to send, so it is only on {}.",
                [local(saved.at), machine.clone()],
            ),
            Some(saved) => Message::new(
                "What the agent had done by {} is on this computer. All of it was committed.",
                [local(saved.at)],
            ),
            None if self.has_reported => Message::new(
                "What was reported is on this computer. Nothing has come since.",
                [],
            ),
            None => Message::new(
                "Nothing of what the agent has done is saved on this computer so far.",
                [],
            ),
        };
        let missing = Message::new(
            if is_online {
                "{} is asked for what is missing here when the agent is stopped. That also stays \
                 there, on the branch {}."
            } else {
                "What is missing here stays on {}, on the branch {}."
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
        vec![there, agent, here, missing, item]
    }
}

/// Items that were just taken back.
#[derive(Debug)]
pub struct TakenBack {
    /// As they are now.
    pub items: Vec<Item>,
    /// How each of them was before.
    pub from: Vec<TakeBack>,
    /// What has become of the work that was saved here, by the keys of the items.
    pub saved: Vec<(String, Message)>,
    /// Others may have waited for room in In Progress.
    pub progress: Progress,
}

/// Take items back from the Machines that they are at, all of them or none. They are Ready
/// then, and not assigned. This does not wait for the other Machines, which may be Offline.
/// What is saved here of their work gets on the branches of the items.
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
    let mut items = store.take_back(board.id, keys)?;
    live_connection::wake(store);
    let saved = saved_progress::bring_back(store, &items);
    if !saved.is_empty() {
        items = keys
            .iter()
            .filter_map(|key| store.get_item(board.id, key).transpose())
            .collect::<Result<_, _>>()?;
    }
    let mode = config.workspace_mode_for(&board.slug);
    refresh_workspace_summary(&Herdr::new(), store, board, mode);
    let progress = queue::go_on(store, board, config);
    Ok(TakenBack {
        items,
        from,
        saved,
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
                item.column().label(),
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

/// The same while this computer has items of other Machines, on all boards or only on `board`.
pub(super) fn guard_nothing_here(
    store: &Store,
    refused: &str,
    board: Option<&JoinedBoard>,
) -> anyhow::Result<()> {
    let mut boards: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut machines: BTreeMap<String, String> = BTreeMap::new();
    let joined = store.joined_boards()?;
    for received in store.open_received()? {
        if board.is_some_and(|board| board.hub_id != received.board) {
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

/// Stop the agents that are still at work on items that were taken back from this computer, and
/// clean up after items that are Done or cancelled at their Main Machines, on all boards or only
/// on `board`. Refused while that does not work for one of them, because nobody would try it
/// again after what the caller is about to do. All items are as before then.
pub(super) fn guard_agents_stopped(
    store: &mut Store,
    config: &Config,
    refused: &str,
    board: Option<&JoinedBoard>,
) -> anyhow::Result<Vec<Cleaned>> {
    let board_id = board.map(|board| board.board_id);
    let finished = finished_elsewhere::due(store, board_id)?;
    // The process that cleans up after finished items holds this lock, so the two never touch
    // the same agent or worktree.
    let cleaning = match finished.is_empty() {
        true => None,
        false => finished_elsewhere::hold(store)?,
    };
    if !finished.is_empty() && cleaning.is_none() {
        let items = finished
            .iter()
            .map(|(item, _)| {
                Ok(format!(
                    "\n  {}: {}: another `hub clean-up` is still cleaning up after it",
                    board_slug(store, item.board_id)?,
                    item.key
                ))
            })
            .collect::<Result<String, StoreError>>()?;
        bail!(
            "{refused}, because another `hub clean-up` is still cleaning up:{items}\n\
             run this again once it has finished"
        );
    }
    // Another process may have finished some of them between the first look and the lock.
    let finished = match cleaning.is_some() {
        true => finished_elsewhere::due(store, board_id)?,
        false => finished,
    };

    let mut stopped_taken_back = Vec::new();
    let mut stopped_finished = Vec::new();
    let mut left = Vec::new();
    let mut failed_taken_back = false;
    let mut failed_finished = false;
    for item in store.items_to_let_go()? {
        if board_id.is_some_and(|board_id| board_id != item.board_id) {
            continue;
        }
        match stop_agent(store, &item) {
            Ok(()) => stopped_taken_back.push(item.id),
            Err(error) => {
                failed_taken_back = true;
                left.push(NotStopped::new(store, item, &error)?);
            }
        }
    }
    for (item, received) in &finished {
        match finished_elsewhere::stop_agent_of(store, item, received) {
            Ok(()) => stopped_finished.push((item, received)),
            Err(why) => {
                failed_finished = true;
                let why = finished_elsewhere::why_with_place(store, item, &why)?;
                left.push(NotStopped::because(store, item.clone(), why)?);
            }
        }
    }
    if !left.is_empty() {
        let items = left
            .iter()
            .map(|NotStopped { board, key, why }| format!("\n  {board}: {key}: {why}"))
            .collect::<String>();
        let what = match (failed_taken_back, failed_finished) {
            (true, true) => "were taken back or are already finished",
            (false, true) => "are already finished",
            _ => "were taken back",
        };
        bail!(
            "{refused}, because the agents of these items could not be stopped, and may still be \
             at work although the items {what}:{items}\n\
             run this again once Herdr answers; if it does and still cannot close the pane of an \
             agent, close that yourself first. `herdr-scrum hub disconnect --force` disconnects \
             all the same, and nobody stops these agents after that"
        );
    }
    store.let_go_of_taken_back(&stopped_taken_back)?;
    let mut cleaned = Vec::with_capacity(stopped_finished.len());
    for (item, received) in stopped_finished {
        let outcome = finished_elsewhere::after_stopping(store, config, item, received)?;
        cleaned.push(Cleaned {
            board: board_slug(store, item.board_id)?,
            key: item.key.clone(),
            outcome,
        });
    }
    if !cleaned.is_empty() {
        // An item may have been dispatched again, which waits for this.
        live_connection::wake(store);
    }
    Ok(cleaned)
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
                saved: None,
            }
        }
    }

    /// What the question about an item says that is in `status`.
    fn asked(status: Status, there: impl FnOnce(Item) -> TakeBack) -> Vec<String> {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None);
        let board = board.expect("board").id;
        let new = new_item("work");
        let item = store.create_item(board, &new, None).expect("item");
        let points = there(Item { status, ..item }).consequences(
            |time| format!("{}m", time.as_mins()),
            |at| at.strftime("%H:%M").to_string(),
        );
        points.iter().map(Message::to_string).collect()
    }

    fn consequences(status: Status, presence: Presence, has_reported: bool) -> Vec<String> {
        asked(status, |item| {
            TakeBack::sample(item, presence, has_reported)
        })
    }

    #[test]
    fn the_human_reads_whether_the_machine_is_online_and_where_the_commits_stay() {
        assert_eq!(
            consequences(Status::InProgress, Presence::Online, false),
            [
                "mini is online, and the agent there is at work.",
                "The agent is stopped. Its worktree and its branch stay on mini.",
                "Nothing of what the agent has done is saved on this computer so far.",
                "mini is asked for what is missing here when the agent is stopped. That also \
                 stays there, on the branch scrum/demo/s-1.",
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
                "What was reported is on this computer. Nothing has come since.",
                "What is missing here stays on mini, on the branch scrum/demo/s-1.",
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
    fn the_human_reads_from_when_the_saved_work_is_and_what_is_not_in_it() {
        for (changes, changes_left_out, expected) in [
            (
                Some("c2"),
                false,
                "What the agent had done by 08:30 is on this computer, with what was not \
                 committed then.",
            ),
            (
                None,
                false,
                "What the agent had done by 08:30 is on this computer. All of it was committed.",
            ),
            (
                None,
                true,
                "What the agent had committed by 08:30 is on this computer. What was not \
                 committed was too large to send, so it is only on mini.",
            ),
        ] {
            // The last report does not matter if something has come since.
            for has_reported in [false, true] {
                let points = asked(Status::InProgress, |item| TakeBack {
                    saved: Some(SavedProgress {
                        changes: changes.map(str::to_string),
                        changes_left_out,
                        ..SavedProgress::sample(&item)
                    }),
                    ..TakeBack::sample(item, Presence::Online, has_reported)
                });
                assert_eq!(points[2], expected);
            }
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
        assert_eq!(there.saved, None);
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
