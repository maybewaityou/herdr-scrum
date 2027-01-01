//! The Check Queue: the runs of Definition of Done checks on this computer, of whichever board,
//! in the order in which they came. The human says how many of them may go on at the same time,
//! and the others wait for their turn.
//!
//! Each run takes a number, and until it is over it has a lock on a file with that number in its
//! name. The file names the checkout directory the run uses. Its turn has come once fewer runs
//! than the limit are before it. With a limit of more than one, a run that would wait for a
//! checkout directory that another run ahead of it uses does not take a place while it waits, so
//! runs for other directories can go on. The system releases the lock with the process, however
//! that ends, so one that was killed is in nobody's way. The database cannot tell who is there:
//! after a restart of the computer, it would go on for ever.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use anyhow::Context;
use tempfile::NamedTempFile;

use super::file_lock::FileLock;
use crate::config::Config;
use crate::domain::{CheckRound, CheckState};
use crate::store::Store;

/// How often a run that waits looks whether its turn has come.
const POLL: Duration = Duration::from_millis(200);

/// How long to wait for another process that is just taking a number.
const NUMBER_LIMIT: Duration = Duration::from_secs(30);

/// Whoever takes a number has a lock on this file meanwhile.
const NUMBERS: &str = "numbers.lock";

/// Whose run it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Runner {
    /// The Check Round with this id.
    Round(i64),
    /// The acceptance of the item with this id, which runs what has not passed yet.
    Acceptance(i64),
}

impl Runner {
    fn file_name(self, number: u64) -> String {
        match self {
            Self::Round(id) => format!("{number}-round-{id}"),
            Self::Acceptance(id) => format!("{number}-acceptance-{id}"),
        }
    }

    /// `None` if this is no name from [`Self::file_name`].
    fn parse(name: &str) -> Option<(u64, Self)> {
        let (number, runner) = name.split_once('-')?;
        let (kind, id) = runner.split_once('-')?;
        let id = id.parse().ok()?;
        let runner = match kind {
            "round" => Self::Round(id),
            "acceptance" => Self::Acceptance(id),
            _ => return None,
        };
        Some((number.parse().ok()?, runner))
    }
}

/// A run has this until it is over, and keeps the runs after it waiting.
#[derive(Debug, Default)]
pub struct Turn {
    /// Without a limit, or if there is nothing to run, it is in nobody's way.
    _place: Option<Place>,
}

/// Wait until it is the turn of `runner`. `checkout` is the directory the checks run in, if they
/// need one: with a limit of more than one, a run that waits for one that another run ahead of it
/// uses takes no place meanwhile. Whoever needs the lock on the checkout for itself as well has
/// to ask for that afterwards.
///
/// `say` hears how many runs are before this one, at first and whenever that has changed.
/// `None` as soon as `is_wanted` says that nobody waits for the result any more.
pub(super) fn take_turn(
    store: &Store,
    config: &Config,
    runner: Runner,
    checkout: Option<&Path>,
    is_wanted: &mut dyn FnMut() -> bool,
    say: &mut dyn FnMut(u32),
) -> anyhow::Result<Option<Turn>> {
    let (Some(limit), Some(directory)) = (config.max_running_checks(), directory(store)) else {
        return Ok(Some(Turn::default()));
    };
    wait(&directory, limit, runner, checkout, is_wanted, say)
        .with_context(|| format!("wait in the check queue in {}", directory.display()))
}

/// `None` for a database in memory, which no other process has.
fn directory(store: &Store) -> Option<PathBuf> {
    Some(store.path()?.with_extension("check-queue"))
}

fn wait(
    directory: &Path,
    limit: u32,
    runner: Runner,
    checkout: Option<&Path>,
    is_wanted: &mut dyn FnMut() -> bool,
    say: &mut dyn FnMut(u32),
) -> io::Result<Option<Turn>> {
    let place = Place::take(directory, runner, checkout)?;
    let mut said = None;
    loop {
        let standing = place.standing(limit)?;
        if !standing.blocked && standing.ahead < limit {
            let turn = Turn {
                _place: Some(place),
            };
            return Ok(Some(turn));
        }
        if said != Some(standing.ahead) {
            say(standing.ahead);
            said = Some(standing.ahead);
        }
        if !is_wanted() {
            return Ok(None);
        }
        thread::sleep(POLL);
    }
}

/// Where one run stands in the Check Queue at a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Standing {
    /// How many runs come before it that are not themselves waiting for the checkout of one
    /// before them.
    ahead: u32,
    /// Whether an earlier run uses the same checkout directory.
    blocked: bool,
}

#[derive(Debug)]
struct Place {
    path: PathBuf,
    _lock: FileLock,
}

impl Place {
    /// The one behind all others.
    fn take(directory: &Path, runner: Runner, checkout: Option<&Path>) -> io::Result<Self> {
        fs::create_dir_all(directory)?;
        let numbers = File::create(directory.join(NUMBERS))?;
        // Until the end, so that nobody else gets the same number, and so that nobody sees a
        // file here that is about to be locked.
        let _numbers = FileLock::exclusive_within(numbers, NUMBER_LIMIT)?;
        let mut last = 0;
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if name == NUMBERS {
                continue;
            }
            // From a process that was killed, maybe before the file had its name.
            if !is_held(&entry.path())? {
                let _ = fs::remove_file(entry.path());
            } else if let Some((number, _)) = name.to_str().and_then(Runner::parse) {
                last = last.max(number);
            }
        }

        let number = last + 1;
        let path = directory.join(runner.file_name(number));
        // Locked before it has its name: without a lock, it would look as if its process was gone.
        let mut new = NamedTempFile::with_prefix_in("new-", directory)?;
        if let Some(checkout) = checkout {
            new.as_file_mut()
                .write_all(checkout.to_string_lossy().as_bytes())?;
        }
        let lock = FileLock::try_exclusive(new.as_file().try_clone()?)?;
        new.persist_noclobber(&path).map_err(|error| error.error)?;
        Ok(Self { path, _lock: lock })
    }

    /// Where this run stands at this moment, with the limit of the computer.
    fn standing(&self, limit: u32) -> io::Result<Standing> {
        let directory = self.path.parent().unwrap_or(Path::new("."));
        let entries = live(directory)?;
        let standings = standings(&entries, limit);
        let found = entries
            .iter()
            .zip(standings)
            .find(|(entry, _)| entry.path == self.path)
            .map(|(_, standing)| standing);
        // Its own file is gone only if somebody else took it for one of a dead process.
        Ok(found.unwrap_or(Standing {
            ahead: 0,
            blocked: false,
        }))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// One run that is there: its number, who it is, and the checkout directory it uses.
#[derive(Debug)]
struct Entry {
    number: u64,
    runner: Runner,
    path: PathBuf,
    checkout: Option<PathBuf>,
}

/// The runs whose process is still there, in the order in which they came.
fn live(directory: &Path) -> io::Result<Vec<Entry>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        // Nobody has ever waited here.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut live = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some((number, runner)) = name.to_str().and_then(Runner::parse) else {
            continue;
        };
        let path = entry.path();
        if !is_held(&path)? {
            continue;
        }
        let content = match fs::read(&path) {
            Ok(content) => content,
            // It has just ended.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let checkout = String::from_utf8_lossy(&content);
        let checkout = (!checkout.is_empty()).then(|| PathBuf::from(checkout.as_ref()));
        live.push(Entry {
            number,
            runner,
            path,
            checkout,
        });
    }
    live.sort_by_key(|entry| entry.number);
    Ok(live)
}

/// Where each run stands, in the order in which they came.
///
/// With a limit of one, every run that came first is ahead, as it always was. With more, a run
/// waits for its checkout without taking a place if an earlier run uses the same one, and a run
/// of another directory may go on before it.
fn standings(entries: &[Entry], limit: u32) -> Vec<Standing> {
    if limit <= 1 {
        return entries
            .iter()
            .enumerate()
            .map(|(index, _)| Standing {
                ahead: u32::try_from(index).unwrap_or(u32::MAX),
                blocked: false,
            })
            .collect();
    }
    let mut standings = Vec::with_capacity(entries.len());
    let mut claimed: HashSet<&Path> = HashSet::new();
    let mut ahead = 0u32;
    let mut going = 0u32;
    for entry in entries {
        let blocked = entry
            .checkout
            .as_deref()
            .is_some_and(|checkout| claimed.contains(checkout));
        standings.push(Standing { ahead, blocked });
        if blocked {
            continue;
        }
        if going < limit {
            going += 1;
            if let Some(checkout) = entry.checkout.as_deref() {
                claimed.insert(checkout);
            }
        }
        ahead += 1;
    }
    standings
}

/// Whether the process that has made the file exists.
fn is_held(path: &Path) -> io::Result<bool> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    match FileLock::try_shared(file) {
        Ok(_) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Who is in the Check Queue at one moment, and how many runs are before each.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CheckQueue(HashMap<Runner, Standing>);

impl CheckQueue {
    pub fn read(store: &Store, config: &Config) -> io::Result<Self> {
        let Some(directory) = directory(store) else {
            return Ok(Self::default());
        };
        let entries = live(&directory)?;
        let limit = config.max_running_checks().unwrap_or(1);
        let standings = standings(&entries, limit);
        let places = entries
            .into_iter()
            .zip(standings)
            .map(|(entry, standing)| (entry.runner, standing))
            .collect();
        Ok(Self(places))
    }

    /// How many runs are before the one that accepts the item `item_id`, while that waits for
    /// its turn or for the checkout directory of another run.
    pub fn before_acceptance(&self, config: &Config, item_id: i64) -> Option<u32> {
        let standing = *self.0.get(&Runner::Acceptance(item_id))?;
        waiting_ahead(standing, config)
    }

    /// The items whose acceptance waits for its turn, each with how many runs are before it.
    pub fn acceptances_ahead(&self, config: &Config) -> Vec<(i64, u32)> {
        self.0
            .iter()
            .filter_map(|(runner, standing)| {
                let Runner::Acceptance(item_id) = *runner else {
                    return None;
                };
                Some((item_id, waiting_ahead(*standing, config)?))
            })
            .collect()
    }

    /// Note in `rounds` how many runs are before each one that waits for its turn or its
    /// checkout directory. Returns whether that was something else before.
    pub fn note_in<'a>(&self, rounds: impl IntoIterator<Item = &'a mut CheckRound>) -> bool {
        let mut has_changed = false;
        for round in rounds {
            let ahead = self
                .0
                .get(&Runner::Round(round.id))
                .map(|standing| standing.ahead);
            // With nobody before it, it is just about to begin.
            let ahead = ahead.filter(|ahead| round.state == CheckState::Pending && *ahead > 0);
            has_changed |= round.ahead != ahead;
            round.ahead = ahead;
        }
        has_changed
    }
}

/// How many runs are before an acceptance that `standing` describes, if it waits.
fn waiting_ahead(standing: Standing, config: &Config) -> Option<u32> {
    let limit = config.max_running_checks()?;
    (standing.blocked || standing.ahead >= limit).then_some(standing.ahead)
}

/// [`Store::current_check`] with its place in the Check Queue, and how many runs are before an
/// acceptance of the item that waits there. The copy of a board has the place that a round has on
/// its Main Machine, and the queue of this computer has nothing to do with it.
pub fn current_check(
    store: &Store,
    config: &Config,
    item_id: i64,
) -> anyhow::Result<(Option<CheckRound>, Option<u32>)> {
    let mut round = store.current_check(item_id)?;
    if store.is_copy() {
        let acceptance = store.shown_acceptance(item_id)?;
        return Ok((round, acceptance));
    }
    let queue = CheckQueue::read(store, config)?;
    queue.note_in(&mut round);
    let acceptance = queue.before_acceptance(config, item_id);
    Ok((round, acceptance))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{Board, Status};
    use crate::service::moves::tests::new_item;

    fn take(directory: &Path, round: i64) -> Place {
        Place::take(directory, Runner::Round(round), None).expect("a place")
    }

    fn ahead(place: &Place) -> u32 {
        place.standing(2).expect("standing").ahead
    }

    fn entry(number: u64, runner: Runner, checkout: Option<&str>) -> Entry {
        Entry {
            number,
            runner,
            path: PathBuf::from(format!("{number}-place")),
            checkout: checkout.map(PathBuf::from),
        }
    }

    #[test]
    fn runs_are_in_the_order_in_which_they_came() {
        let temp = tempfile::tempdir().expect("tempdir");
        let directory = temp.path().join("queue");
        // The ids say nothing about that.
        let [first, second, third] = [30, 10, 20].map(|round| take(&directory, round));
        assert_eq!([&first, &second, &third].map(ahead), [0, 1, 2]);

        // One that gives up lets the others move up, and a new one goes to the end.
        drop(second);
        let fourth = take(&directory, 10);
        assert_eq!([&first, &third, &fourth].map(ahead), [0, 1, 2]);
        drop(first);
        assert_eq!([&third, &fourth].map(ahead), [0, 1]);
        drop((third, fourth));
        assert!(live(&directory).expect("live").is_empty());
    }

    #[test]
    fn a_process_that_was_killed_is_in_nobodys_way() {
        let temp = tempfile::tempdir().expect("tempdir");
        let directory = temp.path();
        // Also one that had not come as far as to give its file the name.
        let left = [Runner::Round(1).file_name(7), "new-Xy12".to_string()];
        for name in &left {
            fs::write(directory.join(name), "").expect("write");
        }
        assert_eq!(live(directory).expect("live").len(), 0);
        let place = take(directory, 2);
        assert_eq!(ahead(&place), 0);
        assert!(place.path.ends_with("1-round-2"));
        for name in &left {
            assert!(!directory.join(name).exists(), "{name}");
        }
        assert!(directory.join(NUMBERS).exists());
    }

    #[test]
    fn as_many_as_the_limit_go_on_at_the_same_time() {
        let temp = tempfile::tempdir().expect("tempdir");
        let directory = temp.path();
        let begin = |round, is_wanted: &mut dyn FnMut() -> bool| {
            let mut said = Vec::new();
            let runner = Runner::Round(round);
            let turn = wait(directory, 2, runner, None, is_wanted, &mut |ahead| {
                said.push(ahead);
            });
            (turn.expect("wait"), said)
        };
        let (first, said) = begin(1, &mut || panic!("it does not wait"));
        assert!(first.is_some() && said.is_empty());
        let (second, said) = begin(2, &mut || panic!("it does not wait"));
        assert!(second.is_some() && said.is_empty());

        // Nobody wants the third one the second time that it looks.
        let mut looks = 0;
        let (third, said) = begin(3, &mut || {
            looks += 1;
            looks < 2
        });
        assert!(third.is_none());
        assert_eq!(said, [2], "only when it changes");
        assert_eq!(live(directory).expect("live").len(), 2);

        // It does not matter which of the two ends first.
        let mut second = second;
        let (third, said) = begin(3, &mut || {
            second = None;
            true
        });
        assert!(third.is_some());
        assert_eq!(said, [2]);
    }

    fn store_with_a_round(directory: &Path) -> (Store, Board, CheckRound) {
        let mut store = Store::open(&directory.join("scrum.db")).expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let item = store.create_item(board.id, &new_item("work"), None);
        let item = item.expect("item");
        for status in [Status::Ready, Status::InProgress] {
            store.move_item(board.id, &item.key, status).unwrap();
        }
        let round = store.request_check_by_hand(board.id, &item.key, None);
        (store, board, round.expect("round"))
    }

    #[test]
    fn a_round_says_how_many_are_before_it_while_it_waits() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (store, _board, round) = store_with_a_round(temp.path());
        let queue = directory(&store).expect("a directory");
        let ahead_of = |round: &CheckRound| {
            let (current, _) =
                current_check(&store, &Config::default(), round.item_id).expect("query");
            current.expect("a round").ahead
        };
        assert_eq!(ahead_of(&round), None, "nobody has ever waited");

        let _others = [take(&queue, 100), take(&queue, 200)];
        assert_eq!(ahead_of(&round), None, "it is not there");
        let _place = take(&queue, round.id);
        assert_eq!(ahead_of(&round), Some(2));
        // It keeps its place until it is over.
        store.begin_check(round.id).expect("begin");
        assert_eq!(ahead_of(&round), None);
    }

    #[test]
    fn whoever_reads_the_queue_hears_what_has_changed() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (store, _board, mut round) = store_with_a_round(temp.path());
        let queue = directory(&store).expect("a directory");
        let mut look = || {
            let queue = CheckQueue::read(&store, &Config::default()).expect("read");
            (queue.note_in([&mut round]), round.ahead)
        };
        assert_eq!(look(), (false, None));
        let first = take(&queue, 100);
        let second = take(&queue, 200);
        let _place = take(&queue, 1);
        assert_eq!(look(), (true, Some(2)));
        assert_eq!(look(), (false, Some(2)));
        drop(first);
        assert_eq!(look(), (true, Some(1)));
        // Its turn has come, and it is just about to begin.
        drop(second);
        assert_eq!(look(), (true, None));
    }

    /// The copy has the place that the Main Machine has written down for an acceptance.
    #[test]
    fn a_copy_says_how_many_runs_are_before_an_acceptance() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (mut store, board, round) = store_with_a_round(temp.path());
        let queue = directory(&store).expect("a directory");
        let config: Config = toml::from_str("[dod]\nmax_running = 1\n").expect("config");
        let other = take(&queue, 100);
        let place = Place::take(&queue, Runner::Acceptance(round.item_id), None).expect("place");
        crate::service::shown_agents::show(&mut store, &config, board.id).expect("show");
        let copy = store.copy_of_board(board.id).expect("copy");
        let copy = Store::open_copy(&copy.database).expect("copy");
        let (_, ahead) = current_check(&copy, &Config::default(), round.item_id).expect("look");
        assert_eq!(ahead, Some(1));
        assert_eq!(
            copy.shown_acceptances(board.id).expect("read"),
            [(round.item_id, 1)].into()
        );

        // Once the run is over, no copy says it any more.
        drop(place);
        drop(other);
        crate::service::shown_agents::show(&mut store, &config, board.id).expect("show");
        let copy = store.copy_of_board(board.id).expect("copy");
        let copy = Store::open_copy(&copy.database).expect("copy");
        let (_, ahead) = current_check(&copy, &Config::default(), round.item_id).expect("look");
        assert_eq!(ahead, None);
        assert!(copy.shown_acceptances(board.id).expect("read").is_empty());
    }

    /// The queue has the acceptances of all boards, but a copy of one board says only its own.
    #[test]
    fn a_copy_says_nothing_about_the_acceptances_of_another_board() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (mut store, board, round) = store_with_a_round(temp.path());
        let other = store
            .get_or_create_board("other", "Other", None)
            .expect("a board");
        let theirs = store
            .create_item(other.id, &new_item("theirs"), None)
            .expect("an item");
        let queue = directory(&store).expect("a directory");
        let config: Config = toml::from_str("[dod]\nmax_running = 1\n").expect("config");
        let _first = take(&queue, 100);
        let _theirs = Place::take(&queue, Runner::Acceptance(theirs.id), None).expect("place");
        let _mine = Place::take(&queue, Runner::Acceptance(round.item_id), None).expect("place");
        crate::service::shown_agents::show(&mut store, &config, board.id).expect("show");
        assert_eq!(
            store.shown_acceptances(board.id).expect("shown"),
            [(round.item_id, 2)].into()
        );
        assert!(
            store.shown_acceptances(other.id).expect("shown").is_empty(),
            "the other board is not shared and has no row"
        );
        let copy = store.copy_of_board(board.id).expect("copy");
        let opened = Store::open_copy(&copy.database).expect("open");
        assert_eq!(
            opened.shown_acceptances(board.id).expect("shown"),
            [(round.item_id, 2)].into()
        );

        // The acceptance of the other board does not change what is written or copied.
        let before = store.own_writes();
        crate::service::shown_agents::show(&mut store, &config, board.id).expect("show");
        assert_eq!(store.own_writes(), before);
        assert!(store.copy_of_board(board.id).expect("copy") == copy);
    }

    #[test]
    fn an_acceptance_waits_as_long_as_the_limit_says() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (store, ..) = store_with_a_round(temp.path());
        let queue = directory(&store).expect("a directory");
        let _others = [take(&queue, 100), take(&queue, 200)];
        let _place = Place::take(&queue, Runner::Acceptance(5), None).expect("a place");
        let before = |limit: &str| {
            let config = toml::from_str(limit).expect("config");
            let queue = CheckQueue::read(&store, &config).expect("read");
            assert_eq!(queue.before_acceptance(&config, 100), None, "a round");
            queue.before_acceptance(&config, 5)
        };
        assert_eq!(before("[dod]\nmax_running = 1"), Some(2));
        assert_eq!(before("[dod]\nmax_running = 2"), Some(2));
        assert_eq!(before("[dod]\nmax_running = 3"), None);
        assert_eq!(before(""), None);
    }

    #[test]
    fn a_run_waiting_for_a_shared_checkout_takes_no_place() {
        let entries = [
            entry(1, Runner::Round(1), Some("/repo")),
            entry(2, Runner::Round(2), Some("/repo")),
            entry(3, Runner::Round(3), Some("/other")),
        ];
        assert_eq!(
            standings(&entries, 2),
            [
                Standing {
                    ahead: 0,
                    blocked: false
                },
                Standing {
                    ahead: 1,
                    blocked: true
                },
                Standing {
                    ahead: 1,
                    blocked: false
                },
            ]
        );
        // The third one may go on: only the first one is before it.
        assert!(!standings(&entries, 2)[2].blocked);
    }

    #[test]
    fn the_order_stays_first_come_first_served_otherwise() {
        let entries = [
            entry(1, Runner::Round(1), Some("/repo")),
            entry(2, Runner::Round(2), Some("/repo")),
            entry(3, Runner::Round(3), Some("/repo")),
            entry(4, Runner::Round(4), Some("/other")),
            entry(5, Runner::Round(5), Some("/third")),
        ];
        let got: Vec<(u32, bool)> = standings(&entries, 2)
            .iter()
            .map(|it| (it.ahead, it.blocked))
            .collect();
        assert_eq!(
            got,
            [(0, false), (1, true), (1, true), (1, false), (2, false)]
        );
        // When the first one ends, the second of the shared checkout goes first.
        let got: Vec<(u32, bool)> = standings(&entries[1..], 2)
            .iter()
            .map(|it| (it.ahead, it.blocked))
            .collect();
        assert_eq!(got, [(0, false), (1, true), (1, false), (2, false)]);

        // Different directories, or a limit of one, are as they were.
        let apart = [
            entry(1, Runner::Round(1), Some("/one")),
            entry(2, Runner::Round(2), Some("/two")),
            entry(3, Runner::Round(3), Some("/three")),
        ];
        for limit in [2, 1] {
            let got: Vec<(u32, bool)> = standings(&apart, limit)
                .iter()
                .map(|it| (it.ahead, it.blocked))
                .collect();
            assert_eq!(got, [(0, false), (1, false), (2, false)], "{limit}");
        }
        let got: Vec<(u32, bool)> = standings(&entries[..3], 1)
            .iter()
            .map(|it| (it.ahead, it.blocked))
            .collect();
        assert_eq!(got, [(0, false), (1, false), (2, false)]);
    }

    #[test]
    fn waiting_for_another_run_in_the_same_checkout_stay_in_the_queue() {
        let temp = tempfile::tempdir().expect("tempdir");
        let directory = temp.path().join("queue");
        let shared = temp.path().join("repo");
        let other = temp.path().join("other");
        fs::create_dir_all(&shared).expect("dir");
        fs::create_dir_all(&other).expect("dir");
        let first = Place::take(&directory, Runner::Round(1), Some(&shared)).expect("a place");
        let second = Place::take(&directory, Runner::Round(2), Some(&shared)).expect("a place");
        assert_eq!(
            first.standing(2).expect("standing"),
            Standing {
                ahead: 0,
                blocked: false
            }
        );
        assert_eq!(
            second.standing(2).expect("standing"),
            Standing {
                ahead: 1,
                blocked: true
            }
        );
        let third = Place::take(&directory, Runner::Round(3), Some(&other)).expect("a place");
        assert_eq!(
            third.standing(2).expect("standing"),
            Standing {
                ahead: 1,
                blocked: false
            }
        );
    }

    #[test]
    fn without_a_limit_nobody_takes_a_number() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (store, ..) = store_with_a_round(temp.path());
        let take_turn = |config: &str| {
            let config = toml::from_str(config).expect("config");
            let mut is_wanted = || panic!("it does not wait");
            let runner = Runner::Round(1);
            take_turn(&store, &config, runner, None, &mut is_wanted, &mut |_| {})
        };
        let _turn = take_turn("").expect("wait").expect("its turn");
        assert!(!directory(&store).expect("a directory").exists());
        // One of a board is about nothing.
        let of_a_board = "[boards.demo.dod]\nmax_running = 1";
        let _turn = take_turn(of_a_board).expect("wait").expect("its turn");
        assert!(!directory(&store).expect("a directory").exists());
        let _turn = take_turn("[dod]\nmax_running = 1").expect("wait");
        assert!(directory(&store).expect("a directory").exists());
    }
}
