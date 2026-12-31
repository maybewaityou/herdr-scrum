//! The Check Queue: the runs of Definition of Done checks on this computer, of whichever board,
//! in the order in which they came. The human says how many of them may go on at the same time,
//! and the others wait for their turn.
//!
//! Each run takes a number, and until it is over it has a lock on a file with that number in its
//! name. Its turn has come once fewer runs than the limit are before it. The system releases the
//! lock with the process, however that ends, so one that was killed is in nobody's way. The
//! database cannot tell who is there: after a restart of the computer, it would go on for ever.

use std::collections::HashMap;
use std::fs::{self, File, TryLockError};
use std::io;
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

/// Wait until it is the turn of `runner`. Whoever needs the checkout for itself as well has to
/// ask for that afterwards: another run may wait for the checkout while it is its turn.
///
/// `say` hears how many runs are before this one, at first and whenever that has changed.
/// `None` as soon as `is_wanted` says that nobody waits for the result any more.
pub(super) fn take_turn(
    store: &Store,
    config: &Config,
    runner: Runner,
    is_wanted: &mut dyn FnMut() -> bool,
    say: &mut dyn FnMut(u32),
) -> anyhow::Result<Option<Turn>> {
    let (Some(limit), Some(directory)) = (config.max_running_checks(), directory(store)) else {
        return Ok(Some(Turn::default()));
    };
    wait(&directory, limit, runner, is_wanted, say)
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
    is_wanted: &mut dyn FnMut() -> bool,
    say: &mut dyn FnMut(u32),
) -> io::Result<Option<Turn>> {
    let place = Place::take(directory, runner)?;
    let mut said = None;
    loop {
        let ahead = place.ahead()?;
        if ahead < limit {
            let turn = Turn {
                _place: Some(place),
            };
            return Ok(Some(turn));
        }
        if said != Some(ahead) {
            say(ahead);
            said = Some(ahead);
        }
        if !is_wanted() {
            return Ok(None);
        }
        thread::sleep(POLL);
    }
}

#[derive(Debug)]
struct Place {
    path: PathBuf,
    number: u64,
    _lock: FileLock,
}

impl Place {
    /// The one behind all others.
    fn take(directory: &Path, runner: Runner) -> io::Result<Self> {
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
        let new = NamedTempFile::with_prefix_in("new-", directory)?;
        let lock = FileLock::try_exclusive(new.as_file().try_clone()?)?;
        new.persist_noclobber(&path).map_err(|error| error.error)?;
        Ok(Self {
            path,
            number,
            _lock: lock,
        })
    }

    /// How many runs that came before this one are not over yet.
    fn ahead(&self) -> io::Result<u32> {
        let directory = self.path.parent().unwrap_or(Path::new("."));
        let mut ahead = 0;
        for (number, _, path) in files(directory)? {
            ahead += u32::from(number < self.number && is_held(&path)?);
        }
        Ok(ahead)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// The files of all runs, also of those whose process is gone, in no particular order.
fn files(directory: &Path) -> io::Result<Vec<(u64, Runner, PathBuf)>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        // Nobody has ever waited here.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if let Some((number, runner)) = name.to_str().and_then(Runner::parse) {
            files.push((number, runner, entry.path()));
        }
    }
    Ok(files)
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
pub struct CheckQueue(HashMap<Runner, u32>);

impl CheckQueue {
    pub fn read(store: &Store) -> io::Result<Self> {
        let Some(directory) = directory(store) else {
            return Ok(Self::default());
        };
        let mut files = files(&directory)?;
        files.sort_by_key(|(number, ..)| *number);
        let mut ahead = HashMap::new();
        for (_, runner, path) in files {
            if is_held(&path)? {
                ahead.insert(runner, u32::try_from(ahead.len()).unwrap_or(u32::MAX));
            }
        }
        Ok(Self(ahead))
    }

    /// How many runs are before the one that accepts the item `item_id`, while that waits for
    /// its turn. Nothing but the limit tells whether it does.
    pub fn before_acceptance(&self, config: &Config, item_id: i64) -> Option<u32> {
        let ahead = *self.0.get(&Runner::Acceptance(item_id))?;
        let limit = config.max_running_checks()?;
        (ahead >= limit).then_some(ahead)
    }

    /// Note in `rounds` how many runs are before each one that waits for its turn. Returns
    /// whether that was something else before.
    pub fn note_in<'a>(&self, rounds: impl IntoIterator<Item = &'a mut CheckRound>) -> bool {
        let mut has_changed = false;
        for round in rounds {
            let ahead = self.0.get(&Runner::Round(round.id)).copied();
            // With nobody before it, it is just about to begin.
            let ahead = ahead.filter(|ahead| round.state == CheckState::Pending && *ahead > 0);
            has_changed |= round.ahead != ahead;
            round.ahead = ahead;
        }
        has_changed
    }
}

/// [`Store::current_check`] with its place in the Check Queue.
pub fn current_check(store: &Store, item_id: i64) -> anyhow::Result<Option<CheckRound>> {
    let mut round = store.current_check(item_id)?;
    if round.is_some() {
        CheckQueue::read(store)?.note_in(&mut round);
    }
    Ok(round)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{Board, Status};
    use crate::service::moves::tests::new_item;

    fn take(directory: &Path, round: i64) -> Place {
        Place::take(directory, Runner::Round(round)).expect("a place")
    }

    fn ahead(place: &Place) -> u32 {
        place.ahead().expect("ahead")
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
        assert_eq!(files(&directory).expect("files"), []);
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
        assert_eq!(files(directory).expect("files").len(), 1);
        let place = take(directory, 2);
        assert_eq!(ahead(&place), 0);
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
            let turn = wait(directory, 2, runner, is_wanted, &mut |ahead| {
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
        assert_eq!(files(directory).expect("files").len(), 2);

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
            let current = current_check(&store, round.item_id).expect("query");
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
            let queue = CheckQueue::read(&store).expect("read");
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

    #[test]
    fn an_acceptance_waits_as_long_as_the_limit_says() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (store, ..) = store_with_a_round(temp.path());
        let queue = directory(&store).expect("a directory");
        let _others = [take(&queue, 100), take(&queue, 200)];
        let _place = Place::take(&queue, Runner::Acceptance(5)).expect("a place");
        let before = |limit: &str| {
            let config = toml::from_str(limit).expect("config");
            let queue = CheckQueue::read(&store).expect("read");
            assert_eq!(queue.before_acceptance(&config, 100), None, "a round");
            queue.before_acceptance(&config, 5)
        };
        assert_eq!(before("[dod]\nmax_running = 1"), Some(2));
        assert_eq!(before("[dod]\nmax_running = 2"), Some(2));
        assert_eq!(before("[dod]\nmax_running = 3"), None);
        assert_eq!(before(""), None);
    }

    #[test]
    fn without_a_limit_nobody_takes_a_number() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (store, ..) = store_with_a_round(temp.path());
        let take_turn = |config: &str| {
            let config = toml::from_str(config).expect("config");
            let mut is_wanted = || panic!("it does not wait");
            let runner = Runner::Round(1);
            take_turn(&store, &config, runner, &mut is_wanted, &mut |_| {})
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
