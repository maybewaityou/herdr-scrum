//! Shared Boards of other Machines (ADR 0005): joining and leaving them, and the copies in
//! which this computer sees them.
//!
//! A copy is a file next to the database. The step that every Machine does at least once a
//! minute gets a new one while somebody has the board open, see [`super::hub::check_in`].
//! Whoever shows a board only reads that file, so it never waits for the network. A command
//! that reads one gets the newest copy first, and waits for that a little, see [`newest`].

mod newest;

use std::fs::{self, File, TryLockError};
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, bail};
use jiff::Timestamp;
use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;
use serde::{Deserialize, Serialize};

pub(in crate::service) use self::newest::get_until;
pub use self::newest::{CopyDoubt, get_newest};

use self::newest::Answers;

use super::file_lock::FileLock;
use super::finished_elsewhere::Cleaned;
use super::hub::{self, connection, lock_step, record_stop, refresh};
use super::live_connection;
use super::messages::Exchange;
use super::messages::commits::tell_commits;
use super::messages::stop::{end_all, end_unshared};
use super::repo_board::{find_repo_board, git_root};
use super::shared_boards::root_commit;
use super::take_back::{guard_agents_stopped, guard_nothing_here};
use super::worktree::main_checkout;
use crate::config::Config;
use crate::domain::{Board, HubLink, JoinedBoard};
use crate::hub::{
    Arrived, COPY_FORMAT, Credentials, Hub, HubError, ListedBoard, OfferedCopy, Secret, Signed,
    sha256,
};
use crate::store::migrations::SCHEMA_VERSION;
use crate::store::{NewJoin, Store, StoreError};

/// How long all copies of one step may take. The other Machines take this one for Offline
/// only after two and a half minutes, and a large file needs its time on a slow connection.
const COPY_LIMIT: Duration = Duration::from_secs(60);

/// How soon to try again after what is temporary.
const RETRY: Duration = Duration::from_secs(5);

/// How soon to go on with a copy that takes longer than one step has for it. The Hub only keeps
/// it for a while once there is another one, so there is no time to lose.
const GO_ON: Duration = Duration::from_secs(1);

/// How often to look for the first copy.
const POLL: Duration = Duration::from_secs(1);

/// How often to look for the first copy in this build. Tests of a debug build can look more often
/// with `HERDR_SCRUM_TEST_POLL_MS`, so that joining does not wait out a whole second; a release
/// build ignores the setting.
fn poll() -> Duration {
    crate::domain::test_setting("HERDR_SCRUM_TEST_POLL_MS", POLL)
}

/// No board comes near this. It only keeps a damaged file from filling the memory.
const LARGEST_COPY: usize = 1024 * 1024 * 1024;

/// A board that was just joined.
#[derive(Debug)]
pub struct Joined {
    pub joined: JoinedBoard,
    /// The board of this computer in whose place it is shown.
    pub own: Board,
}

/// Why there is no newer copy of a board, or none at all, although the Hub answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum CopyTrouble {
    #[error(
        "the main machine has herdr-scrum {program} (database version {schema}), which is newer \
         than {} here (database version {SCHEMA_VERSION}); update the plugin on this computer",
        env!("CARGO_PKG_VERSION")
    )]
    Newer { program: String, schema: i64 },

    #[error(
        "the hub does not show this board to this computer any more; `herdr-scrum boards join` \
         joins it again if it is still shared, and `herdr-scrum boards leave` ends it here"
    )]
    NotJoined,

    #[error("the signature of the copy is wrong: it does not come from the main machine")]
    WrongSignature,

    #[error("the copy is damaged")]
    Damaged,

    #[error("the hub offers a copy that is older than the one here")]
    Older,

    #[error("{0}")]
    Other(String),
}

/// What the Main Machine says about a copy, and what it signs.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Facts {
    format: u32,
    made_at: String,
    schema_version: i64,
    program_version: String,
}

/// A copy as it was received, and is checked again whenever it is opened. The first line of
/// its file has what belongs to the bytes after it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Received {
    head: Head,
    made_at: Timestamp,
    bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Head {
    file: String,
    payload: String,
    signature: String,
}

impl From<OfferedCopy> for Head {
    fn from(offered: OfferedCopy) -> Self {
        let OfferedCopy {
            file,
            payload,
            signature,
            ..
        } = offered;
        Self {
            file,
            payload,
            signature,
        }
    }
}

/// The copy of a Shared Board, open in memory.
pub struct OpenedCopy {
    /// It has nothing but the board, and cannot be written to.
    pub store: Store,
    /// The board in it, with the repository of this computer.
    pub board: Board,
    /// The board does not change without a new copy, so this is when it last changed.
    pub made_at: Timestamp,
    pub may_change: MayChange,
}

/// Whether the Main Machine of a Joined Board changes it if this computer asks for that, see
/// [`super::change_elsewhere`]. What its settings say when it gets a request is what counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MayChange {
    Yes,
    No,
    /// The herdr-scrum of the Main Machine knows nothing of that.
    MainIsTooOld,
}

/// The first version of the database whose copies say who may change the board.
const SAYS_WHO_MAY_CHANGE: i64 = 81;

/// The same for somebody who keeps its parts elsewhere.
#[derive(Clone, Copy)]
pub struct CopyOnHand<'a> {
    pub store: &'a Store,
    pub board: &'a Board,
    pub made_at: Timestamp,
}

impl OpenedCopy {
    pub fn on_hand(&self) -> CopyOnHand<'_> {
        CopyOnHand {
            store: &self.store,
            board: &self.board,
            made_at: self.made_at,
        }
    }
}

/// Shows whoever fetches the copies that somebody has the board open, until it is dropped or
/// the process ends, however that happens.
#[derive(Debug)]
pub struct CopyWatch {
    _lock: FileLock,
}

/// What the files of a board were at some time. Another one means that there may be news.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyStamp([Option<(SystemTime, u64)>; 2]);

/// The files that belong to a joined board. They are named after the board of this computer:
/// the id that the Hub gives is a text from elsewhere.
struct Files {
    copy: PathBuf,
    /// What has arrived of the next one, see [`PartHead`].
    part: PathBuf,
    /// Why there is no newer one. It is not in the database because all open boards would
    /// load everything again.
    trouble: PathBuf,
    /// Locked by those who have the board open.
    open: PathBuf,
    /// Since when this computer asks the Hub for the copies, see [`newest::Asked`].
    asked: PathBuf,
}

fn directory(store: &Store) -> Option<PathBuf> {
    store.path().map(|path| path.with_file_name("copies"))
}

impl Files {
    /// `None` for a database in memory, which is never connected.
    fn of(store: &Store, board_id: i64) -> Option<Self> {
        let directory = directory(store)?;
        let file = |kind: &str| directory.join(format!("{board_id}.{kind}"));
        Some(Self {
            copy: file("copy"),
            part: file("part"),
            trouble: file("json"),
            open: file("open"),
            asked: file("asked"),
        })
    }

    fn remove(&self) {
        self.remove_copy();
        let _ = fs::remove_file(&self.open);
    }

    fn remove_copy(&self) {
        for path in [&self.copy, &self.part, &self.trouble, &self.asked] {
            // The next copy replaces what is left, and no other board accepts it.
            let _ = fs::remove_file(path);
        }
    }

    fn is_open(&self) -> bool {
        File::open(&self.open).is_ok_and(|file| {
            matches!(FileLock::try_exclusive(file), Err(TryLockError::WouldBlock))
        })
    }

    fn trouble(&self) -> Option<CopyTrouble> {
        let text = fs::read_to_string(&self.trouble).ok()?;
        let trouble = serde_json::from_str(&text).ok()?;
        // This computer may have been updated since.
        let is_over =
            matches!(&trouble, CopyTrouble::Newer { schema, .. } if *schema <= SCHEMA_VERSION);
        (!is_over).then_some(trouble)
    }

    fn record(&self, trouble: Option<&CopyTrouble>) -> io::Result<()> {
        if self.trouble().as_ref() == trouble {
            return Ok(());
        }
        match trouble {
            Some(trouble) => write(&self.trouble, &serde_json::to_vec(trouble)?),
            None => match fs::remove_file(&self.trouble) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            },
        }
    }
}

/// The first line of a file with what has arrived of a copy, before the bytes. By the time that
/// the rest is here, the Hub may offer another one, so it has all that belongs to this one.
#[derive(Debug, Serialize, Deserialize)]
struct PartHead {
    copy: Head,
    chunks: usize,
}

impl Files {
    /// The copy that has begun to arrive, and what there is of it by now. `None` if that is of no
    /// use.
    fn begun(&self) -> Option<(Head, Arrived)> {
        let contents = fs::read(&self.part).ok()?;
        let end = contents.iter().position(|byte| *byte == b'\n')?;
        let head: PartHead = serde_json::from_slice(&contents[..end]).ok()?;
        let arrived = Arrived {
            chunks: head.chunks,
            bytes: contents[end + 1..].to_vec(),
        };
        Some((head.copy, arrived))
    }

    /// What has arrived of `file` by now.
    fn arrived(&self, file: &str) -> Arrived {
        let begun = self.begun().filter(|(head, _)| head.file == file);
        begun.map(|(_, arrived)| arrived).unwrap_or_default()
    }

    fn keep(&self, copy: &Head, arrived: &Arrived) -> io::Result<()> {
        let head = PartHead {
            copy: copy.clone(),
            chunks: arrived.chunks,
        };
        let mut contents = serde_json::to_vec(&head)?;
        contents.push(b'\n');
        contents.extend(&arrived.bytes);
        write(&self.part, &contents)
    }
}

/// Write a file so that a reader never finds half of it.
fn write(path: &Path, contents: &[u8]) -> io::Result<()> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    let mut new = path.as_os_str().to_owned();
    new.push(".new");
    fs::write(&new, contents)?;
    fs::rename(&new, path)
}

impl Head {
    /// That of the copy in the file at `path`, as it is written there.
    fn of_file(path: &Path) -> Option<Self> {
        let mut line = Vec::new();
        let file = File::open(path).ok()?;
        BufReader::new(file).read_until(b'\n', &mut line).ok()?;
        serde_json::from_slice(&line).ok()
    }

    /// Check that the Main Machine has signed this, and return what it says.
    fn facts(&self, key: &Secret, joined: &JoinedBoard) -> Result<Facts, CopyTrouble> {
        let signed = Signed {
            kind: "copy",
            board_id: &joined.hub_id,
            from: &joined.main_machine_id,
            file: Some(&self.file),
            payload: &self.payload,
            ..Signed::default()
        };
        signed
            .verify(key, &self.signature)
            .map_err(|_| CopyTrouble::WrongSignature)?;
        serde_json::from_str(&self.payload).map_err(|_| CopyTrouble::Damaged)
    }
}

impl Facts {
    /// Refuse a copy that only a later version can open.
    fn guard_not_newer(&self) -> Result<(), CopyTrouble> {
        if self.format <= COPY_FORMAT && self.schema_version <= SCHEMA_VERSION {
            return Ok(());
        }
        Err(CopyTrouble::Newer {
            program: self.program_version.clone(),
            schema: self.schema_version,
        })
    }

    fn made_at(&self) -> Result<Timestamp, CopyTrouble> {
        self.made_at.parse().map_err(|_| CopyTrouble::Damaged)
    }
}

impl Received {
    /// The copy in the file at `path`, if there is one and it is what the Main Machine made.
    fn read(path: &Path, key: &Secret, joined: &JoinedBoard) -> Result<Option<Self>, CopyTrouble> {
        let contents = match fs::read(path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                let text = format!("read {}: {error}", path.display());
                return Err(CopyTrouble::Other(text));
            }
        };
        let end = contents.iter().position(|byte| *byte == b'\n');
        let (head, bytes) = contents.split_at(end.ok_or(CopyTrouble::Damaged)?);
        let head: Head = serde_json::from_slice(head).map_err(|_| CopyTrouble::Damaged)?;
        let facts = head.facts(key, joined)?;
        let received = Self {
            made_at: facts.made_at()?,
            bytes: bytes[1..].to_vec(),
            head,
        };
        if sha256(&received.bytes) != received.head.file {
            return Err(CopyTrouble::Damaged);
        }
        facts.guard_not_newer()?;
        Ok(Some(received))
    }

    fn write(&self, path: &Path) -> io::Result<()> {
        let mut contents = serde_json::to_vec(&self.head)?;
        contents.push(b'\n');
        contents.extend(&self.bytes);
        write(path, &contents)
    }

    fn open(&self) -> Result<(Store, Board), CopyTrouble> {
        let database = decompress_to_vec_zlib_with_limit(&self.bytes, LARGEST_COPY)
            .map_err(|_| CopyTrouble::Damaged)?;
        let opened = Store::open_copy(&database).and_then(|store| {
            let board = store.list_boards()?.into_iter().next();
            Ok((store, board))
        });
        match opened {
            Ok((store, Some(board))) => Ok((store, board)),
            Ok((_, None)) => Err(CopyTrouble::Damaged),
            Err(StoreError::NewerCopy(schema)) => {
                let facts: Option<Facts> = serde_json::from_str(&self.head.payload).ok();
                Err(CopyTrouble::Newer {
                    program: facts.map_or_else(String::new, |facts| facts.program_version),
                    schema,
                })
            }
            Err(_) => Err(CopyTrouble::Damaged),
        }
    }
}

/// Join a Shared Board in the repository that `cwd` is in: from now on, it is what this
/// computer shows there. Without a `slug`, it is the one that belongs to the repository.
///
/// Another time this repairs what the Hub does not know any more.
pub fn join(
    store: &mut Store,
    cwd: &Path,
    slug: Option<&str>,
    config: &Config,
) -> anyhow::Result<Joined> {
    let (credentials, link) = connection(store)?;
    let root = git_root(cwd).with_context(|| {
        format!(
            "{} is not in a git repository; run this in the clone of the board's repository",
            cwd.display()
        )
    })?;
    let repo = main_checkout(&root).unwrap_or(root);
    let own = find_repo_board(store, &repo)?.map(|found| found.board);
    let own = own.filter(|board| board.archived_at.is_none());
    let before = match &own {
        Some(own) => replaceable(store, own)?,
        None => None,
    };
    let base = config.base_branch_for(slug.unwrap_or_default());
    let root = root_commit(&repo, base.as_deref())?;

    let hub = hub::hub(&credentials);
    // For the name of the Main Machine, and whether it is online.
    let machines = refresh(store, &link, &hub)?;
    // Recording what the Hub said here may have taken longer than one request to it may. Its
    // time begins again here, so that it is not said to have not answered although it was not
    // asked.
    let listed = hub
        .within(hub::limit())
        .boards()
        .context("ask the hub for the shared boards")?;
    let board = choose(&listed, slug, &root, &link)?;
    if let Some(before) = &before
        && before.hub_id != board.id
        && listed.iter().any(|listed| listed.id == before.hub_id)
    {
        bail!(
            "this repository shows the shared board {} already; run `herdr-scrum boards leave` \
             first",
            before.slug
        );
    }
    let main_machine = machines
        .iter()
        .find(|machine| machine.id == board.main_machine_id);
    let joins = NewJoin {
        hub_id: &board.id,
        slug: &board.slug,
        name: &board.name,
        main_machine_id: &board.main_machine_id,
        main_machine: main_machine.map_or(&board.main_machine_id, |machine| &machine.name),
    };
    // First here, where it can be refused. If the Hub then does not learn of it, it is
    // undone.
    let joined = store.join_board(own.map(|own| own.id), &repo, joins)?;
    // Recording the board here may have taken longer than one request to the Hub may. Its
    // time begins again here, so that it is not said to have not answered although it was not
    // asked.
    if let Err(error) = hub.within(hub::limit()).join_board(&board.id) {
        if before.is_none() {
            store.leave_board(joined.board_id)?;
        }
        return Err(error).with_context(|| format!("join board {}", board.slug));
    }
    if before.is_some_and(|before| before.hub_id != joined.hub_id)
        && let Some(files) = Files::of(store, joined.board_id)
    {
        // The Main Machine has shared the board again since. The Hub calls it by another id
        // now, so that nothing from before is signed for it.
        files.remove_copy();
    }
    let JoinedBoard {
        hub_id,
        slug,
        main_machine_id,
        main_machine,
        ..
    } = &joined;
    tell_commits(store, config, hub_id, main_machine_id, slug, &repo).with_context(|| {
        format!(
            "board {slug} is joined, but {main_machine} was not told which commits are here; \
             run this again"
        )
    })?;
    let own = store.board_by_id(joined.board_id)?;
    Ok(Joined {
        own: own.context("the board was just recorded")?,
        joined,
    })
}

/// Refuse to show another board in place of `own`, if that would hide something. Returns the
/// one that is already shown there.
fn replaceable(store: &Store, own: &Board) -> anyhow::Result<Option<JoinedBoard>> {
    if let Some(joined) = store.joined_board(own.id)? {
        return Ok(Some(joined));
    }
    let slug = &own.slug;
    if store.shared_board(own.id)?.is_some() {
        bail!(
            "this computer is the main machine of board {slug}, which belongs to this \
             repository; `herdr-scrum boards unshare {slug}` ends that"
        );
    }
    let items = store.count_own_items(own.id)?;
    if items > 0 {
        let board = slug.clone();
        return Err(StoreError::BoardHasItems { board, items }.into());
    }
    Ok(None)
}

/// The shared board that is to be joined in a repository with the first commit `root`.
fn choose<'a>(
    listed: &'a [ListedBoard],
    slug: Option<&str>,
    root: &str,
    link: &HubLink,
) -> anyhow::Result<&'a ListedBoard> {
    let slugs = |boards: &[&ListedBoard]| {
        let slugs: Vec<&str> = boards.iter().map(|board| &*board.slug).collect();
        slugs.join(", ")
    };
    let theirs = |board: &&ListedBoard| board.main_machine_id != link.machine_id;
    let others: Vec<&ListedBoard> = listed.iter().filter(theirs).collect();
    let is_meant = |board: &&ListedBoard| match slug {
        Some(slug) => board.slug == slug,
        None => board.root_commit == root,
    };
    if let Some(own) = listed
        .iter()
        .find(|board| !theirs(board) && is_meant(board))
    {
        bail!(
            "this computer is the main machine of board {}; the other ones can join it",
            own.slug
        );
    }
    if others.is_empty() {
        bail!(
            "none of your other machines shares a board; `herdr-scrum boards share` on the one \
             with the board does that"
        );
    }
    let all = slugs(&others);
    let meant: Vec<&ListedBoard> = others.into_iter().filter(is_meant).collect();
    match (&meant[..], slug) {
        ([board], _) if board.root_commit == root => Ok(board),
        ([board], _) => bail!(
            "board {} belongs to another repository: its first commit is {}, and the one here \
             is {root}",
            board.slug,
            board.root_commit
        ),
        ([], Some(slug)) => bail!("no shared board is named {slug}; there are: {all}"),
        ([], None) => bail!(
            "none of the shared boards belongs to this repository, whose first commit is \
             {root}; there are: {all}"
        ),
        _ => bail!(
            "several shared boards belong to this repository: {}; name the one to join",
            slugs(&meant)
        ),
    }
}

/// Leave a joined board. What this computer had in its repository before is there again.
/// Refused while this computer has an item of it, which its Main Machine waits for, or an agent
/// that is still at work on one that was taken back or is already finished. Returns what became
/// of the finished items that were cleaned up here before leaving.
pub fn leave(
    store: &mut Store,
    joined: &JoinedBoard,
    config: &Config,
) -> anyhow::Result<Vec<Cleaned>> {
    let refused = format!("board {} cannot be left yet", joined.slug);
    let (credentials, link) = connection(store)?;
    let _no_step = hub::hold_steps(store, &refused)?;
    let hub = hub::hub(&credentials);
    if hub::is_revoked(Some(&link)) {
        end_all(store)?;
    } else {
        // Its Main Machine may have stopped sharing it, or be gone. If the Hub does not answer,
        // the board cannot be left either.
        let _ = end_unshared(store, &hub, &link.machine_id);
    }
    guard_nothing_here(store, &refused, Some(joined))?;
    let cleaned = guard_agents_stopped(store, config, &refused, Some(joined))?;
    // Stopping the agents may have taken longer than one request to the Hub may. Its time
    // begins again here, so that it is not said to have not answered although it was not asked.
    match hub.within(hub::limit()).leave_board(&joined.hub_id) {
        Ok(()) => {}
        // The Hub has done so when this computer was revoked.
        Err(error @ HubError::Revoked) => record_stop(store, Some(&link), &error),
        Err(error) => {
            record_stop(store, Some(&link), &error);
            return Err(error).with_context(|| format!("board {} is still joined", joined.slug));
        }
    }
    store.leave_board(joined.board_id)?;
    if let Some(files) = Files::of(store, joined.board_id) {
        files.remove();
    }
    Ok(cleaned)
}

/// Remove all copies, now that this computer has left all boards.
pub(super) fn forget_copies(store: &Store) {
    if let Some(directory) = directory(store) {
        // Without the key, nobody can open them any more.
        let _ = fs::remove_dir_all(directory);
    }
}

/// Get the newest copy of every joined board that somebody has open. Returns how soon this
/// wants to be asked again; `None` leaves it at a minute.
///
/// This is a part of the step, so only one process at a time does it. In the middle of a copy,
/// `exchange` goes on with the messages. What goes wrong with a copy is recorded for whoever
/// shows the board. An error is about the database.
pub(super) fn fetch_copies(
    store: &mut Store,
    exchange: &mut Exchange<'_>,
) -> anyhow::Result<Option<Duration>> {
    let hub = exchange.hub.within(COPY_LIMIT);
    let key = &exchange.credentials.key;
    let mut next = None;
    for joined in store.joined_boards()? {
        let files = Files::of(store, joined.board_id);
        let Some(files) = files.filter(Files::is_open) else {
            continue;
        };
        let wait = fetch_and_record(&files, &hub, key, &joined, &mut || {
            hub.meanwhile(|| exchange.keep_up(store));
        })?;
        next = [next, wait].into_iter().flatten().min();
    }
    Ok(next)
}

/// Returns how soon another attempt may have more success. `meanwhile` is called between the
/// parts of a file.
fn fetch_and_record(
    files: &Files,
    hub: &Hub,
    key: &Secret,
    joined: &JoinedBoard,
    meanwhile: &mut dyn FnMut(),
) -> anyhow::Result<Option<Duration>> {
    let result = fetch(files, hub, key, joined, &mut Answers::default(), meanwhile);
    let next = match &result {
        Err(Failed::NotThrough) => Some(GO_ON),
        Err(Failed::Hub(error)) if error.is_temporary() => Some(RETRY),
        _ => None,
    };
    let trouble = result.err().and_then(Failed::trouble);
    files
        .record(trouble.as_ref())
        .with_context(|| format!("write {}", files.trouble.display()))?;
    Ok(next)
}

enum Failed {
    Hub(HubError),
    Copy(CopyTrouble),
    /// Nothing is wrong. A part of the file has arrived, and the rest has to wait for the
    /// next step.
    NotThrough,
}

impl Failed {
    /// What to tell whoever shows the board.
    fn trouble(self) -> Option<CopyTrouble> {
        match self {
            Self::NotThrough => None,
            Self::Hub(HubError::NotJoined) => Some(CopyTrouble::NotJoined),
            Self::Hub(HubError::DamagedFile) => Some(CopyTrouble::Damaged),
            Self::Hub(error) => Some(CopyTrouble::Other(error.to_string())),
            Self::Copy(trouble) => Some(trouble),
        }
    }
}

impl From<HubError> for Failed {
    fn from(error: HubError) -> Self {
        Self::Hub(error)
    }
}

impl From<CopyTrouble> for Failed {
    fn from(trouble: CopyTrouble) -> Self {
        Self::Copy(trouble)
    }
}

/// Get the copy that the Hub has now, unless it is the one here. `answers` gets what the Hub says
/// about it.
///
/// If another one has begun to arrive in an earlier step, that comes first, and those in between
/// are left out. Otherwise a Machine that needs several steps for a copy would never have a
/// whole one while the board changes all the time.
fn fetch(
    files: &Files,
    hub: &Hub,
    key: &Secret,
    joined: &JoinedBoard,
    answers: &mut Answers,
    meanwhile: &mut dyn FnMut(),
) -> Result<(), Failed> {
    // This comes first in every step, so that the Main Machine goes on with new ones.
    let Some(offered) = files.ask(hub, joined, answers)? else {
        // There is none before it has learned that somebody waits for it.
        return Ok(());
    };
    let begun = files.begun().map(|(head, _)| head);
    let Some(begun) = begun.filter(|begun| begun.file != offered.file) else {
        return fetch_newest(files, hub, key, joined, offered, answers, meanwhile);
    };
    let has_arrived = match fetch_one(files, hub, key, joined, begun, meanwhile) {
        Ok(()) => true,
        Err(Failed::NotThrough) => return Err(Failed::NotThrough),
        // The Hub does not keep it any longer.
        Err(Failed::Hub(HubError::FileGone)) => false,
        Err(Failed::Hub(error)) if error.is_temporary() => return Err(error.into()),
        // Whatever is wrong with it, the newest one may be right.
        Err(_) => false,
    };
    let _ = fs::remove_file(&files.part);
    let newest = files.ask(hub, joined, answers).map_err(Failed::from);
    let fetched = newest.and_then(|newest| match newest {
        Some(newest) => fetch_newest(files, hub, key, joined, newest, answers, meanwhile),
        None => Ok(()),
    });
    fetched.map_err(|failed| match failed {
        // The time was up after a whole copy had arrived, and that is no trouble.
        Failed::Hub(error) if has_arrived && error.is_temporary() => Failed::NotThrough,
        failed => failed,
    })
}

/// Get the copy that the Hub has just `offered`, or the next one if it does not have that any
/// more.
fn fetch_newest(
    files: &Files,
    hub: &Hub,
    key: &Secret,
    joined: &JoinedBoard,
    mut offered: OfferedCopy,
    answers: &mut Answers,
    meanwhile: &mut dyn FnMut(),
) -> Result<(), Failed> {
    loop {
        let head = offered.clone().into();
        match fetch_one(files, hub, key, joined, head, meanwhile) {
            Err(Failed::Hub(HubError::FileGone)) => {}
            result => return result,
        }
        // There is a newer one, which can be gone as well before it is here. But not for ever:
        // see `SharedBoard::pause_after` on a Hub that does not keep Replaced Copies.
        match files.ask(hub, joined, answers)? {
            None => return Ok(()),
            // It cannot be got, and asking for it on and on would not help.
            Some(newest) if newest.file == offered.file => return Err(HubError::FileGone.into()),
            Some(newest) => offered = newest,
        }
    }
}

/// Get this copy, unless it is the one here. It only takes the place of that one after
/// everything about it has turned out to be right, and if it is newer.
fn fetch_one(
    files: &Files,
    hub: &Hub,
    key: &Secret,
    joined: &JoinedBoard,
    head: Head,
    meanwhile: &mut dyn FnMut(),
) -> Result<(), Failed> {
    // One that cannot be used is as good as none.
    let here = Received::read(&files.copy, key, joined).ok().flatten();
    if here.as_ref().is_some_and(|here| here.head == head) {
        return Ok(());
    }
    let facts = head.facts(key, joined)?;
    let made_at = facts.made_at()?;
    if here.is_some_and(|here| made_at < here.made_at) {
        return Err(CopyTrouble::Older.into());
    }
    facts.guard_not_newer()?;
    let mut arrived = files.arrived(&head.file);
    let before = arrived.chunks;
    let result = hub.go_on_with_download(&joined.hub_id, &head.file, &mut arrived, meanwhile);
    match &result {
        Err(HubError::FileGone) => {}
        Err(error) if error.is_temporary() => {
            if arrived.chunks > before {
                // At worst it begins anew.
                let _ = files.keep(&head, &arrived);
                return Err(Failed::NotThrough);
            }
        }
        _ => {
            let _ = fs::remove_file(&files.part);
        }
    }
    let received = Received {
        bytes: result?,
        made_at,
        head,
    };
    received.open()?;
    received.write(&files.copy).map_err(|error| {
        let path = files.copy.display();
        CopyTrouble::Other(format!("write {path}: {error}"))
    })?;
    Ok(())
}

/// Get the first copy of a board that was just joined. The Main Machine only sends one once
/// it learns that somebody waits for it, so this asks for up to `limit`, but does not wait
/// for a Machine that is Offline. `waits` is called before the first pause. Returns when the
/// copy was made, or `None` if there is none yet.
pub fn first_copy(
    store: &mut Store,
    joined: &JoinedBoard,
    limit: Duration,
    waits: impl FnOnce(),
) -> anyhow::Result<Option<Timestamp>> {
    let (credentials, link) = connection(store)?;
    let files = Files::of(store, joined.board_id).context("the connection belongs to a file")?;
    let is_online = link
        .machine(&joined.main_machine)
        .is_some_and(|machine| machine.online);
    let deadline = Instant::now() + limit;
    let mut waits = Some(waits);
    loop {
        let mut may_come = is_online;
        // The Live Connection may be getting the same one.
        if let Some(_step) = lock_step(store, COPY_LIMIT)? {
            let hub = hub::hub(&credentials).within(COPY_LIMIT);
            let key = &credentials.key;
            may_come |= fetch_and_record(&files, &hub, key, joined, &mut || {})?.is_some();
        }
        if let Some(here) = Received::read(&files.copy, &credentials.key, joined)? {
            return Ok(Some(here.made_at));
        }
        let trouble = files.trouble();
        if !may_come || Instant::now() + poll() >= deadline {
            return trouble.map_or(Ok(None), |trouble| Err(trouble.into()));
        }
        if let Some(waits) = waits.take() {
            waits();
        }
        thread::sleep(poll());
    }
}

/// Open the copy of a joined board that is here, after checking that it is what the Main
/// Machine made. `None` if there is none yet.
pub fn open_copy(store: &Store, joined: &JoinedBoard) -> anyhow::Result<Option<OpenedCopy>> {
    let Some(files) = Files::of(store, joined.board_id) else {
        return Ok(None);
    };
    let path = store.path().map(Credentials::path).unwrap_or_default();
    let credentials = Credentials::load(&path)
        .with_context(|| format!("read {}", path.display()))?
        .context("this computer is not connected to a hub any more")?;
    let Some(received) = Received::read(&files.copy, &credentials.key, joined)? else {
        return Ok(None);
    };
    let (mut copy, mut board) = received.open()?;
    let facts: Facts = serde_json::from_str(&received.head.payload)?;
    let may_change = if facts.schema_version < SAYS_WHO_MAY_CHANGE {
        MayChange::MainIsTooOld
    } else {
        let me = store.code_name()?;
        match me.is_some_and(|me| {
            copy.shown_allowed_machines()
                .is_ok_and(|it| it.contains(&me))
        }) {
            true => MayChange::Yes,
            false => MayChange::No,
        }
    };
    if let Some(link) = main_machine_link(store, joined)? {
        copy.show_machines(&link)?;
    }
    let own = store.board_by_id(joined.board_id)?;
    board.repo_root = own.and_then(|own| own.repo_root);
    board.workspace_id = None;
    Ok(Some(OpenedCopy {
        store: copy,
        board,
        made_at: received.made_at,
        may_change,
    }))
}

/// The Machines as they are to the Main Machine of a joined board, so that its copy looks
/// the same here: the computer that the items without a Machine are for is that one.
pub fn main_machine_link(
    store: &Store,
    joined: &JoinedBoard,
) -> Result<Option<HubLink>, StoreError> {
    Ok(store.hub()?.map(|link| HubLink {
        machine_id: joined.main_machine_id.clone(),
        name: joined.main_machine.clone(),
        can_invite: false,
        stopped: None,
        stopped_version: None,
        ..link
    }))
}

/// How it goes with the copy of a joined board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinedStatus {
    pub joined: JoinedBoard,
    /// When the copy here was made, if there is one that can be used.
    pub made_at: Option<Timestamp>,
    /// Why there is no newer one, or none.
    pub trouble: Option<CopyTrouble>,
}

/// Those of all joined boards.
pub(super) fn statuses(
    store: &Store,
    credentials: &Credentials,
) -> Result<Vec<JoinedStatus>, StoreError> {
    let boards = store.joined_boards()?.into_iter();
    let statuses = boards.map(|joined| {
        let files = Files::of(store, joined.board_id);
        let copy = files.map(|files| Received::read(&files.copy, &credentials.key, &joined));
        let (copy, damage) = match copy.transpose() {
            Ok(copy) => (copy.flatten(), None),
            Err(trouble) => (None, Some(trouble)),
        };
        JoinedStatus {
            made_at: copy.map(|copy| copy.made_at),
            trouble: damage.or_else(|| trouble(store, &joined)),
            joined,
        }
    });
    Ok(statuses.collect())
}

/// Why there is no newer copy of the board, if that is known.
pub fn trouble(store: &Store, joined: &JoinedBoard) -> Option<CopyTrouble> {
    Files::of(store, joined.board_id)?.trouble()
}

/// Something that changes whenever there is a new copy, or another [`trouble`].
pub fn stamp(store: &Store, joined: &JoinedBoard) -> CopyStamp {
    let files = Files::of(store, joined.board_id);
    let of = |path: &Path| {
        let found = fs::metadata(path).ok()?;
        Some((found.modified().ok()?, found.len()))
    };
    CopyStamp(files.map_or([None; 2], |files| [of(&files.copy), of(&files.trouble)]))
}

/// Say that the board is open here, for as long as the result is kept, and have the newest
/// copy fetched at once. If that cannot be said, the board here does not change.
pub fn watch(store: &Store, joined: &JoinedBoard) -> io::Result<CopyWatch> {
    let files = Files::of(store, joined.board_id);
    let files = files.ok_or_else(|| io::Error::other("the database has no file"))?;
    if let Some(directory) = files.open.parent() {
        fs::create_dir_all(directory)?;
    }
    let file = File::create(&files.open)?;
    let watch = CopyWatch {
        _lock: FileLock::shared(file)?,
    };
    live_connection::wake(store);
    Ok(watch)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use miniz_oxide::deflate::compress_to_vec_zlib;
    use serde_json::json;

    use super::super::hub::tests::{Computer, error};
    use super::super::messages::BETWEEN_CHUNKS;
    use super::super::shared_boards::tests::{
        add_item, board, git, let_a_minute_pass, main_machine,
    };
    use crate::domain::{CHANGED, NOT_CHANGED, NewMessage};
    use crate::service::messages::change_tests::fill;
    use crate::store::{ItemFilter, SprintFilter};
    use crate::test_hub::{Fault, TestHub};

    /// Another Machine of the user, with a clone of the repository of `demo`.
    fn mini(mac: &mut Computer, demo: &Board) -> (Computer, PathBuf) {
        let mut mini = Computer::new();
        let code = hub::invite(&mut mac.store, "mini").expect("invite").code;
        hub::connect(&mut mini.store, &code).expect("connect");
        let clone = mini.dir.path().join("clone");
        let from = demo.repo_root.as_deref().expect("a repository");
        let to = clone.display().to_string();
        git(mini.dir.path(), &["clone", "-q", from, &to]);
        (mini, clone)
    }

    fn join_in(mini: &mut Computer, clone: &Path, slug: Option<&str>) -> anyhow::Result<Joined> {
        join(&mut mini.store, clone, slug, &Config::default())
    }

    fn slugs(computer: &Computer) -> Vec<String> {
        let boards = computer.store.list_boards().expect("boards").into_iter();
        boards.map(|board| board.slug).collect()
    }

    /// The board `demo` on `mac`, which `mini` has joined and open.
    pub struct Joining {
        pub hub: TestHub,
        pub mac: Computer,
        pub demo: Board,
        pub mini: Computer,
        pub joined: JoinedBoard,
        /// `None` once the board is closed again.
        pub watch: Option<CopyWatch>,
    }

    impl Joining {
        pub fn new() -> Self {
            let hub = TestHub::start();
            let (mut mac, demo) = main_machine(&hub);
            let (mut mini, clone) = mini(&mut mac, &demo);
            let joined = join_in(&mut mini, &clone, None).expect("join").joined;
            let watch = watch(&mini.store, &joined).expect("watch");
            Self {
                hub,
                mac,
                demo,
                mini,
                joined,
                watch: Some(watch),
            }
        }

        /// The same with items in every status, see [`fill`], and these settings on the Main
        /// Machine.
        pub fn with_work(settings: &Config) -> Self {
            let mut both = Self::new();
            fill(&mut both.mac.store, &both.demo);
            both.check_in_with(settings);
            both
        }

        /// What each Machine does at least once a minute.
        pub fn check_in(&mut self) {
            self.check_in_with(&Config::default());
        }

        /// The same with these settings on the Main Machine.
        pub fn check_in_with(&mut self, config: &Config) {
            self.mini.check_in().expect("check in");
            self.make_copy_with(config);
            self.mini.check_in().expect("check in");
        }

        /// The Main Machine makes a copy, and `mini` does not have it yet.
        pub fn make_copy_with(&mut self, config: &Config) {
            let_a_minute_pass(&self.mac);
            hub::check_in(&mut self.mac.store, config).expect("check in");
        }

        /// Both only exchange messages, which makes no new copy.
        pub fn exchange_with(&mut self, config: &Config) {
            hub::check_in(&mut self.mac.store, config).expect("check in");
            self.mini.check_in().expect("check in");
        }

        /// The same with a Main Machine of an older version: its answers to Change Requests do not
        /// say what the last entry of the history was.
        pub fn exchange_as_before(&mut self, config: &Config) {
            let answers = [CHANGED, NOT_CHANGED];
            answers.iter().for_each(|kind| self.hub.hold_back(kind));
            hub::check_in(&mut self.mac.store, config).expect("check in");
            let (credentials, _) = connection(&mut self.mac.store).expect("connected");
            self.hub.change_messages(|message| {
                if !answers.contains(&&*message.kind) {
                    return;
                }
                let mut payload = message.contents();
                let fields = payload.as_object_mut().expect("an object");
                fields.remove("last_entry");
                message.payload = payload.to_string();
                let signed = Signed {
                    kind: &message.kind,
                    board_id: &message.board,
                    from: &message.from,
                    to: &message.to,
                    id: &message.id,
                    sent_at: &message.sent_at,
                    payload: &message.payload,
                    ..Signed::default()
                };
                message.signature = signed.sign(&credentials.key).expect("sign");
            });
            answers.iter().for_each(|kind| self.hub.deliver(kind));
            self.mini.check_in().expect("check in");
        }

        /// The titles of the items on the board that is shown on `mini`.
        pub fn titles(&self) -> Option<Vec<String>> {
            let copy = open_copy(&self.mini.store, &self.joined).expect("open");
            let copy = copy?;
            let everything = ItemFilter {
                status: None,
                sprint: SprintFilter::All,
                include_archived: true,
            };
            let items = copy.store.list_items(copy.board.id, everything);
            let titles = items.expect("items").into_iter().map(|item| item.title);
            Some(titles.collect())
        }

        fn trouble(&self) -> Option<CopyTrouble> {
            trouble(&self.mini.store, &self.joined)
        }

        /// Have the Main Machine hand over `database` as a copy, with these facts and signed
        /// with this key.
        pub fn hand_over(&mut self, database: &[u8], facts: serde_json::Value, key: &str) {
            let (credentials, link) = connection(&mut self.mac.store).expect("connected");
            let hub = hub::hub(&credentials).within(COPY_LIMIT);
            let file = compress_to_vec_zlib(database, 6);
            let name = sha256(&file);
            let payload = facts.to_string();
            let signed = Signed {
                kind: "copy",
                board_id: &self.joined.hub_id,
                from: &link.machine_id,
                file: Some(&name),
                payload: &payload,
                ..Signed::default()
            };
            let signature = signed.sign(&Secret::new(key.to_string())).expect("sign");
            let id = &self.joined.hub_id;
            hub.upload(id, &name, &file, || true).expect("upload");
            hub.set_copy(id, &name, &payload, &signature, None)
                .expect("set");
        }

        pub fn database(&self) -> Vec<u8> {
            let copy = self.mac.store.copy_of_board(self.demo.id);
            copy.expect("a copy").database
        }
    }

    pub fn facts(made_at: Timestamp, schema: i64) -> serde_json::Value {
        json!({
            "format": 1,
            "made_at": made_at.to_string(),
            "schema_version": schema,
            "program_version": "9.8.7",
        })
    }

    fn later() -> Timestamp {
        Timestamp::now() + Duration::from_secs(60)
    }

    /// It then only has to send what is missing.
    #[test]
    fn the_main_machine_learns_which_commits_are_where_the_board_was_joined() {
        let mut both = Joining::new();
        both.mini.check_in().expect("send");
        both.mac.check_in().expect("take in");
        let mini = both.hub.machine_id("mini");
        let store = &both.mac.store;
        let commits = store.commits_of_machine(&both.joined.hub_id, &mini);
        let repo = both.demo.repo_root.as_deref().expect("a repository");
        let head = git(Path::new(repo), &["rev-parse", "HEAD"]);
        assert_eq!(commits.expect("read"), [head]);
    }

    #[test]
    fn a_board_is_joined_in_the_clone_of_its_repository_and_left_again() {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        let (mut mini, clone) = mini(&mut mac, &demo);
        assert!(mini.store.list_boards().expect("boards").is_empty());

        let joined = join_in(&mut mini, &clone, None).expect("join");
        assert_eq!(hub.joined("demo"), ["mini"]);
        assert_eq!(joined.joined.main_machine, "mac");
        assert_eq!(joined.joined.slug, "demo");
        let found = find_repo_board(&mini.store, &clone).expect("look");
        assert_eq!(found.expect("a board").board.id, joined.own.id);
        // The same another time, by its name.
        let again = join_in(&mut mini, &clone, Some("demo")).expect("join");
        assert_eq!(again.joined, joined.joined);

        // The files go as well.
        let watch = watch(&mini.store, &joined.joined).expect("watch");
        let files = mini.dir.path().join("copies");
        assert_eq!(fs::read_dir(&files).expect("list").count(), 1);
        drop(watch);
        leave(&mut mini.store, &joined.joined, &Config::default()).expect("leave");
        assert!(hub.joined("demo").is_empty());
        assert!(mini.store.list_boards().expect("boards").is_empty());
        assert_eq!(fs::read_dir(&files).expect("list").count(), 0);

        // An empty board that was there before is there again.
        let own = mini.store.get_or_create_board("mine", "Mine", Some(&clone));
        let own = own.expect("a board");
        let joined = join_in(&mut mini, &clone, None).expect("join");
        assert!(joined.own.is_same(&own));
        // The hub has unshared it meanwhile, which does not stand in the way.
        crate::service::shared_boards::unshare(&mut mac.store, &demo).expect("unshare");
        leave(&mut mini.store, &joined.joined, &Config::default()).expect("leave");
        assert_eq!(slugs(&mini), ["mine"]);
        assert!(mini.store.joined_boards().expect("list").is_empty());
    }

    #[test]
    fn a_board_is_not_joined_in_another_repository_or_over_items() {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        let (mut mini, clone) = mini(&mut mac, &demo);
        let says = |mini: &mut Computer, at: &Path, slug: Option<&str>, expected: &[&str]| {
            let before = slugs(mini);
            let says = error(join_in(mini, at, slug));
            for part in expected {
                assert!(says.contains(part), "{part}: {says}");
            }
            assert!(hub.joined("demo").is_empty());
            assert!(mini.store.joined_boards().expect("list").is_empty());
            assert_eq!(slugs(mini), before);
        };

        let nowhere = mini.dir.path().join("nowhere");
        fs::create_dir(&nowhere).expect("a directory");
        says(&mut mini, &nowhere, None, &["not in a git repository"]);
        let shallow = mini.dir.path().join("shallow");
        let from = format!(
            "file://{}",
            demo.repo_root.as_deref().expect("a repository")
        );
        git(
            Path::new(&from[7..]),
            &["commit", "-q", "--allow-empty", "-m", "more"],
        );
        let to = shallow.display().to_string();
        git(&nowhere, &["clone", "-q", "--depth", "1", &from, &to]);
        says(&mut mini, &shallow, None, &["git fetch --unshallow"]);

        let (other, commit) = board(&mut mini, "other");
        let other_repo = PathBuf::from(other.repo_root.as_deref().expect("a repository"));
        let [_, _, root] = hub.board("demo");
        says(&mut mini, &other_repo, None, &[&commit, "there are: demo"]);
        says(&mut mini, &other_repo, Some("demo"), &[&commit, &root]);
        says(
            &mut mini,
            &clone,
            Some("nope"),
            &["named nope", "there are: demo"],
        );

        let own = mini.store.get_or_create_board("mine", "Mine", Some(&clone));
        let own = own.expect("a board");
        add_item(&mut mini.store, &own, "one");
        add_item(&mut mini.store, &own, "two");
        says(&mut mini, &clone, None, &["mine", "2 item"]);
        // An archived board is out of the way.
        mini.store.archive_board(own.id).expect("archive");
        join_in(&mut mini, &clone, None).expect("join");

        let repo = PathBuf::from(demo.repo_root.as_deref().expect("a repository"));
        let own = error(join(&mut mac.store, &repo, None, &Config::default()));
        assert!(own.contains("is the main machine of board demo"), "{own}");
        hub::disconnect(&mut mini.store, &Config::default()).expect("disconnect");
        let says = error(join_in(&mut mini, &clone, None));
        assert!(says.contains("is not connected to a hub"), "{says}");
    }

    #[test]
    fn a_board_with_a_slug_that_is_not_ours_is_not_joined() {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        let (mut mini, clone) = mini(&mut mac, &demo);
        let mut before = "demo".to_string();
        for slug in ["Bad_Slug", "bad slug", "bad--slug", "-bad", "看板"] {
            hub.set_slug(&before, slug);
            let says = error(join_in(&mut mini, &clone, None));
            assert!(says.contains(slug), "{slug}: {says}");
            assert!(says.contains("board slug"), "{slug}: {says}");
            assert!(hub.joined(slug).is_empty(), "{slug}");
            assert!(mini.store.joined_boards().expect("list").is_empty());
            assert!(slugs(&mini).is_empty());
            before = slug.to_string();
        }
    }

    #[test]
    fn what_changes_on_the_main_machine_arrives_while_the_board_is_open() {
        let mut both = Joining::new();
        assert_eq!(both.titles(), None, "nobody has made a copy yet");
        add_item(&mut both.mac.store, &both.demo, "one");
        both.check_in();
        assert_eq!(both.titles().expect("a copy"), ["one"]);
        let first = stamp(&both.mini.store, &both.joined);
        let own = both.mini.store.data_version().expect("version");

        add_item(&mut both.mac.store, &both.demo, "two");
        both.check_in();
        assert_eq!(both.titles().expect("a copy"), ["one", "two"]);
        assert_ne!(stamp(&both.mini.store, &both.joined), first);
        assert_eq!(both.trouble(), None);
        // The database here has none of it, and nothing that others would load again for.
        assert_eq!(
            both.mini
                .store
                .count_own_items(both.joined.board_id)
                .unwrap(),
            0
        );
        assert_eq!(both.mini.store.data_version().expect("version"), own);

        // Without a new copy, the file is not asked for again.
        let gets = |hub: &TestHub| hub.times("blobs.get").len();
        let before = gets(&both.hub);
        both.mini.check_in().expect("check in");
        assert_eq!(gets(&both.hub), before);

        let copy = open_copy(&both.mini.store, &both.joined).unwrap().unwrap();
        let clone = both.mini.dir.path().join("clone");
        let clone = clone.canonicalize().expect("the clone");
        assert_eq!(copy.board.repo_root, Some(clone.display().to_string()));
        assert_eq!(copy.board.slug, "demo");
        let link = copy.store.hub().expect("hub").expect("a link");
        assert_eq!(link.name, "mac", "it is the board as mac sees it");
    }

    #[test]
    fn nobody_waits_for_the_copy_of_a_board_that_is_not_open() {
        let mut both = Joining::new();
        both.check_in();
        let asked = both.hub.times("boards.getCopy").len();
        assert!(asked > 0);
        let Joining {
            hub,
            mut mini,
            watch,
            ..
        } = both;
        drop(watch);
        assert_eq!(mini.check_in().expect("check in"), None);
        assert_eq!(hub.times("boards.getCopy").len(), asked);
    }

    #[test]
    fn a_copy_that_is_not_right_does_not_take_the_place_of_the_one_here() {
        let mut both = Joining::new();
        add_item(&mut both.mac.store, &both.demo, "one");
        both.check_in();
        let good = both.database();
        let key = both.mac.key();
        let look = |both: &mut Joining, expected: Option<CopyTrouble>| {
            both.mini.check_in().expect("the hub itself answers");
            assert_eq!(both.titles().expect("the copy"), ["one"]);
            assert_eq!(both.trouble(), expected);
        };

        let now = |schema| facts(later(), schema);
        let (schema, other_key) = (SCHEMA_VERSION, "ab".repeat(32));
        both.hand_over(&good, now(schema), &other_key);
        look(&mut both, Some(CopyTrouble::WrongSignature));
        both.hand_over(b"no database", now(schema), &key);
        look(&mut both, Some(CopyTrouble::Damaged));
        both.hand_over(&good, json!({ "format": 1 }), &key);
        look(&mut both, Some(CopyTrouble::Damaged));
        let old = Timestamp::now() - Duration::from_secs(600);
        both.hand_over(&good, facts(old, schema), &key);
        look(&mut both, Some(CopyTrouble::Older));
        both.hand_over(&good, now(schema + 1), &key);
        let newer = CopyTrouble::Newer {
            program: "9.8.7".to_string(),
            schema: schema + 1,
        };
        look(&mut both, Some(newer.clone()));
        let says = newer.to_string();
        for part in [
            "9.8.7",
            &(schema + 1).to_string(),
            &schema.to_string(),
            "update",
        ] {
            assert!(says.contains(part), "{part}: {says}");
        }

        // The hub sends something else than the file that it has named.
        both.hand_over(&good, now(schema), &key);
        let file = both.hub.copies("demo").pop().expect("a copy").file;
        both.hub.replace_file("demo", &file, b"something else");
        look(&mut both, Some(CopyTrouble::Damaged));

        // A right one ends all that.
        add_item(&mut both.mac.store, &both.demo, "two");
        both.hand_over(&both.database(), now(schema), &key);
        both.mini.check_in().expect("check in");
        assert_eq!(both.titles().expect("the copy"), ["one", "two"]);
        assert_eq!(both.trouble(), None);
    }

    /// Somebody has changed the file here, or the disk has.
    #[test]
    fn a_copy_is_checked_again_when_it_is_opened() {
        let mut both = Joining::new();
        both.check_in();
        let path = both.mini.dir.path().join("copies");
        let path = path.join(format!("{}.copy", both.joined.board_id));
        let contents = fs::read(&path).expect("the copy");
        let opened = || {
            let opened = open_copy(&both.mini.store, &both.joined);
            opened
                .map(drop)
                .map_err(|error| error.downcast().expect("known"))
        };
        assert_eq!(opened(), Ok(()));

        let mut changed = contents.clone();
        *changed.last_mut().expect("a byte") ^= 1;
        fs::write(&path, &changed).expect("write");
        assert_eq!(opened(), Err(CopyTrouble::Damaged));
        let text = String::from_utf8_lossy(&contents[..200]).into_owned();
        let at = text.find("made_at").expect("the time") + 14;
        let mut changed = contents.clone();
        changed[at] = if changed[at] == b'9' { b'8' } else { b'9' };
        fs::write(&path, &changed).expect("write");
        assert_eq!(opened(), Err(CopyTrouble::WrongSignature));

        // It is replaced, although the hub has nothing new.
        both.mini.check_in().expect("check in");
        assert_eq!(fs::read(&path).expect("the copy"), contents);
    }

    #[test]
    fn a_copy_from_an_older_version_is_upgraded_here() {
        let mut both = Joining::new();
        add_item(&mut both.mac.store, &both.demo, "one");
        let path = both.mac.dir.path().join("old.db");
        fs::write(&path, both.database()).expect("write");
        let old = rusqlite::Connection::open(&path).expect("open");
        old.execute_batch("DROP TABLE joined_board; PRAGMA user_version = 37;")
            .expect("downgrade");
        drop(old);
        let database = fs::read(&path).expect("read");
        let key = both.mac.key();
        both.hand_over(&database, facts(Timestamp::now(), 37), &key);
        both.mini.check_in().expect("check in");
        assert_eq!(both.trouble(), None);
        assert_eq!(both.titles().expect("a copy"), ["one"]);
    }

    /// The next copy of the board, with one more item.
    fn change(mac: &mut Computer, demo: &Board, title: &str) {
        let_a_minute_pass(mac);
        add_item(&mut mac.store, demo, title);
        mac.check_in().expect("check in");
    }

    /// How many chunks of 1000 bytes the newest copy has.
    fn chunks(hub: &TestHub) -> usize {
        let copy = hub.copies("demo").pop().expect("a copy");
        hub.file("demo", &copy.file).len().div_ceil(1_000)
    }

    /// A board whose next copy with the item `one` is ready for the other Machine, in many chunks.
    fn ready_to_arrive() -> Joining {
        let mut both = Joining::new();
        both.hub.set_chunk_size(1_000);
        both.check_in();
        change(&mut both.mac, &both.demo, "one");
        assert!(chunks(&both.hub) > 4);
        both
    }

    /// Get copies until `count` more chunks have arrived and the network fails, or all of them.
    fn fetch_chunks(both: &mut Joining, count: Option<usize>) -> Option<Duration> {
        let fault = count.map(|_| Fault::Disconnect);
        let count = count.unwrap_or_default();
        both.hub.fail_after(count, "blobs.get", fault);
        let (credentials, _) = connection(&mut both.mini.store).expect("connected");
        let hub = hub::hub(&credentials).within(COPY_LIMIT).without_retries();
        let files = Files::of(&both.mini.store, both.joined.board_id).expect("files");
        let key = &credentials.key;
        let next = fetch_and_record(&files, &hub, key, &both.joined, &mut || {});
        assert_eq!(both.trouble(), None, "it only takes its time");
        next.expect("the disk is fine")
    }

    #[test]
    fn a_copy_on_its_way_arrives_whole_although_there_are_newer_ones() {
        let mut both = ready_to_arrive();
        let first = chunks(&both.hub);
        let (mac, demo, mini, hub) = (&mut both.mac, &both.demo, &mut both.mini, &both.hub);
        let asked = || ["boards.getCopy", "blobs.get"].map(|name| hub.times(name).len());
        let before = asked();
        hub.hold("blobs.get");
        thread::scope(|scope| {
            let step = scope.spawn(|| mini.check_in().expect("check in"));
            for title in ["two", "three", "four"] {
                while !hub.holds("blobs.get") {
                    assert!(!step.is_finished(), "it has several chunks");
                    thread::sleep(Duration::from_millis(5));
                }
                change(mac, demo, title);
                hub.let_through("blobs.get");
            }
            hub.stop_holding("blobs.get");
            assert_eq!(step.join().expect("no panic"), None);
        });
        assert_eq!(asked(), [before[0] + 1, before[1] + first]);
        assert_eq!(both.titles().expect("a copy"), ["one"]);
        assert_eq!(both.trouble(), None);

        // Nobody needs those in between.
        both.mini.check_in().expect("check in");
        let last = chunks(&both.hub);
        let asked = both.hub.times("blobs.get").len();
        assert_eq!(asked, before[1] + first + last);
        let all = ["one", "two", "three", "four"];
        assert_eq!(both.titles().expect("a copy"), all);
    }

    /// The network of this Machine is so slow that there is a newer copy in every step.
    #[test]
    fn a_copy_that_takes_several_steps_is_finished_before_a_newer_one() {
        let mut both = ready_to_arrive();
        let files = Files::of(&both.mini.store, both.joined.board_id).expect("files");
        let file_here = || Head::of_file(&files.copy).expect("a copy").file;
        let before = both.hub.times("blobs.get").len();
        let (mut arrived, mut seen) = (vec![file_here()], vec![0]);
        let mut steps = 0;
        while seen.len() < 4 {
            assert_eq!(fetch_chunks(&mut both, Some(3)), Some(GO_ON));
            steps += 1;
            assert!(steps < 100, "it never has a whole one: {seen:?}");
            if arrived.last() != Some(&file_here()) {
                arrived.push(file_here());
                seen.push(both.titles().expect("a copy").len());
            }
            change(&mut both.mac, &both.demo, "more");
        }
        assert_eq!(seen[1], 1, "the one that had begun: {seen:?}");
        assert!(seen.is_sorted(), "never an older one: {seen:?}");
        assert!(seen[2] > 2, "without those in between: {seen:?}");

        // The network is better now, and the board quiet.
        arrived.extend(files.begun().map(|(head, _)| head.file));
        assert_eq!(fetch_chunks(&mut both, None), None);
        assert_eq!(both.titles().expect("a copy").len(), steps + 1);
        arrived.push(file_here());
        arrived.dedup();
        // No chunk was got twice. In each step before, one more was asked for in vain.
        let chunks = |file: &String| both.hub.file("demo", file).len().div_ceil(1_000);
        let expected: usize = arrived[1..].iter().map(chunks).sum();
        let asked = both.hub.times("blobs.get").len() - before;
        assert_eq!(asked - steps, expected);
    }

    #[test]
    fn a_step_that_ends_after_a_whole_copy_goes_on_soon_with_the_newest() {
        let mut both = ready_to_arrive();
        let rest = chunks(&both.hub) - 1;
        assert_eq!(fetch_chunks(&mut both, Some(1)), Some(GO_ON));
        change(&mut both.mac, &both.demo, "two");
        // Nothing of the newest one arrives.
        assert_eq!(fetch_chunks(&mut both, Some(rest)), Some(GO_ON));
        assert_eq!(both.titles().expect("a copy"), ["one"]);
        assert_eq!(fetch_chunks(&mut both, None), None);
        assert_eq!(both.titles().expect("a copy"), ["one", "two"]);
    }

    #[test]
    fn a_copy_that_the_hub_does_not_keep_any_longer_is_given_up() {
        let mut both = ready_to_arrive();
        assert_eq!(fetch_chunks(&mut both, Some(2)), Some(GO_ON));
        change(&mut both.mac, &both.demo, "two");
        both.hub.let_replaced_copies_expire();
        let before = both.hub.times("blobs.get").len();
        assert_eq!(fetch_chunks(&mut both, None), None);
        assert_eq!(both.titles().expect("a copy"), ["one", "two"]);
        // It is asked for once more in vain, and the newest one from its beginning.
        let asked = both.hub.times("blobs.get").len() - before;
        assert_eq!(asked, 1 + chunks(&both.hub));
        let files = Files::of(&both.mini.store, both.joined.board_id).expect("files");
        assert!(!files.part.exists());
    }

    #[test]
    fn what_has_begun_to_arrive_does_not_take_the_place_of_a_newer_copy() {
        let mut both = ready_to_arrive();
        assert_eq!(fetch_chunks(&mut both, Some(2)), Some(GO_ON));
        let files = Files::of(&both.mini.store, both.joined.board_id).expect("files");
        let begun = fs::read(&files.part).expect("a part");
        change(&mut both.mac, &both.demo, "two");
        fs::remove_file(&files.part).expect("remove");
        assert_eq!(fetch_chunks(&mut both, None), None);
        assert_eq!(both.titles().expect("a copy"), ["one", "two"]);

        fs::write(&files.part, begun).expect("write");
        change(&mut both.mac, &both.demo, "three");
        let before = both.hub.times("blobs.get").len();
        assert_eq!(fetch_chunks(&mut both, None), None);
        assert_eq!(both.titles().expect("a copy"), ["one", "two", "three"]);
        let asked = both.hub.times("blobs.get").len() - before;
        assert_eq!(asked, chunks(&both.hub), "nothing of the old one");
    }

    /// As with a hub from before Replaced Copies were kept.
    #[test]
    fn a_copy_that_is_deleted_on_its_way_is_followed_by_the_new_one() {
        let mut both = Joining::new();
        both.hub.delete_replaced_copies();
        both.hub.set_chunk_size(1_000);
        both.check_in();
        let_a_minute_pass(&both.mac);
        add_item(&mut both.mac.store, &both.demo, "one");
        both.mac.check_in().expect("check in");

        let (mac, demo, mini) = (&mut both.mac, &both.demo, &mut both.mini);
        let hub = &both.hub;
        let asked = hub.times("boards.getCopy").len();
        hub.hold("blobs.get");
        let next = thread::scope(|scope| {
            let step = scope.spawn(|| mini.check_in().expect("check in"));
            // The last one stays, as one always does in the end.
            for title in ["two", "three", "four"] {
                while !hub.holds("blobs.get") {
                    assert!(!step.is_finished(), "it has to ask for the new one");
                    thread::sleep(Duration::from_millis(5));
                }
                let_a_minute_pass(mac);
                add_item(&mut mac.store, demo, title);
                mac.check_in().expect("check in");
                hub.let_through("blobs.get");
            }
            hub.stop_holding("blobs.get");
            step.join().expect("no panic")
        });
        assert_eq!(next, None);
        assert_eq!(
            both.titles().expect("a copy"),
            ["one", "two", "three", "four"]
        );
        assert_eq!(both.trouble(), None);
        assert_eq!(both.hub.times("boards.getCopy").len(), asked + 4);
    }

    #[test]
    fn a_copy_that_takes_longer_than_a_step_goes_on_with_the_next_one() {
        let mut both = Joining::new();
        both.hub.set_chunk_size(1_000);
        add_item(&mut both.mac.store, &both.demo, "one");
        both.mac.check_in().expect("check in");
        both.mini.check_in().expect("nobody has made one yet");
        both.mac.check_in().expect("check in");
        let copy = both.hub.copies("demo").pop().expect("a copy");
        let chunks = both.hub.file("demo", &copy.file).len().div_ceil(1_000);

        let files = Files::of(&both.mini.store, both.joined.board_id).expect("files");
        let (credentials, _) = connection(&mut both.mini.store).expect("connected");
        let mut steps = 0;
        loop {
            // No more than a third of them arrives before the time of the step is up.
            both.hub.hold("blobs.get");
            for _ in 0..chunks.div_ceil(3) {
                both.hub.let_through("blobs.get");
            }
            let hub = hub::hub(&credentials).within(Duration::from_secs(1));
            let next = fetch_and_record(&files, &hub, &credentials.key, &both.joined, &mut || {});
            both.hub.stop_holding("blobs.get");
            steps += 1;
            assert_eq!(both.trouble(), None, "it only takes its time");
            match next.expect("the disk is fine") {
                Some(next) => assert_eq!(next, GO_ON),
                None => break,
            }
            assert!(steps < 100, "it never ends");
        }
        assert!(steps > 1);
        assert_eq!(both.titles().expect("a copy"), ["one"]);
        // At most the last one of each step did not arrive in time.
        assert!(both.hub.times("blobs.get").len() < chunks + steps);
        assert!(!files.part.exists());
    }

    #[test]
    fn a_message_does_not_wait_until_a_copy_has_arrived() {
        let mut both = Joining::new();
        both.check_in();
        add_item(&mut both.mac.store, &both.demo, "one");
        let_a_minute_pass(&both.mac);
        // The Hub decides on it when the file is uploaded.
        both.hub.set_chunk_size(500);
        both.mac.check_in().expect("check in");
        both.hub.hold("blobs.get");
        let database = both.mini.dir.path().join("scrum.db");
        let main = both.joined.main_machine_id.clone();
        thread::scope(|scope| {
            let (hub, joined, mini) = (&both.hub, &both.joined, &mut both.mini);
            let step = scope.spawn(|| mini.check_in().expect("check in"));
            let wait_until = |done: &dyn Fn() -> bool| {
                while !done() {
                    assert!(!step.is_finished(), "it had to wait");
                    thread::sleep(Duration::from_millis(5));
                }
            };
            wait_until(&|| hub.holds("blobs.get"));
            let message = NewMessage {
                board: &joined.hub_id,
                to: &main,
                kind: "news",
                payload: json!({ "format": 1 }),
                file: None,
            };
            let mut another = Store::open(&database).expect("open");
            another.send_message(&message).expect("write");
            // It is sent after the first chunk that comes later than this.
            thread::sleep(BETWEEN_CHUNKS);
            hub.let_through("blobs.get");
            wait_until(&|| hub.holds("blobs.get"));
            assert!(hub.messages().iter().any(|it| it.kind == "news"));
            hub.stop_holding("blobs.get");
        });
        assert_eq!(both.titles().expect("a copy"), ["one"]);
    }

    #[test]
    fn what_the_hub_does_not_show_any_more_says_so_until_it_is_joined_again() {
        let mut both = Joining::new();
        add_item(&mut both.mac.store, &both.demo, "one");
        both.check_in();
        crate::service::shared_boards::unshare(&mut both.mac.store, &both.demo).expect("unshare");
        both.mini.check_in().expect("check in");
        assert_eq!(both.trouble(), Some(CopyTrouble::NotJoined));
        assert_eq!(both.titles().expect("the last copy"), ["one"]);
        let (credentials, _) = connection(&mut both.mini.store).expect("connected");
        let known = statuses(&both.mini.store, &credentials);
        let known = known.expect("list").remove(0);
        assert_eq!(known.trouble, Some(CopyTrouble::NotJoined));
        assert!(known.made_at.is_some());

        // It is shared again, with another id.
        let share = crate::service::shared_boards::share;
        share(&mut both.mac.store, &both.demo, &Config::default()).expect("share");
        let clone = both.mini.dir.path().join("clone");
        let joined = join_in(&mut both.mini, &clone, None).expect("join");
        assert_eq!(joined.joined.board_id, both.joined.board_id);
        both.joined = joined.joined;
        assert_eq!(both.titles(), None, "the old copy is of another board");
        both.check_in();
        assert_eq!(both.titles().expect("a copy"), ["one"]);
        assert_eq!(both.trouble(), None);

        hub::disconnect(&mut both.mini.store, &Config::default()).expect("disconnect");
        assert!(both.mini.store.joined_boards().expect("list").is_empty());
        assert!(!both.mini.dir.path().join("copies").exists());
    }

    #[test]
    fn the_first_copy_does_not_wait_for_a_machine_that_is_offline() {
        let mut both = Joining::new();
        let limit = Duration::from_secs(30);
        both.mini.check_in().expect("check in");
        both.hub
            .last_seen("mac", jiff::SignedDuration::from_mins(10));
        both.mini.check_in().expect("check in");
        let wait = || panic!("it waits");
        let copy = first_copy(&mut both.mini.store, &both.joined, limit, wait);
        assert_eq!(copy.expect("no error"), None);

        both.mac.check_in().expect("check in");
        let copy = first_copy(&mut both.mini.store, &both.joined, limit, || {});
        assert!(copy.expect("no error").is_some());
    }
}
