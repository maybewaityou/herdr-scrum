//! The Live Connection: a process that stays connected to the Hub, so that what happens on
//! other Machines arrives here within seconds. launchd or systemd keeps it running, next to
//! the Background Timer; see [`super::watch`].
//!
//! It only knows when: as soon as the Hub has something new, or this computer has and
//! somebody calls [`wake`] or the Base Branch of a Shared Board has moved. What there is to do
//! then is [`hub::check_in`], which the Background Timer does as well. So nothing depends on
//! this process: without it, everything only takes up to a minute longer.

use std::collections::HashMap;
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use super::base_branches::BaseWatch;
use super::file_lock::FileLock;
use super::hub::{self, Standing};
use crate::config::Config;
use crate::domain::HubStop;
use crate::hub::{Credentials, HubError, Listener, ListenerEnded, Pace as StreamPace, Signal};
use crate::store::Store;

/// The Background Timer leaves out a step that was done this recently. That is a little
/// more than the minute between two of them, and little enough for the Hub, to which a
/// Machine is Offline after two and a half.
const JUST_DONE: SignedDuration = SignedDuration::from_secs(75);

/// How often what happens. Tests are in more of a hurry.
#[derive(Debug, Clone, Copy)]
struct Pace {
    /// From one step to the next if nothing asks for one earlier.
    minute: Duration,
    /// The least time from one step to the next, so that events that come together lead to one
    /// step. An answer that is written during a step is sent with the next one, so it waits for
    /// this long.
    least: Duration,
    /// As long as events keep coming, there is one step in this time. Only the first
    /// [`AT_ONCE`] after a quiet time follow each other sooner, see [`Allowance`].
    average: Duration,
    /// How often to look whether the connection has changed or this build was replaced.
    look: Duration,
    /// How often to look whether somebody has called [`wake`].
    wake: Duration,
    stream: StreamPace,
}

impl Pace {
    const REAL: Self = Self {
        minute: Duration::from_secs(60),
        least: Duration::from_millis(200),
        // Together with the steps that come at once, that is never more than 60 in a minute. The
        // Hub answers 600 calls in a minute, and a step makes up to eight.
        average: Duration::from_millis(1100),
        look: Duration::from_secs(5),
        // It only looks whether a file is there.
        wake: Duration::from_millis(200),
        stream: StreamPace::REAL,
    };
}

/// So many steps can follow each other at [`Pace::least`] after a quiet time. To ask another
/// Machine for something and to hear its answer takes each of the two about three.
const AT_ONCE: u32 = 5;

/// How soon a step may follow the one before. Each step costs [`Pace::average`] of time, and up
/// to [`AT_ONCE`] of them can be owed.
#[derive(Debug)]
struct Allowance {
    /// When nothing is owed any more.
    settled: Instant,
}

impl Allowance {
    /// Count a step that has ended `now`. Returns when the next one may be at the earliest.
    fn after_step(&mut self, now: Instant, pace: &Pace) -> Instant {
        self.settled = self.settled.max(now) + pace.average;
        let owed = self.settled - now;
        now + pace
            .least
            .max(owed.saturating_sub(pace.average * (AT_ONCE - 1)))
    }
}

/// Why the process ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// This computer is not connected to a Hub.
    NotConnected,
    /// It was, and somebody has ended that meanwhile.
    Disconnected,
    /// Another process does this already.
    AlreadyRuns,
    /// There is another build to go on with.
    Replaced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveState {
    /// The process does not run.
    Off,
    Connected,
    Disconnected,
}

/// How the Live Connection is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveStatus {
    pub state: LiveState,
    /// Since when it is connected or not.
    pub since: Option<Timestamp>,
    /// What went wrong last, and when. That may be over.
    pub last_problem: Option<(Timestamp, String)>,
}

/// What the process leaves for the others in a file. It is not in the database because an
/// open board would load everything again with each change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Record {
    connected: bool,
    /// Since when that is so.
    since: Option<String>,
    problem: Option<String>,
    problem_at: Option<String>,
    /// When a step last succeeded.
    stepped_at: Option<String>,
}

impl Record {
    fn path(database: &Path) -> PathBuf {
        database.with_file_name("hub-connection.json")
    }

    fn load(database: &Path) -> Self {
        let text = fs::read_to_string(Self::path(database)).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    fn save(&self, database: &Path) -> io::Result<()> {
        // A reader never finds half a file.
        let path = Self::path(database);
        let new = path.with_extension("json.new");
        fs::write(&new, serde_json::to_string(self)?)?;
        fs::rename(&new, &path)
    }

    fn set_connected(&mut self, connected: bool) {
        if self.connected != connected || self.since.is_none() {
            self.connected = connected;
            self.since = Some(now());
        }
    }

    fn set_problem(&mut self, problem: String) {
        self.problem = Some(problem);
        self.problem_at = Some(now());
    }

    fn has_just_stepped(&self) -> bool {
        time(self.stepped_at.as_deref()).is_some_and(|at| {
            let age = Timestamp::now().duration_since(at);
            // The clock may have been set back since.
            !age.is_negative() && age < JUST_DONE
        })
    }
}

fn now() -> String {
    Timestamp::now().to_string()
}

fn time(text: Option<&str>) -> Option<Timestamp> {
    text?.parse().ok()
}

fn lock_path(database: &Path) -> PathBuf {
    database.with_extension("hub.lock")
}

/// Shows that the process runs: the system releases the lock with it, however it ends.
/// `None` if there is one already.
fn hold(database: &Path) -> io::Result<Option<FileLock>> {
    let file = File::create(lock_path(database))?;
    // Whoever looks whether it runs has the lock for a moment.
    match FileLock::exclusive_within(file, Duration::from_secs(1)) {
        Ok(lock) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Whether the process runs for the database at `database`.
pub(super) fn runs(database: &Path) -> bool {
    File::open(lock_path(database))
        .is_ok_and(|file| matches!(FileLock::try_shared(file), Err(TryLockError::WouldBlock)))
}

pub(super) fn status_at(database: &Path) -> LiveStatus {
    if !runs(database) {
        return LiveStatus {
            state: LiveState::Off,
            since: None,
            last_problem: None,
        };
    }
    let record = Record::load(database);
    let state = if record.connected {
        LiveState::Connected
    } else {
        LiveState::Disconnected
    };
    LiveStatus {
        state,
        since: time(record.since.as_deref()),
        last_problem: time(record.problem_at.as_deref()).zip(record.problem),
    }
}

pub fn status(store: &Store) -> LiveStatus {
    // Only a database in memory has no path, and that is never connected.
    status_at(store.path().unwrap_or(Path::new("")))
}

/// Leave nothing behind about a connection that is over.
pub(super) fn forget(store: &Store) {
    if let Some(database) = store.path() {
        // At worst it shows an old problem later on, or does a step too many.
        let _ = fs::remove_file(Record::path(database));
        let _ = fs::remove_file(wake_path(database));
    }
}

/// Have the Live Connection do the step at once, or within about a second if it has just done
/// several, because this computer has something new for the others. The database has to have it
/// already. If the event stream waits longer after a refusal that will not get better, it tries
/// the stream again at once as well, since the Hub has just answered.
///
/// This does not wait for the step, and cannot fail. If the process does not run, nothing
/// happens: it begins with a step when it starts, and until then the Background Timer does
/// one every minute.
pub fn wake(store: &Store) {
    if let Some(database) = store.path()
        && runs(database)
    {
        // At worst the step has to wait for the next minute.
        let _ = File::create(wake_path(database));
    }
}

/// This file is there if somebody has called [`wake`] since the last step began. As with
/// [`Record`], an open board would notice anything in the database.
fn wake_path(database: &Path) -> PathBuf {
    database.with_file_name("hub-wake")
}

/// The step as the Background Timer does it: not if the Live Connection has just done it.
/// `None` for settings that cannot be read just now, see [`hub::check_in_without_settings`].
pub fn check_in_unless_done(store: &mut Store, config: Option<&Config>) -> anyhow::Result<()> {
    let is_done = store
        .path()
        .is_some_and(|database| runs(database) && Record::load(database).has_just_stepped());
    if is_done {
        return Ok(());
    }
    match config {
        Some(config) => hub::check_in(store, config),
        None => hub::check_in_without_settings(store),
    }
    .map(|_| ())
}

/// Stay connected to the Hub, and do the step whenever there may be something new.
///
/// This goes on for as long as this computer is connected to a Hub and `is_replaced` says no.
/// When only the human can help, it does not end, because it would only be started again: it
/// waits without asking the Hub, and goes on once `hub connect` or `hub status` has helped.
///
/// `say` gets what is worth a line in the log.
pub fn run(
    store: &mut Store,
    config: impl Fn() -> Option<Config>,
    is_replaced: impl Fn() -> bool,
    say: impl FnMut(&str),
) -> anyhow::Result<End> {
    run_at(store, config, is_replaced, say, pace())
}

fn run_at(
    store: &mut Store,
    config: impl Fn() -> Option<Config>,
    is_replaced: impl Fn() -> bool,
    say: impl FnMut(&str),
    pace: Pace,
) -> anyhow::Result<End> {
    let step = |store: &mut Store| match config() {
        Some(config) => hub::check_in(store, &config),
        None => hub::check_in_without_settings(store),
    };
    let mut bases = BaseWatch::default();
    let has_news = |store: &Store| {
        let current = || config().unwrap_or_default();
        bases.has_news(store, &current)
    };
    keep_connected(store, pace, step, has_news, is_replaced, say)
}

/// Like [`run`], for the unit tests of what it brings about. Its minute is an hour, so that only
/// events, asks and wakes lead to a step, and it does not hesitate as long before one. Whoever
/// waits for it needs a limit only to keep a broken test from hanging.
#[cfg(test)]
pub(super) fn run_in_a_hurry(
    store: &mut Store,
    is_replaced: impl Fn() -> bool,
) -> anyhow::Result<End> {
    let pace = Pace {
        minute: Duration::from_secs(3600),
        least: Duration::from_millis(50),
        average: Duration::from_millis(50),
        wake: Duration::from_millis(50),
        ..Pace::REAL
    };
    run_at(store, || Some(Config::default()), is_replaced, |_| {}, pace)
}

/// The pace of the real process. Integration tests make the minute long with
/// `HERDR_SCRUM_TEST_MINUTE_MS`, so that only the Hub's events bring a step about: a change that
/// waited for the next minute does not show in time then, however long the computer takes for the
/// work itself. They also make the time between two steps and the look for a wake shorter with
/// [`LIVE_MS`], so that a step that follows another comes at once, however many there are. Only a
/// debug build reads these settings.
fn pace() -> Pace {
    Pace {
        minute: crate::domain::test_setting("HERDR_SCRUM_TEST_MINUTE_MS", Pace::REAL.minute),
        least: crate::domain::test_setting(LIVE_MS, Pace::REAL.least),
        average: crate::domain::test_setting(LIVE_MS, Pace::REAL.average),
        wake: crate::domain::test_setting(LIVE_MS, Pace::REAL.wake),
        ..Pace::REAL
    }
}

const LIVE_MS: &str = "HERDR_SCRUM_TEST_LIVE_MS";

fn keep_connected(
    store: &mut Store,
    pace: Pace,
    mut step: impl FnMut(&mut Store) -> anyhow::Result<Option<Duration>>,
    mut has_news: impl FnMut(&Store) -> bool,
    is_replaced: impl Fn() -> bool,
    say: impl FnMut(&str),
) -> anyhow::Result<End> {
    let database = store.path().map(Path::to_path_buf);
    let Some(database) = database.filter(|database| hub::is_connected(database)) else {
        return Ok(End::NotConnected);
    };
    let Some(_alone) = hold(&database).context("lock the live connection")? else {
        return Ok(End::AlreadyRuns);
    };
    let mut keeper = Keeper::new(database, pace, say);
    loop {
        if is_replaced() {
            return Ok(End::Replaced);
        }
        if !keeper.look(store) {
            forget(store);
            return Ok(End::Disconnected);
        }
        if has_news(store) {
            keeper.due = keeper.due.min(keeper.free);
        }
        keeper.save();
        let is_due = keeper.listen()?;
        // Before the step, which takes a while if the Hub is slow.
        keeper.save();
        if is_due {
            keeper.finish_step(step(store));
        }
    }
}

/// What the process has in mind between two steps.
struct Keeper<Say> {
    database: PathBuf,
    pace: Pace,
    record: Record,
    /// The record as it is in the file.
    saved: Option<Record>,
    log: Log<Say>,
    /// Those that were used last.
    credentials: Option<Credentials>,
    /// `None` while only the human can help.
    listener: Option<Listener>,
    stopped: Option<HubStop>,
    /// The event stream waits longer and longer after a refusal that will not get better
    /// by itself.
    stream_refused: bool,
    /// When the next step is due, and when it may be at the earliest.
    due: Instant,
    free: Instant,
    allowance: Allowance,
}

const STREAM: &str = "not connected to the hub";
const STEP: &str = "hub";
const STOPPED: &str = "stopped";
const DATABASE: &str = "database";
const FILE: &str = "cannot write hub-connection.json";

impl<Say: FnMut(&str)> Keeper<Say> {
    fn new(database: PathBuf, pace: Pace, say: Say) -> Self {
        let mut record = Record::load(&database);
        // Whatever was connected has ended without saying so.
        record.set_connected(false);
        Self {
            database,
            pace,
            record,
            saved: None,
            log: Log {
                say,
                last: HashMap::new(),
            },
            credentials: None,
            listener: None,
            stopped: None,
            stream_refused: false,
            due: Instant::now(),
            free: Instant::now(),
            allowance: Allowance {
                settled: Instant::now(),
            },
        }
    }

    /// Connect as it is wanted now. `false` if this computer is not to be connected at all.
    fn look(&mut self, store: &mut Store) -> bool {
        match Standing::of(store) {
            Ok(Standing::NotConnected) => return false,
            Ok(Standing::Stopped(stop)) => {
                if self.stopped.as_ref() != Some(&stop) {
                    self.listener = None;
                    self.stream_refused = false;
                    let reason = HubError::from(stop.clone()).to_string();
                    self.stopped = Some(stop);
                    self.log.problem(STOPPED, &reason);
                    self.record.set_connected(false);
                    self.record.set_problem(reason);
                }
            }
            Ok(Standing::Connected(credentials)) => {
                self.stopped = None;
                self.log.is_over(STOPPED);
                self.log.is_over(DATABASE);
                self.connect(credentials);
            }
            // Such as a database that is busy. What was so before goes on.
            Err(error) => self.log.problem(DATABASE, &format!("{error:#}")),
        }
        true
    }

    fn connect(&mut self, credentials: Credentials) {
        let is_new = self.credentials.as_ref() != Some(&credentials);
        if self.listener.is_some() && !is_new {
            return;
        }
        if is_new && self.credentials.is_some() {
            // What was wrong with the token before says nothing about this one.
            self.record = Record::default();
            self.record.set_connected(false);
        }
        let stream = self.pace.stream;
        let listener = Listener::start(&credentials.url, &credentials.token, stream);
        self.listener = Some(listener);
        self.stream_refused = false;
        self.credentials = Some(credentials);
        // It begins with a step as soon as it is connected.
        self.due = Instant::now() + self.pace.minute;
    }

    /// Listen until something happens, but not for long. Returns whether the step is due.
    fn listen(&mut self) -> Result<bool, ListenerEnded> {
        let Some(listener) = &self.listener else {
            // Whoever calls `wake` now gets the step once this goes on.
            thread::sleep(self.pace.look);
            return Ok(false);
        };
        let until = Instant::now() + self.pace.look;
        loop {
            let limit = self
                .due
                .min(until)
                .saturating_duration_since(Instant::now());
            let mut next = listener.wait(limit.min(self.pace.wake))?;
            let is_quiet = next.is_none();
            while let Some(signal) = next {
                match signal {
                    Signal::Connected => {
                        self.record.set_connected(true);
                        self.stream_refused = false;
                        self.log.is_over(STREAM);
                        (self.log.say)("connected to the hub");
                        self.due = self.due.min(self.free);
                    }
                    Signal::News => self.due = self.due.min(self.free),
                    Signal::Lost(error) => {
                        if error.stop().is_some() {
                            // The step finds out as well, and knows what is to be done.
                            self.due = self.due.min(self.free);
                        }
                        self.stream_refused = !error.is_temporary();
                        let error = error.to_string();
                        self.log.problem(STREAM, &error);
                        self.record.set_connected(false);
                        self.record.set_problem(error);
                    }
                }
                // What has come meanwhile leads to the same step.
                next = listener.wait(Duration::ZERO)?;
            }
            // Always before a step, never after it: whoever calls while it is under way may
            // have something that it has missed.
            if fs::remove_file(wake_path(&self.database)).is_ok() {
                self.due = self.due.min(self.free);
                if self.stream_refused {
                    // Whoever asked has just found the Hub answering; waiting for the next
                    // long pause would be needless.
                    listener.retry_now();
                }
            }
            let now = Instant::now();
            if self.due <= now {
                return Ok(true);
            }
            if !is_quiet || until <= now {
                return Ok(false);
            }
        }
    }

    /// Plan the next step after this one, which is `Ok` with how soon that has to be.
    fn finish_step(&mut self, done: anyhow::Result<Option<Duration>>) {
        let now = Instant::now();
        let minute = self.pace.minute;
        self.free = self.allowance.after_step(now, &self.pace);
        self.due = now + minute;
        match done {
            Ok(soon) => {
                if let Some(soon) = soon {
                    self.due = (now + soon.min(minute)).max(self.free);
                }
                self.record.stepped_at = Some(self::now());
                self.log.is_over(STEP);
            }
            Err(error) => {
                let error = format!("{error:#}");
                self.log.problem(STEP, &error);
                self.record.set_problem(error);
            }
        }
    }

    fn save(&mut self) {
        if self.saved.as_ref() == Some(&self.record) {
            return;
        }
        match self.record.save(&self.database) {
            Ok(()) => self.log.is_over(FILE),
            Err(error) => self.log.problem(FILE, &error.to_string()),
        }
        // If that failed, the next change is another chance.
        self.saved = Some(self.record.clone());
    }
}

/// Says what goes wrong once, and again only after it was something else or was over.
struct Log<Say> {
    say: Say,
    last: HashMap<&'static str, String>,
}

impl<Say: FnMut(&str)> Log<Say> {
    fn problem(&mut self, of: &'static str, problem: &str) {
        if self.last.get(of).map(String::as_str) != Some(problem) {
            (self.say)(&format!("{of}: {problem}"));
            self.last.insert(of, problem.to_string());
        }
    }

    fn is_over(&mut self, of: &'static str) {
        self.last.remove(of);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Receiver, channel};
    use std::thread::Scope;

    use serde_json::json;

    use crate::domain::{HubLink, HubStop};
    use crate::process;
    use crate::test_hub::{Fault, STREAM, TestHub};

    /// More than any machine needs. It is only the limit of a wait for something that has to
    /// happen: a busy machine can take long, and a program that does nothing fails instead of
    /// waiting forever.
    const LONG: Duration = Duration::from_secs(60);

    /// Fast, except for what is not to happen in a test. Its own minute step is an hour away,
    /// so only events, asks and wakes bring a step about; a test never waits for the minute.
    const PACE: Pace = Pace {
        minute: Duration::from_secs(3600),
        least: Duration::from_millis(5),
        average: Duration::from_millis(5),
        look: Duration::from_millis(20),
        wake: Duration::from_millis(5),
        stream: StreamPace {
            answer: LONG,
            silence: LONG,
            first_pause: Duration::from_millis(5),
            longest_pause: Duration::from_millis(20),
            permanent_first_pause: Duration::from_secs(30),
            permanent_longest_pause: Duration::from_secs(60),
        },
    };

    /// A computer that is connected to a stand-in for the Hub.
    struct Computer {
        dir: tempfile::TempDir,
        hub: TestHub,
        is_replaced: AtomicBool,
    }

    /// The process, as a thread.
    struct Running<'scope> {
        end: Option<thread::ScopedJoinHandle<'scope, End>>,
        /// Gets a message after each step.
        steps: Receiver<()>,
        stop: &'scope AtomicBool,
    }

    impl Drop for Running<'_> {
        fn drop(&mut self) {
            // The test would wait for it, and never say what is wrong.
            if thread::panicking() {
                self.stop.store(true, Ordering::Relaxed);
            }
        }
    }

    impl Running<'_> {
        #[track_caller]
        fn wait_for_a_step(&self) {
            self.steps.recv_timeout(LONG).expect("a step");
        }

        fn end(mut self) -> End {
            let end = self.end.take().expect("it was not asked before");
            end.join().expect("no panic")
        }
    }

    impl Computer {
        fn new() -> Self {
            let computer = Self {
                dir: tempfile::tempdir().expect("tempdir"),
                hub: TestHub::start(),
                is_replaced: AtomicBool::new(false),
            };
            computer.connect("mac");
            computer
        }

        fn connect(&self, name: &str) {
            hub::connect(&mut self.store(), &self.hub.first_code(name)).expect("connect");
        }

        fn store(&self) -> Store {
            Store::open(&self.dir.path().join("scrum.db")).expect("store")
        }

        fn link(&self) -> HubLink {
            self.store().hub().expect("hub").expect("a connection")
        }

        fn live(&self) -> LiveStatus {
            status(&self.store())
        }

        fn problem(&self) -> String {
            let problem = self.live().last_problem;
            problem.map(|(_, problem)| problem).unwrap_or_default()
        }

        #[track_caller]
        fn wait_until(&self, what: &str, mut is_so: impl FnMut() -> bool) {
            let begun = Instant::now();
            while !is_so() {
                // LONG only keeps a wait for something that never comes from hanging the test.
                assert!(begun.elapsed() < LONG, "not {what}: {:?}", self.live());
                thread::sleep(Duration::from_millis(5));
            }
        }

        /// Run the process with this step.
        fn run_with<'scope, 'env>(
            &'env self,
            scope: &'scope Scope<'scope, 'env>,
            pace: Pace,
            mut step: impl FnMut(&mut Store) -> anyhow::Result<Option<Duration>> + Send + 'scope,
        ) -> Running<'scope> {
            let (tell, steps) = channel();
            let end = scope.spawn(move || {
                let step = |store: &mut Store| {
                    let done = step(store);
                    let _ = tell.send(());
                    done
                };
                let is_replaced = || self.is_replaced.load(Ordering::Relaxed);
                keep_connected(
                    &mut self.store(),
                    pace,
                    step,
                    |_| false,
                    is_replaced,
                    |_| {},
                )
                .expect("run")
            });
            Running {
                end: Some(end),
                steps,
                stop: &self.is_replaced,
            }
        }

        /// Run it with the real step.
        fn run<'scope, 'env>(
            &'env self,
            scope: &'scope Scope<'scope, 'env>,
            pace: Pace,
        ) -> Running<'scope> {
            self.run_with(scope, pace, |store| {
                hub::check_in(store, &Config::default())
            })
        }

        fn stop(&self) {
            self.is_replaced.store(true, Ordering::Relaxed);
        }
    }

    /// What this computer has to do is done when it connects, after each event and every
    /// minute.
    #[test]
    fn a_step_follows_whatever_may_have_brought_something_new() {
        let mac = Computer::new();
        thread::scope(|scope| {
            let running = mac.run(scope, PACE);
            running.wait_for_a_step();
            assert_eq!(mac.live().state, LiveState::Connected);

            hub::invite(&mut mac.store(), "mini").expect("invite");
            let online = |name: &str| mac.link().machine(name).is_some_and(|it| it.online);
            assert!(!online("mini"));
            mac.hub.last_seen("mini", SignedDuration::ZERO);
            mac.wait_until("mini online", || online("mini"));
            mac.hub.last_seen("mini", SignedDuration::from_mins(3));
            mac.wait_until("mini offline", || !online("mini"));

            // Whatever came in between has to be asked for.
            while running.steps.try_recv().is_ok() {}
            mac.hub.close_streams();
            running.wait_for_a_step();
            mac.stop();
            assert_eq!(running.end(), End::Replaced);
        });

        let mac = Computer::new();
        mac.hub.fail_streams(Some(Fault::Text(404, "")));
        thread::scope(|scope| {
            let minute = Duration::from_millis(50);
            let mut last: Option<Instant> = None;
            let running = mac.run_with(scope, Pace { minute, ..PACE }, move |store| {
                let now = Instant::now();
                let last = last.replace(now);
                assert!(last.is_none_or(|last| now - last >= minute), "too early");
                hub::check_in(store, &Config::default())
            });
            for _ in 0..3 {
                running.wait_for_a_step();
            }
            mac.wait_until("refused", || mac.problem().contains("HTTP 404"));
            assert_eq!(mac.live().state, LiveState::Disconnected);
            assert_eq!(
                mac.hub.times(STREAM).len(),
                1,
                "the stream is not tried again"
            );
            mac.stop();
        });
    }

    #[test]
    fn a_step_can_ask_for_the_next_one() {
        let mac = Computer::new();
        thread::scope(|scope| {
            let soon = Duration::from_millis(100);
            let mut times = Vec::new();
            let (tell, all) = channel();
            let _running = mac.run_with(scope, PACE, move |_| {
                times.push(Instant::now());
                if times.len() < 4 {
                    return Ok(Some(soon));
                }
                tell.send(times.clone()).expect("tell");
                Ok(None)
            });
            // LONG only keeps steps that never come from hanging the test; the times decide.
            let times = all.recv_timeout(LONG).expect("the asked-for steps");
            for pair in times.windows(2) {
                // A lower bound: a busy machine only makes the gap longer.
                assert!(pair[1] - pair[0] >= soon);
            }
            mac.stop();
        });
    }

    #[test]
    fn many_events_do_not_lead_to_as_many_steps() {
        let mac = Computer::new();
        thread::scope(|scope| {
            let least = Duration::from_millis(300);
            let running = mac.run_with(scope, Pace { least, ..PACE }, |_| Ok(None));
            running.wait_for_a_step();
            for _ in 0..50 {
                mac.hub.send(&json!({"type": "message"}));
            }
            running.wait_for_a_step();
            // One for all of them, or two if the first came in between. Waiting for a step
            // that should not come is only to see its absence; a busy machine makes steps
            // later, never more.
            let until = Instant::now() + least / 2;
            let mut more = 0;
            while Instant::now() < until {
                let left = until.saturating_duration_since(Instant::now());
                match running.steps.recv_timeout(left) {
                    Ok(()) => more += 1,
                    Err(_) => break,
                }
            }
            more += running.steps.try_iter().count();
            assert!(more <= 1, "{more} steps");
            mac.stop();
        });
    }

    /// What is asked for and answered needs a few steps in a row, and none of them waits for
    /// the average. After that, one that is due does.
    #[test]
    fn a_few_steps_follow_each_other_at_once_after_a_quiet_time() {
        let mac = Computer::new();
        let store = mac.store();
        thread::scope(|scope| {
            // Whoever waits for the average waits for an hour here.
            let average = Duration::from_secs(3600);
            let running = mac.run_with(scope, Pace { average, ..PACE }, |_| Ok(None));
            running.wait_for_a_step();
            for _ in 1..AT_ONCE {
                wake(&store);
                running.wait_for_a_step();
            }
            wake(&store);
            // Only to see its absence; a busy machine makes steps later, never more.
            let more = running.steps.recv_timeout(Duration::from_millis(200));
            assert!(more.is_err(), "one more than can be owed");
            mac.stop();
        });
    }

    /// The Hub counts the calls of a Machine in a minute, whatever happened before.
    #[test]
    fn no_minute_has_more_than_sixty_steps_however_many_events_come() {
        let pace = Pace::REAL;
        let begun = Instant::now();
        let mut allowance = Allowance { settled: begun };
        let mut times = Vec::new();
        let mut now = begun;
        // Each step follows as soon as it may and takes no time at all, except after a rest.
        for rest in [0, 2, 5, 60, 300] {
            now += Duration::from_secs(rest);
            for _ in 0..200 {
                times.push(now);
                now = allowance.after_step(now, &pace);
            }
        }
        for (index, from) in times.iter().enumerate() {
            let until = *from + pace.minute;
            let steps = times[index..].iter().take_while(|at| **at <= until);
            assert!(steps.count() <= 60, "from step {index}");
        }
        for first in [0, 600, 800] {
            let few = &times[first..][..AT_ONCE as usize];
            assert!(few.windows(2).all(|pair| pair[1] - pair[0] == pace.least));
        }
        // It does not fall behind either.
        assert_eq!(times[199] - times[198], pace.average);
    }

    /// Calls [`wake`] in the process that the test below starts, and does nothing otherwise.
    #[test]
    fn wake_as_another_process() {
        if let Some(database) = std::env::var_os("HERDR_SCRUM_TEST_WAKE") {
            wake(&Store::open(Path::new(&database)).expect("store"));
        }
    }

    #[test]
    fn another_process_can_wake_it_and_no_board_loads_again() {
        let mac = Computer::new();
        let board = mac.store();
        thread::scope(|scope| {
            // The own minute step of PACE is an hour away, so only what the other process
            // wrote can bring the next step; `wait_for_a_step` only keeps a broken wake from
            // hanging the test.
            let running = mac.run(scope, PACE);
            running.wait_for_a_step();
            let version = board.data_version().expect("version");
            let output = process::output(
                Command::new(std::env::current_exe().expect("this test binary"))
                    .arg("--exact")
                    .arg("service::live_connection::tests::wake_as_another_process")
                    .env("HERDR_SCRUM_TEST_WAKE", board.path().expect("a path")),
            );
            assert!(output.expect("run it").status.success());
            running.wait_for_a_step();
            assert_eq!(board.data_version().expect("version"), version);
            mac.stop();
        });
    }

    #[test]
    fn many_calls_lead_to_one_step_and_none_is_missed() {
        let mac = Computer::new();
        let store = mac.store();
        let wake_often = || (0..50).for_each(|_| wake(&store));
        thread::scope(|scope| {
            let least = Duration::from_secs(1);
            let (tell, steps) = channel();
            let (go_on, may_end) = channel();
            let _running = mac.run_with(scope, Pace { least, ..PACE }, move |_| {
                tell.send(()).expect("tell");
                may_end.recv_timeout(LONG).expect("the test goes on");
                Ok(None)
            });
            let wait_for_a_step = || steps.recv_timeout(LONG).expect("a step");
            let end_step = || go_on.send(()).expect("it waits");

            wait_for_a_step();
            let version = store.data_version().expect("version");
            // Calls while a step is running have to be remembered.
            wake_often();
            end_step();
            wait_for_a_step();
            // The same in the next step; neither may be missed.
            wake_often();
            end_step();
            wait_for_a_step();
            end_step();
            // No call came during the last step, so nobody has asked again. Waiting is the
            // only way to see the absence, and a busy machine only makes steps later.
            let more = steps.recv_timeout(least * 3 / 2);
            assert!(more.is_err(), "nobody has called again");
            assert_eq!(store.data_version().expect("version"), version);
            mac.stop();
        });
    }

    #[test]
    fn nothing_happens_if_there_is_nobody_to_wake() {
        wake(&Store::open_in_memory().expect("store"));

        let mac = Computer::new();
        let store = mac.store();
        let nothing_happens = |when: &str| {
            let seen = || {
                let files = fs::read_dir(mac.dir.path()).expect("a directory");
                let mut files: Vec<_> = files.map(|file| file.expect("a file").path()).collect();
                files.sort();
                (files, mac.hub.requests())
            };
            let before = seen();
            wake(&store);
            assert_eq!(seen(), before, "{when}");
        };
        nothing_happens("it has never run");
        thread::scope(|scope| {
            let running = mac.run(scope, PACE);
            running.wait_for_a_step();
            mac.stop();
            running.end();
        });
        nothing_happens("it has ended");
        hub::disconnect(&mut mac.store(), &Config::default()).expect("disconnect");
        nothing_happens("there is no connection");
    }

    #[test]
    fn it_stops_when_only_the_human_can_help_and_goes_on_after_that() {
        let mac = Computer::new();
        thread::scope(|scope| {
            let running = mac.run(scope, PACE);
            running.wait_for_a_step();

            for (code, status, says) in [
                ("MACHINE_REVOKED", 401, "hub connect CODE"),
                ("PROTOCOL_UNSUPPORTED", 400, "does not speak version 1"),
                (
                    "UNAUTHORIZED",
                    401,
                    "check the address in the connection code",
                ),
            ] {
                mac.wait_until("connected", || mac.live().state == LiveState::Connected);
                mac.hub.fail(Some(Fault::Error {
                    code: code.to_string(),
                    status,
                    data: json!({"min":1,"max":1}),
                }));
                mac.hub.close_streams();
                mac.wait_until("stopped", || {
                    mac.link().stopped.is_some() && mac.problem().contains(says)
                });
                assert_eq!(mac.live().state, LiveState::Disconnected);
                let asked = mac.hub.requests().len();
                wake(&mac.store());
                thread::sleep(PACE.look * 15);
                // It was looking for the stream once more, perhaps, and that arrives late.
                let more = mac.hub.requests().split_off(asked);
                assert!(more.is_empty() || more == [STREAM], "{code}: {more:?}");

                mac.hub.fail(None);
                hub::status(&mut mac.store()).expect("status");
            }
            mac.wait_until("connected", || mac.live().state == LiveState::Connected);

            // The old token is revoked, which is of no interest with the new one.
            mac.connect("mac-2");
            mac.wait_until("connected as another machine", || {
                mac.live().state == LiveState::Connected && mac.problem().is_empty()
            });
            assert_eq!(mac.link().stopped, None);
            assert_eq!(mac.hub.streams(), 1);

            hub::disconnect(&mut mac.store(), &Config::default()).expect("disconnect");
            assert_eq!(running.end(), End::Disconnected);
        });
        assert_eq!(mac.live().state, LiveState::Off);
        for path in [Record::path, wake_path] {
            assert!(!path(&mac.dir.path().join("scrum.db")).exists());
        }
        let mut store = mac.store();
        let ended = keep_connected(&mut store, PACE, |_| Ok(None), |_| false, || false, |_| {});
        assert_eq!(ended.expect("run"), End::NotConnected);
    }

    /// A refusal that concerns only the event stream does not stop the connection, and the
    /// stream comes back by itself once it works again.
    #[test]
    fn the_event_stream_comes_back_by_itself_when_only_it_is_refused() {
        let mac = Computer::new();
        thread::scope(|scope| {
            let mut pace = PACE;
            pace.stream.permanent_first_pause = Duration::from_millis(20);
            pace.stream.permanent_longest_pause = Duration::from_millis(80);
            let running = mac.run(scope, pace);
            running.wait_for_a_step();
            assert_eq!(mac.live().state, LiveState::Connected);

            mac.hub.fail_streams(Some(Fault::Text(404, "")));
            mac.hub.close_streams();
            mac.wait_until("refused", || mac.problem().contains("HTTP 404"));
            assert_eq!(mac.live().state, LiveState::Disconnected);
            assert_eq!(mac.link().stopped, None, "the rest of the hub works");

            mac.wait_until("tried again", || mac.hub.times(STREAM).len() >= 2);
            mac.hub.fail_streams(None);
            mac.wait_until("connected again", || {
                mac.live().state == LiveState::Connected && mac.hub.streams() == 1
            });
            mac.stop();
            assert_eq!(running.end(), End::Replaced);
        });
    }

    /// The event stream waits long after a refusal that will not get better by itself;
    /// `hub status` has just found the Hub answering and makes it try again at once.
    #[test]
    fn hub_status_makes_it_try_the_event_stream_again_at_once() {
        let mac = Computer::new();
        thread::scope(|scope| {
            let running = mac.run(scope, PACE);
            running.wait_for_a_step();
            assert_eq!(mac.live().state, LiveState::Connected);

            mac.hub.fail_streams(Some(Fault::Text(404, "")));
            mac.hub.close_streams();
            mac.wait_until("refused", || mac.problem().contains("HTTP 404"));
            assert_eq!(mac.live().state, LiveState::Disconnected);
            // With PACE the next attempt is half a minute away.
            mac.hub.fail_streams(None);
            let asked = mac.hub.times(STREAM).len();
            let shown = hub::status(&mut mac.store())
                .expect("status")
                .expect("a connection");
            assert!(shown.problem.is_none(), "{:?}", shown.problem);
            mac.wait_until("connected again", || {
                mac.live().state == LiveState::Connected && mac.hub.streams() == 1
            });
            assert!(
                mac.hub.times(STREAM).len() > asked,
                "it tried the stream again"
            );
            mac.stop();
            assert_eq!(running.end(), End::Replaced);
        });
    }

    #[test]
    fn a_new_build_tries_again_after_an_unusable_stop() {
        let mac = Computer::new();
        thread::scope(|scope| {
            let running = mac.run(scope, PACE);
            running.wait_for_a_step();
            mac.hub.fail(Some(Fault::Text(200, "<html>")));
            mac.hub.close_streams();
            mac.wait_until("stopped", || {
                mac.link().stopped.is_some() && mac.problem().contains("not a hub")
            });
            assert_eq!(mac.live().state, LiveState::Disconnected);
            let asked = mac.hub.requests().len();
            mac.hub.fail(None);
            thread::sleep(PACE.look * 15);
            assert_eq!(mac.hub.requests().len(), asked, "the same build waits");

            // Another build compares its version with the one that stopped.
            let mut store = mac.store();
            let link = store.hub().expect("hub").expect("a link");
            let stop = HubStop::Unusable {
                reason: "the hub refused".to_string(),
            };
            store
                .stop_hub(&link.machine_id, &stop, "0.3.0")
                .expect("stop");
            mac.wait_until("connected again", || {
                mac.link().stopped.is_none() && mac.live().state == LiveState::Connected
            });
            assert!(mac.hub.requests().len() > asked, "it tried once more");
            mac.stop();
        });
    }

    #[test]
    fn there_is_only_one_and_the_timer_leaves_the_step_to_it() {
        let mac = Computer::new();
        let timer = || check_in_unless_done(&mut mac.store(), Some(&Config::default()));
        let steps = || mac.hub.times("machines.checkIn").len();
        let before = steps();
        timer().expect("a step");
        assert_eq!(steps(), before + 1, "nobody else does it");

        thread::scope(|scope| {
            let running = mac.run(scope, PACE);
            running.wait_for_a_step();
            let done =
                |store: &Store| Record::load(store.path().expect("a path")).has_just_stepped();
            mac.wait_until("recorded", || done(&mac.store()));
            for _ in 0..20 {
                // Looking whether it runs must not be in its way.
                assert!(runs(&mac.dir.path().join("scrum.db")));
            }
            assert_eq!(mac.run(scope, PACE).end(), End::AlreadyRuns);
            let before = steps();
            timer().expect("nothing to do");
            assert_eq!(steps(), before);
            assert_eq!(mac.hub.times(STREAM).len(), 1);
            mac.stop();
            running.end();
        });
        // Although the last step was only just now.
        let before = steps();
        timer().expect("a step");
        assert_eq!(steps(), before + 1);
    }

    /// One that hangs or cannot reach the Hub is no reason to be taken for Offline.
    #[test]
    fn only_a_recent_step_counts() {
        let ago = |seconds: i64| Record {
            stepped_at: Some((Timestamp::now() - SignedDuration::from_secs(seconds)).to_string()),
            ..Record::default()
        };
        assert!(ago(1).has_just_stepped());
        assert!(ago(70).has_just_stepped());
        assert!(!ago(80).has_just_stepped());
        assert!(!ago(-3600).has_just_stepped(), "the clock was set back");
        assert!(!Record::default().has_just_stepped());
    }

    #[test]
    fn it_says_since_when_it_is_not_connected() {
        let mac = Computer::new();
        let database = mac.dir.path().join("scrum.db");
        let long_ago = "2026-12-28T12:00:00Z";
        let mut record = Record {
            connected: true,
            since: Some(long_ago.to_string()),
            ..Record::default()
        };
        // The process before was killed: nobody knows when, only that it was.
        record.save(&database).expect("save");
        assert_eq!(mac.live().state, LiveState::Off);
        let keeper = Keeper::new(database.clone(), PACE, |_: &str| {});
        assert_ne!(keeper.record.since, record.since);

        record.connected = false;
        record.save(&database).expect("save");
        let mut keeper = Keeper::new(database.clone(), PACE, |_: &str| {});
        keeper.finish_step(Err(anyhow::anyhow!("no network")));
        keeper.save();
        let _runs = hold(&database).expect("lock").expect("alone");
        let status = mac.live();
        assert_eq!(status.state, LiveState::Disconnected);
        assert_eq!(status.since, long_ago.parse().ok(), "it goes on");
        assert_eq!(mac.problem(), "no network");
    }

    #[test]
    fn the_log_has_each_problem_once() {
        let mut said = Vec::new();
        let mut log = Log {
            say: |text: &str| said.push(text.to_string()),
            last: HashMap::new(),
        };
        for problem in ["down", "down", "slow", "down"] {
            log.problem(STEP, problem);
        }
        log.problem(DATABASE, "down");
        log.is_over(STEP);
        log.problem(STEP, "down");
        log.problem(DATABASE, "down");
        assert_eq!(
            said,
            [
                "hub: down",
                "hub: slow",
                "hub: down",
                "database: down",
                "hub: down"
            ]
        );
    }
}
