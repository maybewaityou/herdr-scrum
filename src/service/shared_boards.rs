//! Shared Boards on their Main Machine (ADR 0005): which ones the human shares, and the
//! copies that other Machines see.
//!
//! The Hub only gets a copy while another Machine has the board open or has just read it with a
//! command, and only if there is something new in it. Otherwise this computer confirms that the
//! last one is still the newest, so that a command there need not guess. That is part of the step
//! that every Machine does at least once a minute, see [`super::hub::check_in`]. Neither the board
//! nor any other command waits for it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use jiff::Timestamp;
use miniz_oxide::deflate::compress_to_vec_zlib;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::dispatch::queued;
use super::hub::{self, connection, limit, record_stop};
use super::messages::{Exchange, announce_shared};
use super::repo_board::missing_repo;
use super::take_back::guard_nothing_elsewhere;
use super::worktree::configured_or_current_branch;
use super::{shown_agents, shown_aliases, shown_colors, shown_queue};
use crate::config::Config;
use crate::domain::{Board, FailureKind, SharedBoard, copy_interval};
use crate::hub::{COPY_FORMAT, Hub, HubError, ListedBoard, Signed, sha256};
use crate::process;
use crate::store::{Store, StoreError};

/// How long all copies of one step may take. A Hub far away needs longer for a whole file
/// than for a question, but the others must not take this Machine for Offline meanwhile. A
/// copy that is not through by then goes on with the next step, where it stopped.
/// Messages that are passed on meanwhile have time of their own.
const COPY_LIMIT: Duration = Duration::from_secs(60);

/// From one round of confirmations to the next, there is this much for each board that somebody
/// looks at. The Hub takes no more than 600 calls of a Machine in a minute, and most of these are
/// for the rest of the steps.
const BETWEEN_CONFIRMATIONS: Duration = Duration::from_millis(300);

/// Higher ones take several times as long for a few percent.
const COMPRESSION: u8 = 6;

/// Show a board on the other Machines, with this computer as its Main Machine. Another time
/// this repairs what the Hub does not know any more.
pub fn share(store: &mut Store, board: &Board, config: &Config) -> anyhow::Result<()> {
    let (credentials, link) = connection(store)?;
    if store.joined_board(board.id)?.is_some() {
        return Err(StoreError::BoardJoined(board.slug.clone()).into());
    }
    if missing_repo(board).is_some() {
        bail!(
            "board {} cannot be shared: there is no directory at its repository {} any more",
            board.slug,
            board.repo_root.as_deref().unwrap_or("-")
        );
    }
    let repo = board.repo_root.as_deref().with_context(|| {
        format!(
            "board {} cannot be shared, because it has no repository; the other machines find \
             their clone of it by its first commit",
            board.slug
        )
    })?;
    let base = config.base_branch_for(&board.slug);
    let root = root_commit(Path::new(repo), base.as_deref())?;
    let hub_id = hub::hub(&credentials)
        .share_board(&board.slug, &board.name, &root)
        .inspect_err(|error| record_stop(store, Some(&link), error))
        .with_context(|| format!("share board {}", board.slug))?;
    store.share_board(board.id, &hub_id)?;
    NewCopy::forget(store, board.id);
    Ok(())
}

/// Have the Hub delete what it has of a board, and give it nothing any more. `false` if the
/// board was not shared. Refused while another Machine has an item of it, whose report could
/// not come any more.
pub fn unshare(store: &mut Store, board: &Board) -> anyhow::Result<bool> {
    let Some(shared) = store.shared_board(board.id)? else {
        return Ok(false);
    };
    let refused = format!("board {} cannot be unshared yet", board.slug);
    guard_nothing_elsewhere(store, &refused, |there| there.item.board_id == board.id)?;
    let (credentials, link) = connection(store)?;
    match hub::hub(&credentials).unshare_board(&shared.hub_id) {
        Ok(()) => {}
        // The Hub has done so when this computer was revoked.
        Err(error @ HubError::Revoked) => record_stop(store, Some(&link), &error),
        Err(error) => {
            record_stop(store, Some(&link), &error);
            return Err(error).with_context(|| format!("board {} is still shared", board.slug));
        }
    }
    store.unshare_board(board.id)?;
    NewCopy::forget(store, board.id);
    Ok(true)
}

/// The first commit of a repository, by which another Machine knows its own clone of it. If
/// there are several, it is the last one that Git names, as the protocol wants it.
pub(super) fn root_commit(repo: &Path, base: Option<&str>) -> anyhow::Result<String> {
    let git = |args: &[&str]| -> anyhow::Result<String> {
        let output = process::output(Command::new("git").arg("-C").arg(repo).args(args))
            .context("run git")?;
        if !output.status.success() {
            let error = String::from_utf8_lossy(&output.stderr);
            bail!("git {}: {}", args.join(" "), error.trim());
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    };
    if git(&["rev-parse", "--is-shallow-repository"])? == "true" {
        bail!(
            "{} is a shallow clone, which lacks its first commit; run `git fetch --unshallow` \
             there first",
            repo.display()
        );
    }
    let branch = configured_or_current_branch(repo, base)?;
    // Git resolves the Base Branch by whatever name it has.
    let roots = git(&[
        "rev-list",
        "--max-parents=0",
        "--end-of-options",
        &branch,
        "--",
    ])
    .with_context(|| format!("look for the first commit of {}", repo.display()))?;
    let root = roots.lines().last();
    Ok(root
        .context("the repository has no commit yet")?
        .to_string())
}

/// Give the Hub a new copy of every Shared Board that another Machine has open and that has
/// changed, and confirm that it has the newest one of the others. Returns how soon this wants to be
/// asked again; `None` leaves it at a minute.
///
/// This is a part of the step, which began at `begun`, so only one process at a time does it. In
/// the middle of a copy, `exchange` goes on with the messages. What goes wrong with a copy is
/// recorded for `hub status` and for the board. An error is about the Hub as a whole, or about the
/// database.
///
/// `keeps_replaced` says whether the Hub keeps Replaced Copies for a while, see
/// [`SharedBoard::pause_after`].
pub(super) fn hand_over_copies(
    store: &mut Store,
    exchange: &mut Exchange<'_>,
    keeps_replaced: bool,
    begun: Instant,
) -> anyhow::Result<Option<Duration>> {
    let shared = store.shared_boards()?;
    if shared.is_empty() {
        return Ok(None);
    }
    let me = exchange.me;
    // Only what is read after this is as of the time in it.
    let listed = exchange.hub.within(limit()).boards()?;
    let mut wanted = Vec::new();
    for board in shared {
        let is_it = |other: &&ListedBoard| other.id == board.hub_id && other.main_machine_id == me;
        let on_hub = listed.iter().find(is_it);
        if let Some(on_hub) = on_hub {
            store.keep_machines(&board.hub_id, &on_hub.machine_ids)?;
        }
        match on_hub {
            Some(on_hub) if on_hub.copy_wanted => {
                wanted.push((board.board_id, on_hub.server_time.clone()));
            }
            // Nobody misses what could not be sent.
            Some(_) if board.problem.is_some() => store.record_copy_problem(&board, None)?,
            Some(_) => {}
            None => {
                let text = format!(
                    "the hub does not share this board any more; `herdr-scrum boards share {}` \
                     shares it again",
                    board.slug
                );
                if board.problem.as_ref().is_none_or(|it| it.text != text) {
                    let problem = board.failed(Timestamp::now(), text, FailureKind::Permanent);
                    store.record_copy_problem(&board, Some(&problem))?;
                }
                // The Hub knows no joined Machine any more, so nothing can be dispatched.
                NewCopy::forget(store, board.board_id);
                store.keep_machines(&board.hub_id, &[])?;
                if let Some(own) = store.board_by_id(board.board_id)?
                    && queued::give_up_not_shared(store, &own, exchange.config)?
                {
                    announce_shared(store, exchange.config);
                }
            }
        }
    }
    let Ok(boards @ 1..) = u32::try_from(wanted.len()) else {
        return Ok(None);
    };

    let pause = BETWEEN_CONFIRMATIONS * boards;
    let step = CopyStep {
        hub: exchange.hub.within(COPY_LIMIT),
        keeps_replaced,
        // The Live Connection leaves a second between two steps in any case.
        confirms: pause <= Duration::from_secs(1) || store.begin_confirmations(begun, pause),
    };
    let mut next = Duration::MAX;
    for (id, as_of) in wanted {
        // The human may have ended it while the copy of another board was on its way.
        let Some(board) = store.shared_board(id)? else {
            continue;
        };
        let shown: anyhow::Result<()> = if exchange.settings_known {
            shown_aliases::show(store, exchange.config)
                .and_then(|()| shown_colors::show(store, exchange.config))
                .map_err(anyhow::Error::from)
                .and_then(|()| {
                    shown_queue::show(store, exchange.config, id).map_err(anyhow::Error::from)
                })
                .and_then(|()| shown_agents::show(store, exchange.config, id))
                .and_then(|()| show_allowed(store, exchange.config))
        } else {
            Ok(())
        };
        let mut done =
            shown.and_then(|()| step.keep_current(store, exchange, &board, as_of.as_deref()));
        if as_of.is_some() && done.as_ref().is_err_and(is_bad_request) {
            // The clock of the Hub may have been set back since it was asked for the time.
            // The copy on hand was read before the new time, so a new one is made.
            NewCopy::forget(store, board.board_id);
            let listed = exchange.hub.within(limit()).boards()?;
            let on_hub = listed.into_iter().find(|other| other.id == board.hub_id);
            let as_of = on_hub.and_then(|on_hub| on_hub.server_time);
            done = step.keep_current(store, exchange, &board, as_of.as_deref());
        }
        next = next.min(match done {
            // As often as the protocol wants it, however long this step has taken.
            Ok(Done::Confirmed) => copy_interval().max(pause).saturating_sub(begun.elapsed()),
            Ok(Done::HandedOver) => copy_interval(),
            Ok(Done::Waits(wait)) => wait.max(copy_interval()),
            Err(error) => {
                // The database may be busy, for example.
                let cause = error.downcast_ref::<HubError>();
                let kind = match cause {
                    Some(error) if !error.is_temporary() => FailureKind::Permanent,
                    _ => FailureKind::Temporary,
                };
                let now = Timestamp::now();
                let problem = board.failed(now, format!("{error:#}"), kind);
                store.record_copy_problem(&board, Some(&problem))?;
                Duration::try_from(problem.retry_at.duration_since(now))?
            }
        });
    }
    Ok((next < Duration::MAX).then_some(next))
}

/// Have the next copies say which Machines may change the boards here, so that the board there knows
/// whether it is only to be looked at. Whether one of them really may is up to the settings at the
/// time when it asks.
fn show_allowed(store: &mut Store, config: &Config) -> anyhow::Result<()> {
    let mut allowed = config.allowed_machines();
    // It needs nobody's permission.
    if let Some(hub) = store.hub()? {
        allowed.remove(&hub.name);
    }
    Ok(store.show_allowed_machines(&allowed)?)
}

/// Ask the Hub now which Machines have joined the boards of this computer. Every step takes that
/// down as well, after it has got the messages: one that has just joined may have written already.
pub(super) fn look_who_has_joined(store: &mut Store) -> anyhow::Result<()> {
    let (credentials, link) = connection(store)?;
    let listed = hub::hub(&credentials).boards()?;
    for board in store.shared_boards()? {
        let is_it = |other: &&ListedBoard| {
            other.id == board.hub_id && other.main_machine_id == link.machine_id
        };
        if let Some(on_hub) = listed.iter().find(is_it) {
            store.keep_machines(&board.hub_id, &on_hub.machine_ids)?;
        }
    }
    Ok(())
}

fn is_bad_request(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<HubError>()
        .is_some_and(HubError::is_bad_request)
}

/// How one step sees to it that the Hub has the newest copies.
struct CopyStep {
    hub: Hub,
    keeps_replaced: bool,
    /// Whether it says which ones still are the newest.
    confirms: bool,
}

/// What became of a board in one step.
enum Done {
    /// It is as in the copy that the Hub has.
    Confirmed,
    /// The Hub has a new copy, or an older Hub has the newest one.
    HandedOver,
    /// It is too soon for the next copy.
    Waits(Duration),
}

/// A copy that the Hub does not have.
struct NewCopy {
    /// [`Store::data_version`] and [`Store::own_writes`] from before and after it was made, if
    /// it was made in this process.
    version: Option<i64>,
    written: Option<u64>,
    at: Timestamp,
    file: Vec<u8>,
    sha256: String,
    schema_version: i64,
    /// The time of the Hub's list after which the board was read, for `setCopy`.
    as_of: Option<String>,
    /// Whether it is already kept as the copy on hand, in which case it is not written again.
    is_kept: bool,
}

/// What belongs to a copy on hand, before its bytes.
#[derive(Debug, Serialize, Deserialize)]
struct KeptCopy {
    hub_id: String,
    sha256: String,
    made_at: String,
    schema_version: i64,
    as_of: Option<String>,
}

/// Where the copies on hand of a database are kept, next to it.
fn copies_on_hand(store: &Store) -> Option<PathBuf> {
    store.path().map(|path| path.with_file_name("hub-copies"))
}

impl NewCopy {
    /// The board as it is now. `None` if that is what `last` has, the SHA-256 of a copy.
    fn of(
        store: &mut Store,
        board: &SharedBoard,
        last: Option<&str>,
        as_of: Option<&str>,
    ) -> anyhow::Result<Option<Self>> {
        let version = store.data_version()?;
        let at = board.time_of_copy(Timestamp::now());
        let copy = store.copy_of_board(board.board_id)?;
        let written = store.own_writes();
        let file = compress_to_vec_zlib(&copy.database, COMPRESSION);
        let sha256 = sha256(&file);
        if last == Some(&*sha256) {
            // What has changed belongs to another board, or to this computer.
            store.remember_copy(board.board_id, version);
            return Ok(None);
        }
        Ok(Some(Self {
            version: Some(version),
            written: Some(written),
            at,
            file,
            sha256,
            schema_version: copy.schema_version,
            as_of: as_of.map(str::to_string),
            is_kept: false,
        }))
    }

    /// The copy that an earlier attempt began to send, unless none is there or it belongs to
    /// another board or was damaged.
    fn load(store: &Store, board: &SharedBoard) -> anyhow::Result<Option<Self>> {
        let Some(path) = Self::path(store, board.board_id) else {
            return Ok(None);
        };
        let contents = match fs::read(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error).with_context(|| format!("read {}", path.display()));
            }
        };
        let Some(end) = contents.iter().position(|byte| *byte == b'\n') else {
            let _ = fs::remove_file(&path);
            return Ok(None);
        };
        let head: KeptCopy = match serde_json::from_slice(&contents[..end]) {
            Ok(head) => head,
            Err(_) => {
                let _ = fs::remove_file(&path);
                return Ok(None);
            }
        };
        let file = contents[end + 1..].to_vec();
        let at: Option<Timestamp> = head.made_at.parse().ok();
        let is_valid = head.hub_id == board.hub_id && sha256(&file) == head.sha256 && at.is_some();
        if !is_valid {
            let _ = fs::remove_file(&path);
            return Ok(None);
        }
        if board.copied_sha256.as_deref() == Some(&head.sha256) {
            // The Hub has it already, as when the process ended before the file was removed.
            let _ = fs::remove_file(&path);
            return Ok(None);
        }
        Ok(Some(Self {
            version: None,
            written: None,
            at: at.expect("checked"),
            file,
            sha256: head.sha256,
            schema_version: head.schema_version,
            as_of: head.as_of,
            is_kept: true,
        }))
    }

    fn path(store: &Store, board_id: i64) -> Option<PathBuf> {
        copies_on_hand(store).map(|directory| directory.join(board_id.to_string()))
    }

    /// Keep it for the next attempt, so that a slow upload goes on where it stopped rather
    /// than beginning a new copy from the start.
    fn keep(&mut self, store: &Store, board: &SharedBoard) -> anyhow::Result<()> {
        if self.is_kept {
            return Ok(());
        }
        let Some(path) = Self::path(store, board.board_id) else {
            self.is_kept = true;
            return Ok(());
        };
        let context = || format!("write {}", path.display());
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory).with_context(context)?;
        }
        let head = KeptCopy {
            hub_id: board.hub_id.clone(),
            sha256: self.sha256.clone(),
            made_at: self.at.to_string(),
            schema_version: self.schema_version,
            as_of: self.as_of.clone(),
        };
        let mut contents = serde_json::to_vec(&head)?;
        contents.push(b'\n');
        contents.extend(&self.file);
        let new = path.with_extension("new");
        fs::write(&new, contents).with_context(context)?;
        fs::rename(&new, &path).with_context(context)?;
        self.is_kept = true;
        Ok(())
    }

    fn forget(store: &Store, board_id: i64) {
        if let Some(path) = Self::path(store, board_id) {
            let _ = fs::remove_file(path);
        }
    }
}

/// Remove all copies on hand, now that this computer is not connected any more.
pub(super) fn forget_pending(store: &Store) {
    if let Some(directory) = copies_on_hand(store) {
        let _ = fs::remove_dir_all(directory);
    }
}

impl CopyStep {
    /// Give the Hub the board as it is now, or confirm that it has that already. Its answer from
    /// `as_of` has come before this, see [`ListedBoard::server_time`].
    fn keep_current(
        &self,
        store: &mut Store,
        exchange: &mut Exchange<'_>,
        board: &SharedBoard,
        as_of: Option<&str>,
    ) -> anyhow::Result<Done> {
        let wait = board.next_copy_in(Timestamp::now());
        // Otherwise it can still turn out that there is nothing to wait for.
        let is_of_no_use =
            || as_of.is_none() || board.problem.is_some() || store.has_known_change(board);
        if !wait.is_zero() && is_of_no_use() {
            return Ok(Done::Waits(wait));
        }
        let time_left = self.hub.time_left();
        // A copy that an earlier attempt began to send comes first, even if the board has
        // changed since: otherwise a slow upload would begin anew every time and never end.
        if let Some(pending) = NewCopy::load(store, board)? {
            if !wait.is_zero() {
                store.remember_change(board);
                return Ok(Done::Waits(wait));
            }
            self.send(store, exchange, board, pending, time_left)?;
            return Ok(Done::HandedOver);
        }
        let last = board.copied_sha256.as_deref();
        let mut new = None;
        if store.may_differ_from_copy(board.board_id)? {
            new = NewCopy::of(store, board, last, as_of)?;
        }
        if new.is_none() {
            let is_there = match (as_of, last) {
                (Some(as_of), Some(last)) if self.confirms => {
                    confirm(exchange.hub, board, last, as_of)?
                }
                _ => true,
            };
            if is_there {
                if board.problem.is_some() {
                    store.record_copy_problem(board, None)?;
                }
                return Ok(match as_of {
                    Some(_) => Done::Confirmed,
                    None => Done::HandedOver,
                });
            }
            // It may have lost the last one, for example with a backup that was restored.
            new = NewCopy::of(store, board, None, as_of)?;
        }
        let Some(new) = new else {
            return Ok(Done::HandedOver);
        };
        if !wait.is_zero() {
            store.remember_change(board);
            return Ok(Done::Waits(wait));
        }
        self.send(store, exchange, board, new, time_left)?;
        Ok(Done::HandedOver)
    }

    /// `time_left` is what there was of the time for all copies before this one was made.
    fn send(
        &self,
        store: &mut Store,
        exchange: &mut Exchange<'_>,
        board: &SharedBoard,
        mut new: NewCopy,
        time_left: Duration,
    ) -> anyhow::Result<()> {
        new.keep(store, board)?;
        let hub = &self.hub;
        let payload = json!({
            "format": COPY_FORMAT,
            "made_at": new.at.to_string(),
            "schema_version": new.schema_version,
            "program_version": env!("CARGO_PKG_VERSION"),
        })
        .to_string();
        let signed = Signed {
            kind: "copy",
            board_id: &board.hub_id,
            from: exchange.me,
            file: Some(&new.sha256),
            payload: &payload,
            ..Signed::default()
        };
        let signature = signed.sign(&exchange.credentials.key)?;
        let file = &new.file;
        let sha256 = &new.sha256;
        let mut upload = || {
            hub.upload(&board.hub_id, sha256, file, || {
                hub.meanwhile(|| exchange.keep_up(store));
                true
            })
        };
        // However long the file takes, this stays the time before the board was read.
        let set_copy = || {
            hub.set_copy(
                &board.hub_id,
                sha256,
                &payload,
                &signature,
                new.as_of.as_deref(),
            )
        };
        let sent: anyhow::Result<()> = (|| {
            upload()?;
            match set_copy() {
                // The Hub has cleaned up in between.
                Err(HubError::FileIncomplete) => {
                    upload()?;
                    set_copy()?;
                }
                result => result?,
            }
            Ok(())
        })();
        if let Err(error) = sent {
            // A file that the Hub refuses for good, or one that is older than the copy that the
            // Hub has, will not arrive by trying the same again.
            let give_up = error.downcast_ref::<HubError>().is_some_and(|error| {
                matches!(error, HubError::NotCurrentCopy)
                    || (error != &HubError::FileIncomplete && !error.is_temporary())
            });
            if give_up {
                NewCopy::forget(store, board.board_id);
            }
            return Err(error);
        }
        NewCopy::forget(store, board.board_id);
        // By a message, which this store has written like everything here.
        let has_changed = match (new.written, new.version) {
            (Some(written), Some(_)) => store.own_writes() != written,
            _ => true,
        };
        // Without the messages that were passed on meanwhile, and without what an earlier attempt
        // has sent of the same file.
        let took = time_left.saturating_sub(hub.time_left());
        let pause = board.pause_after(new.at, file.len(), took, self.keeps_replaced);
        store.record_copy(board, new.at, sha256, pause)?;
        if !has_changed && let Some(version) = new.version {
            store.remember_copy(board.board_id, version);
        }
        Ok(())
    }
}

/// Tell the Hub that the board was still as in its copy `last` when it was read after `as_of`.
/// `false` if the Hub has another copy, or none.
fn confirm(hub: &Hub, board: &SharedBoard, last: &str, as_of: &str) -> Result<bool, HubError> {
    let confirmed = hub.within(limit()).confirm_copy(&board.hub_id, last, as_of);
    match confirmed {
        Ok(()) => Ok(true),
        Err(HubError::NotCurrentCopy) => Ok(false),
        // The copy is there all the same, and the next step says so.
        Err(error) if error.is_temporary() => Ok(true),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    use std::sync::Barrier;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::{self, sleep};

    use jiff::SignedDuration;
    use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;
    use serde_json::Value;

    use super::super::hub::tests::{Computer, error};
    use crate::domain::shared_board::COPY_INTERVAL;
    use crate::domain::{ItemKind, NewItem, Status};
    use crate::hub::Secret;
    use crate::service::live_connection;
    use crate::service::start_queue::{QueueFor, QueuedAgent};
    use crate::test_fake::write_fake;
    use crate::test_hub::{Copy, Fault, TestHub};

    pub fn git(repo: &Path, args: &[&str]) -> String {
        let mut git = Command::new("git");
        git.arg("-C").arg(repo).args(args);
        for (role, name) in [("AUTHOR", "a"), ("COMMITTER", "c")] {
            git.env(format!("GIT_{role}_NAME"), name);
            git.env(format!("GIT_{role}_EMAIL"), "test@example.com");
        }
        let output = process::output(&mut git).expect("run git");
        assert!(output.status.success(), "git {args:?}: {output:?}");
        let text = String::from_utf8(output.stdout).expect("utf-8");
        text.trim().to_string()
    }

    /// A board for a new repository with one commit, whose id is returned as well.
    pub fn board(computer: &mut Computer, slug: &str) -> (Board, String) {
        let repo = computer.dir.path().join(slug);
        std::fs::create_dir(&repo).expect("a directory");
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", slug]);
        let board = computer.store.get_or_create_board(slug, slug, Some(&repo));
        (board.expect("a board"), git(&repo, &["rev-parse", "HEAD"]))
    }

    pub fn add_item(store: &mut Store, board: &Board, title: &str) {
        add_item_for(store, board, title, None);
    }

    fn add_item_for(store: &mut Store, board: &Board, title: &str, machine: Option<&str>) {
        let item = NewItem {
            kind: ItemKind::Task,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: None,
            difficulty: None,
            labels: Vec::new(),
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
            machine: machine.map(str::to_string),
        };
        store.create_item(board.id, &item, None).expect("an item");
    }

    /// A computer that shares the board `demo`.
    pub fn main_machine(hub: &TestHub) -> (Computer, Board) {
        let mut mac = Computer::first(hub, "mac");
        let (demo, _) = board(&mut mac, "demo");
        share(&mut mac.store, &demo, &Config::default()).expect("share");
        (mac, demo)
    }

    /// The board in the newest copy, and the titles of its items.
    fn titles(hub: &TestHub, slug: &str) -> Vec<String> {
        let copy = hub.copies(slug).pop().expect("a copy");
        let file = hub.file(slug, &copy.file);
        let database = decompress_to_vec_zlib_with_limit(&file, 1 << 26).expect("zlib");
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("copy.db");
        std::fs::write(&path, database).expect("write");
        let store = Store::open(&path).expect("open the copy");
        let boards = store.list_boards().expect("boards");
        assert_eq!(boards.len(), 1);
        assert_eq!(boards[0].slug, slug);
        let everything = crate::store::ItemFilter {
            status: None,
            sprint: crate::store::SprintFilter::All,
            include_archived: true,
        };
        let items = store.list_items(boards[0].id, everything).expect("items");
        items.into_iter().map(|item| item.title).collect()
    }

    /// Act as if the last copy and the last attempt had been a minute earlier.
    pub fn let_a_minute_pass(computer: &Computer) {
        let path = computer.dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("open");
        let minute = SignedDuration::from_mins(1);
        for board in store.shared_boards().expect("list") {
            if let (Some(at), Some(sha256)) = (board.copied_at, &board.copied_sha256) {
                store
                    .record_copy(&board, at - minute, sha256, COPY_INTERVAL)
                    .expect("record");
            }
            if let Some(mut problem) = board.problem.clone() {
                problem.at -= minute;
                problem.retry_at -= minute;
                store
                    .record_copy_problem(&board, Some(&problem))
                    .expect("record");
            }
        }
    }

    /// Have the last copy wait for the next one a minute from now, however long the test has
    /// taken so far.
    fn let_the_next_copy_wait_a_minute(computer: &Computer) {
        let path = computer.dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("open");
        let now = Timestamp::now();
        for board in store.shared_boards().expect("list") {
            let Some(sha256) = board.copied_sha256.clone() else {
                continue;
            };
            store
                .record_copy(&board, now, &sha256, Duration::from_secs(60))
                .expect("record");
        }
    }

    /// Have the last failure wait for its next try a minute from now, however long the test has
    /// taken so far. `Failure::wait` takes a wait that is longer than the pause for a clock that
    /// was set back, and tries again at once, so the pause is a minute too.
    fn let_the_failure_wait_a_minute(computer: &Computer) {
        let path = computer.dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("open");
        let now = Timestamp::now();
        for board in store.shared_boards().expect("list") {
            let Some(mut problem) = board.problem.clone() else {
                continue;
            };
            problem.at = now;
            problem.retry_at = now + Duration::from_secs(60);
            store
                .record_copy_problem(&board, Some(&problem))
                .expect("record");
        }
    }

    fn uploads(hub: &TestHub) -> usize {
        let is_upload = |name: &&String| name.starts_with("blobs.") || *name == "boards.setCopy";
        hub.requests().iter().filter(is_upload).count()
    }

    fn problem(computer: &Computer) -> Option<String> {
        let boards = computer.store.shared_boards().expect("list");
        boards[0]
            .problem
            .as_ref()
            .map(|problem| problem.text.clone())
    }

    const SOON: Option<Duration> = Some(COPY_INTERVAL);

    /// Only keeps a wait for something that never comes from hanging the test; a busy machine
    /// can take long, and the program's own minute step is an hour away in this test.
    const HANG_GUARD: Duration = Duration::from_secs(60);

    #[track_caller]
    fn wait_until(what: &str, is_so: impl Fn() -> bool) {
        let begun = Instant::now();
        while !is_so() {
            assert!(begun.elapsed() < HANG_GUARD, "not {what}");
            sleep(Duration::from_millis(20));
        }
    }

    /// Whether this is when to come back after a copy was confirmed: about two seconds after the
    /// step began.
    fn is_soon(next: Option<Duration>) -> bool {
        next.is_some_and(|next| next <= COPY_INTERVAL)
    }

    fn confirmations(hub: &TestHub) -> usize {
        hub.times("boards.confirmCopy").len()
    }

    /// As of when the Hub has the last copy, and which one that is.
    fn newest(hub: &TestHub) -> (Option<Timestamp>, String) {
        let copy = hub.copies("demo").pop().expect("a copy");
        (copy.as_of, copy.file)
    }

    #[test]
    fn what_changes_reaches_the_hub_while_somebody_looks() {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        add_item(&mut mac.store, &demo, "one");
        // Nobody looks.
        assert_eq!(mac.check_in().expect("check in"), None);
        assert_eq!(uploads(&hub), 0);

        hub.watch("demo", true);
        assert_eq!(mac.check_in().expect("check in"), SOON);
        assert_eq!(titles(&hub, "demo"), ["one"]);
        let copied_at = mac.store.shared_boards().unwrap()[0].copied_at;

        // Nothing is new, also for another process.
        let_a_minute_pass(&mac);
        let sent = uploads(&hub);
        assert!(is_soon(mac.check_in().expect("check in")));
        let mut again = Store::open(&mac.dir.path().join("scrum.db")).expect("open");
        let next = hub::check_in(&mut again, &Config::default());
        assert!(is_soon(next.expect("check in")));
        assert_eq!(uploads(&hub), sent);

        // Another process writes, as the board or a command does.
        add_item(&mut again, &demo, "two");
        assert_eq!(mac.check_in().expect("check in"), SOON);
        assert_eq!(titles(&hub, "demo"), ["one", "two"]);
        // So does this one, as when it handles a message.
        let_a_minute_pass(&mac);
        add_item(&mut mac.store, &demo, "three");
        mac.check_in().expect("check in");
        assert_eq!(titles(&hub, "demo"), ["one", "two", "three"]);
        assert!(mac.store.shared_boards().unwrap()[0].copied_at > copied_at);

        hub.watch("demo", false);
        let_a_minute_pass(&mac);
        add_item(&mut mac.store, &demo, "four");
        assert_eq!(mac.check_in().expect("check in"), None);
        assert_eq!(hub.copies("demo").len(), 3);
    }

    /// The settings are read for every step, and nothing says that they have changed.
    #[test]
    fn an_alias_makes_another_copy_only_when_it_changes() {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        add_item(&mut mac.store, &demo, "one");
        hub.watch("demo", true);
        let called = |alias: Option<&str>| {
            let mut config = Config::default();
            let machine = config.machines.entry("mini".to_string()).or_default();
            machine.alias = alias.map(str::to_string);
            config
        };
        let steps = [
            (None, 1),
            (Some("M6"), 2),
            (Some("M6"), 2),
            (Some("M4"), 3),
            (Some("M4"), 3),
            (None, 4),
            (None, 4),
        ];
        for (alias, copies) in steps {
            let config = called(alias);
            let_a_minute_pass(&mac);
            hub::check_in(&mut mac.store, &config).expect("check in");
            assert_eq!(hub.copies("demo").len(), copies, "{alias:?}");
            // Nor does another process that does the same.
            let mut again = Store::open(&mac.dir.path().join("scrum.db")).expect("open");
            let sent = uploads(&hub);
            let_a_minute_pass(&mac);
            hub::check_in(&mut again, &config).expect("check in");
            assert_eq!(uploads(&hub), sent, "{alias:?}");
        }
    }

    /// What the newest copy of a board says about the Machines: their aliases and colours.
    fn names_in_copy(
        hub: &TestHub,
        slug: &str,
    ) -> (
        std::collections::BTreeMap<String, String>,
        std::collections::BTreeMap<String, String>,
    ) {
        let copy = hub.copies(slug).pop().expect("a copy");
        let file = hub.file(slug, &copy.file);
        let database = decompress_to_vec_zlib_with_limit(&file, 1 << 26).expect("zlib");
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("copy.db");
        std::fs::write(&path, database).expect("write");
        let store = Store::open(&path).expect("open the copy");
        (
            store.shown_machine_aliases().expect("aliases"),
            store.shown_machine_colors().expect("colours"),
        )
    }

    /// A process that cannot read `config.toml` now goes on with what the copies say: the
    /// aliases and colours of the Machines stay, and the mistake causes no copy. A foreground
    /// command that fell back to the built-in defaults does the same. Once the file is readable
    /// again, a change gets there as usual.
    #[test]
    fn without_readable_settings_the_copies_keep_their_names() {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        add_item(&mut mac.store, &demo, "one");
        hub.watch("demo", true);
        let config: Config =
            toml::from_str("[machines.mini]\nalias = \"M6 主机\"\ncolor = \"violet\"\n")
                .expect("config");
        hub::check_in(&mut mac.store, &config).expect("check in");
        let before = names_in_copy(&hub, "demo");
        let old_aliases = [("mini".to_string(), "M6 主机".to_string())].into();
        let old_colors = [("mini".to_string(), "violet".to_string())].into();
        assert_eq!(before, (old_aliases, old_colors));

        // Another process starts, and the file is broken while it runs. What the copy has
        // stays, and nothing new is sent because of it.
        let mut fresh = Store::open(&mac.dir.path().join("scrum.db")).expect("open");
        assert_eq!(fresh.shown_machine_aliases().expect("aliases"), before.0);
        assert_eq!(fresh.shown_machine_colors().expect("colours"), before.1);
        let_a_minute_pass(&mac);
        let sent = uploads(&hub);
        hub::check_in_without_settings(&mut fresh).expect("check in");
        assert_eq!(hub.copies("demo").len(), 1);
        assert_eq!(uploads(&hub), sent);
        assert_eq!(fresh.shown_machine_aliases().expect("aliases"), before.0);
        assert_eq!(fresh.shown_machine_colors().expect("colours"), before.1);

        // A command that fell back to the built-in defaults marks the config as such, and its
        // step keeps what the copies have too.
        let fallback = Config {
            settings_unreadable: true,
            ..Config::default()
        };
        let_a_minute_pass(&mac);
        hub::check_in(&mut fresh, &fallback).expect("check in");
        assert_eq!(hub.copies("demo").len(), 1);
        assert_eq!(uploads(&hub), sent);
        assert_eq!(fresh.shown_machine_aliases().expect("aliases"), before.0);
        assert_eq!(fresh.shown_machine_colors().expect("colours"), before.1);

        // Once the file is readable again, what it says reaches the next copy.
        let fixed: Config =
            toml::from_str("[machines.mini]\nalias = \"M4\"\ncolor = \"#a98bfb\"\n")
                .expect("config");
        let_a_minute_pass(&mac);
        hub::check_in(&mut fresh, &fixed).expect("check in");
        assert_eq!(hub.copies("demo").len(), 2);
        let after_aliases = [("mini".to_string(), "M4".to_string())].into();
        let after_colors = [("mini".to_string(), "#a98bfb".to_string())].into();
        assert_eq!(names_in_copy(&hub, "demo"), (after_aliases, after_colors));
    }

    /// The step runs in two processes, and one of them does it for every event.
    #[test]
    fn two_copies_are_at_least_two_seconds_apart() {
        assert_two_copies_are_apart(Duration::ZERO, SignedDuration::from_secs(2));
    }

    #[test]
    fn after_a_copy_that_took_long_the_next_one_waits_four_times_as_long() {
        let on_its_way = Duration::from_millis(600);
        assert_two_copies_are_apart(on_its_way, SignedDuration::from_millis(4 * 600));
    }

    fn assert_two_copies_are_apart(on_its_way: Duration, least: SignedDuration) {
        let hub = TestHub::start();
        hub.set_slow("blobs.put", on_its_way);
        let (mut mac, demo) = main_machine(&hub);
        hub.watch("demo", true);
        let mut other = Store::open(&mac.dir.path().join("scrum.db")).expect("open");
        while hub.copies("demo").len() < 2 {
            add_item(&mut other, &demo, "more");
            assert!(mac.check_in().expect("check in").is_some());
            let next = hub::check_in(&mut other, &Config::default());
            assert!(next.expect("check in").is_some());
            sleep(Duration::from_millis(50));
        }
        let copies = hub.copies("demo");
        let made = |copy: &Copy| -> Timestamp {
            let payload: Value = serde_json::from_str(&copy.payload).expect("json");
            payload["made_at"]
                .as_str()
                .expect("a time")
                .parse()
                .expect("a time")
        };
        for pair in copies.windows(2) {
            let apart = made(&pair[1]).duration_since(made(&pair[0]));
            assert!(apart >= least, "{apart}");
        }
    }

    /// How long the next copy waits after one that was `on_its_way` for so long, and how long the
    /// whole step took.
    fn pause_after_a_copy(hub: &TestHub, on_its_way: Duration) -> (SignedDuration, Duration) {
        let (mut mac, _) = main_machine(hub);
        hub.watch("demo", true);
        hub.set_slow("blobs.put", on_its_way);
        let begun = Instant::now();
        mac.check_in().expect("check in");
        // Measured around the call, so a busy machine only makes it longer than what the
        // program itself measured, never shorter.
        let took = begun.elapsed();
        let shared = mac.store.shared_boards().expect("list").remove(0);
        let [made, next] = [shared.copied_at, shared.next_copy_at].map(|at| at.expect("a time"));
        (next.duration_since(made), took)
    }

    /// This is how the step learns what kind of a hub it is.
    #[test]
    fn only_a_hub_that_keeps_replaced_copies_changes_the_pause() {
        let on_its_way = Duration::from_millis(600);
        let hub = TestHub::start();
        let (pause, took) = pause_after_a_copy(&hub, on_its_way);
        let pause = pause.unsigned_abs();
        assert!(pause >= on_its_way * 4 && pause <= took * 4, "{pause:?}");

        let hub = TestHub::start();
        hub.delete_replaced_copies();
        let (pause, _) = pause_after_a_copy(&hub, on_its_way);
        assert_eq!(pause, SignedDuration::from_secs(2));
    }

    /// The Background Timer and the Live Connection may get to it at the same moment.
    #[test]
    fn processes_that_come_together_send_one_copy() {
        let hub = TestHub::start();
        let (mac, _) = main_machine(&hub);
        hub.watch("demo", true);
        let start = Barrier::new(4);
        thread::scope(|scope| {
            let processes = [(); 4].map(|()| {
                scope.spawn(|| {
                    let mut store = Store::open(&mac.dir.path().join("scrum.db")).expect("open");
                    start.wait();
                    hub::check_in(&mut store, &Config::default())
                })
            });
            for process in processes {
                let next = process.join().expect("no panic");
                assert!(next.expect("check in").is_some());
            }
        });
        assert_eq!(hub.copies("demo").len(), 1);
        assert_eq!(uploads(&hub), 3, "it begins, sends one chunk and ends once");
    }

    /// No event says that something has changed on this computer.
    #[test]
    fn the_live_connection_sends_a_change_within_seconds() {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        let path = mac.dir.path().join("scrum.db");
        let is_over = AtomicBool::new(false);
        let copies = || hub.copies("demo").len();
        let (first, second) = thread::scope(|scope| {
            // A wrong program has to stop the connection too, instead of making the scope
            // wait for its minute step after a failing assertion.
            struct StopOnPanic<'a>(&'a AtomicBool);
            impl Drop for StopOnPanic<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Relaxed);
                }
            }
            let _stop = StopOnPanic(&is_over);
            scope.spawn(|| {
                let mut store = Store::open(&path).expect("open");
                let is_over = || is_over.load(Ordering::Relaxed);
                // Its own minute step is an hour away, so only the events and the step that
                // asked for another copy soon bring a copy about.
                live_connection::run_in_a_hurry(&mut store, is_over)
            });
            // Somebody opens the board, which is an event.
            wait_until("the event stream", || hub.streams() == 1);
            hub.watch("demo", true);
            wait_until("the first copy", || copies() == 1);
            let first = copies();
            add_item(&mut mac.store, &demo, "one");
            wait_until("the second copy", || copies() == 2);
            let second = copies();
            (first, second)
        });
        assert_eq!((first, second), (1, 2));
        assert_eq!(titles(&hub, "demo"), ["one"]);
    }

    #[test]
    fn the_signature_shows_who_has_made_a_copy_and_of_what() {
        let hub = TestHub::start();
        let (mut mac, _) = main_machine(&hub);
        hub.watch("demo", true);
        mac.check_in().expect("check in");
        let copy = hub.copies("demo").pop().expect("a copy");
        assert_eq!(copy.file, sha256(&hub.file("demo", &copy.file)));
        let payload: Value = serde_json::from_str(&copy.payload).expect("json");
        assert_eq!(payload["format"], 1);
        assert_eq!(payload["program_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(
            payload["schema_version"],
            crate::store::migrations::SCHEMA_VERSION
        );

        let link = mac.store.hub().expect("hub").expect("a link");
        let [id, ..] = hub.board("demo");
        let signed = Signed {
            kind: "copy",
            board_id: &id,
            from: &link.machine_id,
            file: Some(&copy.file),
            payload: &copy.payload,
            ..Signed::default()
        };
        let key = Secret::new(mac.key());
        assert_eq!(signed.verify(&key, &copy.signature), Ok(()));
    }

    #[test]
    fn a_board_that_is_not_shared_never_leaves_this_computer() {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        let (demo, root) = board(&mut mac, "demo");
        let (secret, _) = board(&mut mac, "secret");
        add_item(&mut mac.store, &secret, "hidden");
        let before = hub.requests().len();
        assert_eq!(mac.check_in().expect("check in"), None);
        let asked = &hub.requests()[before..];
        assert_eq!(
            asked,
            ["machines.checkIn", "machines.list", "messages.pending"]
        );

        share(&mut mac.store, &demo, &Config::default()).expect("share");
        assert_eq!(hub.boards(), ["demo"]);
        assert_eq!(hub.board("demo")[1..], ["demo".to_string(), root]);
        hub.watch("demo", true);
        mac.check_in().expect("check in");
        assert_eq!(titles(&hub, "demo"), [""; 0]);
        // Only a change on the other board, which concerns nobody else.
        let_a_minute_pass(&mac);
        let sent = uploads(&hub);
        add_item(&mut mac.store, &secret, "more");
        assert!(is_soon(mac.check_in().expect("check in")));
        assert_eq!(uploads(&hub), sent);

        assert!(unshare(&mut mac.store, &demo).expect("unshare"));
        assert!(!unshare(&mut mac.store, &demo).expect("again"));
        assert_eq!(hub.boards(), [""; 0]);
        add_item(&mut mac.store, &demo, "private again");
        assert_eq!(mac.check_in().expect("check in"), None);
        assert_eq!(uploads(&hub), sent);
        // The Hub gives it another id now, and has to get all of it.
        let [first, second] = [(); 2].map(|()| {
            share(&mut mac.store, &demo, &Config::default()).expect("share");
            hub.board("demo")[0].clone()
        });
        assert_eq!(first, second);
        hub.watch("demo", true);
        mac.check_in().expect("check in");
        assert_eq!(titles(&hub, "demo"), ["private again"]);
    }

    #[test]
    fn an_interrupted_copy_goes_on_with_the_missing_chunks() {
        let hub = TestHub::start();
        hub.set_chunk_size(1000);
        let (mut mac, demo) = main_machine(&hub);
        add_item(&mut mac.store, &demo, "one");
        hub.watch("demo", true);
        hub.fail_after(2, "blobs.put", Some(Fault::Disconnect));
        assert_eq!(mac.check_in().expect("the hub itself answers"), SOON);
        assert!(
            problem(&mac)
                .expect("a problem")
                .contains("cannot be reached")
        );
        assert_eq!(hub.copies("demo"), []);
        // It is not tried again at once.
        let sent = uploads(&hub);
        let_the_failure_wait_a_minute(&mac);
        assert!(mac.check_in().expect("check in") > SOON);
        assert_eq!(uploads(&hub), sent);

        hub.fail_after(0, "blobs.put", None);
        let_a_minute_pass(&mac);
        let before = hub.requests().len();
        mac.check_in().expect("check in");
        assert_eq!(titles(&hub, "demo"), ["one"]);
        assert_eq!(problem(&mac), None);
        let size = hub.file("demo", &hub.copies("demo")[0].file).len();
        let requests = hub.requests().split_off(before);
        let puts = requests.iter().filter(|name| *name == "blobs.put").count();
        assert_eq!(puts, size.div_ceil(1000) - 2);
    }

    #[test]
    fn a_file_that_the_hub_has_cleaned_up_or_damaged_is_sent_again() {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        hub.watch("demo", true);
        hub.clean_up_before_copy();
        assert_eq!(mac.check_in().expect("check in"), SOON);
        assert_eq!(problem(&mac), None);
        assert_eq!(titles(&hub, "demo"), [""; 0]);

        let_a_minute_pass(&mac);
        add_item(&mut mac.store, &demo, "one");
        hub.damage_uploads(1);
        assert_eq!(mac.check_in().expect("check in"), SOON);
        assert_eq!(problem(&mac), None);
        assert_eq!(titles(&hub, "demo"), ["one"]);

        // Something is wrong for good, so the user learns of it.
        let_a_minute_pass(&mac);
        add_item(&mut mac.store, &demo, "two");
        hub.damage_uploads(2);
        mac.check_in().expect("check in");
        let says = problem(&mac).expect("a problem");
        assert!(says.contains("arrived damaged"), "{says}");
        assert_eq!(titles(&hub, "demo"), ["one"], "the last one stays");
    }

    #[test]
    fn the_pauses_after_a_failure_grow_and_the_reason_stays_until_it_is_solved() {
        let hub = TestHub::start();
        let (mut mac, _) = main_machine(&hub);
        hub.watch("demo", true);
        let error = |status| Fault::Error {
            code: "INTERNAL_SERVER_ERROR".to_string(),
            status,
            data: Value::Null,
        };
        hub.fail_after(0, "boards.setCopy", Some(error(500)));
        let step = |mac: &mut Computer| mac.check_in().expect("check in").unwrap().as_secs();
        assert_eq!(step(&mut mac), 2);
        assert!(problem(&mac).unwrap().contains("HTTP 500"));
        let_a_minute_pass(&mac);
        assert_eq!(step(&mut mac), 4);
        // What does not go away by itself waits for a minute.
        hub.fail_after(0, "boards.setCopy", Some(error(400)));
        let_a_minute_pass(&mac);
        assert_eq!(step(&mut mac), 60);
        // Nobody looks any more, so nobody misses it.
        hub.watch("demo", false);
        assert_eq!(mac.check_in().expect("check in"), None);
        assert_eq!(problem(&mac), None);
        hub.fail_after(0, "boards.setCopy", None);
        hub.watch("demo", true);
        assert_eq!(step(&mut mac), 2);
        assert_eq!(hub.copies("demo").len(), 1);
    }

    /// The board on the Main Machine loads everything again whenever something is written.
    #[test]
    fn a_step_without_news_writes_nothing() {
        let hub = TestHub::start();
        let (mut mac, _) = main_machine(&hub);
        hub.watch("demo", true);
        mac.check_in().expect("check in");
        let board = Store::open(&mac.dir.path().join("scrum.db")).expect("open");
        let version = board.data_version().expect("version");
        for _ in 0..3 {
            assert!(is_soon(mac.check_in().expect("check in")));
        }
        assert_eq!(board.data_version().expect("version"), version);
    }

    #[test]
    fn a_copy_that_is_still_the_newest_is_confirmed_while_somebody_looks() {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        hub.watch("demo", true);
        mac.check_in().expect("check in");
        let (handed_over, file) = newest(&hub);
        assert_eq!(
            confirmations(&hub),
            0,
            "it is as of the time when it was made"
        );

        // Also while the next copy has to wait.
        let sent = uploads(&hub);
        mac.check_in().expect("check in");
        let (confirmed, same) = newest(&hub);
        assert!(confirmed > handed_over && same == file);
        // Something is written that concerns nobody else.
        let (secret, _) = board(&mut mac, "secret");
        add_item(&mut mac.store, &secret, "hidden");
        mac.check_in().expect("check in");
        assert!(newest(&hub).0 > confirmed);
        assert_eq!((confirmations(&hub), uploads(&hub)), (2, sent));

        // What has changed is neither handed over nor confirmed until its time has come.
        let_the_next_copy_wait_a_minute(&mac);
        add_item(&mut mac.store, &demo, "one");
        let before = newest(&hub);
        for _ in 0..2 {
            let_the_next_copy_wait_a_minute(&mac);
            assert!(mac.check_in().expect("check in") > SOON);
        }
        assert_eq!(newest(&hub), before);
        assert_eq!((confirmations(&hub), uploads(&hub)), (2, sent));
        let_a_minute_pass(&mac);
        mac.check_in().expect("check in");
        assert_eq!(titles(&hub, "demo"), ["one"]);
        assert!(newest(&hub).0 > before.0);

        hub.watch("demo", false);
        for _ in 0..2 {
            assert_eq!(mac.check_in().expect("check in"), None);
        }
        assert_eq!(confirmations(&hub), 2, "nobody looks");
    }

    #[test]
    fn an_old_hub_is_not_told_as_of_when_a_copy_is() {
        let hub = TestHub::start();
        hub.forget_times_of_copies();
        let (mut mac, _) = main_machine(&hub);
        hub.watch("demo", true);
        for _ in 0..3 {
            let_a_minute_pass(&mac);
            assert_eq!(mac.check_in().expect("check in"), SOON);
        }
        assert_eq!(newest(&hub).0, None);
        assert_eq!((confirmations(&hub), problem(&mac)), (0, None));
    }

    /// Such as one that was restored from a backup.
    #[test]
    fn a_hub_with_another_copy_gets_the_newest_one_again() {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        hub.watch("demo", true);
        mac.check_in().expect("check in");
        let old = hub.copies("demo").pop().expect("a copy");
        let_a_minute_pass(&mac);
        add_item(&mut mac.store, &demo, "one");
        mac.check_in().expect("check in");
        let (_, file) = newest(&hub);
        hub.offer("demo", old);
        let_a_minute_pass(&mac);
        mac.check_in().expect("check in");
        assert_eq!((newest(&hub).1, problem(&mac)), (file, None));
        assert_eq!(titles(&hub, "demo"), ["one"]);
    }

    #[test]
    fn when_the_clock_of_the_hub_is_set_back_the_step_asks_for_the_time_again() {
        for (procedure, titles_then) in [
            ("boards.confirmCopy", &[][..]),
            ("boards.setCopy", &["one"]),
        ] {
            let hub = TestHub::start();
            let (mut mac, demo) = main_machine(&hub);
            hub.watch("demo", true);
            mac.check_in().expect("check in");
            let_a_minute_pass(&mac);
            for title in titles_then {
                add_item(&mut mac.store, &demo, title);
            }
            let ago = SignedDuration::from_secs(30);
            let next = thread::scope(|scope| {
                hub.hold(procedure);
                let step = scope.spawn(|| mac.check_in());
                while !hub.holds(procedure) {
                    assert!(!step.is_finished());
                    sleep(Duration::from_millis(5));
                }
                hub.set_clock_ahead(-ago);
                hub.stop_holding(procedure);
                step.join().expect("no panic")
            });
            next.expect("check in");
            assert_eq!(problem(&mac), None, "{procedure}");
            assert_eq!(titles(&hub, "demo"), titles_then);
            let as_of = newest(&hub).0.expect("a time");
            assert!(
                as_of < Timestamp::now() - ago / 2,
                "by the clock of the hub"
            );
        }
    }

    #[test]
    fn only_a_confirmation_that_never_gets_through_is_a_problem() {
        let hub = TestHub::start();
        let (mut mac, _) = main_machine(&hub);
        hub.watch("demo", true);
        mac.check_in().expect("check in");
        let fail = |mac: &mut Computer, code: &str, status| {
            let fault = Fault::Error {
                code: code.to_string(),
                status,
                data: Value::Null,
            };
            hub.fail_after(0, "boards.confirmCopy", Some(fault));
            let next = mac.check_in().expect("check in");
            (next, problem(mac))
        };
        let (next, says) = fail(&mut mac, "INTERNAL_SERVER_ERROR", 500);
        assert!(is_soon(next) && says.is_none(), "{says:?}");
        let (next, says) = fail(&mut mac, "BAD_REQUEST", 400);
        assert!(says.expect("a problem").contains("BAD_REQUEST"));
        assert!(next > SOON);
        // It is not tried again at once, and the board is not loaded anew by that.
        let before = confirmations(&hub);
        let_the_failure_wait_a_minute(&mac);
        assert!(fail(&mut mac, "BAD_REQUEST", 400).0 > SOON);
        assert_eq!(confirmations(&hub), before);

        hub.fail_after(0, "boards.confirmCopy", None);
        let_a_minute_pass(&mac);
        mac.check_in().expect("check in");
        assert_eq!((confirmations(&hub), problem(&mac)), (before + 1, None));
    }

    #[test]
    fn a_board_that_the_hub_has_lost_says_how_to_share_it_again() {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        // A new code for the first machine: the hub revokes the old one with its boards.
        hub::connect(&mut mac.store, &hub.first_code("mac")).expect("connect");
        for _ in 0..2 {
            assert_eq!(mac.check_in().expect("check in"), None);
            let problem = problem(&mac).expect("a problem");
            assert!(problem.contains("boards share demo"), "{problem}");
        }
        share(&mut mac.store, &demo, &Config::default()).expect("share");
        assert_eq!(problem(&mac), None);
        assert_eq!(hub.boards(), ["demo"]);
    }

    #[test]
    fn a_board_stays_shared_until_the_hub_has_said_that_it_is_not() {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        hub.fail(Some(Fault::Text(500, "")));
        let refused = error(unshare(&mut mac.store, &demo));
        assert!(
            refused.starts_with("board demo is still shared: the hub"),
            "{refused}"
        );
        assert_eq!(mac.store.shared_boards().expect("list").len(), 1);

        // This computer was revoked, and with that the board was unshared.
        hub.fail(None);
        hub.first_token("another");
        assert_eq!(hub.boards(), [""; 0]);
        assert!(unshare(&mut mac.store, &demo).expect("unshare"));
        assert_eq!(mac.store.shared_boards().expect("list"), []);
    }

    #[test]
    fn a_copy_on_its_way_is_finished_before_a_newer_one() {
        let hub = TestHub::start();
        hub.set_chunk_size(1000);
        let (mut mac, demo) = main_machine(&hub);
        add_item(&mut mac.store, &demo, "one");
        hub.watch("demo", true);
        hub.fail_after(2, "blobs.put", Some(Fault::Disconnect));
        assert_eq!(mac.check_in().expect("the hub itself answers"), SOON);
        assert!(problem(&mac).is_some());
        // The board changes before the next attempt.
        add_item(&mut mac.store, &demo, "two");
        let_a_minute_pass(&mac);
        hub.fail_after(0, "blobs.put", None);
        let before = hub.requests().len();
        mac.check_in().expect("check in");
        assert_eq!(titles(&hub, "demo"), ["one"], "the copy on hand came first");
        let copy = hub.copies("demo").pop().expect("a copy");
        let chunks = hub.file("demo", &copy.file).len().div_ceil(1000);
        let requests = hub.requests().split_off(before);
        let puts = requests.iter().filter(|name| *name == "blobs.put").count();
        assert_eq!(puts, chunks - 2, "only what was still missing was sent");
        assert_eq!(problem(&mac), None);
        // Then the newest copy follows.
        let_a_minute_pass(&mac);
        mac.check_in().expect("check in");
        assert_eq!(titles(&hub, "demo"), ["one", "two"]);
    }

    #[test]
    fn items_waiting_for_another_machine_leave_when_the_hub_lost_the_board() {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        hub::invite(&mut mac.store, "mini").expect("invite");
        hub.join("demo", "mini");
        hub.last_seen("mini", SignedDuration::from_mins(5));
        mac.check_in().expect("learn who has joined");
        add_item_for(&mut mac.store, &demo, "work", Some("mini"));
        let key = "S-1".to_string();
        mac.store
            .move_item(demo.id, &key, Status::Ready)
            .expect("ready");
        let queued = crate::service::start_queue::queue_starts(
            &mut mac.store,
            &demo,
            &Config::default(),
            std::slice::from_ref(&key),
            QueueFor::Usual,
            &QueuedAgent {
                kind: "claude".to_string(),
                args: None,
            },
        )
        .expect("queue");
        assert_eq!(queued.len(), 1);
        assert!(queued[0].1.machine() == Some("mini"));
        assert!(!queued[0].1.is_starting());

        let calls = mac.dir.path().join("calls");
        let notifier = mac.dir.path().join("notifier");
        write_fake(
            &notifier,
            format!("#!/bin/sh\necho \"$1|$2\" >> '{}'\n", calls.display()),
        );
        let mut config = Config::default();
        config.notifications.enabled = true;
        config.notifications.command = Some(notifier.display().to_string());

        // The Hub has lost the board, as when its data was cleared.
        hub.forget_board("demo");
        hub::check_in(&mut mac.store, &config).expect("check in");
        assert_eq!(mac.store.start_queue(demo.id).expect("queue"), []);
        let item = mac
            .store
            .get_item(demo.id, &key)
            .expect("item")
            .expect("there");
        assert_eq!(item.status, Status::Ready);
        let events = mac.store.events_for_item(item.id).expect("history");
        let last = events.last().expect("an event");
        assert_eq!(
            last.event_kind(),
            Some(crate::domain::EventKind::QueuedStartFailed)
        );
        assert!(
            last.note.as_deref().is_some_and(|note| {
                note.contains("the board is not shared with mini any more")
            })
        );
        assert!(item_notified(&calls, &key));
        // The step goes on, and nobody hears of it again.
        hub::check_in(&mut mac.store, &config).expect("check in");
        assert_eq!(
            std::fs::read_to_string(&calls)
                .expect("told")
                .lines()
                .count(),
            1
        );
    }

    fn item_notified(path: &Path, key: &str) -> bool {
        let told = std::fs::read_to_string(path).unwrap_or_default();
        told.lines()
            .any(|line| line.contains(key) && line.contains("not shared with mini"))
    }

    /// While `config.toml` cannot be read, a step dispatches nothing from the Start Queue and
    /// starts nothing here, but it stays online. Once the file is readable again, the next step
    /// dispatches the item.
    #[test]
    fn without_readable_settings_queued_items_are_not_dispatched() {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        hub::invite(&mut mac.store, "mini").expect("invite");
        hub.join("demo", "mini");
        hub.last_seen("mini", SignedDuration::from_mins(5));
        mac.check_in().expect("learn who has joined");
        add_item_for(&mut mac.store, &demo, "work", Some("mini"));
        let key = "S-1".to_string();
        mac.store
            .move_item(demo.id, &key, Status::Ready)
            .expect("ready");
        let queued = crate::service::start_queue::queue_starts(
            &mut mac.store,
            &demo,
            &Config::default(),
            std::slice::from_ref(&key),
            QueueFor::Usual,
            &QueuedAgent {
                kind: "claude".to_string(),
                args: None,
            },
        )
        .expect("queue");
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].1.machine(), Some("mini"));
        assert_eq!(mac.store.start_queue(demo.id).expect("queue").len(), 1);

        hub.last_seen("mini", SignedDuration::ZERO);
        let checks = hub.times("machines.checkIn").len();
        let fallback = Config {
            settings_unreadable: true,
            ..Config::default()
        };
        hub::check_in(&mut mac.store, &fallback).expect("check in");
        assert!(
            hub.messages().iter().all(|message| message.kind != "start"),
            "nothing is dispatched without readable settings"
        );
        assert!(
            hub.times("machines.checkIn").len() > checks,
            "this computer stays online"
        );
        assert_eq!(
            mac.store.start_queue(demo.id).expect("queue").len(),
            1,
            "the item waits in the queue"
        );

        hub::check_in_without_settings(&mut mac.store).expect("check in");
        assert!(hub.messages().iter().all(|message| message.kind != "start"));

        // Fixed, the next step dispatches it.
        hub::check_in(&mut mac.store, &Config::default()).expect("check in");
        let starts: Vec<_> = hub
            .messages()
            .into_iter()
            .filter(|message| message.kind == "start")
            .collect();
        assert_eq!(starts.len(), 1, "{starts:?}");
        assert_eq!(starts[0].to, hub.machine_id("mini"));
        assert!(mac.store.start_queue(demo.id).expect("queue").is_empty());
    }

    #[test]
    fn only_a_board_that_others_can_find_is_shared() {
        let hub = TestHub::start();
        let mut mac = Computer::first(&hub, "mac");
        let (demo, root) = board(&mut mac, "demo");
        let config = Config::default();
        let mut refused = |board: &Board| {
            let refused = error(share(&mut mac.store, board, &config));
            assert_eq!(mac.store.shared_boards().expect("list"), []);
            refused
        };

        let nowhere = Board {
            repo_root: None,
            ..demo.clone()
        };
        assert!(refused(&nowhere).contains("it has no repository"));
        let dir = Path::new(demo.repo_root.as_deref().expect("a repository")).to_path_buf();
        let at = |name: &str| Board {
            repo_root: Some(dir.with_file_name(name).display().to_string()),
            ..demo.clone()
        };
        assert!(refused(&at("gone")).contains("there is no directory"));

        git(&dir, &["commit", "-q", "--allow-empty", "-m", "second"]);
        let source = format!("file://{}", dir.display());
        let [shallow, whole] = ["shallow", "whole"].map(|name| {
            let to = dir.with_file_name(name).display().to_string();
            let depth: &[&str] = if name == "shallow" {
                &["--depth", "1"]
            } else {
                &[]
            };
            git(&dir, &[&["clone", "-q"], depth, &[&source, &to]].concat());
            at(name)
        });
        let says = refused(&shallow);
        assert!(says.contains("git fetch --unshallow"), "{says}");
        std::fs::create_dir(dir.with_file_name("empty")).expect("a directory");
        git(&dir.with_file_name("empty"), &["init", "-q", "-b", "main"]);
        let says = refused(&at("empty"));
        assert!(says.contains("look for the first commit"), "{says}");
        assert_eq!(hub.boards(), [""; 0]);

        // Another clone has the same first commit, and so has a branch with more.
        for board in [&whole, &demo] {
            let repo = Path::new(board.repo_root.as_deref().expect("a repository"));
            assert_eq!(root_commit(repo, None).expect("a commit"), root);
        }
        git(&dir, &["checkout", "-q", "-b", "feature"]);
        git(&dir, &["commit", "-q", "--allow-empty", "-m", "third"]);
        assert_eq!(root_commit(&dir, Some("feature")).expect("a commit"), root);
        // Git resolves the Base Branch by whatever name it has.
        git(&dir, &["update-ref", "refs/remotes/origin/main", "main"]);
        git(&dir, &["tag", "v1", "main"]);
        for base in ["origin/main", "v1"] {
            assert_eq!(
                root_commit(&dir, Some(base)).expect("a commit"),
                root,
                "{base}"
            );
        }

        hub::disconnect(&mut mac.store, &Config::default()).expect("disconnect");
        let says = error(share(&mut mac.store, &demo, &config));
        assert!(says.contains("is not connected to a hub"), "{says}");
    }
}
