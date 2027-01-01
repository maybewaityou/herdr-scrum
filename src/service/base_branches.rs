//! The Base Branch of a Shared Board on all Machines (ADR 0005): wherever it is on the Main
//! Machine, it is soon on the others.
//!
//! The Main Machine sends its commits, see [`super::messages::base`]. On the others, handling
//! that message only records it. A process of its own, [`follow`], then puts the commits at
//! `refs/remotes/hub/`, has the branch follow if that takes nothing away from the human, and
//! tells the Main Machine which commits are here. It may have to wait for a merge in the same
//! repository, and nothing else must wait for that.

use std::collections::HashMap;
use std::fs::{self, File, TryLockError};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, bail};
use jiff::{SignedDuration, Timestamp};

use super::bundle::{self, Bundle, BundleError, Destination, is_commit_id};
use super::file_lock::FileLock;
use super::finalize::{branch_is_merged, local_branch, rev_parse, shell_word};
use super::follow::{self, FastForward, FilesLeft, WriteFailed, count, fast_forward};
use super::git_version::{self, GitTooOld};
use super::held_branch::NoAnswer;
use super::messages::Files;
use super::messages::commits::{commits_of, tell_with};
use super::refusal::Refusal;
use super::worktree::{CREATION_LIMIT, configured_or_current_branch, hold_worktrees};
use crate::config::Config;
use crate::domain::{
    JoinedBoard, Message, NotFollowed, ReceivedBase, SharedBoard, Value, not_followed, short_commit,
};
use crate::process;
use crate::store::Store;

/// How long to wait before a branch that could not follow is tried again: a little less than
/// the time from one step to the next.
const AGAIN_AFTER: SignedDuration = SignedDuration::from_secs(50);

/// How long to wait for another process that is at the same branch. It goes on with what has
/// arrived meanwhile, so whoever gives up has nothing left to do.
const LOCK_LIMIT: Duration = Duration::from_secs(60);

/// When a process has been at a Base Branch for this long, it is stuck or waits for something
/// that takes long, and the human should know.
const STUCK_AFTER: SignedDuration = SignedDuration::from_mins(3);

/// Where the Base Branch of a board is on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseBranch {
    pub repo: PathBuf,
    pub branch: String,
    pub commit: String,
}

fn repo_of(store: &Store, board_id: i64) -> anyhow::Result<PathBuf> {
    let board = store.board_by_id(board_id)?;
    let repo = board.and_then(|board| board.repo_root).map(PathBuf::from);
    let repo = repo.context("the board has no repository")?;
    if !repo.is_dir() {
        bail!("there is no directory at {} any more", repo.display());
    }
    Ok(repo)
}

pub(super) fn base_branch(
    store: &Store,
    board: &SharedBoard,
    config: &Config,
) -> anyhow::Result<BaseBranch> {
    let repo = repo_of(store, board.board_id)?;
    let branch =
        configured_or_current_branch(&repo, config.base_branch_for(&board.slug).as_deref())?;
    let Some(local) = local_branch(&repo, &branch) else {
        let repo_text = repo.display().to_string();
        if rev_parse(&repo, &branch).is_none() {
            return Err(Refusal::BaseBranchMissing {
                base: branch,
                repo: repo_text,
            }
            .into());
        }
        return Err(Refusal::BaseBranchNotLocalToFollow {
            base: branch,
            repo: repo_text,
        }
        .into());
    };
    let commit = rev_parse(&repo, &format!("refs/heads/{local}"))
        .with_context(|| format!("look up the branch {local}"))?;
    Ok(BaseBranch {
        repo,
        branch: local,
        commit,
    })
}

/// Start a process for each joined board whose Base Branch is to follow. This does not wait
/// for them.
pub(super) fn begin_to_follow(store: &mut Store) {
    // If the database is busy, the next step is another chance.
    let boards = store.claim_bases_to_follow(Timestamp::now(), AGAIN_AFTER);
    for slug in boards.unwrap_or_default() {
        // In a unit test, this is not the program. The tests call `follow` themselves.
        if !cfg!(test) {
            // The next attempt is planned already.
            let _ = process::begin_apart(&["hub", "follow", "--", &slug]);
        }
    }
}

/// What has become of the Base Branch of a joined board here.
#[derive(Debug)]
pub struct Followed {
    pub board: JoinedBoard,
    /// `None` if nothing has arrived for it yet, or another process is at it.
    pub result: Option<(ReceivedBase, anyhow::Result<FastForward>)>,
    /// Which other process that is.
    pub busy: Option<Busy>,
}

/// The process that is at a Base Branch, which keeps all others from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy {
    pub process: u32,
    pub since: Timestamp,
}

impl Busy {
    /// Who has the lock at `path`. `None` if nobody has.
    fn at(path: &Path) -> Option<Self> {
        let locked = FileLock::try_shared(File::open(path).ok()?);
        if !matches!(locked, Err(TryLockError::WouldBlock)) {
            return None;
        }
        // Nothing is there for a moment after it was locked.
        let written = fs::read_to_string(path).ok()?;
        let (process, since) = written.trim().split_once(' ')?;
        Some(Self {
            process: process.parse().ok()?,
            since: since.parse().ok()?,
        })
    }

    /// Whether that has taken so long that the human should know.
    pub fn is_stuck(&self) -> bool {
        Timestamp::now().duration_since(self.since) >= STUCK_AFTER
    }
}

/// Have the Base Branches of the joined boards, or of the one with this slug, follow what has
/// arrived for them. This waits for a merge in the same repository.
pub fn follow(store: &mut Store, slug: Option<&str>) -> anyhow::Result<Vec<Followed>> {
    let mut boards = store.joined_boards()?;
    boards.retain(|board| slug.is_none_or(|slug| board.slug == slug));
    if let (Some(slug), true) = (slug, boards.is_empty()) {
        bail!("this computer has not joined a board {slug}");
    }
    let mut followed = Vec::new();
    for board in boards {
        let path = lock_path(store, board.board_id)?;
        let (result, busy) = match lock(&path)? {
            Some(_alone) => (follow_board(store, &board)?, None),
            None => {
                let busy = Busy::at(&path);
                if busy.as_ref().is_some_and(Busy::is_stuck) {
                    let _ = tell_busy(store, &board);
                }
                (None, busy)
            }
        };
        followed.push(Followed {
            board,
            result,
            busy,
        });
    }
    Ok(followed)
}

fn lock_path(store: &Store, board_id: i64) -> anyhow::Result<PathBuf> {
    let path = store.path().context("the connection belongs to a file")?;
    Ok(path.with_extension(format!("hub-follow-{board_id}.lock")))
}

/// `None` if another process has it.
fn lock(path: &Path) -> anyhow::Result<Option<FileLock>> {
    let is_stuck = Busy::at(path).is_some_and(|busy| busy.is_stuck());
    // Another minute makes no difference then.
    let limit = if is_stuck { Duration::ZERO } else { LOCK_LIMIT };
    // What is in there says who has the lock, so it stays.
    let mut options = File::options();
    let options = options.create(true).truncate(false).write(true);
    let lock = options
        .open(path)
        .map_err(TryLockError::Error)
        .and_then(|file| FileLock::exclusive_within(file, limit));
    match lock {
        Ok(lock) => {
            // It is only there for `Busy`.
            let _ = lock.write(&format!("{} {}\n", std::process::id(), Timestamp::now()));
            Ok(Some(lock))
        }
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => {
            Err(error).with_context(|| format!("lock {}", path.display()))
        }
    }
}

fn follow_board(
    store: &mut Store,
    board: &JoinedBoard,
) -> anyhow::Result<Option<(ReceivedBase, anyhow::Result<FastForward>)>> {
    loop {
        let Some(mut base) = store.received_base(&board.hub_id)? else {
            return Ok(None);
        };
        let result = take_over(store, board, &base);
        let not_followed = not_followed_of_result(&base.branch, &result);
        let told = tell_what_is_here(store, board, &mut base, not_followed.as_ref());
        let result = result.and_then(|outcome| told.map(|()| outcome));
        base.problem = result
            .as_ref()
            .err()
            .map(|error| one_line_reason(&format!("{error:#}")));
        // Its commits and the reason why it does not follow can change without a new `base`,
        // so the next look is a little less than a minute later, also when it has followed.
        let try_at = Some(Timestamp::now() + AGAIN_AFTER);
        // If it is not recorded, another message has come meanwhile.
        if store.record_followed_base(&base, try_at)? {
            return Ok(Some((base, result)));
        }
    }
}

/// Keep what has arrived at `refs/remotes/hub/`, and have the branch follow. It can be repeated.
fn take_over(
    store: &Store,
    board: &JoinedBoard,
    base: &ReceivedBase,
) -> anyhow::Result<FastForward> {
    let repo = repo_of(store, board.board_id)?;
    let to = Destination::Branch(&base.branch);
    // An item that has just been dispatched may take in the same commits. Git only waits for a
    // moment while another process changes a branch, and one of the two would fail.
    let alone = hold_worktrees(&repo, CREATION_LIMIT)?;
    let received = match (bundle::receive(&repo, None, &base.commit, to), &base.file) {
        // The first time, it is only in the Bundle.
        (Err(BundleError::MissingCommits(_)), Some(name)) => {
            let file = Files::of(store)?.path(name);
            let bundle = Bundle {
                file: &file,
                sha256: name,
            };
            bundle::receive(&repo, Some(bundle), &base.commit, to)
        }
        (received, _) => received,
    };
    drop(alone);
    received?;
    if let Some(error) = git_version::too_old() {
        return Err(error.into());
    }
    fast_forward(&repo, &base.branch)
}

/// Tell the Main Machine which commits are here after a message from it, and then again
/// whenever they or the reason why the branch did not follow have changed.
fn tell_what_is_here(
    store: &mut Store,
    board: &JoinedBoard,
    base: &mut ReceivedBase,
    not_followed: Option<&NotFollowed>,
) -> anyhow::Result<()> {
    let repo = repo_of(store, board.board_id)?;
    let here = commits_of(&repo, &base.branch)?;
    let says_the_same =
        base.told.as_ref() == Some(&here) && base.told_not_followed.as_ref() == not_followed;
    if !says_the_same {
        tell_with(
            store,
            &board.hub_id,
            &board.main_machine_id,
            &here,
            not_followed,
        )?;
        base.told = Some(here);
        base.told_not_followed = not_followed.cloned();
    }
    Ok(())
}

/// Tell the Main Machine that the update here has made no progress for a long time, while another
/// process holds the lock of the board.
fn tell_busy(store: &mut Store, board: &JoinedBoard) -> anyhow::Result<()> {
    let Some(mut base) = store.received_base(&board.hub_id)? else {
        return Ok(());
    };
    let repo = repo_of(store, board.board_id)?;
    let at = rev_parse(&repo, &format!("refs/heads/{}", base.branch));
    if at.as_deref() == Some(base.commit.as_str()) {
        return Ok(());
    }
    let here = commits_of(&repo, &base.branch)?;
    let busy = not_followed_of(
        &base.branch,
        not_followed::BUSY,
        "the update is waiting for a merge in this repository, or Git is not answering".to_string(),
    );
    if base.told.as_ref() == Some(&here) && base.told_not_followed.as_ref() == Some(&busy) {
        return Ok(());
    }
    tell_with(
        store,
        &board.hub_id,
        &board.main_machine_id,
        &here,
        Some(&busy),
    )?;
    base.told = Some(here);
    base.told_not_followed = Some(busy);
    store.record_told_base(&base)?;
    Ok(())
}

fn not_followed_of(branch: &str, code: &str, reason: String) -> NotFollowed {
    NotFollowed {
        branch: branch.to_string(),
        code: code.to_string(),
        reason: one_line_reason(&reason),
    }
}

/// A reason on one line, without the random names of temporary directories. Git errors can
/// have several lines and name the temporary directory of an attempt, which changes from one
/// attempt to the next. Only line breaks and the whitespace around them become one space;
/// whitespace within a line stays as it is, so that paths in commands keep their spaces.
pub fn one_line_reason(reason: &str) -> String {
    let reason = bundle::without_temporary_paths(reason);
    let mut out = String::with_capacity(reason.len());
    let mut rest = reason.as_str();
    while !rest.is_empty() {
        let whitespace = rest.starts_with(|c: char| c.is_whitespace());
        let end = rest
            .find(|c: char| c.is_whitespace() != whitespace)
            .unwrap_or(rest.len());
        let run = &rest[..end];
        if whitespace && (run.contains('\n') || run.contains('\r')) {
            out.push(' ');
        } else {
            out.push_str(run);
        }
        rest = &rest[end..];
    }
    out.trim().to_string()
}

fn not_followed_of_result(
    branch: &str,
    result: &anyhow::Result<FastForward>,
) -> Option<NotFollowed> {
    match result {
        Ok(FastForward::Unchanged | FastForward::Advanced(_)) => None,
        Ok(FastForward::Stayed { reason, .. }) => {
            Some(not_followed_of(branch, reason.code(), reason.to_string()))
        }
        Err(error) => Some(not_followed_of_error(branch, error)),
    }
}

fn not_followed_of_error(branch: &str, error: &anyhow::Error) -> NotFollowed {
    let code = if matches!(
        error.downcast_ref::<BundleError>(),
        Some(BundleError::MissingCommits(_))
    ) {
        not_followed::NOT_ARRIVED
    } else if error.is::<NoAnswer>() {
        not_followed::BUSY
    } else if error.is::<GitTooOld>() {
        not_followed::GIT_TOO_OLD
    } else if error.is::<FilesLeft>() {
        not_followed::HALF_WRITTEN
    } else if error.is::<WriteFailed>() {
        not_followed::WRITE_FAILED
    } else {
        not_followed::FAILED
    };
    not_followed_of(branch, code, format!("{error:#}"))
}

/// Why the Base Branch of a joined board does not follow right now, as this computer would tell
/// its Main Machine. `None` if it follows, or if no `base` has arrived yet.
pub fn not_followed_now(store: &Store, hub_board_id: &str, repo: &Path) -> Option<NotFollowed> {
    let base = store.received_base(hub_board_id).ok().flatten()?;
    let branch = base.branch.clone();
    let at = rev_parse(repo, &format!("refs/heads/{branch}"));
    if at.as_deref() == Some(base.commit.as_str()) {
        return None;
    }
    let arrived = rev_parse(repo, &Destination::Branch(&branch).reference());
    if arrived.as_deref() != Some(base.commit.as_str()) {
        let reason = base.problem.clone().unwrap_or_else(|| {
            format!(
                "the commits of {} are not here yet",
                short_commit(&base.commit)
            )
        });
        return Some(not_followed_of(&branch, not_followed::NOT_ARRIVED, reason));
    }
    match follow::look(repo, &branch) {
        Ok(FastForward::Unchanged) => None,
        Ok(FastForward::Advanced(_)) => Some(not_followed_of(
            &branch,
            not_followed::FAILED,
            "the branch has not followed yet".to_string(),
        )),
        Ok(FastForward::Stayed { reason, .. }) => {
            Some(not_followed_of(&branch, reason.code(), reason.to_string()))
        }
        Err(error) => Some(not_followed_of_error(&branch, &error)),
    }
}

/// How far the Base Branch of a joined board is here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseHere {
    pub branch: String,
    /// Where it is on the Main Machine, as far as this computer has heard.
    pub commit: String,
    /// What the branch would come to now. `None` if the commits have not arrived.
    pub outcome: Option<FastForward>,
    /// What went wrong when it was last tried.
    pub problem: Option<String>,
    /// The process that has been at it for so long that nothing goes on any more.
    pub stuck: Option<Busy>,
}

/// `None` if the Main Machine has not said anything about it yet.
pub fn base_here(store: &Store, board: &JoinedBoard) -> anyhow::Result<Option<BaseHere>> {
    let Some(base) = store.received_base(&board.hub_id)? else {
        return Ok(None);
    };
    let repo = repo_of(store, board.board_id)?;
    let arrived = rev_parse(&repo, &Destination::Branch(&base.branch).reference());
    let outcome = if arrived.as_ref() == Some(&base.commit) {
        Some(follow::look(&repo, &base.branch)?)
    } else {
        None
    };
    let busy = Busy::at(&lock_path(store, board.board_id)?);
    Ok(Some(BaseHere {
        branch: base.branch,
        commit: base.commit,
        outcome,
        problem: base.problem.map(|problem| one_line_reason(&problem)),
        stuck: busy.filter(Busy::is_stuck),
    }))
}

/// How far the Base Branch of a Shared Board is on the Machines that have joined it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseElsewhere {
    pub branch: String,
    /// Where it is here.
    pub commit: String,
    /// By the names of the Machines, in their order.
    pub machines: Vec<(String, Place)>,
}

/// Where the branch of another Machine is, as far as it has told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub state: PlaceState,
    /// Whether it has all commits, wherever its branch is.
    pub has_arrived: bool,
    /// How many commits of the Base Branch here it lacks, if that is known.
    pub behind: Option<usize>,
    /// Why its branch did not follow, as it last told. `None` if it followed, or if the Machine
    /// is an older version that does not tell.
    pub not_followed: Option<NotFollowed>,
    /// Why the last message about the Base Branch to it was refused, if it was.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceState {
    UpToDate,
    /// It lacks this number of commits.
    Behind(usize),
    /// It has commits that are not here, so nobody here can tell how many it lacks.
    OwnCommits,
    /// It is at a commit that the branch here does not contain any more, and lacks this number
    /// of others.
    Rewritten(usize),
}

/// `None` if nobody has joined the board. Then nothing is read either.
pub fn base_elsewhere(
    store: &Store,
    board: &SharedBoard,
    config: &Config,
) -> anyhow::Result<Option<BaseElsewhere>> {
    let told = store.commits_of_machines(&board.hub_id)?;
    if told.is_empty() {
        return Ok(None);
    }
    let base = base_branch(store, board, config)?;
    let mut machines = Vec::new();
    for told in told {
        let problem = store.refused_base_problem(&board.hub_id, &told.machine_id)?;
        let name = store
            .machine_name(&told.machine_id)?
            .unwrap_or(told.machine_id);
        machines.push((
            name,
            place(&base, &told.commits, told.not_followed, problem)?,
        ));
    }
    machines.sort_by(|one, other| one.0.cmp(&other.0));
    Ok(Some(BaseElsewhere {
        branch: base.branch,
        commit: base.commit,
        machines,
    }))
}

/// `commits` are those that a Machine has told of: first the one that its branch is at.
fn place(
    base: &BaseBranch,
    commits: &[String],
    not_followed: Option<NotFollowed>,
    problem: Option<String>,
) -> anyhow::Result<Place> {
    let BaseBranch { repo, commit, .. } = base;
    let at = commits.first().filter(|it| is_commit_id(it));
    let state = match at.filter(|at| rev_parse(repo, at).is_some()) {
        None => PlaceState::OwnCommits,
        Some(at) if at == commit => PlaceState::UpToDate,
        Some(at) => {
            let behind = count(repo, &[commit, &format!("^{at}")])?;
            if branch_is_merged(repo, at, commit)? {
                PlaceState::Behind(behind)
            } else {
                PlaceState::Rewritten(behind)
            }
        }
    };
    let behind = match state {
        PlaceState::UpToDate => Some(0),
        PlaceState::Behind(behind) | PlaceState::Rewritten(behind) => Some(behind),
        // Only for one that tells why: then its older commits name one that is here.
        PlaceState::OwnCommits if not_followed.is_some() => {
            let known = commits.iter().find(|it| rev_parse(repo, it).is_some());
            match known {
                Some(known) => Some(count(repo, &[commit, &format!("^{known}")])?),
                None => None,
            }
        }
        PlaceState::OwnCommits => None,
    };
    Ok(Place {
        state,
        has_arrived: commits.contains(commit),
        behind,
        not_followed,
        problem,
    })
}

/// What the Main Machine says about why the Base Branch of a Machine did not follow: what is
/// wrong, with the Machine's own reason, and what the human can do there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotFollowedText {
    pub what: Message,
    pub advice: Message,
}

/// How the Main Machine puts a [`NotFollowed`] into words. The English is for the CLI; the TUI
/// translates it. A code that this build does not know is shown as its `reason`.
pub fn not_followed_text(not_followed: &NotFollowed, machine: &str) -> NotFollowedText {
    let branch = not_followed.branch.as_str();
    let reason = one_line_reason(&not_followed.reason);
    let machine_text = |template: &'static str| Message::new(template, [machine.to_string()]);
    let (what, advice) = match not_followed.code.as_str() {
        not_followed::NOT_ARRIVED => (
            Message::new("the commits have not arrived yet", []),
            Message::new("the main machine sends them again by itself", []),
        ),
        not_followed::NO_BRANCH => (
            Message::new("there is no branch {} there", [branch.to_string()]),
            machine_text("create the branch on {} or choose another base branch"),
        ),
        not_followed::UNFINISHED => (
            Message::new("a merge, rebase or cherry-pick is not finished there", []),
            machine_text("finish or abort it on {}"),
        ),
        not_followed::OWN_COMMITS => (
            Message::new(
                "the branch has commits of its own that the main machine does not have",
                [],
            ),
            machine_text("merge or reset them on {} if you want it to follow"),
        ),
        not_followed::REWRITTEN => (
            Message::new("the history was rewritten on the main machine", []),
            Message::new(
                "on {} run `git reset --keep hub/{}` if you need none of the old commits",
                [machine.to_string(), shell_word(branch)],
            ),
        ),
        not_followed::UNCOMMITTED_CHANGES => (
            Message::new("the checkout has uncommitted changes", []),
            machine_text("commit, stash or undo them on {}"),
        ),
        not_followed::UNTRACKED_FILES => (
            Message::new("untracked files are in the way of new files", []),
            machine_text("move, remove or ignore them on {}"),
        ),
        not_followed::HALF_WRITTEN => (
            Message::new("some files could not be put back after a failed update", []),
            machine_text("on {} follow the reason to commit, stash or undo the files"),
        ),
        not_followed::WRITE_FAILED => (
            Message::new("writing files failed", []),
            machine_text("check disk space or Git LFS on {}; it tries again by itself"),
        ),
        not_followed::GIT_TOO_OLD => (
            Message::new("Git is too old there", []),
            machine_text("update Git on {}"),
        ),
        not_followed::BUSY => (
            Message::new("the update has made no progress for a long time", []),
            machine_text("check for a long merge or a stuck Git on {}; it tries again by itself"),
        ),
        _ => {
            let what = if reason.is_empty() {
                Message::new("the branch did not follow there", [])
            } else {
                Message::verbatim(reason)
            };
            return NotFollowedText {
                what,
                advice: machine_text("run `herdr-scrum hub status` on {}"),
            };
        }
    };
    let what = if reason.is_empty() {
        what
    } else {
        Message::parts("{}: {}", vec![Value::Message(what), Value::from(reason)])
    };
    NotFollowedText { what, advice }
}

/// The progress of a Machine's branch on the Base Branch, as a translatable sentence.
fn progress_message(place: &Place) -> Message {
    let count = |n: usize| n.to_string();
    match (place.state, place.behind) {
        (PlaceState::UpToDate, _) => Message::new("up to date", []),
        (PlaceState::OwnCommits, None) => Message::new("has commits of its own", []),
        (PlaceState::OwnCommits, Some(0)) => {
            Message::new("not behind, with commits of its own", [])
        }
        (PlaceState::OwnCommits, Some(n)) => match n {
            1 => Message::new("{} commit behind, with commits of its own", [count(n)]),
            _ => Message::new("{} commits behind, with commits of its own", [count(n)]),
        },
        (_, Some(0)) => Message::new("not behind", []),
        (_, Some(n)) => match n {
            1 => Message::new("{} commit behind", [count(n)]),
            _ => Message::new("{} commits behind", [count(n)]),
        },
        (_, None) => Message::new("stays as it is", []),
    }
}

/// A sentence for `hub status` and the board about a Machine whose Base Branch did not follow.
/// `None` if it followed, or if the Machine is an older version that does not tell.
pub fn not_followed_report(place: &Place, machine: &str, fallback_branch: &str) -> Option<Message> {
    let not_followed = place.not_followed.as_ref()?;
    let branch = if not_followed.branch.is_empty() {
        fallback_branch
    } else {
        &not_followed.branch
    };
    let text = not_followed_text(not_followed, machine);
    Some(Message::parts(
        "{} on {}: {}; {}; {}",
        vec![
            Value::from(branch.to_string()),
            Value::from(machine.to_string()),
            Value::Message(progress_message(place)),
            Value::Message(text.what),
            Value::Message(text.advice),
        ],
    ))
}

/// Notices that the Base Branch of a Shared Board may have moved, whoever has done that. It
/// looks at the files in which Git keeps where a branch is, so it can be asked every few
/// seconds without starting a process each time.
#[derive(Debug, Default)]
pub(super) struct BaseWatch {
    /// By the ids of the boards: the directory of the repository's Git files, and what was
    /// found there the last time.
    seen: HashMap<i64, (PathBuf, Stamp)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    /// Says which branch the main checkout is on.
    head: String,
    files: [Option<(SystemTime, u64, u64)>; 3],
}

impl Stamp {
    fn of(git_dir: &Path, configured: Option<&str>) -> Self {
        let head = fs::read_to_string(git_dir.join("HEAD")).unwrap_or_default();
        let current = head.trim().strip_prefix("ref: refs/heads/");
        let branch = configured.or(current).unwrap_or_default();
        let branch = format!("refs/heads/{branch}");
        let files = [&*branch, "packed-refs", "reftable/tables.list"].map(|file| {
            let found = fs::metadata(git_dir.join(file)).ok()?;
            // Git replaces a file instead of writing into it.
            Some((found.modified().ok()?, found.ino(), found.len()))
        });
        Self { head, files }
    }
}

impl BaseWatch {
    /// Whether there may be something new for another Machine since the last call. The first
    /// look at a board counts as that. Nothing is read for a board that nobody has joined.
    pub fn has_news(&mut self, store: &Store, config: &dyn Fn() -> Config) -> bool {
        // If the database is busy, the next look finds it.
        let mut boards = store.shared_boards().unwrap_or_default();
        boards.retain(|board| {
            let told = store.commits_of_machines(&board.hub_id);
            told.is_ok_and(|told| !told.is_empty())
        });
        if boards.is_empty() {
            return false;
        }
        let config = config();
        let mut has_news = false;
        for board in boards {
            let known = self.seen.get(&board.board_id);
            let git_dir = known.map(|(git_dir, _)| git_dir.clone());
            let find = || git_dir_of(&repo_of(store, board.board_id).ok()?);
            let Some(git_dir) = git_dir.filter(|it| it.is_dir()).or_else(find) else {
                continue;
            };
            let configured = config.base_branch_for(&board.slug);
            let stamp = Stamp::of(&git_dir, configured.as_deref());
            has_news |= known.is_none_or(|(_, before)| *before != stamp);
            self.seen.insert(board.board_id, (git_dir, stamp));
        }
        has_news
    }
}

/// The directory that all checkouts of a repository share.
fn git_dir_of(repo: &Path) -> Option<PathBuf> {
    let directory = bundle::git(repo, &["rev-parse", "--git-common-dir"]).ok()?;
    Some(repo.join(bundle::line_of(&directory)))
}

#[cfg(test)]
mod tests;
