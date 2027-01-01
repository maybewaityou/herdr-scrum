//! This computer leaves for a while: the human sits in front of it, is about to disconnect it, and
//! says so here instead of on the Main Machine.
//!
//! Only the Main Machine decides what becomes of its items (ADR 0005). So this only tells every
//! Main Machine whose board is joined here, with the message `away`, and then waits. The Main
//! Machine takes back what is not finished here. This computer stops the agents and sends how far
//! they have come, as for every item that is taken back. Once the Hub has all of that, nobody needs
//! this computer any more.
//!
//! Where that does not happen in time, the newest state of the work goes to the Hub all the same,
//! and the human hears what is missing and what it means to disconnect now. The Main Machine gets
//! the message whenever it is there again.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use jiff::{SignedDuration, Timestamp};

use super::away::name_of;
use super::dispatch::somebody_listens;
use super::notify::{notification_title, notify};
use super::{hub, live_connection, progress_back};
use crate::config::Config;
use crate::domain::dispatch::{ReceivedStep, StopReason};
use crate::domain::{HubLink, HubStop, Presence};
use crate::hub::HubError;
use crate::store::{ItemHere, Store, Told};

/// For how long this waits for what. Tests are in more of a hurry.
#[derive(Debug, Clone, Copy)]
struct Pace {
    /// For the Main Machines, all in all.
    main_machines: Duration,
    /// After that, for the Hub to get the newest state of what is still here.
    sending: Duration,
    /// For a Hub that does not answer. It may just be restarting.
    hub: Duration,
    /// From one step to the next.
    step: Duration,
}

impl Pace {
    const REAL: Self = Self {
        main_machines: Duration::from_secs(2 * 60),
        sending: Duration::from_secs(30),
        hub: Duration::from_secs(20),
        step: Duration::from_secs(2),
    };
}

/// What it comes to if this computer leaves, for the human to see before they do it.
#[derive(Debug, Clone)]
pub struct Leaving {
    /// The name of this computer.
    pub machine: String,
    /// The Main Machines of the boards that it has joined.
    pub main_machines: Vec<String>,
    /// The names of the items that are not finished here, and whether an agent has started.
    pub unfinished: Vec<(String, bool)>,
    /// Those whose Completion Report the Main Machine has or is about to get.
    pub reported: Vec<String>,
    /// The boards of which this computer is the Main Machine itself.
    pub own_boards: Vec<String>,
}

impl Leaving {
    /// Refused if no other Machine gives this computer items.
    pub fn of(store: &Store) -> anyhow::Result<Self> {
        let link = connected(store)?;
        let joined = store.joined_boards()?;
        let shared = store.shared_boards()?.into_iter();
        let own_boards: Vec<String> = shared.map(|board| board.slug).collect();
        let machine = link.name;
        if joined.is_empty() && !own_boards.is_empty() {
            bail!(
                "{machine} is the main machine of {}, and has joined no board of another one. \
                 Its boards change only here, so while it is gone, all of them stand still, and no \
                 other machine can go on for it. Nothing was changed",
                own_boards.join(", ")
            );
        }
        if joined.is_empty() {
            bail!(
                "{machine} has joined no board of another machine, so none gives it items, and it \
                 can be disconnected at any time. Nothing was changed"
            );
        }
        let main_machines = joined.iter().map(|board| board.main_machine.clone());
        let main_machines: BTreeSet<String> = main_machines.collect();
        let mut unfinished = Vec::new();
        let mut reported = Vec::new();
        for item in store.items_here()? {
            let name = name(&item, joined.len() > 1);
            match item.received.step {
                ReceivedStep::Waiting => unfinished.push((name, false)),
                ReceivedStep::Started => unfinished.push((name, true)),
                ReceivedStep::Reported => reported.push(name),
                ReceivedStep::NotStarted | ReceivedStep::Ended(_) => {}
            }
        }
        Ok(Self {
            machine,
            main_machines: main_machines.into_iter().collect(),
            unfinished,
            reported,
            own_boards,
        })
    }
}

/// The connection to the Hub, if that accepts anything from this computer.
fn connected(store: &Store) -> anyhow::Result<HubLink> {
    let link = store.hub()?.context(
        "this computer is not connected to a hub, so no other machine gives it items; \
         `herdr-scrum hub connect CODE` connects it",
    )?;
    if link.stopped == Some(HubStop::Revoked) {
        return Err(HubError::from(HubStop::Revoked).into());
    }
    Ok(link)
}

fn name(item: &ItemHere, with_board: bool) -> String {
    let board = with_board.then_some(item.board.slug.as_str());
    name_of(board, &item.received.start.key)
}

/// What has become of the items when this computer has told that it leaves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Left {
    /// The names of those that were taken back, and of which the Hub has all that was done here.
    pub handed_over: Vec<String>,
    /// Those for which this computer is still needed.
    pub not_ready: Vec<NotReady>,
    /// Those that are to be finished here.
    pub kept: Vec<String>,
    /// The Main Machines that do not know of it yet, and will as soon as the Hub can be reached.
    pub untold: Vec<String>,
    /// What of the work here could not be sent, and why, with the key of each item.
    pub problems: Vec<String>,
    /// Why the Hub does not answer.
    pub hub_problem: Option<String>,
    /// Whether anything on this computer sends the rest once this process is gone.
    pub is_seen_to: bool,
}

impl Left {
    /// Whether nobody needs this computer any more.
    pub fn can_disconnect(&self) -> bool {
        self.kept.is_empty() && self.not_ready.is_empty()
    }
}

/// An item for which this computer is still needed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotReady {
    pub name: String,
    pub key: String,
    pub main_machine: String,
    /// Whether its Main Machine has done its part, so that only something from here is missing.
    pub is_taken_back: bool,
    pub why: Why,
    /// Whether the Main Machine knows that this computer leaves, or will.
    pub told: Told,
    /// How much of the work the Hub or the Main Machine has.
    pub saved: Saved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// Its Main Machine has not taken it back, because that is Offline.
    Offline(SignedDuration),
    /// Its Main Machine has not come since the Hub has had the message, so it does not know of it.
    /// This is when the Hub has last heard from it, which calls it Online for a while after that.
    NotHeardOf(Timestamp),
    /// Its Main Machine is too old to do so.
    TooOld,
    /// Its Main Machine has not taken it back in time, although it has come since then.
    TimeIsUp,
    /// The Hub does not answer or does not take the message, for this reason.
    NoHub(String),
    /// It was taken back, but its agent could not be stopped, or what that has done last could not
    /// be written down.
    NotStopped,
    /// It was taken back or reported, but the last message about it has not got to the Hub in time,
    /// for this reason if it is known.
    NotSent(Option<String>),
}

impl Why {
    /// In one word, for programs.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Offline(_) | Self::NotHeardOf(_) => "main_machine_offline",
            Self::TooOld => "main_machine_too_old",
            Self::TimeIsUp => "timeout",
            Self::NoHub(_) => "hub_unreachable",
            Self::NotStopped => "agent_not_stopped",
            Self::NotSent(_) => "not_sent",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saved {
    /// The work as it was then.
    AsOf(Timestamp),
    /// What the last Completion Report was about.
    AsReported,
    Nothing,
    /// There is none: no agent has started yet.
    NotStarted,
}

impl Saved {
    /// Whether another machine has nothing to go on from.
    pub fn is_nothing(self) -> bool {
        matches!(self, Self::Nothing | Self::NotStarted)
    }
}

/// How far an item is from not needing this computer any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Its Main Machine has not taken it back.
    Here,
    /// It has, or it was reported, and something has yet to be done here.
    Ending,
    HandedOver,
    /// It is in Review, Done or cancelled, or was never started.
    Over,
}

impl Stage {
    fn of(item: &ItemHere) -> Self {
        match item.received.step {
            ReceivedStep::Waiting | ReceivedStep::Started => Self::Here,
            ReceivedStep::Ended(StopReason::TakenBack) if item.is_ending || item.is_unsent => {
                Self::Ending
            }
            ReceivedStep::Ended(StopReason::TakenBack) => Self::HandedOver,
            ReceivedStep::Reported if item.is_unsent => Self::Ending,
            ReceivedStep::Reported | ReceivedStep::NotStarted | ReceivedStep::Ended(_) => {
                Self::Over
            }
        }
    }

    fn needs_this_computer(self) -> bool {
        matches!(self, Self::Here | Self::Ending)
    }
}

/// How it goes with the Hub.
#[derive(Default)]
struct Contact {
    /// Since when it does not answer, and why.
    failing: Option<(Instant, String)>,
    /// Asking again is of no use.
    is_over: bool,
    /// When the Hub has had what was said about each board, by its own clock. The clock of this
    /// computer may be wrong.
    arrived: HashMap<String, Timestamp>,
}

impl Contact {
    /// Do the step that every Machine does, see [`hub::check_in`]. If the Live Connection runs, both
    /// do it in turn.
    fn step(&mut self, store: &mut Store, config: &Config) {
        let result = hub::check_in(store, config);
        // The step itself does nothing then.
        let stopped = connected(store).map(|link| link.stopped);
        self.is_over = !matches!(stopped, Ok(None));
        let problem = match (result, stopped) {
            (_, Err(error)) => Some(format!("{error:#}")),
            (_, Ok(Some(stop))) => Some(HubError::from(stop).to_string()),
            (Err(error), Ok(None)) => Some(format!("{error:#}")),
            (Ok(_), Ok(None)) => None,
        };
        self.failing = problem.map(|problem| {
            let since = self.failing.as_ref().map(|(since, _)| *since);
            (since.unwrap_or_else(Instant::now), problem)
        });
        if self.failing.is_none() {
            // The next step tries again.
            let _ = self.note_arrivals(store);
        }
    }

    /// The Hub does not say when it has got a message. But it says when it has last heard from each
    /// Machine, also from the one that asks. So this asks right after the message has gone.
    fn note_arrivals(&mut self, store: &mut Store) -> anyhow::Result<()> {
        let said = store.said_away()?.into_iter();
        let sent = said.filter(|said| said.told == Told::Sent);
        let mut new: Vec<String> = sent.map(|said| said.board.hub_id).collect();
        new.retain(|board| !self.arrived.contains_key(board));
        if new.is_empty() {
            return Ok(());
        }
        let link = connected(store)?;
        let mut machines = hub::machines(store)?.into_iter();
        let this = machines.find(|machine| link.is_this(&machine.name));
        if let Some(at) = this.and_then(|machine| machine.last_seen_at) {
            self.arrived
                .extend(new.into_iter().map(|board| (board, at)));
        }
        Ok(())
    }

    /// The Main Machines that have not come since the Hub has had the message for them, by the
    /// boards of the items, with when it has last heard from them.
    fn not_heard_of(&self, store: &mut Store, seen: &[Seen]) -> HashMap<String, Timestamp> {
        let is_open = |seen: &&Seen| seen.stage == Stage::Here && seen.told == Told::Sent;
        if self.failing.is_some() || !seen.iter().any(|seen| is_open(&seen)) {
            return HashMap::new();
        }
        let machines = hub::machines(store).unwrap_or_default();
        let since = |seen: &Seen| {
            let board = &seen.item.board;
            let mut machines = machines.iter();
            let main_machine = machines.find(|machine| machine.id == board.main_machine_id)?;
            let last = main_machine.last_seen_at?;
            let is_before = last < *self.arrived.get(&board.hub_id)?;
            is_before.then(|| (board.hub_id.clone(), last))
        };
        seen.iter().filter(is_open).filter_map(since).collect()
    }

    fn has_failed_for(&self, long: Duration) -> bool {
        let failing = self.failing.as_ref();
        self.is_over || failing.is_some_and(|(since, _)| since.elapsed() >= long)
    }

    fn problem(&self) -> Option<String> {
        self.failing.as_ref().map(|(_, problem)| problem.clone())
    }
}

/// The items that count: those that somebody still needed this computer for when it began to
/// leave, and those that have come or were returned for Rework since.
struct Items {
    with_board: bool,
    /// The Dispatches of the others.
    over_before: HashSet<String>,
    announced: HashSet<String>,
}

/// An item with what its Main Machine knows, and whether anybody still has to wait for that.
struct Seen {
    item: ItemHere,
    stage: Stage,
    told: Told,
    presence: Presence,
}

impl Seen {
    /// Whether it is of no use to wait until the Main Machine takes the item back.
    fn is_in_vain(&self) -> bool {
        let is_there = matches!(self.presence, Presence::Online | Presence::Unknown);
        !is_there || matches!(self.told, Told::NotUnderstood | Told::Refused(_))
    }
}

impl Items {
    fn new(store: &Store) -> anyhow::Result<Self> {
        let here = store.items_here()?.into_iter();
        let over = here.filter(|item| !Stage::of(item).needs_this_computer());
        Ok(Self {
            with_board: store.joined_boards()?.len() > 1,
            over_before: over.map(|item| item.received.id).collect(),
            announced: HashSet::new(),
        })
    }

    fn look(&mut self, store: &Store) -> anyhow::Result<Vec<Seen>> {
        let said = store.said_away()?;
        let link = store.hub()?;
        let now = Timestamp::now();
        let mut here = store.items_here()?;
        here.retain(|item| {
            let id = &item.received.id;
            if Stage::of(item).needs_this_computer() {
                self.over_before.remove(id);
            }
            !self.over_before.contains(id)
        });
        let seen = here.into_iter().map(|item| {
            let said = said.iter().find(|said| said.board == item.board);
            let presence = link
                .as_ref()
                .map(|link| link.presence(&item.board.main_machine, now));
            Seen {
                stage: Stage::of(&item),
                told: said.map_or(Told::NotYet, |said| said.told.clone()),
                presence: presence.unwrap_or(Presence::Unknown),
                item,
            }
        });
        Ok(seen.collect())
    }

    /// Say which ones are handed over by now, each once.
    fn announce(&mut self, seen: &[Seen], say: &mut impl FnMut(&str)) {
        for seen in seen.iter().filter(|seen| seen.stage == Stage::HandedOver) {
            if self.announced.insert(seen.item.received.id.clone()) {
                let name = name(&seen.item, self.with_board);
                let main_machine = &seen.item.board.main_machine;
                say(&format!("{name}: handed over to {main_machine}"));
            }
        }
    }
}

/// Tell the Main Machines that this computer leaves, and wait until nobody needs it any more, but
/// not for long. With `keep` it only gets nothing new, and finishes what it has.
///
/// `say` gets what is worth a line while the human waits. The Main Machines go on with it if this is
/// interrupted, and so does this computer if it stays connected.
pub fn leave(
    store: &mut Store,
    config: &Config,
    keep: bool,
    say: impl FnMut(&str),
) -> anyhow::Result<Left> {
    leave_at(store, config, keep, Pace::REAL, say)
}

fn leave_at(
    store: &mut Store,
    config: &Config,
    keep: bool,
    pace: Pace,
    mut say: impl FnMut(&str),
) -> anyhow::Result<Left> {
    // Nothing is said on a computer that cannot leave.
    let plan = Leaving::of(store)?;
    let mut items = Items::new(store)?;
    store.say_away(true, keep)?;
    live_connection::wake(store);

    let mut contact = Contact::default();
    if keep {
        until_told(store, config, &mut contact, pace)?;
        let unfinished = plan.unfinished.into_iter();
        return Ok(Left {
            handed_over: Vec::new(),
            not_ready: Vec::new(),
            kept: unfinished.map(|(name, _)| name).collect(),
            untold: untold(store)?,
            problems: Vec::new(),
            hub_problem: contact.problem(),
            is_seen_to: somebody_listens(store),
        });
    }

    let begun = Instant::now();
    let mut has_said = false;
    loop {
        contact.step(store, config);
        // The step has begun with that in a process of its own, unless this one is faster.
        let has_told = progress_back::tell(store)? > 0;
        let seen = items.look(store)?;
        items.announce(&seen, &mut say);
        let waits = |seen: &&Seen| match seen.stage {
            Stage::Here => !seen.is_in_vain(),
            Stage::Ending => true,
            Stage::HandedOver | Stage::Over => false,
        };
        let waiting: Vec<&Seen> = seen.iter().filter(waits).collect();
        let is_done = waiting.is_empty() && untold(store)?.is_empty();
        let time_is_up = begun.elapsed() >= pace.main_machines;
        if is_done || time_is_up || contact.has_failed_for(pace.hub) {
            break;
        }
        let here = waiting.iter().filter(|seen| seen.stage == Stage::Here);
        let names = here.map(|seen| &*seen.item.board.main_machine);
        let names: BTreeSet<&str> = names.collect();
        if !has_said && !names.is_empty() && contact.failing.is_none() {
            has_said = true;
            let names: Vec<&str> = names.into_iter().collect();
            say(&format!(
                "waiting for {}, for two minutes at most",
                names.join(", ")
            ));
        }
        if !has_told {
            thread::sleep(pace.step);
        }
    }
    let complete = send_newest(store, config, &mut items, &mut contact, pace)?;

    let mut left = Left {
        handed_over: Vec::new(),
        not_ready: Vec::new(),
        kept: Vec::new(),
        untold: untold(store)?,
        problems: store.progress_not_sent()?,
        hub_problem: contact.problem(),
        is_seen_to: somebody_listens(store),
    };
    let seen = items.look(store)?;
    items.announce(&seen, &mut say);
    let not_heard_of = contact.not_heard_of(store, &seen);
    for seen in seen {
        let name = name(&seen.item, items.with_board);
        match seen.stage {
            Stage::HandedOver => left.handed_over.push(name),
            Stage::Over => {}
            Stage::Here | Stage::Ending => {
                let not_heard_of = not_heard_of.get(&seen.item.board.hub_id).copied();
                let why = why_not(&seen, &contact, not_heard_of);
                left.not_ready.push(NotReady {
                    name,
                    key: seen.item.received.start.key.clone(),
                    main_machine: seen.item.board.main_machine.clone(),
                    is_taken_back: matches!(seen.item.received.step, ReceivedStep::Ended(_)),
                    why,
                    saved: saved(&seen.item, &complete),
                    told: seen.told,
                });
            }
        }
    }
    Ok(left)
}

/// Send the newest state of what is still at work here, and all that is left to be sent. Returns
/// for which Dispatches everything was written down, and when.
fn send_newest(
    store: &mut Store,
    config: &Config,
    items: &mut Items,
    contact: &mut Contact,
    pace: Pace,
) -> anyhow::Result<HashMap<String, Timestamp>> {
    let seen = items.look(store)?;
    if !seen.iter().any(|seen| seen.stage.needs_this_computer()) {
        return Ok(HashMap::new());
    }
    let begun = Instant::now();
    // Also if the Hub does not answer: then it goes there as soon as it does.
    let complete = progress_back::tell_before_leaving(store, pace.sending)?;
    loop {
        contact.step(store, config);
        let has_told = progress_back::tell(store)? > 0;
        let seen = items.look(store)?;
        let is_sent = |seen: &Seen| match seen.stage {
            Stage::Here => !seen.item.is_unsent,
            Stage::Ending => false,
            Stage::HandedOver | Stage::Over => true,
        };
        if seen.iter().all(is_sent)
            || begun.elapsed() >= pace.sending
            || contact.has_failed_for(pace.hub)
        {
            return Ok(complete);
        }
        if !has_told {
            thread::sleep(pace.step);
        }
    }
}

fn why_not(seen: &Seen, contact: &Contact, not_heard_of: Option<Timestamp>) -> Why {
    if seen.stage == Stage::Ending {
        return if seen.item.is_ending {
            Why::NotStopped
        } else {
            Why::NotSent(contact.problem().or_else(|| seen.item.send_problem.clone()))
        };
    }
    match &seen.told {
        Told::NotUnderstood => return Why::TooOld,
        Told::Refused(problem) => return Why::NoHub(problem.clone()),
        Told::Sent | Told::NotYet => {}
    }
    if let Some(problem) = contact.problem() {
        return Why::NoHub(problem);
    }
    match seen.presence {
        Presence::Offline(lasted) => Why::Offline(lasted),
        _ => not_heard_of.map_or(Why::TimeIsUp, Why::NotHeardOf),
    }
}

fn saved(item: &ItemHere, complete: &HashMap<String, Timestamp>) -> Saved {
    if item.received.step == ReceivedStep::Waiting {
        return Saved::NotStarted;
    }
    let complete = complete.get(&item.received.id).filter(|_| item.has_newest);
    match complete.copied().or(item.sent_as_of) {
        Some(at) => Saved::AsOf(at),
        None if item.received.reported.is_some() => Saved::AsReported,
        None => Saved::Nothing,
    }
}

/// The Main Machines for which the Hub does not have the message yet.
fn untold(store: &Store) -> anyhow::Result<Vec<String>> {
    let said = store.said_away()?.into_iter();
    let untold = said.filter(|said| said.told == Told::NotYet);
    let untold: BTreeSet<String> = untold.map(|said| said.board.main_machine).collect();
    Ok(untold.into_iter().collect())
}

/// Wait until the Hub has what this computer has said.
fn until_told(
    store: &mut Store,
    config: &Config,
    contact: &mut Contact,
    pace: Pace,
) -> anyhow::Result<()> {
    let begun = Instant::now();
    loop {
        contact.step(store, config);
        if untold(store)?.is_empty()
            || begun.elapsed() >= pace.sending
            || contact.has_failed_for(pace.hub)
        {
            return Ok(());
        }
        thread::sleep(pace.step);
    }
}

/// Who knows that this computer is back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Back {
    /// The name of this computer.
    pub machine: String,
    /// The Main Machines that give it items again.
    pub told: Vec<String>,
    /// Those that hear of it as soon as the Hub can be reached.
    pub untold: Vec<String>,
    /// Why the Hub does not answer.
    pub hub_problem: Option<String>,
    /// Whether anything on this computer tells them once this process is gone.
    pub is_seen_to: bool,
}

/// Tell the Main Machines that this computer is back, and gets items again.
pub fn come_back(store: &mut Store, config: &Config) -> anyhow::Result<Back> {
    come_back_at(store, config, Pace::REAL)
}

fn come_back_at(store: &mut Store, config: &Config, pace: Pace) -> anyhow::Result<Back> {
    let plan = Leaving::of(store)?;
    store.say_away(false, false)?;
    live_connection::wake(store);
    let mut contact = Contact::default();
    until_told(store, config, &mut contact, pace)?;
    let untold = untold(store)?;
    let told = plan.main_machines.into_iter();
    Ok(Back {
        machine: plan.machine,
        told: told.filter(|name| !untold.contains(name)).collect(),
        untold,
        hub_problem: contact.problem(),
        is_seen_to: somebody_listens(store),
    })
}

/// Tell the human once that a Main Machine is too old to know what `hub away` and `hub back` on this
/// computer mean. The command may have ended before that was known.
pub(super) fn tell_too_old(store: &mut Store, config: &Config) {
    while let Ok(Some(machine)) = store.claim_too_old() {
        if config.notifications.enabled {
            let shown = config.display_name(&machine);
            let text = format!(
                "{shown} hands nothing over and gives this computer items as before: \
                 herdr-scrum there is too old to know that a machine can be away; update it there"
            );
            // `hub status` has it as well.
            let _ = notify(&config.notifications, &notification_title(None), &text);
        }
    }
}

#[cfg(test)]
mod tests;
