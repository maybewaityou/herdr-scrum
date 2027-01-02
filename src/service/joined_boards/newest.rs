//! What a command does before it reads the boards of other Machines: it gets their newest
//! copies, and finds out whether these have everything.
//!
//! A Main Machine only looks after its copies while somebody asks for them. Every two seconds or
//! so, it then hands over a new one, or confirms that the last one is still the newest. The Hub
//! says as of when that is. If it is not before the first question of a command, then nothing is
//! missing that was there when the command began, see [`Answers`].
//!
//! A Main Machine or a Hub from before that says nothing of the kind. Then the copy is taken for the
//! newest if this computer has been asking for a while, see [`Asked`].

use std::thread;
use std::time::{Duration, Instant};

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use super::{CopyTrouble, Failed, Files, Head, fetch, write};
use crate::domain::facilitator::format_age;
use crate::domain::{HubLink, JoinedBoard, Machine};
use crate::hub::{Hub, HubError, OfferedCopy, Secret};
use crate::service::hub::{self, Standing, lock_step, record_stop, refresh};
use crate::service::live_connection::{self, LiveState};
use crate::store::Store;

/// How long a command takes for all this at most, whatever the network is like.
const LIMIT: Duration = Duration::from_secs(3);

/// How often to look for a new copy meanwhile.
const POLL: Duration = Duration::from_millis(250);

/// How often to look for a new copy in this build. Tests of a debug build can look more often
/// with `HERDR_SCRUM_TEST_POLL_MS`, so that a command gets the copy it waits for sooner; a release
/// build ignores the setting.
fn poll() -> Duration {
    crate::domain::test_setting("HERDR_SCRUM_TEST_POLL_MS", POLL)
}

/// After the last question of a computer, the Hub has the Main Machine go on with new copies for
/// this long.
const WANTED_FOR: SignedDuration = SignedDuration::from_secs(150);

/// If there is no new copy this long after the first question, an old Main Machine has nothing
/// new. It needs a second or two for a copy.
const ENOUGH: SignedDuration = SignedDuration::from_secs(3);

/// The same if the time of the command is up before that, because the network is slow.
const JUST_ENOUGH: SignedDuration = SignedDuration::from_secs(2);

/// While copies are wanted, a Main Machine with a Live Connection talks to the Hub every two
/// seconds, unless it is busy. An old Hub does not say who has one, but whoever has been silent
/// for longer probably only does so once a minute.
const SILENT: SignedDuration = SignedDuration::from_secs(10);

/// Why the copy here may not have everything that is on the Main Machine.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CopyDoubt {
    #[error(transparent)]
    Trouble(#[from] CopyTrouble),

    #[error(transparent)]
    Hub(#[from] HubError),

    #[error("{machine} has been offline for {}", format_age(*.lasted))]
    MainIsOffline {
        machine: String,
        lasted: SignedDuration,
    },

    #[error(
        "the hub last heard from {machine} {} ago; without a live connection there, changes take \
         up to a minute (`herdr-scrum watch install` on {machine} starts one)",
        format_age(*.lasted)
    )]
    MainIsSilent {
        machine: String,
        lasted: SignedDuration,
    },

    /// It is connected, but has not looked since the command began.
    #[error(
        "{machine} has not said in time whether anything has changed there, and may be busy; run \
         the command again in a few seconds"
    )]
    MainHasNotAnswered { machine: String },

    #[error(
        "a new copy takes longer than a command waits for it; run the command again in a few \
         seconds"
    )]
    NotInTime,

    #[error(
        "this computer is still busy with other news from the hub; run the command again in a \
         few seconds"
    )]
    Busy,

    /// Such as a disk that is full.
    #[error("{0}")]
    Other(String),
}

impl From<anyhow::Error> for CopyDoubt {
    fn from(error: anyhow::Error) -> Self {
        match error.downcast_ref::<HubError>() {
            Some(error) => Self::Hub(error.clone()),
            None => Self::Other(format!("{error:#}")),
        }
    }
}

type Verdict = Result<(), CopyDoubt>;

/// What the Hub has said to one command about the copy of a board. Its times are by its own clock,
/// so they are only compared with each other.
#[derive(Debug, Default)]
pub(super) struct Answers {
    /// What was on the board before this is enough. `None` for all of it from before the command.
    until: Option<Timestamp>,
    /// When it got the first question that it had a copy for.
    first_asked_at: Option<Timestamp>,
    /// The copy in its last answer.
    file: Option<String>,
    /// All that was on the board before this is in that copy. `None` if the Hub does not know it.
    as_of: Option<Timestamp>,
}

impl Answers {
    fn add(&mut self, offered: Option<&OfferedCopy>) {
        let asked_at = offered.and_then(|offered| offered.asked_at);
        self.first_asked_at = self.first_asked_at.or(asked_at);
        self.file = offered.map(|offered| offered.file.clone());
        self.as_of = offered.and_then(|offered| offered.as_of);
    }

    /// Whether the last copy has all that is wanted. The Main Machine may have looked long before
    /// the command began, and has said nothing then about what came after.
    fn has_everything(&self) -> bool {
        self.until
            .or(self.first_asked_at)
            .zip(self.as_of)
            .is_some_and(|(asked_at, as_of)| as_of >= asked_at)
    }
}

/// Since when this computer asks for the copies of a board without a longer pause, both for the
/// open board and for commands. Every answer of the Hub is recorded, so that commands that run
/// at the same time or one after the other know what the others have begun.
///
/// The times are in milliseconds since 1970.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Asked {
    /// When the Hub had surely got the first question.
    since: i64,
    /// Right before the last question.
    last: i64,
    /// The copy that the Hub had at first. Another one was made since then.
    first: Option<String>,
    /// The one that it had last.
    latest: Option<String>,
    /// Whether it said as of when that was the newest. Then this says nothing about it any more.
    #[serde(default)]
    is_dated: bool,
}

impl Asked {
    /// What is known after another question, which went out at `begun`.
    fn after(
        before: Option<Self>,
        begun: Timestamp,
        answered: Timestamp,
        offered: Option<String>,
    ) -> Self {
        let last = begun.as_millisecond();
        match before.filter(|before| before.is_wanted(answered)) {
            Some(before) => Self {
                last,
                latest: offered,
                ..before
            },
            None => Self {
                since: answered.as_millisecond(),
                last,
                first: offered.clone(),
                latest: offered,
                is_dated: false,
            },
        }
    }

    /// Whether the Main Machine still goes on with new copies because of that.
    fn is_wanted(&self, now: Timestamp) -> bool {
        let pause = SignedDuration::from_millis(now.as_millisecond() - self.last);
        // The clock may have been set back since.
        (SignedDuration::ZERO..=WANTED_FOR).contains(&pause)
    }

    fn lasted(&self, now: Timestamp) -> SignedDuration {
        SignedDuration::from_millis(now.as_millisecond() - self.since)
    }

    fn has_new_copy(&self) -> bool {
        self.first != self.latest
    }

    /// Whether the Main Machine has had the time to send what is new.
    fn is_enough(&self, now: Timestamp) -> bool {
        self.has_new_copy() || self.lasted(now) >= ENOUGH
    }

    /// Why the last copy may not have everything, according to `machines` as the Hub has just
    /// listed them. If `is_dated`, the Main Machine would have said so if it did. Otherwise that is
    /// concluded from how long this computer has asked.
    fn verdict(
        &self,
        joined: &JoinedBoard,
        machines: &[Machine],
        me: &str,
        now: Timestamp,
        is_dated: bool,
    ) -> Verdict {
        let seen = |id: &str| {
            let machine = machines.iter().find(|machine| machine.id == id)?;
            Some((machine, machine.last_seen_at?))
        };
        // This computer has just asked, so its time is what the clock of the Hub says.
        let (Some((main, heard_at)), Some((_, now_there))) =
            (seen(&joined.main_machine_id), seen(me))
        else {
            return Err(CopyTrouble::NotJoined.into());
        };
        let lasted = now_there.duration_since(heard_at).max(SignedDuration::ZERO);
        let machine = main.name.clone();
        if !main.online {
            return Err(CopyDoubt::MainIsOffline { machine, lasted });
        }
        // It has to have learned that a copy is wanted.
        let has_heard = self.has_new_copy() || lasted <= self.lasted(now);
        if is_dated || lasted > SILENT || !has_heard {
            return Err(match main.is_live {
                Some(true) => CopyDoubt::MainHasNotAnswered { machine },
                _ => CopyDoubt::MainIsSilent { machine, lasted },
            });
        }
        if self.latest.is_none() || !(self.has_new_copy() || self.lasted(now) >= JUST_ENOUGH) {
            return Err(CopyDoubt::NotInTime);
        }
        Ok(())
    }
}

impl Files {
    fn asked(&self) -> Option<Asked> {
        let text = std::fs::read_to_string(&self.asked).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Ask the Hub which copy it has now, and take that down, also in `answers`. This has the Main
    /// Machine send new ones for a while.
    pub(super) fn ask(
        &self,
        hub: &Hub,
        joined: &JoinedBoard,
        answers: &mut Answers,
    ) -> Result<Option<OfferedCopy>, HubError> {
        let begun = Timestamp::now();
        let offered = hub.copy(&joined.hub_id)?;
        answers.add(offered.as_ref());
        let asked = Asked {
            is_dated: answers.as_of.is_some(),
            ..Asked::after(self.asked(), begun, Timestamp::now(), answers.file.clone())
        };
        if let Ok(contents) = serde_json::to_vec(&asked) {
            // At worst, commands wait for a copy that does not come.
            let _ = write(&self.asked, &contents);
        }
        Ok(offered)
    }

    /// Whether the copy here is this one, if there is any.
    fn has(&self, latest: Option<&str>) -> bool {
        let here = || Head::of_file(&self.copy).map(|here| here.file);
        latest.is_none() || here().as_deref() == latest
    }

    /// The verdict without a question, if the Live Connection gets every new copy at once because
    /// the board is open. `None` if it does not, or if that is not certain. It is not if the Main
    /// Machine confirms its copies: only a question brings to light when it did so last.
    fn followed(&self, joined: &JoinedBoard, link: &HubLink) -> Option<Verdict> {
        let now = Timestamp::now();
        let asked = self.asked()?;
        let is_followed = self.is_open()
            && link.is_current(now)
            && asked.is_wanted(now)
            && asked.is_enough(now)
            && !asked.is_dated
            && asked.latest.is_some()
            && self.has(asked.latest.as_deref());
        if !is_followed {
            return None;
        }
        if let Some(trouble) = self.trouble() {
            return Some(Err(trouble.into()));
        }
        match asked.verdict(joined, &link.machines, &link.machine_id, now, false) {
            // The list of the Machines may be from before the board was opened. Until then, the
            // Main Machine had no reason to talk to the Hub more than once a minute.
            Err(CopyDoubt::MainIsSilent { .. }) => None,
            verdict => Some(verdict),
        }
    }
}

/// Get the newest copies of these boards, for a command that is about to read them. Returns for
/// each of them why it may not have everything, or `None` if it does.
///
/// This waits for a Main Machine that has to make a copy first, but for no more than three
/// seconds in total, and not at all if that is of no use.
pub fn get_newest(store: &mut Store, boards: &[JoinedBoard]) -> Vec<Option<CopyDoubt>> {
    get_within(LIMIT, store, boards, None)
}

/// The same for whoever only needs to know what was on the board `until` then, by the clock of the
/// Hub. This also finds that out with a Main Machine that looks for news only once a minute: then
/// nobody gets its newest copy for certain, but one that is late enough comes all the same.
pub(in crate::service) fn get_until(
    store: &mut Store,
    joined: &JoinedBoard,
    until: Timestamp,
) -> Option<CopyDoubt> {
    let board = std::slice::from_ref(joined);
    get_within(LIMIT, store, board, Some(until)).pop().flatten()
}

#[cfg(test)]
fn get_newest_within(
    limit: Duration,
    store: &mut Store,
    boards: &[JoinedBoard],
) -> Vec<Option<CopyDoubt>> {
    get_within(limit, store, boards, None)
}

fn get_within(
    limit: Duration,
    store: &mut Store,
    boards: &[JoinedBoard],
    until: Option<Timestamp>,
) -> Vec<Option<CopyDoubt>> {
    // Only a database in memory has no files, and that is never connected.
    let mut boards: Vec<Sought> = boards
        .iter()
        .filter_map(|joined| {
            let files = Files::of(store, joined.board_id)?;
            Some(Sought {
                joined,
                files,
                answers: Answers {
                    until,
                    ..Answers::default()
                },
                verdict: None,
            })
        })
        .collect();
    // What stands in the way of one stands in the way of all that are left.
    let all = seek(limit, store, &mut boards).err();
    let doubt = |board: Sought| match board.verdict {
        Some(verdict) => verdict.err(),
        None => all.clone(),
    };
    boards.into_iter().map(doubt).collect()
}

/// A board whose newest copy is wanted.
struct Sought<'a> {
    joined: &'a JoinedBoard,
    files: Files,
    answers: Answers,
    /// `None` as long as it is worth waiting.
    verdict: Option<Verdict>,
}

impl Sought<'_> {
    /// Get the copy that the Hub has now. An error is about the Hub or this computer, and so
    /// about all boards.
    fn fetch(&mut self, hub: &Hub, key: &Secret) -> Result<(), CopyDoubt> {
        let answers = &mut self.answers;
        let trouble = match fetch(&self.files, hub, key, self.joined, answers, &mut || {}) {
            Ok(()) => None,
            // The Hub may be one that deletes a copy as soon as there is another one.
            Err(Failed::NotThrough | Failed::Hub(HubError::FileGone)) => {
                self.verdict = Some(Err(CopyDoubt::NotInTime));
                None
            }
            // It is not recorded like what is wrong with a copy: it may be over before anybody
            // looks at that.
            Err(Failed::Hub(error))
                if !matches!(error, HubError::NotJoined | HubError::DamagedFile) =>
            {
                return Err(error.into());
            }
            Err(failed) => failed.trouble(),
        };
        self.files.record(trouble.as_ref()).map_err(|error| {
            let path = self.files.trouble.display();
            CopyDoubt::Other(format!("write {path}: {error}"))
        })?;
        if let Some(trouble) = trouble {
            self.verdict = Some(Err(trouble.into()));
        } else if self.answers.has_everything() && self.files.has(self.answers.file.as_deref()) {
            // Whatever has become of the Main Machine since.
            self.verdict = Some(Ok(()));
        }
        Ok(())
    }

    /// Decide on the copy that was fetched last, by what was known at `now`, unless it is worth
    /// waiting for another one.
    fn decide(&mut self, machines: &[Machine], me: &str, now: Timestamp, may_wait: bool) {
        let Some(asked) = self.files.asked() else {
            // It could not be written.
            self.verdict = Some(Err(CopyDoubt::NotInTime));
            return;
        };
        // The time may have been up while a new one was on its way.
        let is_here = self.files.has(asked.latest.as_deref());
        let is_dated = self.answers.as_of.is_some();
        let verdict = if is_here {
            asked.verdict(self.joined, machines, me, now, is_dated)
        } else {
            Err(CopyDoubt::NotInTime)
        };
        let is_over = match &verdict {
            Err(CopyDoubt::MainIsOffline { .. }) => true,
            // Once it is not busy any more, it says whether there is anything new.
            Err(CopyDoubt::MainHasNotAnswered { .. }) if is_dated => false,
            _ => is_here && asked.is_enough(now),
        };
        if is_over || !may_wait {
            self.verdict = Some(verdict);
        }
    }
}

/// Reach a verdict on each of these boards within `limit`. An error counts for all that have none
/// yet.
fn seek(limit: Duration, store: &mut Store, boards: &mut [Sought<'_>]) -> Result<(), CopyDoubt> {
    if boards.is_empty() {
        return Ok(());
    }
    let deadline = Instant::now() + limit;
    let credentials = match Standing::of(store)? {
        Standing::Connected(credentials) => credentials,
        Standing::Stopped(stop) => return Err(HubError::from(stop).into()),
        // Nobody can open a copy then, and whoever tries says so.
        Standing::NotConnected => return Ok(()),
    };
    let link = store.hub().map_err(anyhow::Error::from)?;
    let link = link.unwrap_or_default();
    if live_connection::status(store).state == LiveState::Connected {
        for board in &mut *boards {
            board.verdict = board.files.followed(board.joined, &link);
        }
    }

    let hub = hub::hub(&credentials).within(limit).without_retries();
    // The Machines as the last round has found them, and when.
    let mut known: Option<(Vec<Machine>, Timestamp)> = None;
    loop {
        let begun = Instant::now();
        let listed = ask_once(store, boards, &hub, &credentials.key, &link, deadline);
        let is_over = matches!(listed, Err(CopyDoubt::Hub(HubError::TimedOut)));
        let (machines, at) = match (listed, known.take()) {
            (Ok(Some(machines)), _) => (machines, Timestamp::now()),
            (Ok(None), _) => return Ok(()),
            // The time of the command is up in the middle of a round. What the one before has
            // found out still holds, and says more than that.
            (Err(_), Some(known)) if is_over => known,
            (Err(doubt), _) => return Err(doubt),
        };
        // Another round would take as long as this one.
        let may_wait = !is_over && Instant::now() + poll() + begun.elapsed() < deadline;
        for board in boards.iter_mut().filter(|it| it.verdict.is_none()) {
            board.decide(&machines, &link.machine_id, at, may_wait);
        }
        if boards.iter().all(|board| board.verdict.is_some()) {
            return Ok(());
        }
        known = Some((machines, at));
        thread::sleep(poll());
    }
}

#[cfg(test)]
thread_local! {
    /// How many more questions `ask_once` lets through before it says the Hub timed out. A test
    /// can then look at what `seek` keeps from the round before without waiting for the clock.
    static TIMEOUT_AFTER: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// `TimedOut` once a test has asked for it on this thread after so many questions.
#[cfg(test)]
fn test_timeout() -> Option<HubError> {
    TIMEOUT_AFTER.with(|left| match left.get() {
        None => None,
        Some(0) => {
            left.set(None);
            Some(HubError::TimedOut)
        }
        Some(rounds) => {
            left.set(Some(rounds - 1));
            None
        }
    })
}

/// Get the copies that are still wanted once, and then the Machines as the Hub lists them. `None`
/// if there is a verdict on each board already.
fn ask_once(
    store: &mut Store,
    boards: &mut [Sought<'_>],
    hub: &Hub,
    key: &Secret,
    link: &HubLink,
    deadline: Instant,
) -> Result<Option<Vec<Machine>>, CopyDoubt> {
    #[cfg(test)]
    if let Some(error) = test_timeout() {
        return Err(CopyDoubt::Hub(error));
    }
    for board in boards.iter_mut().filter(|it| it.verdict.is_none()) {
        // The Live Connection may be getting the same one.
        let left = deadline.saturating_duration_since(Instant::now());
        let _step = lock_step(store, left)?.ok_or(CopyDoubt::Busy)?;
        board.fetch(hub, key).inspect_err(|doubt| {
            if let CopyDoubt::Hub(error) = doubt {
                record_stop(store, Some(link), error);
            }
        })?;
    }
    if boards.iter().all(|board| board.verdict.is_some()) {
        return Ok(None);
    }
    Ok(Some(refresh(store, link, hub)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs::File;

    use crate::config::Config;
    use crate::service::file_lock::FileLock;
    use crate::service::joined_boards::tests::Joining;
    use crate::service::shared_boards::tests::{add_item, let_a_minute_pass};
    use crate::test_hub::{Copy, Fault, TestHub};

    const MINUTE: i64 = 60;

    /// So many seconds after some moment.
    fn at(seconds: i64) -> Timestamp {
        Timestamp::from_second(1_800_000_000 + seconds).expect("a time")
    }

    /// A computer that has asked at these times, and what the Hub offered then.
    fn asked(questions: &[(i64, Option<&str>)]) -> Asked {
        let ask = |before, (seconds, offered): &(i64, Option<&str>)| {
            let (begun, answered) = (at(*seconds), at(seconds + 1));
            Some(Asked::after(
                before,
                begun,
                answered,
                offered.map(str::to_string),
            ))
        };
        questions.iter().fold(None, ask).expect("a question")
    }

    #[test]
    fn a_pause_of_two_and_a_half_minutes_begins_anew() {
        let (old, new) = (Some("old"), Some("new"));
        let lasted = |asked: &Asked, seconds| asked.lasted(at(seconds)).as_secs();
        // An open board asks once a minute.
        let often = asked(&[
            (0, old),
            (MINUTE, old),
            (2 * MINUTE, new),
            (4 * MINUTE, new),
        ]);
        assert_eq!(lasted(&often, 4 * MINUTE), 4 * MINUTE - 1);
        assert!(often.has_new_copy());
        // The Hub may have had the last question for longer than the answer to it took.
        let rare = asked(&[(0, old), (149, old)]);
        assert_eq!(lasted(&rare, 149), 148);
        let rare = asked(&[(0, old), (150, new)]);
        assert_eq!(lasted(&rare, 151), 0);
        assert!(!rare.has_new_copy(), "nobody knows how old it is");
        let clock_set_back = asked(&[(MINUTE, old), (0, old)]);
        assert_eq!(lasted(&clock_set_back, 1), 0);
    }

    #[test]
    fn a_copy_is_the_newest_only_if_the_main_machine_had_a_reason_to_send_another() {
        let joined = JoinedBoard {
            board_id: 1,
            hub_id: "b_1".to_string(),
            slug: "demo".to_string(),
            main_machine_id: "m_mac".to_string(),
            main_machine: "mac".to_string(),
        };
        let verdict = |asked: &Asked, seconds: i64, silent: i64, online: bool| {
            let machine = |id: &str, seen| Machine {
                id: id.to_string(),
                name: id.trim_start_matches("m_").to_string(),
                last_seen_at: Some(at(seen)),
                online,
                ..Machine::default()
            };
            // The clock of the Hub is another one.
            let machines = [machine("m_mac", 5000 - silent), machine("m_mini", 5000)];
            asked.verdict(&joined, &machines, "m_mini", at(seconds), false)
        };
        let machine = || "mac".to_string();
        let silent_for = |seconds| {
            Err(CopyDoubt::MainIsSilent {
                machine: machine(),
                lasted: SignedDuration::from_secs(seconds),
            })
        };
        let (old, new) = (Some("old"), Some("new"));

        // It is known since second 1 that a copy is wanted.
        let unchanged = asked(&[(0, old)]);
        assert_eq!(verdict(&unchanged, 4, 1, true), Ok(()));
        assert_eq!(
            verdict(&unchanged, 4, 4, true),
            silent_for(4),
            "from before"
        );
        assert_eq!(verdict(&unchanged, 2, 0, true), Err(CopyDoubt::NotInTime));
        assert!(unchanged.is_enough(at(4)) && !unchanged.is_enough(at(3)));
        let changed = asked(&[(0, old), (1, new)]);
        assert_eq!(verdict(&changed, 2, 1, true), Ok(()));
        assert!(changed.is_enough(at(2)));
        let nothing = asked(&[(0, None)]);
        assert_eq!(verdict(&nothing, 60, 1, true), Err(CopyDoubt::NotInTime));

        // Without a Live Connection, it only comes by once a minute.
        assert_eq!(verdict(&changed, 60, 40, true), silent_for(40));
        assert_eq!(verdict(&changed, 60, 10, true), Ok(()));
        // The Hub knows better whether it has one than how long it has been silent.
        let machines = [("m_mac", 4960, Some(true)), ("m_mini", 5000, None)];
        let machines = machines.map(|(id, seen, is_live)| Machine {
            id: id.to_string(),
            name: id.trim_start_matches("m_").to_string(),
            last_seen_at: Some(at(seen)),
            online: true,
            is_live,
            ..Machine::default()
        });
        assert_eq!(
            changed.verdict(&joined, &machines, "m_mini", at(60), false),
            Err(CopyDoubt::MainHasNotAnswered { machine: machine() })
        );
        let offline = CopyDoubt::MainIsOffline {
            machine: machine(),
            lasted: SignedDuration::from_mins(5),
        };
        assert_eq!(verdict(&changed, 60, 5 * MINUTE, false), Err(offline));
    }

    fn newest(both: &mut Joining) -> Option<CopyDoubt> {
        let joined = std::slice::from_ref(&both.joined);
        get_newest(&mut both.mini.store, joined).remove(0)
    }

    /// The newest copy, with time enough for the Hub however busy the computer is. Only for
    /// tests whose answer does not wait for the time of a command to be up.
    fn newest_with_time(both: &mut Joining) -> Option<CopyDoubt> {
        let joined = std::slice::from_ref(&both.joined);
        get_newest_within(LONG, &mut both.mini.store, joined).remove(0)
    }

    fn questions(hub: &TestHub) -> usize {
        hub.times("boards.getCopy").len()
    }

    /// Make `ask_once` let this many more rounds through before it says the Hub timed out, until
    /// dropped.
    struct TimeoutAfter;

    impl TimeoutAfter {
        fn after(rounds: usize) -> Self {
            TIMEOUT_AFTER.with(|left| left.set(Some(rounds)));
            Self
        }
    }

    impl Drop for TimeoutAfter {
        fn drop(&mut self) {
            TIMEOUT_AFTER.with(|left| left.set(None));
        }
    }

    /// Nothing keeps the main machine connected, so three seconds without a new copy say nothing.
    #[test]
    fn a_main_machine_that_has_not_heard_of_the_question_is_not_taken_for_one_without_news() {
        let mut both = Joining::new();
        both.hub.forget_times_of_copies();
        both.watch = None;
        add_item(&mut both.mac.store, &both.demo, "one");
        let begun = Instant::now();
        let doubt = newest(&mut both);
        let ended = Instant::now();
        assert!(
            matches!(doubt, Some(CopyDoubt::MainIsSilent { .. })),
            "{doubt:?}"
        );
        // It asks until there is no time for another round, however long one takes here. The
        // last one has begun after the last question but one.
        let asked = both.hub.times("boards.getCopy");
        let before_last = asked.iter().rev().nth(1).unwrap_or(&begun);
        assert!((ended - begun) + POLL + (ended - *before_last) >= LIMIT);
        assert_eq!(both.titles(), None);

        // Its Background Timer comes by. The next command need not wait.
        both.mac.check_in().expect("check in");
        let before = questions(&both.hub);
        assert_eq!(newest_with_time(&mut both), None);
        assert_eq!(questions(&both.hub), before + 1);
        assert_eq!(both.titles().expect("a copy"), ["one"]);
    }

    /// `mini` has a copy, and nobody has asked for another one for long. Returns the next one,
    /// with the item `one`, which the Hub only has once the test offers it. `mac` is too old to say
    /// as of when they are.
    fn with_the_next_copy() -> (Joining, Copy) {
        let mut both = Joining::new();
        both.hub.have_old_main_machines();
        both.check_in();
        both.watch = None;
        let last = |both: &Joining| both.hub.copies("demo").pop().expect("a copy");
        let old = last(&both);
        let_a_minute_pass(&both.mac);
        add_item(&mut both.mac.store, &both.demo, "one");
        both.mac.check_in().expect("check in");
        let next = last(&both);
        assert_ne!(next, old);
        both.hub.offer("demo", old);
        both.hub.watch("demo", false);
        let files = Files::of(&both.mini.store, both.joined.board_id).expect("files");
        std::fs::remove_file(&files.asked).expect("remove");
        (both, next)
    }

    /// Ask the fake Hub once for the copy and the Machines, with time enough however busy the
    /// computer is. Returns the `Sought` after that question, the Machines and who is asking.
    fn ask_once_with_time<'a>(
        store: &mut Store,
        joined: &'a JoinedBoard,
    ) -> (Sought<'a>, Vec<Machine>, String) {
        let (credentials, link) = hub::connection(store).expect("connected");
        let hub = hub::hub(&credentials).within(LONG).without_retries();
        let files = Files::of(store, joined.board_id).expect("files");
        let mut sought = Sought {
            joined,
            files,
            answers: Answers::default(),
            verdict: None,
        };
        sought.fetch(&hub, &credentials.key).expect("get the copy");
        let machines = refresh(store, &link, &hub).expect("machines");
        (sought, machines, link.machine_id)
    }

    /// A later question might be answered with another copy, and `mac` has just been heard from.
    /// The time of the command is up by then, and what was found out before still holds.
    #[test]
    fn what_was_found_out_before_the_time_was_up_still_holds() {
        let (mut both, next) = with_the_next_copy();
        // `mac` has been quiet for longer than a Main Machine with a Live Connection may be
        // silent, and has none. The first question finds that out, whatever the timing of its
        // steps.
        both.hub.last_seen("mac", SignedDuration::from_secs(20));
        let (mut sought, machines, me) = ask_once_with_time(&mut both.mini.store, &both.joined);
        let asked = sought.files.asked().expect("a question");
        // One second after the question was answered: not enough to stop waiting, also when
        // the computer was busy between the steps.
        let at = Timestamp::from_millisecond(asked.since + 1_000).expect("a time");
        sought.decide(&machines, &me, at, true);
        assert_eq!(sought.verdict, None, "worth waiting for another one yet");

        both.hub.offer("demo", next);
        both.hub.last_seen("mac", SignedDuration::ZERO);
        sought.decide(&machines, &me, at, false);
        assert!(
            matches!(sought.verdict, Some(Err(CopyDoubt::MainIsSilent { .. }))),
            "{:?}",
            sought.verdict
        );
    }

    /// The second round gets no answer from the Hub. The Machines and the time of the round
    /// before still decide, so a silent main machine is not taken for a Hub that timed out.
    #[test]
    fn a_round_that_times_out_still_decides_by_the_round_before() {
        let (mut both, _next) = with_the_next_copy();
        // `mac` has been quiet for longer than a Main Machine with a Live Connection may be
        // silent, and has none. The first round finds that out.
        both.hub.last_seen("mac", SignedDuration::from_secs(20));
        let _timeout = TimeoutAfter::after(1);
        let joined = std::slice::from_ref(&both.joined);
        let doubt = get_newest_within(LONG, &mut both.mini.store, joined).remove(0);
        assert!(
            matches!(
                &doubt,
                Some(CopyDoubt::MainIsSilent { machine, .. }) if machine == "mac"
            ),
            "{doubt:?}"
        );
    }

    /// The Hub has it at the next question, and its file is still on its way. The copy that is
    /// here is not taken for it, and when the time of the command is up that is `NotInTime`.
    #[test]
    fn a_copy_that_is_still_on_its_way_is_not_taken_for_the_one_that_is_here() {
        let (mut both, next) = with_the_next_copy();
        let (credentials, link) = hub::connection(&mut both.mini.store).expect("connected");
        let hub = hub::hub(&credentials).within(LONG).without_retries();
        let files = Files::of(&both.mini.store, both.joined.board_id).expect("files");
        // The command has asked for the next copy, and the Hub has offered it. Its file has not
        // arrived yet.
        both.hub.offer("demo", next);
        let mut answers = Answers::default();
        let offered = files
            .ask(&hub, &both.joined, &mut answers)
            .expect("ask")
            .expect("a copy");
        assert!(!files.has(Some(&offered.file)), "the file is not here");
        let machines = refresh(&mut both.mini.store, &link, &hub).expect("machines");
        let mut sought = Sought {
            joined: &both.joined,
            files,
            answers,
            verdict: None,
        };
        sought.decide(&machines, &link.machine_id, Timestamp::now(), false);
        assert_eq!(sought.verdict, Some(Err(CopyDoubt::NotInTime)));
        // The old copy is here, but it is not taken for the new one.
        assert_eq!(both.titles().expect("the old copy"), [""; 0]);
    }

    /// The first one has asked a moment ago, and the main machine is about to send a copy.
    #[test]
    fn a_command_that_runs_next_to_another_one_waits_for_the_same_copy() {
        let (both, next) = with_the_next_copy();
        let path = both.mini.dir.path().join("scrum.db");
        let (hub, joined) = (&both.hub, std::slice::from_ref(&both.joined));
        let before = questions(hub);
        let ask = || {
            let mut store = Store::open(&path).expect("open");
            get_newest_within(LONG, &mut store, joined).remove(0)
        };
        let doubts = thread::scope(|scope| {
            let wait_for = |count: usize| {
                while questions(hub) < before + count {
                    thread::sleep(Duration::from_millis(5));
                }
            };
            let first = scope.spawn(ask);
            wait_for(1);
            let second = scope.spawn(ask);
            // The second one has got the old copy by then.
            wait_for(4);
            hub.offer("demo", next);
            hub.last_seen("mac", SignedDuration::ZERO);
            [first, second].map(|command| command.join().expect("no panic"))
        });
        assert_eq!(doubts, [None, None]);
        assert_eq!(both.titles().expect("a copy"), ["one"]);
    }

    #[test]
    fn nobody_asks_an_old_main_machine_for_what_the_live_connection_gets() {
        for make_old in [
            TestHub::forget_times_of_copies,
            TestHub::have_old_main_machines,
        ] {
            assert_nobody_asks_for_an_open_board(make_old);
        }
    }

    fn assert_nobody_asks_for_an_open_board(make_old: fn(&TestHub)) {
        let mut both = Joining::new();
        make_old(&both.hub);
        both.check_in();
        let ask = |both: &mut Joining| {
            let before = questions(&both.hub);
            (newest_with_time(both), questions(&both.hub) - before)
        };
        assert_eq!(ask(&mut both), (None, 1), "nothing gets it here");

        // As the process does it.
        let database = both.mini.dir.path().join("scrum.db");
        let lock = File::create(database.with_extension("hub.lock")).expect("create");
        let _live = FileLock::try_exclusive(lock).expect("lock");
        let record = database.with_file_name("hub-connection.json");
        std::fs::write(record, r#"{"connected":true}"#).expect("write");
        assert_eq!(ask(&mut both), (None, 0));

        // The list of the machines is from when nobody looked at the board.
        both.hub.last_seen("mac", SignedDuration::from_secs(40));
        hub::status(&mut both.mini.store).expect("record the list");
        both.mac.check_in().expect("check in");
        assert_eq!(ask(&mut both), (None, 1));

        both.watch = None;
        assert_eq!(ask(&mut both), (None, 1));
    }

    /// More than any machine needs. Whoever waits for something in vain only fails after that.
    const LONG: Duration = Duration::from_secs(60);

    fn wait_until(is_so: impl Fn() -> bool) {
        let begun = Instant::now();
        while !is_so() {
            assert!(begun.elapsed() < LONG, "in vain");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// `mini` has the newest copy of `mac`, which has a Live Connection and was asked for copies.
    fn with_the_newest_copy() -> Joining {
        let mut both = Joining::new();
        both.check_in();
        both.hub.pretend_live("mac", true);
        both
    }

    #[test]
    fn a_command_goes_on_as_soon_as_the_main_machine_has_confirmed_the_copy() {
        let mut both = with_the_newest_copy();
        let (hub, joined) = (&both.hub, std::slice::from_ref(&both.joined));
        let (mini, mac) = (&mut both.mini.store, &mut both.mac);
        let copies = hub.copies("demo").len();
        let before = questions(hub);
        let doubt = thread::scope(|scope| {
            let command = scope.spawn(|| get_newest_within(LONG, mini, joined).remove(0));
            // That it was the newest before the command began says nothing.
            wait_until(|| questions(hub) >= before + 2);
            hub.hold("boards.getCopy");
            wait_until(|| hub.holds("boards.getCopy"));
            assert!(!command.is_finished());
            mac.check_in().expect("check in");
            // It gets the answer to this question, and none to any other.
            hub.let_through("boards.getCopy");
            command.join().expect("no panic")
        });
        assert_eq!(doubt, None);
        assert_eq!(hub.copies("demo").len(), copies);
        assert_eq!(hub.times("boards.confirmCopy").len(), 1);
    }

    /// The Main Machine has read its database, and then something changes before the Hub has heard
    /// what came of it: a new copy, or that the last one is still right.
    #[test]
    fn what_changes_after_the_main_machine_has_looked_is_not_taken_for_known() {
        for (procedure, titles) in [
            ("boards.setCopy", &["one", "late"][..]),
            ("boards.confirmCopy", &["late"]),
        ] {
            let mut both = with_the_newest_copy();
            let (hub, demo) = (&both.hub, &both.demo);
            let joined = std::slice::from_ref(&both.joined);
            let database = both.mac.dir.path().join("scrum.db");
            let [mut board, mut live] = [(); 2].map(|()| Store::open(&database).expect("open"));
            let look = |live: &mut Store| {
                hub::check_in(live, &Config::default()).expect("check in");
            };
            let_a_minute_pass(&both.mac);
            // Without this, there is nothing to hand over.
            if procedure == "boards.setCopy" {
                add_item(&mut board, demo, "one");
            }
            hub.hold(procedure);
            let mini = &mut both.mini.store;
            let doubt = thread::scope(|scope| {
                let looks = scope.spawn(|| look(&mut live));
                wait_until(|| hub.holds(procedure));
                add_item(&mut board, demo, "late");
                let before = questions(hub);
                let command = scope.spawn(|| get_newest_within(LONG, mini, joined).remove(0));
                wait_until(|| questions(hub) > before);
                hub.stop_holding(procedure);
                looks.join().expect("no panic");
                // Now it learns what the Main Machine has seen before the change.
                let before = questions(hub);
                wait_until(|| questions(hub) >= before + 2);
                assert!(!command.is_finished(), "{procedure}");
                let_a_minute_pass(&both.mac);
                look(&mut Store::open(&database).expect("open"));
                command.join().expect("no panic")
            });
            assert_eq!(doubt, None, "{procedure}");
            assert_eq!(both.titles().expect("a copy"), titles);
        }
    }

    /// Nothing changes and `mac` was heard from, for longer than any copy takes. That is all it
    /// would need from an old one.
    #[test]
    fn a_copy_that_was_not_confirmed_is_never_called_the_newest() {
        let mut both = with_the_newest_copy();
        let asked_for_long = |both: &Joining| {
            let files = Files::of(&both.mini.store, both.joined.board_id).expect("files");
            let mut asked = files.asked().expect("a question");
            asked.since -= 60_000;
            write(&files.asked, &serde_json::to_vec(&asked).expect("json")).expect("write");
        };
        let busy = CopyDoubt::MainHasNotAnswered {
            machine: "mac".to_string(),
        };
        // The time of the command is up, so it decides on what the Hub has answered. The Hub
        // has time enough to answer, however busy the computer is.
        let decide_now = |both: &mut Joining| {
            asked_for_long(both);
            let (credentials, link) = hub::connection(&mut both.mini.store).expect("connected");
            let hub = hub::hub(&credentials).within(LONG).without_retries();
            let files = Files::of(&both.mini.store, both.joined.board_id).expect("files");
            let mut sought = Sought {
                joined: &both.joined,
                files,
                answers: Answers::default(),
                verdict: None,
            };
            sought.fetch(&hub, &credentials.key).expect("get the copy");
            let machines = refresh(&mut both.mini.store, &link, &hub).expect("machines");
            assert_eq!(sought.verdict, None, "not the newest while unconfirmed");
            sought.decide(&machines, &link.machine_id, Timestamp::now(), false);
            sought.verdict.expect("a verdict").expect_err("a doubt")
        };
        for silent in [0, 40] {
            // It may take long to hand over a large board.
            both.hub.last_seen("mac", SignedDuration::from_secs(silent));
            assert_eq!(decide_now(&mut both), busy, "{silent}");
        }

        // Without a Live Connection, it is of no use to wait.
        both.hub.pretend_live("mac", false);
        asked_for_long(&both);
        let before = questions(&both.hub);
        let joined = std::slice::from_ref(&both.joined);
        let doubt = get_newest_within(LONG, &mut both.mini.store, joined).remove(0);
        assert!(
            matches!(doubt, Some(CopyDoubt::MainIsSilent { .. })),
            "{doubt:?}"
        );
        assert_eq!(questions(&both.hub), before + 1);
        both.hub.last_seen("mac", SignedDuration::from_mins(5));
        asked_for_long(&both);
        let joined = std::slice::from_ref(&both.joined);
        let doubt = get_newest_within(LONG, &mut both.mini.store, joined).remove(0);
        assert!(
            matches!(doubt, Some(CopyDoubt::MainIsOffline { .. })),
            "{doubt:?}"
        );
    }

    /// The Live Connection gets every new copy there, but does not hear of a confirmation.
    #[test]
    fn a_command_asks_for_itself_although_the_board_is_open() {
        let both = with_the_newest_copy();
        let link = both.mini.store.hub().expect("hub").expect("a link");
        let files = Files::of(&both.mini.store, both.joined.board_id).expect("files");
        let mut asked = files.asked().expect("a question");
        assert!(asked.is_dated && files.is_open());
        let mut followed = |is_dated| {
            asked = Asked {
                since: asked.since - 60_000,
                is_dated,
                ..asked.clone()
            };
            write(&files.asked, &serde_json::to_vec(&asked).expect("json")).expect("write");
            files.followed(&both.joined, &link)
        };
        assert_eq!(followed(true), None);
        assert_eq!(followed(false), Some(Ok(())), "an old main machine");
    }

    #[test]
    fn a_hub_that_has_refused_this_computer_is_not_asked() {
        let mut both = Joining::new();
        both.check_in();
        both.hub.fail(Some(Fault::Error {
            code: "MACHINE_REVOKED".to_string(),
            status: 401,
            data: serde_json::Value::Null,
        }));
        let revoked = Some(CopyDoubt::Hub(HubError::Revoked));
        let before = both.hub.requests().len();
        assert_eq!(newest_with_time(&mut both), revoked);
        assert_eq!(newest_with_time(&mut both), revoked);
        assert_eq!(both.hub.requests().len(), before + 1);
        assert_eq!(both.titles().expect("the last copy"), [""; 0]);
    }

    #[test]
    fn what_is_wrong_with_the_copy_is_told_at_once() {
        let mut both = Joining::new();
        both.check_in();
        crate::service::shared_boards::unshare(&mut both.mac.store, &both.demo).expect("unshare");
        let before = questions(&both.hub);
        let not_joined = CopyTrouble::NotJoined;
        assert_eq!(newest_with_time(&mut both), Some(not_joined.clone().into()));
        assert_eq!(questions(&both.hub), before + 1);
        let known = super::super::trouble(&both.mini.store, &both.joined);
        assert_eq!(known, Some(not_joined), "the open board says so as well");
    }
}
