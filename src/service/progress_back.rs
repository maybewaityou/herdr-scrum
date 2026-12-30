//! How far the work on the items of other Machines has come here, on its way to these.
//!
//! While an agent is at work, its worktree is looked at with every step that this computer does
//! with the Hub. If something has changed, the Main Machine of the item gets all of it, also what
//! is not committed, so that another computer can go on if this one is not there any more. When
//! the Main Machine takes an item back, it can ask for the last state, which is sent once the
//! agent is gone. And if this computer is about to be disconnected, it gets everything once more
//! before that, however lately it has heard of it, see [`tell_before_leaving`].
//!
//! Git can take many seconds in a large repository, and no message is to wait for that. So the
//! step only starts a process of its own, [`tell`]. That writes the messages, and the next step
//! sends them.
//!
//! A Completion Report does not depend on any of this. It has everything itself.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context;
use jiff::Timestamp;

use super::auto_review::tab::Alive;
use super::earlier_work::tree_of;
use super::finalize::rev_parse;
use super::follow::is_being_rebased;
use super::live_connection;
use super::messages::files::Files;
use super::snapshot::{NoChanges, Snapshot};
use super::start_queue::repository;
use super::worktree::branch_worktree;
use crate::domain::dispatch::{Base, PROGRESS, ProgressPayload, StartPayload};
use crate::domain::{MESSAGE_FORMAT, NewMessage};
use crate::process;
use crate::store::{DueProgress, KnownProgress, Store};

/// The lock of the process that looks at the worktrees. One does it for all items: several at
/// once would only take longer, and slow down the agents.
const LOCK: &str = "hub-progress";

/// No message is larger than this. A file stays on the Hub for about a day, and there can be a
/// new one every few minutes.
const LARGEST: u64 = 16 * MB;
const MB: u64 = 1024 * 1024;

/// A worktree is looked at no more often than this.
const BETWEEN_TWO_LOOKS: Duration = Duration::from_secs(30);

/// If that takes long, this many times as long passes until the next look.
const PAUSE: u32 = 4;

/// If the Bundle was too large, no other one is made for this long. That writes a lot to the disk.
const AFTER_TOO_LARGE: Duration = Duration::from_secs(5 * 60);

/// So often it is tried to find out what is not committed, before the Main Machine only gets
/// what is.
const ATTEMPTS: u32 = 3;

/// Start the process if there is something to look at, and do not wait for it.
pub(super) fn begin(store: &Store) {
    let due = store.due_progress().unwrap_or_default();
    // In a unit test, this is not the program. The tests call `tell` themselves.
    if cfg!(test) || due.is_empty() || Alive::is_held(store, LOCK) {
        return;
    }
    // The next step tries again.
    let _ = process::begin_apart(&["hub", "tell-progress"]);
}

/// Look at the worktrees whose turn it is, and write the messages for those that have changed.
/// Returns how many. Nothing happens if another process is at it.
pub fn tell(store: &mut Store) -> anyhow::Result<usize> {
    let mut told = 0;
    let Some(_alive) = Alive::hold(store, LOCK)? else {
        return Ok(told);
    };
    remove_used_files(store)?;
    let mut seen: HashSet<(String, bool)> = HashSet::new();
    loop {
        // Others may be due by now, and an item may have been taken back.
        let due = store.due_progress()?.into_iter();
        let is_new = |due: &DueProgress| !seen.contains(&(due.received.id.clone(), due.is_last));
        let Some(due) = { due }.find(is_new) else {
            break;
        };
        seen.insert((due.received.id.clone(), due.is_last));
        let has_told = tell_one(store, &due)? == Told::News;
        told += usize::from(has_told);
        if has_told || due.is_last {
            // The message has to go. The item may have been dispatched again, which waits for
            // the last one.
            live_connection::wake(store);
        }
    }
    Ok(told)
}

/// The same for every item whose agent is at work, because this computer is about to be
/// disconnected. Returns those of which the Main Machine is told everything now, by their
/// Dispatches, each with the time from which that is.
///
/// What another process has just written may be older than that. So this waits for it, but no longer
/// than `patience`.
pub(super) fn tell_before_leaving(
    store: &mut Store,
    patience: Duration,
) -> anyhow::Result<HashMap<String, Timestamp>> {
    let until = Instant::now() + patience;
    let mut complete = HashMap::new();
    let _alive = loop {
        if let Some(alive) = Alive::hold(store, LOCK)? {
            break alive;
        }
        if Instant::now() >= until {
            return Ok(complete);
        }
        thread::sleep(Duration::from_millis(100));
    };
    for mut due in store.progress_before_leaving()? {
        for _ in 0..ATTEMPTS {
            let at = Timestamp::now();
            match tell_one(store, &due)? {
                Told::News | Told::NoNews => {
                    complete.insert(due.received.id.clone(), at);
                    break;
                }
                Told::TooLarge => break,
                Told::Failed => due.attempts += 1,
            }
        }
    }
    live_connection::wake(store);
    Ok(complete)
}

/// The Hub has these, so nobody needs them here any more. Only this process writes and removes
/// such files, so none can be the same as one whose message is just being written.
fn remove_used_files(store: &mut Store) -> anyhow::Result<()> {
    let used = store.used_progress_files()?;
    let files = Files::of(store)?;
    for file in &used {
        // Whatever cannot be removed now goes after a day, like every file that is not used.
        let _ = fs::remove_file(files.path(file));
    }
    Ok(store.progress_files_are_removed(&used)?)
}

/// An item as it is now.
struct State {
    known: KnownProgress,
    /// The commit with what is not committed.
    changes: Option<String>,
    /// The Bundle, unless the Main Machine has everything.
    file: Option<String>,
    /// Why something is left out.
    problem: Option<String>,
}

/// What came of a look at a worktree.
struct Seen {
    /// The Bundle with everything was too large.
    is_too_large: bool,
    news: News,
}

enum News {
    /// The Main Machine knows all that can be sent. This says why something is left out.
    None(Option<String>),
    Some(State),
    /// Not even what is committed can go to the Main Machine, for this reason.
    TooLarge(String),
}

impl From<News> for Seen {
    fn from(news: News) -> Self {
        Self {
            is_too_large: matches!(news, News::TooLarge(_)),
            news,
        }
    }
}

/// What has become of a look at a worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Told {
    /// There is a message with it now.
    News,
    /// The Main Machine was told everything before, or does not want to hear it any more.
    NoNews,
    /// Not even what is committed can be sent.
    TooLarge,
    Failed,
}

fn tell_one(store: &mut Store, due: &DueProgress) -> anyhow::Result<Told> {
    // As exact as the protocol writes it.
    let begun = Timestamp::now();
    let at = Timestamp::from_second(begun.as_second())?;
    let seen = look(store, due, at);
    let now = Timestamp::now();
    let took = Duration::try_from(now.duration_since(begun)).unwrap_or_default();
    let mut pause = (took * PAUSE).max(BETWEEN_TWO_LOOKS);
    if seen.as_ref().is_ok_and(|seen| seen.is_too_large) {
        pause = pause.max(AFTER_TOO_LARGE);
    }
    match seen.map(|seen| seen.news) {
        Ok(News::None(problem)) => {
            store.progress_is_known(due, now + pause, problem.as_deref())?;
            Ok(Told::NoNews)
        }
        Ok(News::Some(state)) => {
            let received = &due.received;
            let payload = ProgressPayload {
                format: MESSAGE_FORMAT,
                key: received.start.key.clone(),
                dispatch: received.id.clone(),
                commit: state.known.commit.clone(),
                changes: state.changes,
                changes_left_out: state.known.left_out,
                at,
                last: due.is_last,
            };
            let message = NewMessage {
                board: &received.board,
                to: &received.main_machine,
                kind: PROGRESS,
                payload: serde_json::to_value(payload)?,
                file: state.file.as_deref(),
            };
            let problem = state.problem.as_deref();
            let is_wanted = store.send_progress(due, &state.known, &message, now + pause, problem);
            Ok(if is_wanted? { Told::News } else { Told::NoNews })
        }
        Ok(News::TooLarge(why)) => {
            // The agent of the last one is gone, so that does not become smaller.
            let again = (!due.is_last).then_some(now + pause);
            store.progress_has_failed(due, again, &why)?;
            Ok(Told::TooLarge)
        }
        Err(error) => {
            let gives_up = due.is_last && due.attempts + 1 >= 2 * ATTEMPTS;
            let pause = if due.is_last { Duration::ZERO } else { pause };
            let again = (!gives_up).then_some(now + pause);
            store.progress_has_failed(due, again, &format!("{error:#}"))?;
            Ok(Told::Failed)
        }
    }
}

fn look(store: &Store, due: &DueProgress, now: Timestamp) -> anyhow::Result<Seen> {
    let start = &due.received.start;
    let as_given = || News::Some(State::as_given(start, None)).into();
    let board = match due.received.item_id.filter(|_| !due.not_begun) {
        Some(item) => store.board_of_item(item)?,
        None => None,
    };
    let Some(board) = board else {
        return Ok(as_given());
    };
    let repo = repository(&board)?;
    let branch = format!("refs/heads/{}", start.branch);
    // Before the files: if the agent commits in between, these are only newer than the branch.
    // The other way round, a commit would seem to be undone.
    let Some(tip) = rev_parse(repo, &branch) else {
        if due.is_last {
            return Ok(as_given());
        }
        anyhow::bail!("there is no branch {} any more", start.branch);
    };
    let worktree = branch_worktree(repo, &start.branch);
    if worktree.is_none() && !due.is_last && !due.is_leaving {
        // In the middle of a rebase, for example, no worktree is on the branch. That passes.
        return Ok(News::None(None).into());
    }

    let snapshot = Snapshot::new(repo)?;
    let mut problem = None;
    let mut left_out = false;
    let changes = match &worktree {
        Some(worktree) => snapshot.changes(worktree.path(), &tip, &start.key, now),
        None if is_being_rebased(repo, &branch)? => Err(NoChanges::InRebase),
        None => Ok(None),
    };
    let changes = match changes {
        Ok(changes) => changes,
        Err(NoChanges::Failed(error)) if due.attempts + 1 < ATTEMPTS => {
            return Err(error.context("find out what is not committed"));
        }
        Err(why) => {
            left_out = true;
            problem = Some(format!("what is not committed is only here: {why}"));
            None
        }
    };
    if let Some(missing) = changes.as_ref().and_then(|it| it.missing.as_deref()) {
        problem = Some(format!("not every file could be read: {missing}"));
    }

    let mut state = State {
        known: KnownProgress {
            commit: tip,
            tree: changes.as_ref().map(|changes| changes.tree.clone()),
            left_out,
        },
        changes: changes.map(|changes| changes.commit),
        file: None,
        problem,
    };
    let given = State::as_given(start, Some(repo));
    let known = due.known.as_ref().unwrap_or(&given.known);
    let is_news = |state: &State| due.is_last || state.known != *known;
    if !is_news(&state) {
        return Ok(News::None(state.problem).into());
    }
    if state.known == given.known {
        // The Main Machine has these commits itself.
        let problem = state.problem;
        return Ok(News::Some(State { problem, ..given }).into());
    }
    let files = Files::of(store)?;
    let mut size = state.pack(&snapshot, &files, &start.base)?;
    let is_too_large = size > LARGEST;
    if is_too_large && state.changes.is_some() {
        state.problem = Some(format!(
            "what is not committed is only here: with it, {} MB would have to be sent, and no \
             more than {} MB can be",
            size.div_ceil(MB),
            LARGEST / MB
        ));
        state.changes = None;
        state.known.tree = None;
        state.known.left_out = true;
        if !is_news(&state) {
            let news = News::None(state.problem);
            return Ok(Seen { is_too_large, news });
        }
        size = state.pack(&snapshot, &files, &start.base)?;
    }
    if size > LARGEST {
        return Ok(News::TooLarge(format!(
            "nothing newer was sent to its main machine: its commits are {} MB, and no more than \
             {} MB can be sent before the work is done",
            size.div_ceil(MB),
            LARGEST / MB
        ))
        .into());
    }
    let news = News::Some(state);
    Ok(Seen { is_too_large, news })
}

impl State {
    /// The item as the Main Machine has given it to this computer. Without the repository,
    /// nobody can compare that with anything else.
    fn as_given(start: &StartPayload, repo: Option<&Path>) -> Self {
        let (commit, changes) = start.given();
        let tree = repo
            .zip(changes)
            .and_then(|(repo, changes)| tree_of(repo, changes).ok());
        Self {
            known: KnownProgress {
                commit: commit.to_string(),
                tree,
                left_out: false,
            },
            changes: changes.map(str::to_string),
            file: None,
            problem: None,
        }
    }

    /// Make the Bundle with everything since the work began, and return its size. One that is too
    /// large is not kept.
    fn pack(&mut self, snapshot: &Snapshot, files: &Files, base: &Base) -> anyhow::Result<u64> {
        let tip = self.changes.as_ref().unwrap_or(&self.known.commit);
        let (size, file) = files.keep(|to| {
            let packed = snapshot.pack(tip, &base.commit, to)?;
            if packed.sha256.is_none() {
                return Ok((0, None));
            }
            let size = to.metadata().context("look at the Bundle")?.len();
            Ok((size, packed.sha256.filter(|_| size <= LARGEST)))
        })?;
        self.file = file;
        Ok(size)
    }
}
