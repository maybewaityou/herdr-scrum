//! Messages between this computer and the other Machines, in both directions. Passing them on
//! is a part of the step that every Machine does at least once a minute, see
//! [`super::hub::check_in`]. The protocol of the Hub says what they contain.
//!
//! None gets lost and none takes effect twice, wherever a process is interrupted:
//!
//! - A message is written in the transaction of the change that it tells of, and stays in the
//!   database until the Hub has it. The Hub ignores one that it has already.
//! - One that arrives is in the database, and its file next to it, before the Hub is told that
//!   it need not keep them. It takes effect in the same transaction that records that it has.
//!
//! None waits for long either. Whoever handles one only writes to the database, see
//! [`Handler`]. Files go in chunks, and between two of them everything else is passed on.

mod agents;
#[cfg(test)]
mod agreed_change_tests;
#[cfg(test)]
mod asked_change_tests;
mod away;
pub(super) mod base;
mod change;
#[cfg(test)]
pub(super) mod change_tests;
pub(super) mod commits;
pub(super) mod files;
mod focus;
#[cfg(test)]
mod focus_tests;
mod handlers;
mod not_started;
mod progress;
pub(super) mod prompts;
mod report;
mod rework;
mod start;
mod started;
pub(super) mod stop;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use anyhow::Context;
use jiff::Timestamp;
use serde_json::json;

pub(super) use self::files::Files;
pub(super) use self::handlers::Handlers;
use super::hub::{LIMIT, SOON};
use super::live_connection;
use super::notify::{Undelivered, announce, notification_title, notify};
use crate::config::Config;
use crate::domain::dispatch::{PROGRESS, START};
use crate::domain::{
    ANSWER_MAY_TAKE, Failure, FailureKind, Incoming, MESSAGE_FORMAT, NOT_UNDERSTOOD, NewMessage,
    Outcome, Outgoing, Topic, is_awaited_by_human,
};
use crate::hub::{
    Credentials, Hub, HubError, MESSAGES_AT_ONCE, Received, SignatureError, Signed, Withdrawn,
    is_sha256,
};
use crate::store::{Handling, Store, StoreError};

/// How long one step passes on messages with their files. What is not through by then goes on
/// with the next step, which begins with the messages that need no file.
const EXCHANGE_LIMIT: Duration = Duration::from_secs(20);

/// While a file is on its way, the Hub is asked for messages no more often than this.
pub(super) const BETWEEN_CHUNKS: Duration = Duration::from_secs(1);

/// What the messages that arrive do here.
pub(super) trait Handler {
    /// Whether this build knows what such a message means.
    fn knows(&self, kind: &str, format: u64) -> bool;

    /// Have a message take effect. If a file belongs to it, that has arrived as well.
    ///
    /// This holds up all other messages, and is undone if the process is interrupted. So it
    /// only writes to the database, with `handling`. What takes longer, such as making a
    /// worktree or starting an agent, is only recorded here, and left to [`Self::begin_work`].
    ///
    /// Whoever finds out that the message has no effect must not have written anything.
    fn handle(&self, message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError>;

    /// Whether [`Self::handle`] would find out that the message has no effect, whatever is in its
    /// file. That need not come then.
    fn has_no_effect(&self, _store: &Store, _message: &Incoming) -> Result<bool, StoreError> {
        Ok(false)
    }

    /// The file that has to come before `message` can take effect is gone for good, so that will
    /// never happen, `why` says which. The Main Machine may wait for an answer all the same.
    ///
    /// [`Outcome::Done`] says that the human has to know. It is something else if the message
    /// would not have had an effect with its file either, or if that is not known yet.
    fn has_lost_its_file(
        &self,
        _message: &Incoming,
        _why: &str,
        _handling: &Handling<'_>,
    ) -> Result<Outcome, StoreError> {
        Ok(Outcome::Done)
    }

    /// Have other processes do what handled messages have left to do. This must not wait for
    /// them. Every step calls it, also if nothing has arrived, so it finds what was interrupted
    /// as well. A process that is done calls [`live_connection::wake`]: messages about the same
    /// item may have waited for it.
    ///
    /// What goes wrong belongs to one item and is recorded there. It must not hold up others.
    fn begin_work(&self, _store: &mut Store, _config: &Config) {}
}

/// Write a message that no other change belongs to, and have it sent.
pub(super) fn send(store: &mut Store, message: &NewMessage<'_>) -> Result<String, StoreError> {
    let id = store.send_message(message)?;
    live_connection::wake(store);
    Ok(id)
}

/// Tell the human at once what the messages that were handled mean for them. Without this, it
/// takes until the next sync if nobody has the board open. That sync also sends what could not
/// be sent here, and says why if it cannot either.
pub(super) fn announce_shared(store: &Store, config: &Config) {
    for board in store.list_boards().unwrap_or_default() {
        if let Ok(Some(_)) = store.shared_board(board.id) {
            let _ = announce(store, &board, config, Undelivered::LeaveToSync);
        }
    }
}

/// Passes on the messages of this computer during one step. Only one process at a time does so.
pub(super) struct Exchange<'a> {
    pub hub: &'a Hub,
    pub credentials: &'a Credentials,
    /// The id of this Machine.
    pub me: &'a str,
    pub config: &'a Config,
    /// Whether the settings that this pass has were read from `config.toml` now. When they
    /// could not be read, the copies keep the aliases, colours and queue that they say.
    pub settings_known: bool,
    handler: &'a dyn Handler,
    files: Files,
    /// When the Hub was last asked for messages.
    asked_at: Option<Instant>,
    /// The files that the Hub has completely.
    uploaded: HashSet<String>,
}

/// What is left after all messages were passed on that need no file.
#[derive(Default)]
struct Left {
    upload: Option<Outgoing>,
    download: Option<Incoming>,
    /// How soon to try again what has failed.
    again: Option<Duration>,
}

impl Left {
    fn try_again_in(&mut self, wait: Duration) {
        self.again = Some(self.again.map_or(wait, |again| again.min(wait)));
    }

    /// Whether something else needs its file than how far the work on an item has come.
    fn has_other_files(&self) -> bool {
        let upload = self.upload.as_ref().map(|message| &message.kind);
        let download = self.download.as_ref().map(|message| &message.kind);
        [upload, download]
            .into_iter()
            .flatten()
            .any(|kind| kind != PROGRESS)
    }

    /// Whether the time has come for something that has failed because of `problem`.
    fn is_due(&mut self, problem: Option<&Failure>) -> bool {
        let wait = problem.map_or(Duration::ZERO, |problem| problem.wait(Timestamp::now()));
        if !wait.is_zero() {
            self.try_again_in(wait);
        }
        wait.is_zero()
    }
}

impl<'a> Exchange<'a> {
    pub fn new(
        store: &Store,
        hub: &'a Hub,
        credentials: &'a Credentials,
        me: &'a str,
        config: &'a Config,
        handler: &'a dyn Handler,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            hub,
            credentials,
            me,
            config,
            settings_known: true,
            handler,
            files: Files::of(store)?,
            asked_at: None,
            uploaded: HashSet::new(),
        })
    }

    /// Send all messages that wait for it, and handle all that have arrived. Returns how soon
    /// this has to be done again, `None` for as usual.
    ///
    /// What is wrong with a single message is recorded with it. An error is about the Hub as a
    /// whole, or about the database.
    pub fn run(&mut self, store: &mut Store) -> anyhow::Result<Option<Duration>> {
        self.drop_void_messages(store)?;
        let until = Instant::now() + EXCHANGE_LIMIT;
        let again = loop {
            let left = self.pass_on(store)?;
            if Instant::now() >= until && (left.upload.is_some() || left.download.is_some()) {
                break Some(SOON);
            }
            // How far the work on an item has come only goes first if nothing else has to go.
            let has_other_files = left.has_other_files();
            let has_turn = |kind: &str| kind != PROGRESS || !has_other_files;
            if let Some(message) = left.upload.filter(|message| has_turn(&message.kind)) {
                self.upload(store, &message, until)?;
            } else if let Some(message) = left.download {
                self.download(store, &message, until)?;
            } else {
                break left.again;
            }
        };
        self.files.remove_unused(&store.files_of_messages()?)?;
        Ok(again)
    }

    /// The same in the middle of something that takes long, unless it was done just before.
    pub fn keep_up(&mut self, store: &mut Store) {
        if self.is_time_to_ask() {
            // The next step meets the same problem, and says so.
            let _ = self.run(store);
        }
    }

    fn is_time_to_ask(&self) -> bool {
        self.asked_at
            .is_none_or(|at| at.elapsed() >= BETWEEN_CHUNKS)
    }

    /// Everything that needs no file, or whose file is there.
    fn pass_on(&mut self, store: &mut Store) -> anyhow::Result<Left> {
        let mut left = Left::default();
        self.end_late_requests(store, &mut left)?;
        self.send_all(store, &mut left)?;
        self.take_in(store, &mut left)?;
        self.handle_all(store, &mut left)?;
        self.handler.begin_work(store, self.config);
        // The answers.
        left.upload = None;
        self.send_all(store, &mut left)?;
        // Some of them may be new requests.
        self.end_late_requests(store, &mut left)?;
        Ok(left)
    }

    /// Take back the requests of a human for which it is too late, so that a Machine that has been
    /// Offline does not get a pile of them. For any other, the next step has to come in time.
    fn end_late_requests(&self, store: &mut Store, left: &mut Left) -> anyhow::Result<()> {
        for asked in store.open_requests()? {
            let late = store.hub_time()?.duration_since(asked.expires_at);
            if late.is_negative() {
                left.try_again_in(late.unsigned_abs());
                continue;
            }
            if !store.stop_asking(&asked.id)? {
                continue;
            }
            let hub = self.hub.within(LIMIT).without_retries();
            match hub.withdraw_message(&asked.id) {
                Ok(withdrawn) => {
                    let is_withdrawn = withdrawn != Withdrawn::No;
                    store.request_is_withdrawn(&asked.id, is_withdrawn)?;
                }
                Err(error) if error.stop().is_some() => return Err(error.into()),
                Err(_) if late < ANSWER_MAY_TAKE => left.try_again_in(SOON),
                // Nobody waits any more, and whoever gets it sees that it is too late.
                Err(_) => store.request_is_withdrawn(&asked.id, false)?,
            }
        }
        Ok(())
    }

    fn send_all(&mut self, store: &mut Store, left: &mut Left) -> anyhow::Result<()> {
        let mut waiting: HashSet<Topic> = HashSet::new();
        for message in store.outgoing_messages()? {
            if waiting.contains(&message.topic()) {
                continue;
            }
            let is_due = left.is_due(message.problem.as_ref());
            // Nothing else waits for one of these, whatever is wrong with it.
            let is_alone = is_awaited_by_human(&message.kind);
            if is_alone && !is_due {
                continue;
            }
            if let Some(file) = &message.file {
                let is_uploaded = self.uploaded.contains(file);
                if !is_due || !is_uploaded {
                    waiting.insert(message.topic());
                    if is_due && left.upload.is_none() {
                        left.upload = Some(message);
                    }
                    continue;
                }
            } else if !is_due {
                break;
            }
            match self.send(&message)? {
                Ok(()) => store.message_is_sent(&message.id)?,
                Err(error) if is_about_the_message(&error) => {
                    self.refused(store, &message, &error)?;
                    if is_alone {
                        // Whoever has asked for it may have to hear that.
                        left.try_again_in(SOON);
                    }
                }
                Err(error) => {
                    if let (HubError::FileIncomplete, Some(file)) = (&error, &message.file) {
                        self.uploaded.remove(file);
                    }
                    left.try_again_in(not_sent(store, &message, error)?);
                    if is_alone {
                        continue;
                    }
                    // What was written after it waits as well, so the order stays the same.
                    break;
                }
            }
        }
        self.withdraw_replaced(store)
    }

    /// Withdraw what the Hub has a newer message of, so that the Main Machine need not get both.
    /// That it has got the earlier one already is fine as well.
    fn withdraw_replaced(&self, store: &mut Store) -> anyhow::Result<()> {
        for id in store.replaced_progress()? {
            match self.hub.within(LIMIT).withdraw_message(&id) {
                Ok(_) => store.progress_message_is_gone(&id)?,
                Err(error) if error.stop().is_some() => return Err(error.into()),
                // The next step tries again.
                Err(_) => break,
            }
        }
        Ok(())
    }

    fn send(&self, message: &Outgoing) -> Result<Result<(), HubError>, SignatureError> {
        let signed = Signed {
            kind: &message.kind,
            board_id: &message.board,
            from: self.me,
            to: &message.to,
            id: &message.id,
            sent_at: &message.sent_at,
            file: message.file.as_deref(),
            payload: &message.payload,
        };
        let signature = signed.sign(&self.credentials.key)?;
        Ok(self.hub.within(LIMIT).send_message(&signed, &signature))
    }

    fn refused(
        &self,
        store: &mut Store,
        message: &Outgoing,
        error: &HubError,
    ) -> anyhow::Result<()> {
        if is_awaited_by_human(&message.kind) {
            let why = match error {
                HubError::NotJoined => "it has left the board, or that is not shared any more",
                error => &error.to_string(),
            };
            return Ok(store.awaited_message_is_refused(&message.id, why)?);
        }
        let to = name_of(store, &message.to)?;
        let what = describe(&message.kind, message.key.as_deref());
        let text = match error {
            // Somebody has wanted it so.
            HubError::NotJoined => format!(
                "{what} was not sent: {to} has left the board, or the board is not shared any more"
            ),
            error => {
                let text = format!("{what} to {to} was not sent: {error}");
                let shown = format!(
                    "{what} to {} was not sent: {error}",
                    self.config.display_name(&to)
                );
                self.tell_unless_dispatch(message, &shown);
                text
            }
        };
        prompts::refused(store, message, error)?;
        Ok(store.message_is_refused(&message.id, text)?)
    }

    fn upload(
        &mut self,
        store: &mut Store,
        message: &Outgoing,
        until: Instant,
    ) -> anyhow::Result<()> {
        let name = message
            .file
            .as_deref()
            .context("a message without a file")?;
        let Some(file) = self.files.read(name)? else {
            let what = describe(&message.kind, message.key.as_deref());
            let text = format!("{what} was not sent: its file is not there any more");
            self.tell_unless_dispatch(message, &text);
            return Ok(store.message_is_refused(&message.id, text)?);
        };
        let hub = self.hub.within(EXCHANGE_LIMIT + LIMIT);
        let sent = hub.upload(&message.board, name, &file, || {
            self.pass_on_between_chunks(store, &message.kind) && Instant::now() < until
        });
        match sent {
            Ok(true) => {
                self.uploaded.insert(name.to_string());
            }
            // The next step sends the rest.
            Ok(false) => {}
            Err(error) if is_about_the_message(&error) => self.refused(store, message, &error)?,
            Err(error) => {
                not_sent(store, message, error)?;
            }
        }
        Ok(())
    }

    /// Whether the file of a message of this `kind` goes on after that. One that says how far the
    /// work on an item has come makes room for every other one, and goes on later.
    fn pass_on_between_chunks(&mut self, store: &mut Store, kind: &str) -> bool {
        if !self.is_time_to_ask() {
            return true;
        }
        // As in `keep_up`.
        let left = self.pass_on(store).unwrap_or_default();
        kind != PROGRESS || !left.has_other_files()
    }

    /// Get all messages from the Hub, and keep them here. Those that cannot be handled yet then
    /// do not keep the Hub from handing over more.
    ///
    /// The Hub may remove a file as soon as it need not keep the message. So one whose file is
    /// still to come stays there as well, and comes again with the next call.
    fn take_in(&mut self, store: &mut Store, left: &mut Left) -> anyhow::Result<()> {
        let until = Instant::now() + EXCHANGE_LIMIT;
        while Instant::now() < until {
            // So many can be long together.
            let received = self.hub.within(EXCHANGE_LIMIT).pending_messages()?;
            self.asked_at = Some(Instant::now());
            if received.is_empty() {
                return Ok(());
            }
            let mut ids: Vec<String> = received.iter().map(|message| message.id.clone()).collect();
            let mut messages = Vec::new();
            for message in received {
                match self.verify(&message) {
                    Ok(()) => messages.push(incoming(message)),
                    Err(SignatureError::DamagedKey) => {
                        return Err(SignatureError::DamagedKey.into());
                    }
                    Err(SignatureError::Wrong | SignatureError::LineBreak) => {
                        self.forged(store, &incoming(message))?;
                    }
                }
            }
            store.take_in_messages(&messages)?;
            let waiting = store.waiting_messages()?;
            let incomplete = |id: &str| {
                let message = waiting.iter().find(|message| message.id == id);
                message.is_some_and(|message| self.missing_file(message).is_some())
            };
            let is_last = ids.len() < MESSAGES_AT_ONCE;
            ids.retain(|id| !incomplete(id));
            if !ids.is_empty() {
                self.hub.within(LIMIT).acknowledge(&ids)?;
            }
            // If the others all wait for a file, there are more once the first of those is here.
            if is_last || ids.is_empty() {
                return Ok(());
            }
        }
        left.try_again_in(SOON);
        Ok(())
    }

    fn verify(&self, message: &Received) -> Result<(), SignatureError> {
        let signed = Signed {
            kind: &message.kind,
            board_id: &message.board_id,
            from: &message.from,
            to: self.me,
            id: &message.id,
            sent_at: &message.sent_at,
            file: message.file.as_deref(),
            payload: &message.payload,
        };
        signed.verify(&self.credentials.key, &message.signature)
    }

    /// Whoever has made up a message must not get an answer, and nothing happens because of it.
    fn forged(&self, store: &mut Store, message: &Incoming) -> anyhow::Result<()> {
        let from = name_of(store, &message.from)?;
        let dropped = |from: &str| {
            format!(
                "a message that says it is from {from} was dropped, because it is not signed with \
                 the key of your machines; either the hub has changed it, or {from} was invited \
                 by an earlier first machine and has to be revoked and invited again"
            )
        };
        let text = dropped(&from);
        if store.message_is_forged(message, &text)? {
            self.tell(&dropped(self.config.display_name(&from)));
        }
        Ok(())
    }

    /// An item that was not dispatched after all is up to the human, who is told of that. How far
    /// the work on one has come is told again a few minutes later.
    fn tell_unless_dispatch(&self, message: &Outgoing, text: &str) {
        if !matches!(&*message.kind, START | PROGRESS) {
            self.tell(text);
        }
    }

    /// Tell the human, once, what no later step repeats.
    fn tell(&self, text: &str) {
        let notifications = &self.config.notifications;
        if notifications.enabled {
            // `hub status` has it as well.
            let _ = notify(notifications, &notification_title(None), text);
        }
    }

    fn handle_all(&mut self, store: &mut Store, left: &mut Left) -> anyhow::Result<()> {
        let mut waiting: HashSet<Topic> = HashSet::new();
        for message in without_replaced(store)? {
            let topic = message.topic();
            if !waiting.contains(&topic) && !self.handle(store, message, left)? {
                waiting.insert(topic);
            }
        }
        Ok(())
    }

    /// Whether this build can do something with the message.
    fn is_known(&self, message: &Incoming) -> bool {
        // Whatever else that may be, it is no name for a file.
        message.file.as_deref().is_none_or(is_sha256)
            && (message.format()).is_some_and(|format| self.handler.knows(&message.kind, format))
    }

    /// The file that has to come before the message can take effect.
    fn missing_file<'m>(&self, message: &'m Incoming) -> Option<&'m str> {
        let file = message.file.as_deref()?;
        let has_effect = self.is_known(message) && !message.is_too_old(Timestamp::now());
        (has_effect && !self.files.has(file)).then_some(file)
    }

    /// Handle a message. `false` if it has to wait.
    fn handle(
        &mut self,
        store: &mut Store,
        message: Incoming,
        left: &mut Left,
    ) -> anyhow::Result<bool> {
        if self.missing_file(&message).is_some() && !self.handler.has_no_effect(store, &message)? {
            if left.download.is_none() && left.is_due(message.problem.as_ref()) {
                left.download = Some(message);
            }
            return Ok(false);
        }

        let from = name_of(store, &message.from)?;
        let outcome = store.handle_message(&message.id, |handling| {
            if message.is_too_old(Timestamp::now()) {
                return Ok(Outcome::Ignored("it is older than 30 days".to_string()));
            }
            let outcome = match self.is_known(&message) {
                true => self.handler.handle(&message, handling)?,
                false => Outcome::NotUnderstood,
            };
            if outcome != Outcome::NotUnderstood {
                return Ok(outcome);
            }
            // Two builds that do not understand each other would go on like this forever.
            if message.kind != NOT_UNDERSTOOD {
                handling.send(&answer(&message))?;
            }
            Ok(Outcome::Problem(format!(
                "{from} has sent {what}, which this version of herdr-scrum does not understand; \
                 update it",
                what = describe(&message.kind, message.key()),
            )))
        });
        // What fails is undone. It must not keep the messages about other items.
        let why = match outcome {
            Ok(Some(Outcome::Later(why))) => why,
            Ok(Some(Outcome::UnderWay)) => return Ok(false),
            Ok(_) => return Ok(true),
            Err(error) => error.to_string(),
        };
        let what = describe(&message.kind, message.key());
        let text = format!("{what} from {from} has to wait: {why}");
        if message.problem.is_none_or(|before| before.text != text) {
            let now = Timestamp::now();
            let problem = Failure {
                text,
                at: now,
                // Every step looks again, because that takes no time.
                retry_at: now,
            };
            store.message_has_to_wait(&message.id, &problem)?;
        }
        Ok(false)
    }

    fn download(
        &mut self,
        store: &mut Store,
        message: &Incoming,
        until: Instant,
    ) -> anyhow::Result<()> {
        let name = message
            .file
            .as_deref()
            .context("a message without a file")?;
        let files = self.files.clone();
        let hub = self.hub.within(EXCHANGE_LIMIT + LIMIT);
        let got = files.get(&hub, &message.board, name, || {
            self.pass_on_between_chunks(store, &message.kind) && Instant::now() < until
        });
        let Err(error) = got else {
            // If it is not complete, the next step gets the rest.
            return Ok(());
        };
        let cause = error.downcast_ref::<HubError>();
        if cause.is_some_and(|error| error.stop().is_some()) {
            return Err(error);
        }
        let what = describe(&message.kind, message.key());
        let from = name_of(store, &message.from)?;
        if cause == Some(&HubError::FileGone) {
            // It will never come. Nothing else about the item has to wait for that.
            let lost =
                |from: &str| format!("{what} from {from} has no effect: the hub has lost its file");
            let text = lost(&from);
            let why = "the hub has lost the file with the commits";
            let outcome = store.handle_message(&message.id, |handling| {
                let outcome = self.handler.has_lost_its_file(message, why, handling)?;
                Ok(match outcome {
                    Outcome::Done => Outcome::Problem(text.clone()),
                    outcome => outcome,
                })
            })?;
            match outcome {
                Some(Outcome::Problem(_)) if message.kind != PROGRESS => {
                    self.tell(&lost(self.config.display_name(&from)));
                }
                Some(Outcome::Later(why)) => {
                    let text = format!("{what} from {from} has to wait: {why}");
                    let before = message.problem.as_ref();
                    let problem =
                        Failure::after(before, Timestamp::now(), text, FailureKind::Temporary);
                    store.message_has_to_wait(&message.id, &problem)?;
                }
                // It may have been dealt with while its file was on its way.
                _ => {}
            }
            return Ok(());
        }
        let kind = match cause {
            Some(&HubError::DamagedFile) => FailureKind::DamagedFile,
            Some(error) if error.is_temporary() => FailureKind::Temporary,
            Some(_) => FailureKind::Permanent,
            None => FailureKind::Temporary,
        };
        let waiting =
            |from: &str| format!("{what} from {from} has to wait for its file: {error:#}");
        let text = waiting(&from);
        let before = message.problem.as_ref();
        if cause == Some(&HubError::DamagedFile)
            && message.kind != PROGRESS
            && before.is_none_or(|it| it.text != text)
        {
            self.tell(&waiting(self.config.display_name(&from)));
        }
        let problem = Failure::after(before, Timestamp::now(), text, kind);
        store.message_has_to_wait(&message.id, &problem)?;
        Ok(())
    }

    /// Drop the messages that had to wait and whose Machine has since left the board or was
    /// revoked. The Hub drops them then, but has given them away already.
    fn drop_void_messages(&self, store: &mut Store) -> anyhow::Result<()> {
        let waiting = store.waiting_messages()?;
        if waiting.is_empty() {
            return Ok(());
        }
        let boards = self.hub.within(LIMIT).boards()?;
        for message in waiting {
            let mut boards = boards.iter().filter(|board| board.id == message.board);
            if boards.any(|board| board.has(&message.from)) {
                continue;
            }
            let why = "its machine has left the board, or the board is not shared any more";
            store.handle_message(&message.id, |_| Ok(Outcome::Ignored(why.to_string())))?;
        }
        Ok(())
    }
}

/// The messages that wait here, without those that say how far the work on an item has come and
/// after which a newer one has come. The first one stays unless something is wrong with it: its
/// file may have come for the most part, and if every new one took its place, none would ever be
/// complete.
fn without_replaced(store: &mut Store) -> Result<Vec<Incoming>, StoreError> {
    let mut newest: HashMap<Topic, String> = HashMap::new();
    let waiting = store.waiting_messages()?;
    for message in waiting.iter().filter(|message| message.kind == PROGRESS) {
        newest.insert(message.topic(), message.id.clone());
    }
    let mut first: HashSet<Topic> = HashSet::new();
    let mut left = Vec::new();
    for message in waiting {
        let is_newest = newest
            .get(&message.topic())
            .is_none_or(|id| *id == message.id);
        if is_newest || (message.problem.is_none() && first.insert(message.topic())) {
            left.push(message);
            continue;
        }
        let why = "a newer one has come";
        store.handle_message(&message.id, |_| Ok(Outcome::Ignored(why.to_string())))?;
    }
    Ok(left)
}

fn incoming(message: Received) -> Incoming {
    Incoming {
        id: message.id,
        board: message.board_id,
        from: message.from,
        kind: message.kind,
        sent_at: message.sent_at,
        file: message.file,
        payload: serde_json::from_str(&message.payload).unwrap_or_default(),
        problem: None,
    }
}

/// What to answer to a message that is not understood.
fn answer(message: &Incoming) -> NewMessage<'_> {
    NewMessage {
        board: &message.board,
        to: &message.from,
        kind: NOT_UNDERSTOOD,
        payload: json!({
            "format": MESSAGE_FORMAT,
            "key": message.key(),
            "dispatch": message.dispatch(),
            "message": message.id,
            "program_version": env!("CARGO_PKG_VERSION"),
        }),
        file: None,
    }
}

/// Record that a message could not be sent, and return how soon to try again. An error is one
/// after which nothing at all can be sent.
fn not_sent(store: &mut Store, message: &Outgoing, error: HubError) -> anyhow::Result<Duration> {
    if error.stop().is_some() {
        return Err(error.into());
    }
    let now = Timestamp::now();
    let what = describe(&message.kind, message.key.as_deref());
    let text = format!("{what} is not sent yet: {error}");
    // The Hub may have removed the file again, and can have it once more.
    let kind = if error.is_temporary() || error == HubError::FileIncomplete {
        FailureKind::Temporary
    } else {
        FailureKind::Permanent
    };
    let problem = Failure::after(message.problem.as_ref(), now, text, kind);
    store.message_is_not_sent(&message.id, &problem)?;
    Ok(problem.wait(now))
}

/// Whether the Hub refuses this message for good, and would take another one.
fn is_about_the_message(error: &HubError) -> bool {
    match error {
        // The file was sent twice, and arrived damaged both times.
        HubError::NotJoined | HubError::NotMainMachine | HubError::FileMismatch => true,
        // Those two are about the request as such, for example if the Hub is too old for it.
        HubError::Refused { code, .. } => !matches!(&**code, "NOT_FOUND" | "UNAUTHORIZED"),
        _ => false,
    }
}

fn describe(kind: &str, key: Option<&str>) -> String {
    match key {
        Some(key) => format!("the message `{kind}` about {key}"),
        None => format!("the message `{kind}`"),
    }
}

pub(super) fn name_of(store: &Store, machine: &str) -> Result<String, StoreError> {
    let name = store.machine_name(machine)?;
    Ok(name.unwrap_or_else(|| "an unknown machine".to_string()))
}
