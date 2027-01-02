//! The connection of this computer to the Hub (ADR 0005): connecting and disconnecting,
//! adding other Machines, and the step that keeps this one up to date. The Background
//! Timer does that step every minute, and the [Live Connection](super::live_connection)
//! also as soon as there is something new.
//!
//! What is secret is in a file next to the database, see [`Credentials`]. The rest is in
//! the database, where the guards and the board find it. Without that file there is no
//! connection, and nothing here sends a request.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use jiff::{SignedDuration, Timestamp};

use super::away;
use super::dispatch::{queued, starting};
use super::file_lock::FileLock;
use super::finished_elsewhere::{self, Cleaned};
use super::joined_boards::{self, JoinedStatus, fetch_copies, forget_copies};
use super::live_connection::{self, LiveStatus};
use super::messages::base::send_base_branches;
use super::messages::stop::{end_all, end_unshared, give_up_all};
use super::messages::{Exchange, Handler, Handlers, announce_shared};
use super::notify::{notification_title, notify};
use super::rework_elsewhere;
use super::shared_boards::{forget_pending, hand_over_copies};
use super::steps_back;
use super::take_back::{guard_agents_stopped, guard_nothing_elsewhere, guard_nothing_here};
use crate::config::Config;
use crate::domain::dispatch::STOP;
use crate::domain::{HubLink, HubStop, Machine, MessageStatus, SharedBoard};
use crate::hub::{CheckedIn, ConnectionCode, Credentials, Hub, HubError, HubUrl, Secret};

/// For `disconnect`.
pub use super::messages::stop::NotStopped;
/// For `doctor`.
pub use crate::hub::PROTOCOL;
use crate::store::Store;

/// The build of this program. Another build tries an `Unusable` stop once more.
const VERSION: &str = env!("HERDR_SCRUM_VERSION");

/// How long one command or one step of the Background Timer deals with the Hub at most.
/// A Hub that does not answer must not hold up anything else. Messages and copies of boards
/// have more time after that.
pub(super) const LIMIT: Duration = Duration::from_secs(5);

/// The limit of this build. Tests of a debug build can make it shorter with
/// `HERDR_SCRUM_TEST_HUB_LIMIT_MS`, so that a step does not wait five seconds on a Hub that does
/// not answer; a release build ignores the setting.
pub(super) fn limit() -> Duration {
    #[cfg(test)]
    if let Some(limit) = TEST_LIMIT.with(std::cell::Cell::get) {
        return limit;
    }
    crate::domain::test_setting("HERDR_SCRUM_TEST_HUB_LIMIT_MS", LIMIT)
}

#[cfg(test)]
thread_local! {
    /// A limit that a unit test gives to the Hub on its own thread, instead of the setting of
    /// the whole test process, so that a busy step outlasts it in less than a second.
    static TEST_LIMIT: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
}

/// How soon to come back to a step that another process is in the middle of, or that has not
/// had enough time.
pub(super) const SOON: Duration = Duration::from_secs(1);

/// With a larger difference between the clocks, the times that Machines tell each other
/// are misleading.
const MAX_CLOCK_DIFFERENCE: SignedDuration = SignedDuration::from_mins(5);

/// What a check of the connection found.
#[derive(Debug)]
pub struct HubStatus {
    pub url: HubUrl,
    /// As it is now, or was when the Hub last answered. `None` if it never has.
    pub link: Option<HubLink>,
    /// The boards that this computer shares, and how it goes with the copies of them.
    pub shared: Vec<SharedBoard>,
    /// Those of other Machines that it has joined, and the copies of them here.
    pub joined: Vec<JoinedStatus>,
    /// Why there is no answer now.
    pub problem: Option<HubError>,
    /// Since when this computer has told a Main Machine that it is away, and not that it is back.
    pub said_away: Option<Timestamp>,
    /// By how much the clock of this computer is ahead, if that is too much.
    pub clock_ahead: Option<SignedDuration>,
    pub live: LiveStatus,
    pub messages: MessageStatus,
    /// Why the Main Machine does not have all that the agents here have done, a text for each
    /// item.
    pub progress_not_sent: Vec<String>,
    /// The same for what has come here from other Machines and could not be saved.
    pub progress_not_saved: Vec<String>,
}

/// What this computer may ask of the Hub by itself now.
#[derive(Debug)]
pub(super) enum Standing {
    NotConnected,
    /// Nothing, until the human has done something about this.
    Stopped(HubStop),
    Connected(Credentials),
}

impl Standing {
    pub(super) fn of(store: &mut Store) -> anyhow::Result<Self> {
        let Some(credentials) = credentials(store)? else {
            return Ok(Self::NotConnected);
        };
        let link = store.hub()?;
        let stop = link.as_ref().and_then(|link| link.stopped.as_ref());
        let stopped_version = link
            .as_ref()
            .and_then(|link| link.stopped_version.as_deref());
        Ok(
            match stop.filter(|stop| !may_try_again(stop, stopped_version)) {
                Some(stop) => Self::Stopped(stop.clone()),
                None => Self::Connected(credentials),
            },
        )
    }
}

/// Whether the database at `database` belongs to a computer that is connected to a Hub.
pub(super) fn is_connected(database: &Path) -> bool {
    Credentials::path(database).exists()
}

/// A connection that was just made.
#[derive(Debug)]
pub struct Connection {
    pub link: HubLink,
    /// The other Machines have the key of an earlier first machine, and this one could not
    /// know it.
    pub is_stranger: bool,
}

/// A code for another computer.
#[derive(Debug)]
pub struct Invitation {
    pub code: String,
    /// The address in it leads to this computer only.
    pub is_local: bool,
}

/// Where the credentials are. A database in memory has none.
fn credentials_path(store: &Store) -> Option<PathBuf> {
    store.path().map(Credentials::path)
}

fn load(path: &Path) -> anyhow::Result<Option<Credentials>> {
    Credentials::load(path).with_context(|| {
        format!(
            "read {}; `herdr-scrum hub disconnect` removes it",
            path.display()
        )
    })
}

/// The credentials of this computer, if it is connected to a Hub.
///
/// If somebody has removed the file, the connection is over, and the guards must not go on
/// with what the database says about it.
fn credentials(store: &mut Store) -> anyhow::Result<Option<Credentials>> {
    let Some(path) = credentials_path(store) else {
        return Ok(None);
    };
    let credentials = load(&path)?;
    if credentials.is_none() && store.hub()?.is_some() {
        store.forget_hub()?;
        forget_copies(store);
    }
    Ok(credentials)
}

/// The credentials and what is known about the connection, for a command that needs one.
pub(super) fn connection(store: &mut Store) -> anyhow::Result<(Credentials, HubLink)> {
    match (credentials(store)?, store.hub()?) {
        (Some(credentials), Some(link)) => Ok((credentials, link)),
        _ => bail!(
            "this computer is not connected to a hub; `herdr-scrum hub connect CODE` connects it"
        ),
    }
}

pub(super) fn hub(credentials: &Credentials) -> Hub {
    Hub::new(&credentials.url, &credentials.token, limit())
}

/// Say that this computer is online, and get the list of the Machines.
fn contact(hub: &Hub) -> Result<(CheckedIn, Vec<Machine>), HubError> {
    Ok((hub.check_in()?, hub.machines()?))
}

/// Ask the Hub for the Machines, and record nothing. When it has last heard from each of them is
/// exact here. In the [`HubLink`] that can be older.
pub(super) fn machines(store: &mut Store) -> anyhow::Result<Vec<Machine>> {
    match Standing::of(store)? {
        Standing::Connected(credentials) => Ok(hub(&credentials).machines()?),
        Standing::Stopped(stop) => Err(HubError::from(stop).into()),
        Standing::NotConnected => Ok(Vec::new()),
    }
}

/// Connect this computer to a Hub with the connection code `text`.
///
/// A new code for the same Hub replaces the token, for example after the old one was
/// revoked. Everything else would lose the signing key, which exists nowhere else on the
/// first Machine, so the human has to disconnect first.
pub fn connect(store: &mut Store, text: &str) -> anyhow::Result<Connection> {
    let path = credentials_path(store).ok_or_else(|| anyhow!("there is no database yet"))?;
    let code = ConnectionCode::parse(text)?;
    let before = load(&path)?;
    if let Some(before) = &before
        && (before.url != code.url || code.key.as_ref().is_some_and(|key| *key != before.key))
    {
        bail!(
            "this computer is already connected to {}; run `herdr-scrum hub disconnect` first",
            before.url
        );
    }

    let known_key = code.key.or(before.map(|before| before.key));
    let hub = Hub::new(&code.url, &code.token, limit());
    let (me, machines) = contact(&hub).with_context(|| format!("connect to {}", code.url))?;
    let is_stranger = known_key.is_none() && machines.len() > 1;
    let key = match known_key {
        Some(key) => key,
        // Another key than that of the others would make this Machine a stranger to them.
        None if !me.can_invite => bail!(
            "this connection code has no signing key, and this is not the first machine; \
             run `herdr-scrum hub invite {}` on the first one and use that code",
            me.name
        ),
        None => Secret::new_key().context("make a signing key")?,
    };
    let credentials = Credentials {
        url: code.url,
        token: code.token,
        key,
    };
    credentials
        .save(&path)
        .with_context(|| format!("write {}", path.display()))?;
    // What was wrong with the token before is over.
    live_connection::forget(store);
    let code_name = Some(code.name.as_str());
    store.connect_hub_with(
        &me.machine_id,
        &me.name,
        me.can_invite,
        &machines,
        code_name,
    )?;
    store.record_clock(me.clock_ahead)?;
    Ok(Connection {
        link: store.hub()?.context("the connection was just recorded")?,
        is_stranger,
    })
}

const CANNOT_DISCONNECT: &str = "this computer cannot disconnect yet";

/// What became of the items when this computer gave them up for good.
#[derive(Debug, Default)]
pub struct GivenUp {
    /// Items whose agents could not be stopped.
    pub not_stopped: Vec<NotStopped>,
    /// Items that are Done or cancelled at their Main Machines, and what became of them here.
    pub finished: Vec<Cleaned>,
}

/// The items of other Machines that this computer does not work on any more, although nobody
/// has taken them back: their Main Machine or the Hub is gone for good. This stops their agents
/// and keeps their branches, also of those that were taken back but are still at work, and it
/// cleans up after items that are Done or cancelled there. Returns what could not be done.
///
/// Refused where [`disconnect_anyway`] would still be refused after that.
pub fn give_up_items(store: &mut Store, config: &Config) -> anyhow::Result<GivenUp> {
    guard_nothing_elsewhere(store, CANNOT_DISCONNECT, |_| true)?;
    let not_stopped = give_up_all(store)?;
    let finished = finished_elsewhere::give_up(store, config)?;
    Ok(GivenUp {
        not_stopped,
        finished,
    })
}

/// Tell the other Machines what they have to know before this computer disconnects: which items
/// it has taken back, perhaps only a moment ago. Returns the names of those that could not be
/// told, each with the item.
pub fn tell_what_is_taken_back(
    store: &mut Store,
    config: &Config,
) -> anyhow::Result<Vec<(String, String)>> {
    let untold = |store: &Store| -> anyhow::Result<Vec<(String, String)>> {
        let messages = store.outgoing_messages()?.into_iter();
        let stops = messages.filter(|message| message.kind == STOP);
        stops
            .map(|message| {
                let machine = store.machine_name(&message.to)?;
                Ok((
                    machine.unwrap_or(message.to),
                    message.key.unwrap_or_default(),
                ))
            })
            .collect()
    };
    if !untold(store)?.is_empty() {
        // Whatever goes wrong, what is left is what matters.
        let _ = check_in(store, config);
    }
    untold(store)
}

/// What ending the connection did.
#[derive(Debug)]
pub struct Disconnected {
    /// The connection that was ended, if there was one.
    pub link: Option<HubLink>,
    /// What became of the items that are finished at their Main Machines, before leaving.
    pub finished: Vec<Cleaned>,
}

/// End the connection of this computer, and return what it was. The Hub is not asked: it
/// goes on listing this Machine until the first one revokes it.
///
/// Refused while an item is at another Machine, or came from there: nobody could tell the other
/// one what becomes of it. Also refused while the agent of an item that was taken back or that is
/// already finished cannot be stopped: nobody would try it again.
pub fn disconnect(store: &mut Store, config: &Config) -> anyhow::Result<Disconnected> {
    let _no_step = match store.hub()? {
        Some(_) => Some(hold_steps(store, CANNOT_DISCONNECT)?),
        None => None,
    };
    guard_no_items(store)?;
    let mut finished = Vec::new();
    // Without a connection there is nothing to refuse. `disconnect_anyway` may have left an agent.
    if store.hub()?.is_some() {
        finished = guard_agents_stopped(store, config, CANNOT_DISCONNECT, None)?;
    }
    let link = end_connection(store)?;
    Ok(Disconnected { link, finished })
}

/// The same after [`give_up_items`], whether or not that could stop all agents.
pub fn disconnect_anyway(store: &mut Store) -> anyhow::Result<Option<HubLink>> {
    // A step that takes longer than that does not stand in the way: the human wants this anyway.
    let _no_step = match store.hub()? {
        Some(_) => lock_step(store, limit() * 2)?,
        None => None,
    };
    guard_no_items(store)?;
    end_connection(store)
}

fn guard_no_items(store: &mut Store) -> anyhow::Result<()> {
    guard_nothing_elsewhere(store, CANNOT_DISCONNECT, |_| true)?;
    if is_revoked(store.hub()?.as_ref()) {
        // It is not told anything any more.
        end_all(store)?;
    }
    guard_nothing_here(store, CANNOT_DISCONNECT, None)
}

fn end_connection(store: &mut Store) -> anyhow::Result<Option<HubLink>> {
    let link = store.hub()?;
    if let Some(path) = credentials_path(store) {
        Credentials::remove(&path).with_context(|| format!("remove {}", path.display()))?;
    }
    live_connection::forget(store);
    store.forget_hub()?;
    forget_copies(store);
    forget_pending(store);
    Ok(link)
}

/// Register another Machine and make its connection code. This is the only time that the
/// code can be seen.
pub fn invite(store: &mut Store, name: &str) -> anyhow::Result<Invitation> {
    let (credentials, link) = connection(store)?;
    guard_first(&link)?;
    let hub = hub(&credentials);
    let known = refresh(store, &link, &hub)?;
    let taken = || {
        anyhow!(
            "the hub already has a machine named {name}; choose another name, or run \
             `herdr-scrum hub revoke {name}` first, for example to make a new code for it"
        )
    };
    if known.iter().any(|machine| machine.name == name) {
        return Err(taken());
    }
    // Recording the Machines here may have taken longer than one request to the Hub may. The
    // invitation gets its own time, because it is made only once.
    let invited = hub.within(limit()).invite(name).map_err(|error| {
        if error == HubError::MachineNameTaken {
            return taken();
        }
        let is_unclear = error.is_temporary();
        let error = anyhow::Error::from(error);
        if is_unclear {
            // The answer had the token, and nobody can ask for it again.
            error.context(format!(
                "{name} may be registered without a code; if `herdr-scrum hub status` lists it, \
                 run `herdr-scrum hub revoke {name}` before the next attempt"
            ))
        } else {
            error
        }
    })?;
    // It can be chosen for items from now on. If this fails, that takes a minute longer.
    let _ = refresh(store, &link, &hub.within(limit()));
    let is_local = credentials.url.is_loopback();
    let code = ConnectionCode {
        url: credentials.url,
        name: name.to_string(),
        token: invited.token,
        key: Some(credentials.key),
    };
    Ok(Invitation {
        code: code.encode(),
        is_local,
    })
}

/// Have the Hub accept nothing any more from the Machine `name`.
pub fn revoke(store: &mut Store, name: &str) -> anyhow::Result<()> {
    let (credentials, link) = connection(store)?;
    guard_first(&link)?;
    if link.is_this(name) {
        bail!(
            "{name} is this computer, which cannot revoke itself; \
             `herdr-scrum hub disconnect` ends its connection"
        );
    }
    let hub = hub(&credentials);
    let machines = refresh(store, &link, &hub)?;
    let machine = machines.iter().find(|machine| machine.name == name);
    let machine = machine.ok_or_else(|| {
        let names: Vec<&str> = machines.iter().map(|machine| &*machine.name).collect();
        anyhow!(
            "the hub has no machine named {name}; there are: {}",
            names.join(", ")
        )
    })?;
    let refused = format!("{name} cannot be revoked yet");
    guard_nothing_elsewhere(store, &refused, |there| {
        there.dispatch.machine_id == machine.id
    })?;
    // Looking for items at other machines may have taken longer than one request to the Hub
    // may. The revocation gets its own time.
    hub.within(limit()).revoke(&machine.id)?;
    let _ = refresh(store, &link, &hub.within(limit()));
    Ok(())
}

fn guard_first(link: &HubLink) -> anyhow::Result<()> {
    if !link.can_invite {
        return Err(HubError::NotFirstMachine.into());
    }
    Ok(())
}

/// Get the list of the Machines for a command, and record it.
pub(super) fn refresh(
    store: &mut Store,
    link: &HubLink,
    hub: &Hub,
) -> anyhow::Result<Vec<Machine>> {
    let machines = hub
        .machines()
        .inspect_err(|error| record_stop(store, Some(link), error))?;
    store.record_hub_contact(&link.machine_id, &link.name, link.can_invite, &machines)?;
    Ok(machines)
}

/// Take down that asking again is of no use, if that is so.
pub(super) fn record_stop(store: &mut Store, link: Option<&HubLink>, error: &HubError) {
    if let (Some(link), Some(stop)) = (link, error.stop()) {
        // Without it, the Background Timer finds out for itself.
        let _ = store.stop_hub(&link.machine_id, &stop, VERSION);
    }
}

/// Whether the Hub has said that it accepts nothing any more from this computer. A new code
/// makes it another Machine.
pub(super) fn is_revoked(link: Option<&HubLink>) -> bool {
    link.is_some_and(|link| link.stopped == Some(HubStop::Revoked))
}

/// Whether the Hub is to be asked again although there was a reason to stop.
fn may_try_again(stop: &HubStop, stopped_version: Option<&str>) -> bool {
    match stop {
        HubStop::Revoked => false,
        // This build may speak a version that the Hub knows.
        HubStop::Protocol(version) => *version != PROTOCOL,
        // Another build of herdr-scrum may be what the Hub can use. A stop from before the
        // version was recorded is tried once as well.
        HubStop::Unusable { .. } => stopped_version != Some(VERSION),
    }
}

/// The step that keeps this computer up to date: say that it is online, see which other
/// Machines are, exchange messages with them, send them the Base Branches of the Shared Boards,
/// give the Hub a copy of each of these boards that one of them has open, and get the copies of
/// those of others that are open here. Whoever does it again only repeats what does no harm.
///
/// Returns how soon it has to be done again, `None` for as usual, after a minute. Only the
/// Live Connection can keep to that.
///
/// Without a connection this does nothing. After an error that only the human can deal with
/// it stops asking and tells them once; `herdr-scrum hub status` tries again.
///
/// If `config` came from [`Config::load`] after `config.toml` could not be read, the step keeps
/// the aliases, colours and queue that the copies have, as [`check_in_without_settings`] does.
pub fn check_in(store: &mut Store, config: &Config) -> anyhow::Result<Option<Duration>> {
    check_in_with(store, config, &Handlers)
}

/// The step when `config.toml` cannot be read just now. It stays online and exchanges messages,
/// but pauses what depends on the settings: it dispatches nothing from the Start Queue, reports
/// no Base Branch and starts no queued item. The copies keep the aliases, colours and queue that
/// the last readable settings said, so that a mistake in the file reaches no other Machine and
/// causes no copy.
pub fn check_in_without_settings(store: &mut Store) -> anyhow::Result<Option<Duration>> {
    let config = Config {
        settings_unreadable: true,
        ..Config::default()
    };
    check_in_going(store, &config, &Handlers, false)
}

/// The step, with what the messages do that arrive.
pub(super) fn check_in_with(
    store: &mut Store,
    config: &Config,
    handler: &dyn Handler,
) -> anyhow::Result<Option<Duration>> {
    check_in_going(store, config, handler, !config.settings_unreadable)
}

fn check_in_going(
    store: &mut Store,
    config: &Config,
    handler: &dyn Handler,
    settings_known: bool,
) -> anyhow::Result<Option<Duration>> {
    match Standing::of(store)? {
        Standing::Connected(_) => {}
        Standing::Stopped(HubStop::Revoked) => {
            // Until all agents have stopped. Without any, this costs two questions to the
            // database.
            give_up_all(store)?;
            finished_elsewhere::begin(store);
            return Ok(None);
        }
        Standing::Stopped(_) | Standing::NotConnected => return Ok(None),
    }
    // One process after the other, so that the second finds what the first has done. Copies
    // may take longer than this waits. Whoever gives up then has nothing left to do: the
    // other one has said that this computer is online, and is sending them.
    let Some(_step) = lock_step(store, limit() * 2)? else {
        return Ok(Some(SOON));
    };
    let Standing::Connected(credentials) = Standing::of(store)? else {
        return Ok(None);
    };
    let begun = Instant::now();
    let link = store.hub()?;
    let hub = hub(&credentials);
    match contact(&hub) {
        Ok((me, machines)) => {
            let id = &me.machine_id;
            if !store.record_hub_contact(id, &me.name, me.can_invite, &machines)? {
                // The connection has just ended, or is another one now.
                return Ok(None);
            }
            store.record_clock(me.clock_ahead)?;
            let mut exchange = Exchange::new(store, &hub, &credentials, id, config, handler)?;
            exchange.settings_known = settings_known;
            // Messages do not wait for copies. What is wrong with one of these does not keep
            // the others from being done.
            let overdue = starting::end_overdue(store, &hub);
            let unshared = end_unshared(store, &hub, id);
            let told = steps_back::tell(store, config);
            let messages = pass_on_messages(store, &mut exchange, config);
            if settings_known {
                announce_shared(store, config);
            }
            // Somebody may just have said which commits are missing there.
            let bases = send_base_branches(store, &mut exchange);
            let keeps_replaced = !me.keeps_replaced_for.is_zero();
            let handed_over = hand_over_copies(store, &mut exchange, keeps_replaced, begun);
            let fetched = fetch_copies(store, &mut exchange);
            unshared?;
            let next = [overdue?, told?, messages?, bases?, handed_over?, fetched?];
            Ok(next.into_iter().flatten().min())
        }
        Err(error) => {
            record_stop(store, link.as_ref(), &error);
            if error.stop() == Some(HubStop::Revoked) {
                // Later steps go on with it.
                let _ = give_up_all(store);
            }
            if error.stop().is_some() && config.notifications.enabled {
                // The log has it as well.
                let _ = notify(
                    &config.notifications,
                    &notification_title(None),
                    &error.to_string(),
                );
            }
            Err(error.into())
        }
    }
}

/// Pass on all messages, and see to the items that were dispatched. After that it may be the turn
/// of others in the Start Queue: this step knows how the Machines are.
fn pass_on_messages(
    store: &mut Store,
    exchange: &mut Exchange<'_>,
    config: &Config,
) -> anyhow::Result<Option<Duration>> {
    let mut next = exchange.run(store)?;
    starting::end_refused(store)?;
    let mut is_new = starting::dispatch_again(store, exchange, config)?;
    is_new |= rework_elsewhere::look_after(store, exchange)?;
    let (is_handed_over, next_hand_over) = away::look_after(store, config, Timestamp::now())?;
    is_new |= is_handed_over;
    if exchange.settings_known {
        for shared in store.shared_boards()? {
            if let Some(board) = store.board_by_id(shared.board_id)? {
                // Its warnings are for whoever watches, and the next sync has them as well.
                let progress = queued::advance(store, &board, config, Some(&mut *exchange));
                is_new |= !progress.notices.is_empty();
            }
        }
    }
    if is_new {
        next = exchange.run(store)?;
        starting::end_refused(store)?;
    }
    Ok(next.into_iter().chain(next_hand_over).min())
}

/// Wait for another process to finish its step. `None` if that takes longer than `limit`.
pub(super) fn lock_step(store: &Store, limit: Duration) -> anyhow::Result<Option<FileLock>> {
    let path = store.path().context("the connection belongs to a file")?;
    let path = path.with_extension("hub-step.lock");
    let lock = File::create(&path)
        .map_err(TryLockError::Error)
        .and_then(|file| FileLock::exclusive_within(file, limit));
    match lock {
        Ok(lock) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => {
            Err(error).with_context(|| format!("lock {}", path.display()))
        }
    }
}

/// Keep all processes from a step until this is dropped. Only a step handles messages, so nothing
/// that has arrived takes effect between what a command finds out about the items here and what it
/// does then. Without that, an item could come and end in between, and nobody would clean up after
/// it once this computer has left. `refused` says what cannot be done if another process does not
/// finish its step in time.
pub(super) fn hold_steps(store: &Store, refused: &str) -> anyhow::Result<FileLock> {
    hold_steps_within(store, refused, limit() * 2)
}

/// The same with a time `limit` of its own for the step of another process.
pub(super) fn hold_steps_within(
    store: &Store,
    refused: &str,
    limit: Duration,
) -> anyhow::Result<FileLock> {
    lock_step(store, limit)?.ok_or_else(|| {
        anyhow!(
            "{refused}, because this computer is still exchanging data with the hub; run this \
             again in a moment"
        )
    })
}

/// Ask the Hub now, whatever happened before, and record what it says. `None` if this
/// computer is not connected.
pub fn status(store: &mut Store) -> anyhow::Result<Option<HubStatus>> {
    let Some(credentials) = credentials(store)? else {
        return Ok(None);
    };
    let (problem, clock_ahead) = match contact(&hub(&credentials)) {
        Ok((me, machines)) => {
            // Not only an update: `connect` may have failed after it had written the file.
            store.connect_hub(&me.machine_id, &me.name, me.can_invite, &machines)?;
            store.record_clock(me.clock_ahead)?;
            // The Hub answers again: an event stream that was refused may work now, and the
            // Live Connection tries it at once.
            live_connection::wake(store);
            (None, Some(me.clock_ahead))
        }
        Err(error) => {
            let link = store.hub()?;
            record_stop(store, link.as_ref(), &error);
            (Some(error), None)
        }
    };
    let joined = joined_boards::statuses(store, &credentials)?;
    let said_away = store.said_away()?.into_iter().filter(|said| said.away);
    Ok(Some(HubStatus {
        url: credentials.url,
        link: store.hub()?,
        shared: store.shared_boards()?,
        joined,
        problem,
        said_away: said_away.map(|said| said.at).min(),
        clock_ahead: clock_ahead.filter(|ahead| ahead.abs() > MAX_CLOCK_DIFFERENCE),
        live: live_connection::status(store),
        messages: store.message_status()?,
        progress_not_sent: store.progress_not_sent()?,
        progress_not_saved: store.progress_not_saved()?,
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use std::fs;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    use crate::config::NotificationsConfig;
    use crate::domain::Status;
    use crate::domain::dispatch::{NewDispatch, StartPayload};
    use crate::service::look_around;
    use crate::service::shared_boards::tests::{add_item, main_machine};
    use crate::store::NewJoin;
    use crate::test_dispatch::{TestDispatch, dispatched, received};
    use crate::test_fake::write_fake;
    use crate::test_hub::{Fault, TestHub, contents};

    /// A computer of its own, with a directory for its database.
    pub struct Computer {
        pub dir: tempfile::TempDir,
        pub store: Store,
    }

    impl Computer {
        pub fn new() -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let store = Store::open(&dir.path().join("scrum.db")).expect("store");
            Self { dir, store }
        }

        pub fn first(hub: &TestHub, name: &str) -> Self {
            let mut computer = Self::new();
            connect(&mut computer.store, &hub.first_code(name)).expect("connect");
            computer
        }

        pub fn key(&mut self) -> String {
            let credentials = credentials(&mut self.store)
                .expect("read")
                .expect("connected");
            credentials.key.expose().to_string()
        }

        pub fn check_in(&mut self) -> anyhow::Result<Option<Duration>> {
            check_in(&mut self.store, &Config::default())
        }

        fn names(&self) -> Vec<String> {
            let machines = self.store.hub().expect("hub").expect("a link").machines;
            machines.into_iter().map(|machine| machine.name).collect()
        }
    }

    pub fn error<T: std::fmt::Debug>(result: anyhow::Result<T>) -> String {
        format!("{:#}", result.expect_err("refused"))
    }

    #[test]
    fn the_first_machine_makes_the_key_and_passes_it_on() {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        assert_eq!(mac.key().len(), 64);
        let invitation = invite(&mut mac.store, "mini").expect("invite");
        assert!(invitation.is_local);
        assert_eq!(contents(&invitation.code)["key"], mac.key());
        assert_eq!(mac.names(), ["mac", "mini"], "it can be chosen at once");

        let mut mini = Computer::new();
        let made = connect(&mut mini.store, &invitation.code).expect("connect");
        let link = made.link;
        assert!(!made.is_stranger);
        assert_eq!((&*link.name, link.can_invite), ("mini", false));
        assert_eq!(mini.key(), mac.key());
        for refused in [
            error(invite(&mut mini.store, "vps")),
            error(revoke(&mut mini.store, "mac")),
        ] {
            assert!(refused.contains("only the first machine"), "{refused}");
        }
        assert!(error(invite(&mut mac.store, "mini")).contains("already has a machine"));
        assert!(error(revoke(&mut mac.store, "mac")).contains("cannot revoke itself"));
        let unknown = error(revoke(&mut mac.store, "vps"));
        assert!(unknown.ends_with("there are: mac, mini"), "{unknown}");

        // The key never goes to the hub, so it cannot tell it to anybody.
        revoke(&mut mac.store, "mini").expect("revoke");
        assert_eq!(mac.names(), ["mac"]);
        assert!(error(mini.check_in()).contains("was revoked"));
    }

    #[test]
    fn a_second_machine_needs_the_key_of_the_first() {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        let invitation = invite(&mut mac.store, "mini").expect("invite");
        let mut code = contents(&invitation.code);
        code.as_object_mut().expect("an object").remove("key");

        let mut mini = Computer::new();
        let refused = error(connect(&mut mini.store, &crate::test_hub::code(&code)));
        assert!(refused.contains("has no signing key"), "{refused}");
        assert_eq!(mini.store.hub().expect("hub"), None);
        assert!(credentials(&mut mini.store).expect("read").is_none());
    }

    #[test]
    fn a_new_code_replaces_the_token_and_nothing_else() {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        let key = mac.key();
        // Such as after a loss of the old one. The key is not in this code.
        connect(&mut mac.store, &hub.first_code("mac-2")).expect("connect again");
        assert_eq!(mac.key(), key);
        assert_eq!(mac.store.hub().unwrap().unwrap().name, "mac-2");

        let other = TestHub::start();
        let refused = error(connect(&mut mac.store, &other.first_code("mac")));
        assert!(refused.contains("hub disconnect"), "{refused}");
        assert_eq!(other.requests(), [""; 0]);
        disconnect(&mut mac.store, &Config::default()).expect("disconnect");
        connect(&mut mac.store, &other.first_code("mac-3")).expect("connect");
        assert_ne!(mac.key(), key);
    }

    /// The first machine was lost, and with it the key that the others have.
    #[test]
    fn another_first_machine_is_a_stranger_to_the_others() {
        let hub = TestHub::start();
        let mut old = Computer::first(&hub, "mac");
        invite(&mut old.store, "mini").expect("invite");
        let mut new = Computer::new();
        let made = connect(&mut new.store, &hub.first_code("mac")).expect("connect");
        assert!(made.link.can_invite && made.is_stranger);
        assert_ne!(new.key(), old.key());
        assert!(error(old.check_in()).contains("was revoked"));
        assert_eq!(new.names(), ["mac", "mini"]);
    }

    /// The hub has registered the machine, but nobody has its token.
    #[test]
    fn an_invitation_without_an_answer_can_be_made_again() {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        hub.lose_answer("machines.invite");
        let lost = error(invite(&mut mac.store, "mini"));
        assert!(
            lost.contains("run `herdr-scrum hub revoke mini` before"),
            "{lost}"
        );
        assert_eq!(hub.machines(), ["mac", "mini"]);
        let taken = error(invite(&mut mac.store, "mini"));
        assert!(
            taken.contains("already has a machine named mini"),
            "{taken}"
        );
        revoke(&mut mac.store, "mini").expect("revoke");
        invite(&mut mac.store, "mini").expect("invite");
    }

    #[test]
    fn a_failed_attempt_to_connect_leaves_nothing_behind() {
        let hub = TestHub::start();
        let code = hub.first_code("mac");
        let mut mac = Computer::new();
        let error_of = |fault| Fault::Error {
            code: String::from(fault),
            status: 401,
            data: serde_json::Value::Null,
        };
        hub.fail_once(error_of("MACHINE_REVOKED"));
        let refused = error(connect(&mut mac.store, &code));
        assert!(refused.contains("new connection code"), "{refused}");
        assert!(!refused.contains("token-1"), "{refused}");
        assert_eq!(mac.store.hub().expect("hub"), None);
        let files = fs::read_dir(mac.dir.path()).expect("files");
        let names = files.map(|file| file.expect("a file").file_name());
        assert!(names.into_iter().all(|name| name != "hub.json"));
        connect(&mut mac.store, &code).expect("the code is still good");
    }

    /// Asking every minute would change nothing, and nobody watches the timer.
    #[test]
    fn what_only_the_human_can_solve_stops_the_timer_and_is_announced_once() {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        let calls = mac.dir.path().join("calls");
        let notifier = mac.dir.path().join("notifier");
        write_fake(
            &notifier,
            format!("#!/bin/sh\necho \"$1|$2\" >> '{}'\n", calls.display()),
        );
        let config = Config {
            notifications: NotificationsConfig {
                enabled: true,
                command: Some(notifier.display().to_string()),
            },
            ..Config::default()
        };
        for (code, http, says) in [
            ("MACHINE_REVOKED", 401, "hub connect CODE"),
            ("PROTOCOL_UNSUPPORTED", 400, "update herdr-scrum"),
            (
                "UNAUTHORIZED",
                401,
                "check the address in the connection code",
            ),
            ("NOT_FOUND", 404, "check the address in the connection code"),
        ] {
            let _ = fs::remove_file(&calls);
            hub.fail(Some(Fault::Error {
                code: code.to_string(),
                status: http,
                data: serde_json::json!({"min":1,"max":1}),
            }));
            let before = hub.requests().len();
            let refused = error(check_in(&mut mac.store, &config));
            assert!(refused.contains(says), "{refused}");
            check_in(&mut mac.store, &config).expect("it does not ask any more");
            assert_eq!(hub.requests().len(), before + 1, "{code}");
            let announced = fs::read_to_string(&calls).expect("announced");
            assert_eq!(announced, format!("herdr-scrum|{refused}\n"));

            // The human can have it ask, and with an answer it goes on.
            let ask = |mac: &mut Computer| status(&mut mac.store).unwrap().unwrap();
            assert!(ask(&mut mac).problem.is_some());
            assert_eq!(hub.requests().len(), before + 2, "{code}");
            hub.fail(None);
            check_in(&mut mac.store, &config).expect("still stopped");
            assert_eq!(hub.requests().len(), before + 2, "{code}");
            assert_eq!(ask(&mut mac).problem, None);
            check_in(&mut mac.store, &config).expect("check in");
            assert_eq!(hub.requests().len(), before + 7, "{code}");
        }
    }

    /// The Background Timer and the Live Connection may both get to it at the same moment.
    #[test]
    fn processes_do_the_step_one_after_the_other() {
        let hub = TestHub::start();
        let mac = Computer::first(&hub, "mac");
        let calls = mac.dir.path().join("calls");
        let notifier = mac.dir.path().join("notifier");
        write_fake(
            &notifier,
            format!("#!/bin/sh\necho told >> '{}'\n", calls.display()),
        );
        let config = Config {
            notifications: NotificationsConfig {
                enabled: true,
                command: Some(notifier.display().to_string()),
            },
            ..Config::default()
        };
        hub.fail(Some(Fault::Error {
            code: "MACHINE_REVOKED".to_string(),
            status: 401,
            data: serde_json::Value::Null,
        }));
        let before = hub.requests().len();
        let start = std::sync::Barrier::new(6);
        let refused = std::thread::scope(|scope| {
            let processes = [(); 6].map(|()| {
                scope.spawn(|| {
                    let mut store = Store::open(&mac.dir.path().join("scrum.db")).expect("store");
                    start.wait();
                    check_in(&mut store, &config).is_err()
                })
            });
            let results = processes.map(|process| process.join().expect("no panic"));
            results.into_iter().filter(|refused| *refused).count()
        });
        assert_eq!(refused, 1);
        assert_eq!(hub.requests().len(), before + 1);
        assert_eq!(fs::read_to_string(&calls).expect("told"), "told\n");
    }

    #[test]
    fn a_step_that_takes_long_is_not_waited_for_without_end() {
        let mac = Computer::new();
        let lock = || lock_step(&mac.store, Duration::from_millis(1)).expect("a file");
        let step = lock().expect("nobody else is at it");
        assert!(lock().is_none());
        drop(step);
        assert!(lock().is_some());
    }

    #[test]
    fn what_is_not_a_hub_stops_and_says_what_to_do() {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        hub.fail(Some(Fault::Text(200, "<html>")));
        let refused = error(check_in(&mut mac.store, &Config::default()));
        assert!(refused.contains("not a hub"), "{refused}");
        assert!(
            refused.contains("check the address in the connection code"),
            "{refused}"
        );
        let before = hub.requests().len();
        check_in(&mut mac.store, &Config::default()).expect("it does not ask any more");
        assert_eq!(hub.requests().len(), before);
        let ask = status(&mut mac.store).expect("status").expect("connected");
        assert!(
            ask.problem
                .as_ref()
                .is_some_and(|problem| problem.to_string().contains("check the address")),
            "{:?}",
            ask.problem
        );
        hub.fail(None);
        let ask = status(&mut mac.store).expect("status").expect("connected");
        assert_eq!(ask.problem, None);
        assert_eq!(mac.store.hub().expect("hub").expect("link").stopped, None);
    }

    #[test]
    fn a_build_with_another_protocol_tries_again_by_itself() {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        let link = mac.store.hub().expect("hub").expect("a link");
        let older = HubStop::Protocol(PROTOCOL - 1);
        mac.store
            .stop_hub(&link.machine_id, &older, VERSION)
            .expect("stop");
        mac.check_in().expect("check in");
        let link = mac.store.hub().expect("hub").expect("a link");
        assert_eq!(link.stopped, None);
    }

    /// After an update, a stop because the Hub refused for good is tried once more.
    #[test]
    fn a_new_build_tries_an_unusable_stop_once_more() {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        let link = mac.store.hub().expect("hub").expect("a link");
        let refused = HubStop::Unusable {
            reason: "the hub refused: no (UNAUTHORIZED)".to_string(),
        };
        mac.store
            .stop_hub(&link.machine_id, &refused, "0.3.0")
            .expect("stop");
        let before = hub.requests().len();
        mac.check_in().expect("check in");
        assert!(hub.requests().len() > before, "it tried");
        let link = mac.store.hub().expect("hub").expect("a link");
        assert_eq!((link.stopped, link.stopped_version), (None, None));
    }

    /// A stop that still fails waits for the next build, and a revoked connection waits for a
    /// new code.
    #[test]
    fn an_unusable_stop_waits_for_another_build_and_revoked_for_a_new_code() {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        hub.fail(Some(Fault::Text(200, "<html>")));
        assert!(error(mac.check_in()).contains("not a hub"));
        let link = mac.store.hub().expect("hub").expect("a link");
        assert!(matches!(link.stopped, Some(HubStop::Unusable { .. })));
        assert_eq!(link.stopped_version.as_deref(), Some(VERSION));
        let before = hub.requests().len();
        mac.check_in().expect("the same build waits");
        assert_eq!(hub.requests().len(), before);

        // As after an update, and as a stop from before versions were recorded.
        for older in [Some("0.3.0"), None] {
            match older {
                Some(older) => {
                    let stop = HubStop::Unusable {
                        reason: "no".to_string(),
                    };
                    mac.store
                        .stop_hub(&link.machine_id, &stop, older)
                        .expect("stop");
                }
                None => {
                    let database =
                        rusqlite::Connection::open(mac.dir.path().join("scrum.db")).expect("open");
                    database
                        .execute("UPDATE hub SET stopped_version = NULL", [])
                        .expect("clear the version");
                }
            }
            let before = hub.requests().len();
            assert!(mac.check_in().is_err(), "it tries once");
            let asked = hub.requests().len();
            assert!(asked > before);
            let link = mac.store.hub().expect("hub").expect("a link");
            assert_eq!(link.stopped_version.as_deref(), Some(VERSION));
            mac.check_in().expect("it stays stopped");
            assert_eq!(hub.requests().len(), asked);
        }

        let link = mac.store.hub().expect("hub").expect("a link");
        mac.store
            .stop_hub(&link.machine_id, &HubStop::Revoked, "0.3.0")
            .expect("stop");
        let before = hub.requests().len();
        mac.check_in().expect("stopped");
        assert_eq!(hub.requests().len(), before);
    }

    #[test]
    fn what_is_temporary_changes_nothing_that_is_known() {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        invite(&mut mac.store, "mini").expect("invite");
        let before = mac.store.hub().expect("hub");
        let requests = hub.requests().len();
        hub.fail(Some(Fault::Text(503, "")));
        assert!(error(mac.check_in()).contains("HTTP 503"));
        assert!(hub.requests().len() > requests + 1, "it tried again");
        assert_eq!(mac.store.hub().expect("hub"), before);
        // The next minute is another chance.
        hub.fail(None);
        mac.check_in().expect("check in");
    }

    #[test]
    fn clocks_that_differ_by_more_than_five_minutes_are_reported() {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        for (minutes, reported) in [(0, None), (4, None), (6, Some(-6)), (-7, Some(7))] {
            hub.set_clock_ahead(SignedDuration::from_mins(minutes));
            let status = status(&mut mac.store).expect("status").expect("connected");
            let ahead = status.clock_ahead;
            let ahead = ahead.map(|ahead| ahead.round(jiff::Unit::Minute).unwrap().as_mins());
            assert_eq!(ahead, reported, "{minutes}");
        }
    }

    #[test]
    fn the_connection_is_what_the_file_says() {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        // As if the database could not be written at the end of `connect`.
        mac.store.forget_hub().expect("forget");
        let link = status(&mut mac.store).expect("status").expect("connected");
        assert_eq!(link.link.expect("a link").name, "mac");

        fs::remove_file(mac.dir.path().join("hub.json")).expect("remove");
        mac.check_in().expect("nothing to do");
        assert_eq!(mac.store.hub().expect("hub"), None);
    }

    #[test]
    fn without_a_connection_nothing_is_asked() {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        let link = disconnect(&mut mac.store, &Config::default()).expect("disconnect");
        assert_eq!(link.link.expect("the connection").name, "mac");
        let requests = hub.requests().len();
        assert!(
            disconnect(&mut mac.store, &Config::default())
                .expect("again")
                .link
                .is_none()
        );
        mac.check_in().expect("nothing to do");
        assert!(status(&mut mac.store).expect("status").is_none());
        for refused in [
            error(invite(&mut mac.store, "mini")),
            error(revoke(&mut mac.store, "mini")),
        ] {
            assert!(refused.contains("not connected to a hub"), "{refused}");
        }
        assert_eq!(hub.requests().len(), requests);

        let mut in_memory = Store::open_in_memory().expect("store");
        check_in(&mut in_memory, &Config::default()).expect("nothing to do");
        assert!(status(&mut in_memory).expect("status").is_none());
    }

    /// Sets the Hub limit on this thread until dropped.
    struct ShortLimit(Option<Duration>);

    impl ShortLimit {
        fn new(limit: Duration) -> Self {
            Self(TEST_LIMIT.with(|it| it.replace(Some(limit))))
        }
    }

    impl Drop for ShortLimit {
        fn drop(&mut self) {
            TEST_LIMIT.with(|it| it.set(self.0));
        }
    }

    fn database_of(computer: &Computer) -> PathBuf {
        computer.dir.path().join("scrum.db")
    }

    /// Runs `action` while another connection holds the database, as a busy computer does.
    /// Once the Hub has been asked for the list of Machines after `asked`, the database stays
    /// held for `busy` longer, and is let go then.
    fn with_busy_database<T>(
        database: &Path,
        hub: &TestHub,
        asked: usize,
        busy: Duration,
        action: impl FnOnce() -> T,
    ) -> T {
        let lock = rusqlite::Connection::open(database).expect("open the database");
        lock.execute_batch("BEGIN IMMEDIATE")
            .expect("hold the database");
        let done = AtomicBool::new(false);
        thread::scope(|scope| {
            let release = {
                let done = &done;
                scope.spawn(move || {
                    while !done.load(Ordering::Relaxed) && hub.times("machines.list").len() <= asked
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                    if !done.load(Ordering::Relaxed) {
                        thread::sleep(busy);
                    }
                    lock.execute_batch("COMMIT").expect("release the database");
                })
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(action));
            done.store(true, Ordering::Relaxed);
            release.join().expect("release the database");
            result.unwrap_or_else(|payload| std::panic::resume_unwind(payload))
        })
    }

    fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
        if let Some(text) = payload.downcast_ref::<String>() {
            return text.clone();
        }
        if let Some(text) = payload.downcast_ref::<&str>() {
            return (*text).to_string();
        }
        "a panic without a message".to_string()
    }

    /// On a busy computer the local work before a request to the Hub can take longer than one
    /// request may. The request then still gets time of its own, so that it is made. Here
    /// another connection holds the database of the computer for longer than the short limit
    /// of the test, as in `boards join`.
    #[test]
    fn a_hub_request_after_local_work_has_time_of_its_own() {
        type Case = (&'static str, fn(Duration, Duration));
        let limit = Duration::from_millis(400);
        let busy = limit + Duration::from_millis(100);
        let cases: [Case; 5] = [
            ("hub invite", invite_after_busy_local_work),
            ("hub revoke", revoke_after_busy_local_work),
            (
                "check_in ends an overdue dispatch",
                overdue_after_busy_local_work,
            ),
            (
                "check_in ends the work of a board that is not shared",
                unshared_after_busy_local_work,
            ),
            ("dispatch asks the hub", ask_hub_after_busy_local_work),
        ];
        let failures: Vec<(String, String)> = thread::scope(|scope| {
            let running: Vec<_> = cases
                .into_iter()
                .map(|(name, run)| {
                    scope.spawn(move || {
                        std::panic::catch_unwind(|| run(limit, busy))
                            .map_err(panic_text)
                            .map_err(|said| (name.to_string(), said))
                    })
                })
                .collect();
            running
                .into_iter()
                .filter_map(|case| case.join().expect("no panic").err())
                .collect()
        });
        assert!(failures.is_empty(), "{failures:#?}");
    }

    fn invite_after_busy_local_work(limit: Duration, busy: Duration) {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        // Another Machine came online since `mac` last heard of them, so asking now records
        // the list again, which is the local work that waits for the database.
        let code = invite(&mut mac.store, "other").expect("invite").code;
        let mut other = Computer::new();
        connect(&mut other.store, &code).expect("connect");
        let asked = hub.times("machines.list").len();
        let path = database_of(&mac);
        let _short = ShortLimit::new(limit);
        let invitation =
            with_busy_database(&path, &hub, asked, busy, || invite(&mut mac.store, "mini"))
                .expect("invite");
        assert!(invitation.is_local);
        assert_eq!(
            mac.names(),
            ["mac", "mini", "other"],
            "the invitation is recorded"
        );
        assert_eq!(hub.times("machines.invite").len(), 2);
    }

    fn revoke_after_busy_local_work(limit: Duration, busy: Duration) {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        let invitation = invite(&mut mac.store, "mini").expect("invite");
        let mut mini = Computer::new();
        connect(&mut mini.store, &invitation.code).expect("connect");
        let asked = hub.times("machines.list").len();
        let path = database_of(&mac);
        let _short = ShortLimit::new(limit);
        with_busy_database(&path, &hub, asked, busy, || revoke(&mut mac.store, "mini"))
            .expect("revoke");
        assert_eq!(mac.names(), ["mac"], "the revocation is recorded");
        assert_eq!(hub.machines(), ["mac"]);
        assert_eq!(hub.times("machines.revoke").len(), 1);
    }

    fn overdue_after_busy_local_work(limit: Duration, busy: Duration) {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        let invitation = invite(&mut mac.store, "mini").expect("invite");
        let mut mini = Computer::new();
        connect(&mut mini.store, &invitation.code).expect("connect");
        add_item(&mut mac.store, &demo, "work");
        mac.store
            .move_item(demo.id, "S-1", Status::Ready)
            .expect("ready");
        let start: StartPayload =
            serde_json::from_value(TestDispatch::default().start()).expect("a start");
        let new = NewDispatch {
            board_id: demo.id,
            machine: "mini",
            start: &start,
            file: None,
            replaces: None,
            turn: None,
        };
        let dispatch = mac
            .store
            .in_one_transaction(|handling| {
                let dispatch = handling.dispatch(new)?;
                handling.record_dispatch(&dispatch, &start)?;
                Ok(dispatch)
            })
            .expect("dispatch");
        let age = "UPDATE dispatch SET dispatched_at = '2020-01-01T00:00:00Z' WHERE id = ?1";
        let database = rusqlite::Connection::open(database_of(&mac)).expect("open");
        database.execute(age, [&dispatch.id]).expect("age");
        drop(database);
        let asked = hub.times("machines.list").len();
        let path = database_of(&mac);
        let _short = ShortLimit::new(limit);
        with_busy_database(&path, &hub, asked, busy, || mac.check_in()).expect("check in");
        assert!(
            mac.store.starting_dispatches().expect("look").is_empty(),
            "the overdue dispatch is ended"
        );
    }

    fn unshared_after_busy_local_work(limit: Duration, busy: Duration) {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        let invitation = invite(&mut mac.store, "mini").expect("invite");
        let mut mini = Computer::new();
        connect(&mut mini.store, &invitation.code).expect("connect");
        // Another Machine came online since `mini` last heard of them, so that asking now
        // records the list again, which is the local work that waits for the database.
        let other_code = invite(&mut mac.store, "other").expect("invite").code;
        let mut other = Computer::new();
        connect(&mut other.store, &other_code).expect("connect");
        let board = hub.join("demo", "mini");
        let main_machine_id = hub.machine_id("mac");
        let joins = NewJoin {
            hub_id: &board,
            slug: "demo",
            name: "Demo",
            main_machine_id: &main_machine_id,
            main_machine: "mac",
        };
        let joined = mini
            .store
            .join_board(None, mini.dir.path(), joins)
            .expect("join");
        let own = mini.store.board_by_id(joined.board_id).expect("look");
        let own = own.expect("a board");
        add_item(&mut mac.store, &demo, "work");
        add_item(&mut mini.store, &own, "work");
        let mac_database = rusqlite::Connection::open(database_of(&mac)).expect("open");
        let mini_database = rusqlite::Connection::open(database_of(&mini)).expect("open");
        let dispatch = dispatched(&mac_database, "S-1", "mini");
        received(&mini_database, &dispatch);
        drop(mac_database);
        drop(mini_database);
        hub.leave("demo", "mini");
        let asked = hub.times("machines.list").len();
        let path = database_of(&mini);
        let _short = ShortLimit::new(limit);
        with_busy_database(&path, &hub, asked, busy, || mini.check_in()).expect("check in");
        assert!(
            mini.store.open_received().expect("look").is_empty(),
            "the work on the board that is not shared is ended"
        );
    }

    fn ask_hub_after_busy_local_work(limit: Duration, busy: Duration) {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        let invitation = invite(&mut mac.store, "mini").expect("invite");
        let mut mini = Computer::new();
        connect(&mut mini.store, &invitation.code).expect("connect");
        let shared = mac.store.shared_board(demo.id).expect("look");
        let shared = shared.expect("a shared board");
        mac.store
            .keep_machines(&shared.hub_id, &[])
            .expect("nobody joined yet");
        hub.join("demo", "mini");
        let asked = hub.times("machines.list").len();
        let path = database_of(&mac);
        let _short = ShortLimit::new(limit);
        with_busy_database(&path, &hub, asked, busy, || {
            look_around(&mut mac.store, &demo)
        });
        assert!(
            mac.store.has_joined(demo.id, "mini").expect("look"),
            "the machines that joined are recorded"
        );
    }
}
