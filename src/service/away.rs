//! Machines that are not there, and the work that they had (ADR 0005).
//!
//! By default nothing happens to it: an item stays where it is, however long its Machine is
//! Offline. That changes only because of what the human says, in one of two ways. They send the
//! Machine away ([`send_away`], or [`super::leaving`] over there), or its settings say after how
//! many minutes the others go on (`[machines.NAME] hand_over_after_mins`). Then this computer, the
//! Main Machine, takes the items back and puts them into the Start Queue, which chooses other
//! Machines for them.
//!
//! What was in the settings before the human was gone must not overrule what they have said about
//! one item: the second way leaves those there that they have given to the Machine themselves.
//!
//! Neither takes an item away that no other Machine could go on with, for example because it is
//! too hard for them. It would leave the one place where it is being worked on for nothing.
//!
//! [`look_after`] is part of the step that every Machine does at least once a minute. Everything
//! that it does can be interrupted: what is not done is done by the next one.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use anyhow::{Context, bail};
use jiff::{SignedDuration, Timestamp};

use super::auto_review::Progress;
use super::badges::refresh_workspace_summary;
use super::dispatch::somebody_listens;
use super::notify::{as_of, notification_title, notify};
use super::refusal::Refusal;
use super::start::default_agent_kind;
use super::{live_connection, machine_choice, queue, saved_progress};
use crate::config::Config;
use crate::domain::dispatch::Dispatch;
use crate::domain::facilitator::format_lasted;
use crate::domain::{Away, Board, HubLink, Item, Machine, Message, Presence};
use crate::herdr::Herdr;
use crate::store::{HandOver, NotThere, ProgressElsewhere, Store, StoreError, WentOn, WorkGoesOn};

/// When the human hears what became of the items that were handed over, although some still wait
/// for a Machine. By then nothing holds them up any more but room.
const TELL_AFTER: SignedDuration = SignedDuration::from_mins(4);

/// An item, with the slug of its board if this computer shares several.
#[derive(Debug, Clone)]
pub struct ItemThere {
    pub board: Option<String>,
    pub item: Item,
    /// Why it stays there: no other Machine could go on with it. `None` if one can.
    pub why_stays: Option<Refusal>,
}

impl ItemThere {
    /// Its key, with the board if there are several.
    pub fn name(&self) -> String {
        name_of(self.board.as_deref(), &self.item.key)
    }
}

pub(super) fn name_of(board: Option<&str>, key: &str) -> String {
    match board {
        Some(board) => format!("{board} {key}"),
        None => key.to_string(),
    }
}

/// What sending a Machine away comes to, for the human to see before they do it.
#[derive(Debug, Clone)]
pub struct SendAway {
    pub machine: String,
    pub presence: Presence,
    /// If it is away already.
    pub away: Option<Away>,
    /// The items that are not finished there, with how far the work on each is saved here. Those
    /// that no other Machine could go on with stay in any case.
    pub unfinished: Vec<(ItemThere, Dispatch, ProgressElsewhere)>,
    /// Those in Review, whose commits are here, or on their way there.
    pub reported: Vec<ItemThere>,
    /// Those in the Start Queue that are assigned to it.
    pub waiting: Vec<ItemThere>,
}

impl SendAway {
    pub fn of(store: &Store, config: &Config, name: &str) -> anyhow::Result<Self> {
        let link = known(store, name)?;
        let machine = other(store, &link, name)?;
        let boards = shared(store)?;
        let slug = |board: &Board| (boards.len() > 1).then(|| board.slug.clone());
        let there = |item: Item| -> Result<ItemThere, StoreError> {
            let board = boards.iter().find(|board| board.id == item.board_id);
            Ok(ItemThere {
                board: board.and_then(slug),
                why_stays: why_stays(store, config, &link, &item, name)?,
                item,
            })
        };

        let mut unfinished = Vec::new();
        for (item, dispatch) in store.unfinished_at(&machine.id, None, false)? {
            let progress = store.progress_elsewhere_of(item.id)?;
            unfinished.push((there(item)?, dispatch, progress));
        }
        let mut reported = Vec::new();
        for elsewhere in store.items_elsewhere()? {
            let is_new = !{ unfinished.iter() }.any(|(it, ..)| it.item.id == elsewhere.item.id);
            if is_new && elsewhere.dispatch.machine_id == machine.id {
                reported.push(there(elsewhere.item)?);
            }
        }
        let mut waiting = Vec::new();
        for board in &boards {
            for (key, queued) in store.start_queue(board.id)? {
                if queued.machine() == Some(name)
                    && let Some(item) = store.get_item(board.id, &key)?
                {
                    waiting.push(there(item)?);
                }
            }
        }
        Ok(Self {
            machine: name.to_string(),
            presence: link.presence(name, Timestamp::now()),
            away: machine.away,
            unfinished,
            reported,
            waiting,
        })
    }

    /// Whether anything goes on elsewhere, unless it is to be kept there.
    pub fn hands_over(&self) -> bool {
        let mut items = self.unfinished.iter();
        items.any(|(there, ..)| there.why_stays.is_none())
    }

    /// What becomes of the items that are not finished there: each group of them below what that
    /// is. With `keep`, all stay. `local` puts a time into words.
    pub fn groups(
        &self,
        keep: bool,
        local: impl Fn(Timestamp) -> String,
    ) -> Vec<(Message, Vec<Message>)> {
        let mut groups: Vec<(Message, Vec<Message>)> = Vec::new();
        for (there, dispatch, progress) in &self.unfinished {
            let becomes = self.becomes(keep, there.why_stays.as_ref());
            let item = Self::standing(there, dispatch, progress, &local);
            match groups.iter_mut().find(|(text, _)| *text == becomes) {
                Some((_, items)) => items.push(item),
                None => groups.push((becomes, vec![item])),
            }
        }
        // What the human is asked about comes first.
        groups.sort_by_key(|(text, _)| *text != self.becomes(keep, None));
        groups
    }

    /// An item with its status and how far it is saved here.
    fn standing(
        there: &ItemThere,
        dispatch: &Dispatch,
        progress: &ProgressElsewhere,
        local: impl Fn(Timestamp) -> String,
    ) -> Message {
        let mut values = vec![there.name().into()];
        values.push(if dispatch.is_starting() {
            Message::new("no agent has started yet", []).into()
        } else {
            Message::new(there.item.column().label(), []).into()
        });
        match saved_progress::standing(progress, Some(dispatch), &local) {
            Some(saved) => {
                values.push(saved.into());
                Message::parts("{} · {} · {}", values)
            }
            None => Message::parts("{} · {}", values),
        }
    }

    fn becomes(&self, keep: bool, why_stays: Option<&Refusal>) -> Message {
        let machine = || [self.machine.clone()];
        match (why_stays, self.presence) {
            _ if keep => Message::new("These stay on {} and are finished there:", machine()),
            (Some(Refusal::TooHardForAll { .. }), _) => Message::new(
                "These stay on {} and are finished there, because no other machine takes items \
                 this hard:",
                machine(),
            ),
            (Some(_), _) => Message::new(
                "These stay on {} and are finished there, because no other machine gets new \
                 items of the board:",
                machine(),
            ),
            (None, Presence::Online) => Message::new(
                "These go on at another machine, which the start queue chooses. {} is asked for \
                 what is not saved here yet, which takes two minutes at most:",
                machine(),
            ),
            (None, _) => Message::new(
                "These go on at another machine, which the start queue chooses, with what is \
                 saved here. Whatever else was done stays on {}:",
                machine(),
            ),
        }
    }

    /// What does not change, and what the human might not expect.
    pub fn rest(&self, keep: bool) -> Vec<Message> {
        let machine = &self.machine;
        let names = |items: &[&ItemThere]| {
            let names: Vec<String> = items.iter().map(|it| it.name()).collect();
            names.join(", ")
        };
        let mut rest = Vec::new();
        if self.unfinished.is_empty() {
            let text = "No item is being worked on at {}.";
            rest.push(Message::new(text, [machine.clone()]));
        }
        let reported = self.reported.iter();
        let (returning, moving): (Vec<_>, Vec<_>) =
            reported.partition(|it| keep || it.why_stays.is_some());
        if !moving.is_empty() {
            let text = "In Review, and stay there: {}. If one is returned in the meantime, \
                        another machine does the rework.";
            rest.push(Message::new(text, [names(&moving)]));
        }
        if !returning.is_empty() && keep {
            let text = "In Review, and stay there: {}.";
            rest.push(Message::new(text, [names(&returning)]));
        } else if !returning.is_empty() {
            let text = "In Review, and stay there: {}. If one is returned in the meantime, it \
                        goes back to {}, because no other machine could do the rework.";
            let values = [names(&returning), machine.clone()];
            rest.push(Message::new(text, values));
        }
        if !self.waiting.is_empty() {
            let waiting: Vec<&ItemThere> = self.waiting.iter().collect();
            let text = "Assigned to {} in the start queue, and wait until it is back: {}.";
            rest.push(Message::new(text, [machine.clone(), names(&waiting)]));
        }
        let text = "{} gets no new items until it is back.";
        rest.push(Message::new(text, [machine.clone()]));
        rest
    }
}

/// What has become of a Machine that was sent away.
#[derive(Debug)]
pub struct SentAway {
    /// The names of the items that were taken from it.
    pub handed_over: Vec<String>,
    /// The names of those that are not finished there and stay.
    pub staying: Vec<String>,
    /// What has become of the work that was saved here, by the names of the items.
    pub saved: Vec<(String, Message)>,
    /// Others may have waited for room in In Progress.
    pub progress: Progress,
    /// Whether anything on this computer sees to the rest once this process is gone.
    pub is_seen_to: bool,
}

/// The connection to the Hub, if that knows a Machine called `name`.
fn known(store: &Store, name: &str) -> anyhow::Result<HubLink> {
    let link = store.hub()?.context(
        "this computer is not connected to a hub, so it knows no other machine; \
         `herdr-scrum hub connect CODE` connects it",
    )?;
    if link.machine(name).is_none() {
        let registered = link.machines.into_iter().map(|machine| machine.name);
        return Err(StoreError::MachineNotRegistered {
            name: name.to_string(),
            registered: registered.collect(),
        }
        .into());
    }
    Ok(link)
}

/// The Machine called `name`, unless it is this computer. That gives the items to the others, so
/// it cannot go away itself. If it gives none to any, nothing would come of it, and whoever is at
/// the wrong computer would not notice.
fn other<'a>(store: &Store, link: &'a HubLink, name: &str) -> anyhow::Result<&'a Machine> {
    if link.is_this(name) {
        bail!(
            "{name} is this computer: only another machine can be sent away from here. If it has \
             joined a board of another one, `herdr-scrum hub away` without a name says that it \
             leaves"
        );
    }
    let machine = link.machine(name);
    let machine = machine.context("the hub has just forgotten the machine")?;
    if machine.away.is_none() && shared(store)?.is_empty() {
        let joined = store.joined_boards()?.into_iter();
        let mains: BTreeSet<String> = joined.map(|board| board.main_machine).collect();
        let mains: Vec<String> = mains.into_iter().collect();
        let which = if mains.is_empty() {
            String::new()
        } else {
            format!(" ({})", mains.join(", "))
        };
        bail!(
            "this computer gives no items to other machines, so it does not matter here whether \
             {name} is away; run this on the main machine of the board{which}"
        );
    }
    Ok(machine)
}

/// The boards that this computer gives items of to other Machines.
fn shared(store: &Store) -> Result<Vec<Board>, StoreError> {
    let boards = store.shared_boards()?.into_iter();
    let boards = boards.map(|shared| store.board_by_id(shared.board_id));
    boards.filter_map(Result::transpose).collect()
}

/// Why the `item` stays at `machine` although that is not there: no other one could go on with
/// it. `None` if one can.
fn why_stays(
    store: &Store,
    config: &Config,
    link: &HubLink,
    item: &Item,
    machine: &str,
) -> Result<Option<Refusal>, StoreError> {
    match store.board_by_id(item.board_id)? {
        Some(board) => machine_choice::why_no_other(store, &board, config, link, item, machine),
        None => Ok(None),
    }
}

/// The ids of the items that are not finished at the `machine`, and that no other one could go on
/// with.
fn staying_at(
    store: &Store,
    config: &Config,
    link: &HubLink,
    machine: &Machine,
) -> Result<Vec<i64>, StoreError> {
    let mut staying = Vec::new();
    for (item, _) in store.unfinished_at(&machine.id, None, false)? {
        if why_stays(store, config, link, &item, &machine.name)?.is_some() {
            staying.push(item.id);
        }
    }
    Ok(staying)
}

/// Send the Machine called `name` away: it gets no new items, and what is not finished there goes
/// on elsewhere, unless that is to be kept there or no other Machine could go on with it. That
/// works whether or not it is online.
pub fn send_away(
    store: &mut Store,
    config: &Config,
    name: &str,
    keep: bool,
) -> anyhow::Result<SentAway> {
    let link = known(store, name)?;
    let machine = other(store, &link, name)?;
    let agent = default_agent_kind(config, None);
    let staying = staying_at(store, config, &link, machine)?;
    let handed_over = store.send_away(&machine.id, keep, &staying, &agent)?;
    live_connection::wake(store);

    let boards = shared(store)?;
    let items: Vec<Item> = handed_over.into_iter().map(|handed| handed.item).collect();
    let mut sent = SentAway {
        handed_over: Vec::new(),
        staying: Vec::new(),
        saved: Vec::new(),
        progress: Progress::default(),
        is_seen_to: somebody_listens(store),
    };
    for board in &boards {
        let name = |key: &str| name_of((boards.len() > 1).then_some(&board.slug), key);
        let items = items.iter().filter(|item| item.board_id == board.id);
        let items: Vec<Item> = items.cloned().collect();
        let left = store.unfinished_at(&machine.id, Some(board.id), false)?;
        sent.staying
            .extend(left.iter().map(|(item, _)| name(&item.key)));
        if items.is_empty() {
            continue;
        }
        let saved = saved_progress::bring_back(store, &items);
        sent.saved
            .extend(saved.into_iter().map(|(key, note)| (name(&key), note)));
        let handed_over = items.iter().map(|item| name(&item.key));
        sent.handed_over.extend(handed_over);
        let mode = config.workspace_mode_for(&board.slug);
        refresh_workspace_summary(&Herdr::new(), store, board, mode);
        sent.progress.append(queue::go_on(store, board, config));
    }
    Ok(sent)
}

/// Have the Machine called `name` get items again. `false` if it was not away.
pub fn call_back(store: &mut Store, name: &str) -> anyhow::Result<bool> {
    let link = known(store, name)?;
    let was_away = store.is_back(&other(store, &link, name)?.id)?;
    live_connection::wake(store);
    Ok(was_away)
}

/// Hand over what the human wants to have handed over by `now`, and tell them what became of it.
/// Returns whether there is something new to send to the Machines, and how soon this has to be
/// done again.
///
/// Without readable settings it waits: when to hand an item over and which agent takes it are
/// settings.
pub(super) fn look_after(
    store: &mut Store,
    config: &Config,
    now: Timestamp,
) -> anyhow::Result<(bool, Option<Duration>)> {
    if config.settings_unreadable {
        return Ok((false, None));
    }
    let mut taken = Vec::new();
    if let Some(link) = store.hub()? {
        let agent = default_agent_kind(config, None);
        for machine in &link.machines {
            let Some(why) = why_due(config, &link, machine, now) else {
                continue;
            };
            let hand_over = HandOver {
                machine_id: &machine.id,
                why,
                only_chosen: why != NotThere::Away,
                staying: &staying_at(store, config, &link, machine)?,
                agent: &agent,
            };
            taken.extend(store.hand_over(hand_over)?);
        }
    }
    let items: Vec<Item> = taken.into_iter().map(|handed| handed.item).collect();
    if !items.is_empty() {
        saved_progress::bring_back(store, &items);
    }
    tell(store, config, now)?;
    let next = store.next_end_of_waiting()?.map(|end| {
        let left = end.duration_since(now);
        // A moment later, because the times are in whole seconds.
        Duration::try_from(left).unwrap_or_default() + Duration::from_secs(1)
    });
    Ok((!items.is_empty(), next))
}

/// Why others are to go on with what is not finished at the `machine`, if they are to by `now`.
fn why_due(config: &Config, link: &HubLink, machine: &Machine, now: Timestamp) -> Option<NotThere> {
    // If the human has sent it away, something may have got there at the same moment.
    if let Some(away) = machine.away {
        return (!away.keep).then_some(NotThere::Away);
    }
    let name = machine.name.as_str();
    let after = config.machine(name).hand_over_after()?;
    if link.is_this(name) || !link.has_been_absent_for(name, after, now) {
        return None;
    }
    let since = link.absent_since(name).unwrap_or(now);
    Some(NotThere::Offline(now.duration_since(since)))
}

/// Tell the human what became of the items that were handed over, once for each Machine that had
/// them: as soon as all have gone on, or once it is clear that some have to wait.
fn tell(store: &mut Store, config: &Config, now: Timestamp) -> anyhow::Result<()> {
    let mut machines: BTreeMap<String, Vec<WentOn>> = BTreeMap::new();
    for went_on in store.untold_hand_overs()? {
        let machine = machines.entry(went_on.from.clone()).or_default();
        machine.push(went_on);
    }
    for (machine, items) in machines {
        let is_clear = |it: &WentOn| !it.is_queued || now.duration_since(it.at) >= TELL_AFTER;
        if !items.iter().all(is_clear) || !store.claim_hand_overs(&items)? {
            continue;
        }
        if !config.notifications.enabled {
            continue;
        }
        let first = items.first().map(|it| it.board.as_str());
        let board = first.filter(|first| items.iter().all(|it| it.board == *first));
        let title = notification_title(board);
        let body = text(
            &machine,
            &items,
            board.is_none(),
            &staying(store, config, &machine)?,
            config,
        );
        if let Err(error) = notify(&config.notifications, &title, &body) {
            store.release_hand_overs(&items)?;
            bail!("the notification about a hand-over could not be sent: {error}");
        }
    }
    Ok(())
}

/// The keys of the items that stay at a Machine although it is Offline, by the reason.
type Staying = BTreeMap<&'static str, Vec<String>>;

/// The human has given it to that Machine.
const GIVEN: &str = "you have chosen that machine";

fn staying(store: &Store, config: &Config, machine: &str) -> Result<Staying, StoreError> {
    let mut staying = Staying::new();
    let Some(link) = store.hub()? else {
        return Ok(staying);
    };
    let there = link.machine(machine);
    let Some(there) = there.filter(|there| there.away.is_none() && !there.online) else {
        return Ok(staying);
    };
    let chosen = store.unfinished_at(&there.id, None, true)?;
    for (item, dispatch) in store.unfinished_at(&there.id, None, false)? {
        let is_given = !chosen.iter().any(|(_, it)| it.id == dispatch.id);
        let why = if is_given {
            GIVEN
        } else {
            match why_stays(store, config, &link, &item, machine)? {
                Some(Refusal::TooHardForAll { .. }) => "no other machine takes items this hard",
                Some(_) => "no other machine gets new items of the board",
                // It is the next one to go on elsewhere.
                None => continue,
            }
        };
        staying.entry(why).or_default().push(item.key);
    }
    Ok(staying)
}

fn text(
    machine: &str,
    items: &[WentOn],
    with_board: bool,
    staying: &Staying,
    config: &Config,
) -> String {
    let items = items.iter().map(|it| {
        let name = name_of(with_board.then_some(&it.board), &it.key);
        let place = match &it.to {
            Some(to) if it.is_not_started => {
                format!("did not start on {}", config.display_name(to))
            }
            Some(to) => format!("to {}", config.display_name(to)),
            None if it.is_queued => "waits for a machine".to_string(),
            None => "is not queued any more".to_string(),
        };
        let with = match it.with {
            WorkGoesOn::From {
                at,
                left_out: false,
            } => format!("work as of {}", as_of(at)),
            WorkGoesOn::From { at, left_out: true } => format!(
                "committed work as of {}; what was not committed was too large to send and is \
                 only on {}",
                as_of(at),
                config.display_name(machine)
            ),
            WorkGoesOn::Unsaved => "nothing was saved, so it is begun anew".to_string(),
            WorkGoesOn::Unstarted => "no agent had started".to_string(),
        };
        format!("{name} {place} ({with})")
    });
    let items: Vec<String> = items.collect();
    let mut text = format!(
        "handed over from {}: {}",
        config.display_name(machine),
        items.join(", ")
    );
    for (why, keys) in staying {
        text += &format!("; {} stays there, because {why}", keys.join(", "));
    }
    text
}

/// What becomes of the work at a Machine that is Offline for so long that the human hears of it.
/// `None` if there is none that another one could go on with, or if the human has already said
/// what is to become of it.
pub(super) fn what_goes_on(
    store: &Store,
    board: &Board,
    config: &Config,
    link: &HubLink,
    name: &str,
) -> Result<Option<String>, StoreError> {
    let Some(machine) = link.machine(name).filter(|there| there.away.is_none()) else {
        return Ok(None);
    };
    let staying = staying_at(store, config, link, machine)?;
    let keys = |only_chosen| -> Result<Vec<String>, StoreError> {
        let there = store.unfinished_at(&machine.id, Some(board.id), only_chosen)?;
        let moving = there.into_iter().map(|(item, _)| item);
        let moving = moving.filter(|item| !staying.contains(&item.id));
        Ok(moving.map(|item| item.key).collect())
    };
    let all = keys(false)?;
    if all.is_empty() {
        return Ok(None);
    }
    let away = format!("`herdr-scrum hub away {name}`");
    let Some(after) = config.machine(name).hand_over_after() else {
        // If not all can go on elsewhere, it says which.
        let there = store.unfinished_at(&machine.id, Some(board.id), false)?;
        let with = if all.len() == there.len() {
            "it".to_string()
        } else {
            all.join(", ")
        };
        return Ok(Some(format!("{away} has other machines go on with {with}")));
    };
    let chosen = keys(true)?;
    let given: Vec<String> = { all.iter() }
        .filter(|key| !chosen.contains(key))
        .cloned()
        .collect();
    let mut texts = Vec::new();
    if !chosen.is_empty() {
        texts.push(format!(
            "another machine goes on with {} once that has lasted {}",
            chosen.join(", "),
            format_lasted(after)
        ));
    }
    if !given.is_empty() {
        texts.push(format!(
            "{} stays there, because you have chosen that machine; {away} hands it over",
            given.join(", ")
        ));
    }
    Ok(Some(texts.join("; ")))
}

/// Whether the Rework of an `item` in Review goes to another Machine than `machine`, which has it:
/// the human has sent that away, and does not want it to finish what it has. And there is another
/// one that could do the Rework.
pub(super) fn is_done_elsewhere(
    store: &Store,
    board: &Board,
    config: &Config,
    item: &Item,
    machine: &str,
) -> Result<bool, StoreError> {
    let Some(link) = store.hub()? else {
        return Ok(false);
    };
    let is_gone = link.away(machine).is_some_and(|away| !away.keep);
    Ok(is_gone
        && machine_choice::why_no_other(store, board, config, &link, item, machine)?.is_none())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    impl SendAway {
        /// `item` is worked on at `machine`, which has one more in Review.
        pub fn sample(machine: &str, item: Item, dispatch: Dispatch) -> Self {
            let there = |item: Item| ItemThere {
                board: None,
                item,
                why_stays: None,
            };
            Self {
                machine: machine.to_string(),
                presence: Presence::Online,
                away: None,
                reported: vec![there(item.clone())],
                waiting: vec![there(item.clone())],
                unfinished: vec![(there(item), dispatch, ProgressElsewhere::default())],
            }
        }
    }

    use std::fs;

    use crate::store::{dispatched_to_mini, rate_hard, received_from_mac};
    use crate::test_fake::write_fake;

    /// The Main Machine `mac`, whose notifications end up in a file, with S-1 at `mini`.
    fn mac() -> (tempfile::TempDir, Store, Board, Config) {
        let temp = tempfile::tempdir().expect("a directory");
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None);
        let board = board.expect("board");
        dispatched_to_mini(&mut store, &board);
        let told = temp.path().join("told");
        let notify = temp.path().join("notify");
        let script = format!("#!/bin/sh\necho \"$1|$2\" >> '{}'\n", told.display());
        write_fake(&notify, &script);
        let mut config = Config::default();
        config.notifications.enabled = true;
        config.notifications.command = Some(notify.display().to_string());
        (temp, store, board, config)
    }

    fn set(config: &mut Config, machines: &str) {
        let set: Config = toml::from_str(machines).expect("config");
        config.machines = set.machines;
    }

    /// This computer gets no items, and `air`, the only other one that does, is Offline. So all
    /// have to wait.
    fn not_here(store: &mut Store, config: &mut Config) {
        set(config, "[machines.mac]\nassign = false\n");
        let mut machines = store.hub().expect("read").expect("a connection").machines;
        machines.push(Machine {
            id: "m_air".to_string(),
            name: "air".to_string(),
            last_seen_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
            ..Machine::default()
        });
        let connected = store.connect_hub("m_mac", "mac", true, &machines);
        connected.expect("connect");
    }

    fn item(store: &Store, board: &Board) -> Item {
        let item = store.get_item(board.id, "S-1").expect("read");
        item.expect("S-1")
    }

    fn told(temp: &tempfile::TempDir) -> Vec<String> {
        let told = fs::read_to_string(temp.path().join("told")).unwrap_or_default();
        told.lines().map(str::to_string).collect()
    }

    #[test]
    fn the_human_hears_once_what_became_of_the_items_or_what_they_wait_for() {
        let (temp, mut store, _, mut config) = mac();
        not_here(&mut store, &mut config);
        let sent = send_away(&mut store, &config, "mini", false).expect("away");
        assert_eq!(sent.handed_over, ["S-1"]);
        let now = Timestamp::now();
        // It may still go on in a moment.
        look_after(&mut store, &config, now).expect("the step");
        look_after(&mut store, &config, now + SignedDuration::from_mins(3)).expect("the step");
        assert_eq!(told(&temp), [""; 0]);
        for minutes in [5, 6] {
            let later = now + SignedDuration::from_mins(minutes);
            look_after(&mut store, &config, later).expect("the step");
        }
        let expected = "herdr-scrum · demo|handed over from mini: S-1 waits for a machine (nothing \
                        was saved, so it is begun anew)";
        assert_eq!(told(&temp), [expected]);
    }

    /// Nobody could go on with it anywhere else.
    #[test]
    fn what_is_too_hard_for_all_others_stays_there() {
        let (temp, mut store, board, mut config) = mac();
        rate_hard(&store, "S-1");
        set(&mut config, "[machines.mac]\nmax_difficulty = \"medium\"\n");
        let next = |store: &Store, config: &Config| {
            let link = store.hub().expect("read").expect("a connection");
            what_goes_on(store, &board, config, &link, "mini").expect("no error")
        };
        assert_eq!(next(&store, &config), None);
        let plan = |config: &Config, store: &Store| {
            let plan = SendAway::of(store, config, "mini").expect("a plan");
            let groups = plan.groups(false, as_of);
            let texts = groups
                .iter()
                .map(|(text, items)| (text.to_string(), items.len()));
            (plan.hands_over(), texts.collect::<Vec<_>>())
        };
        let why = "These stay on mini and are finished there, because no other machine takes items \
                   this hard:";
        assert_eq!(plan(&config, &store), (false, vec![(why.to_string(), 1)]));
        // It is the same if nobody else gets anything, however easy it is.
        let mut nobody = config.clone();
        set(&mut nobody, "[machines.mac]\nassign = false\n");
        let why = "These stay on mini and are finished there, because no other machine gets new \
                   items of the board:";
        assert_eq!(plan(&nobody, &store), (false, vec![(why.to_string(), 1)]));

        let sent = send_away(&mut store, &config, "mini", false).expect("away");
        assert_eq!(
            (sent.handed_over.len(), &sent.staying[..]),
            (0, &["S-1".to_string()][..])
        );
        let is_there = |store: &Store| item(store, &board).machine.as_deref() == Some("mini");
        let later = Timestamp::now() + SignedDuration::from_mins(5);
        look_after(&mut store, &config, later).expect("the step");
        assert!(is_there(&store));
        // Its Rework is done there as well.
        let elsewhere = |store: &Store, config: &Config| {
            let item = item(store, &board);
            is_done_elsewhere(store, &board, config, &item, "mini").expect("no error")
        };
        assert!(!elsewhere(&store, &config));

        // Until the human says that others take such items.
        set(&mut config, "[machines.mac]\nmax_difficulty = \"hard\"\n");
        assert!(elsewhere(&store, &config));
        look_after(&mut store, &config, later).expect("the step");
        assert!(!is_there(&store));
        assert_eq!(told(&temp).len(), 1);
    }

    #[test]
    fn one_notification_that_cannot_be_sent_is_sent_later() {
        let (temp, mut store, _, mut config) = mac();
        not_here(&mut store, &mut config);
        send_away(&mut store, &config, "mini", false).expect("away");
        let mut broken = config.clone();
        broken.notifications.command = Some("/nonexistent/notify".to_string());
        let later = Timestamp::now() + SignedDuration::from_mins(5);
        let failed = look_after(&mut store, &broken, later).expect_err("nobody heard it");
        assert!(failed.to_string().contains("could not be sent"), "{failed}");
        look_after(&mut store, &config, later).expect("the step");
        assert_eq!(told(&temp).len(), 1);
    }

    #[test]
    fn the_notification_says_where_each_item_went_and_with_what() {
        let at: Timestamp = "2026-12-29T09:30:00Z".parse().expect("a time");
        let went = |key: &str, to: Option<&str>, with| WentOn {
            turn: 1,
            item_id: 1,
            board_id: 1,
            board: "demo".to_string(),
            key: key.to_string(),
            from: "mini".to_string(),
            at,
            is_queued: to.is_none(),
            to: to.map(str::to_string),
            is_not_started: false,
            with,
        };
        let from = |left_out| WorkGoesOn::From { at, left_out };
        let failed = WentOn {
            is_not_started: true,
            ..went("S-4", Some("air"), from(false))
        };
        let items = [
            went("S-1", Some("air"), from(false)),
            went("S-2", Some("mac"), from(true)),
            went("S-3", None, WorkGoesOn::Unstarted),
            failed,
        ];
        let clock = as_of(at);
        assert_eq!(
            text(
                "mini",
                &items,
                false,
                &[(GIVEN, vec!["S-9".to_string()])].into(),
                &Config::default()
            ),
            format!(
                "handed over from mini: S-1 to air (work as of {clock}), S-2 to mac (committed work \
                 as of {clock}; what was not committed was too large to send and is only on mini), \
                 S-3 waits for a machine (no agent had started), S-4 did not start on air (work as \
                 of {clock}); S-9 stays there, because you have chosen that machine"
            )
        );
        assert!(
            text(
                "mini",
                &items[..1],
                true,
                &Staying::new(),
                &Config::default()
            )
            .contains("demo S-1 to air")
        );
    }

    #[test]
    fn the_notice_about_a_machine_that_is_offline_says_what_the_human_can_do() {
        let (_temp, mut store, board, config) = mac();
        let set = |text: &str| -> Config { toml::from_str(text).expect("config") };
        let next = |store: &Store, config: &Config| {
            let link = store.hub().expect("read").expect("a connection");
            what_goes_on(store, &board, config, &link, "mini").expect("no error")
        };
        let by_hand = "`herdr-scrum hub away mini` has other machines go on with it";
        assert_eq!(next(&store, &config).as_deref(), Some(by_hand));
        let given = "S-1 stays there, because you have chosen that machine; `herdr-scrum hub away \
                     mini` hands it over";
        let after = set("[machines.mini]\nhand_over_after_mins = 45\n");
        assert_eq!(next(&store, &after).as_deref(), Some(given));
        // Nobody else gets items.
        assert_eq!(next(&store, &set("[machines.mac]\nassign = false\n")), None);
        // The human knows that it is not there.
        let link = store.hub().expect("read").expect("a connection");
        let id = link.machine("mini").expect("mini").id.clone();
        store.send_away(&id, true, &[], "claude").expect("away");
        assert_eq!(next(&store, &config), None);
    }

    #[test]
    fn a_name_that_leads_nowhere_changes_nothing() {
        let (_temp, mut store, _, config) = mac();
        let refused = |result: anyhow::Result<SentAway>| result.expect_err("refused").to_string();
        let why = refused(send_away(&mut store, &config, "mimi", false));
        assert!(why.contains("mimi"), "{why}");
        let why = refused(send_away(&mut store, &config, "mac", false));
        assert!(why.starts_with("mac is this computer"), "{why}");

        // This is `mini` now, which does not share the board.
        let mut there = Store::open_in_memory().expect("store");
        let board = there.get_or_create_board("demo", "Demo", None);
        received_from_mac(&mut there, &board.expect("board"));
        for refused in [
            refused(send_away(&mut there, &config, "mac", false)),
            call_back(&mut there, "mac")
                .expect_err("refused")
                .to_string(),
        ] {
            let why = "this computer gives no items to other machines";
            assert!(refused.starts_with(why), "{refused}");
        }

        let mut alone = Store::open_in_memory().expect("store");
        let why = call_back(&mut alone, "mini")
            .expect_err("refused")
            .to_string();
        assert!(
            why.starts_with("this computer is not connected to a hub"),
            "{why}"
        );
    }
}
