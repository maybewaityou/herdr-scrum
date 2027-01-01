//! A push that the human has confirmed on the board on the screen, in a process of its own: the
//! board goes on meanwhile, and the push goes on when the board or its pane closes.
//!
//! What was confirmed and what has become of it are in a file next to the database, one for each
//! board. So another window sees the push as well, and one that opens later still learns why it has
//! failed. What Git and the hook write is in a second file, all of it: the line that says what is
//! wrong can be the first one of thousands.
//!
//! Each push has a [`PushId`]. What one window shows can be over while another one has pushed again,
//! so whoever has seen a push says which one that was.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use super::auto_review::tab::Alive;
use super::file_lock::FileLock;
use super::push::{Confirmed, NotPushed, PushPlan, push};
use super::whole_file::write_whole_file;
use crate::domain::Board;
use crate::store::Store;

/// How long the process may take to begin. A computer on which many agents work needs seconds.
const BEGINS_WITHIN: SignedDuration = SignedDuration::from_secs(60);

/// How long to wait for somebody who begins or forgets a push. That takes moments.
const GUARD_WITHIN: Duration = Duration::from_secs(5);

/// About how many bytes of what Git and the hook have written are read at once.
const PART: u64 = 16 * 1024;

/// Tells a push from every other one, also from one of the same commits to the same place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushId(String);

impl PushId {
    /// For a push that this process begins at that time. It never begins two at once.
    fn of(began_at: Timestamp) -> Self {
        Self(format!("{began_at} {}", std::process::id()))
    }
}

/// The last push that was confirmed on a board on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardPush {
    pub id: PushId,
    pub confirmed: Confirmed,
    pub began_at: Timestamp,
    /// `None` while it goes on.
    pub outcome: Option<Outcome>,
}

#[cfg(test)]
impl BoardPush {
    /// A push that nobody carries out.
    pub fn sample(plan: &PushPlan, outcome: Option<Outcome>) -> Self {
        let began_at = Timestamp::now();
        Self {
            id: PushId::of(began_at),
            confirmed: Confirmed::of(plan),
            began_at,
            outcome,
        }
    }
}

/// What has become of a push.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Pushed {
        /// How many commits were merged after the human had looked at it.
        left: usize,
        /// What went wrong afterwards.
        warnings: Vec<String>,
    },
    /// [`said`] has what Git and the hook have written about it.
    Failed(Why),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Why {
    NotPushed(NotPushed),
    Other(String),
}

impl Why {
    fn of(error: anyhow::Error) -> Self {
        match error.downcast() {
            Ok(why) => Self::NotPushed(why),
            Err(error) => Self::Other(format!("{error:#}")),
        }
    }

    pub fn error(&self) -> anyhow::Error {
        match self {
            Self::NotPushed(why) => why.clone().into(),
            Self::Other(why) => anyhow!("{why}"),
        }
    }
}

/// What Git and the `pre-push` hook have written during a push. It can be of any length, and the
/// line that says what is wrong can be anywhere in it. So nothing is left out, and it is read in
/// parts, as far as somebody looks at it.
#[derive(Debug, Clone, Default)]
pub struct Said {
    /// It can still be read if somebody else forgets the push meanwhile.
    file: Option<Arc<File>>,
    size: u64,
}

impl Said {
    fn of(file: File) -> io::Result<Self> {
        Ok(Self {
            size: file.metadata()?.len(),
            file: Some(Arc::new(file)),
        })
    }

    #[cfg(test)]
    pub fn sample(text: &str) -> Self {
        let mut file = tempfile::tempfile().expect("a file");
        file.write_all(text.as_bytes()).expect("write");
        Self::of(file).expect("its size")
    }

    /// How many parts there are.
    pub fn parts(&self) -> u64 {
        self.size.div_ceil(PART)
    }

    /// One of them: whole lines, unless one is longer than that. All of them in turn are the whole
    /// text. None has more than twice as many bytes as [`PART`], and some can be empty.
    pub fn part(&self, index: u64) -> io::Result<String> {
        let (from, to) = (self.start_of(index)?, self.start_of(index + 1)?);
        let bytes = self.read(from, to)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn start_of(&self, index: u64) -> io::Result<u64> {
        let from = index.saturating_mul(PART);
        if index == 0 || from >= self.size {
            return Ok(from.min(self.size));
        }
        let next = self.read(from, from + PART)?;
        let after = match next.iter().position(|byte| *byte == b'\n') {
            Some(end) => end + 1,
            // The last line is that long.
            None if from + PART >= self.size => next.len(),
            // Not in the middle of a character.
            None => next.iter().take_while(|byte| **byte & 0xc0 == 0x80).count(),
        };
        Ok(from + after as u64)
    }

    fn read(&self, from: u64, to: u64) -> io::Result<Vec<u8>> {
        let to = to.min(self.size);
        let mut bytes = vec![0; to.saturating_sub(from) as usize];
        if let Some(file) = &self.file {
            file.read_exact_at(&mut bytes, from)?;
        }
        Ok(bytes)
    }
}

/// What is in the file.
#[derive(Debug, Serialize, Deserialize)]
struct Record {
    id: PushId,
    /// A new board can get the id of a deleted one.
    board: String,
    board_created_at: String,
    confirmed: Confirmed,
    began_at: String,
    /// The process for it has the lock.
    is_at_work: bool,
    outcome: Option<Outcome>,
    /// Somebody has seen what became of it. Kept only for windows that still show it.
    #[serde(default)]
    forgotten: bool,
}

impl Record {
    fn path(store: &Store, board: &Board) -> Option<PathBuf> {
        beside(store, board, "json")
    }

    fn read(store: &Store, board: &Board) -> Option<Self> {
        let text = fs::read_to_string(Self::path(store, board)?).ok()?;
        // One that another version has written says nothing here.
        let record: Self = serde_json::from_str(&text).ok()?;
        let is_same = record.board == board.slug && record.board_created_at == board.created_at;
        is_same.then_some(record)
    }

    fn write(&self, store: &Store, board: &Board) -> anyhow::Result<()> {
        let path = Self::path(store, board).context("the database has no file")?;
        let text = serde_json::to_string(self)?;
        write_whole_file(&path, &text, None).with_context(|| format!("write {}", path.display()))
    }

    fn remove(&self, store: &Store, board: &Board) {
        for kind in ["log", "json"] {
            if let Some(path) = beside(store, board, kind) {
                let _ = fs::remove_file(path);
            }
        }
    }

    /// Whether its process may still be about to begin.
    fn may_begin(&self) -> bool {
        let began_at = self.began_at.parse::<Timestamp>();
        !self.is_at_work
            && began_at.is_ok_and(|at| Timestamp::now().duration_since(at) < BEGINS_WITHIN)
    }
}

/// The lock of the process that pushes for `board`, and the name of the file.
fn lock(board: &Board) -> String {
    format!("push-{}", board.id)
}

/// The file of this `kind` next to the database. What is written during a push goes to the `log`.
fn beside(store: &Store, board: &Board, kind: &str) -> Option<PathBuf> {
    let name = format!("{}.{kind}", lock(board));
    Some(store.path()?.with_extension(name))
}

/// As long as this is held, nobody else puts a new push in the place of the last one, or takes that
/// away. So what was looked at is still what is there.
///
/// This is not the lock of the process that pushes: who only forgets a push must not look like one.
fn guard(store: &Store, board: &Board) -> anyhow::Result<FileLock> {
    let path = beside(store, board, "guard").context("the database has no file")?;
    let mut options = File::options();
    let opened = options.create(true).write(true).truncate(false).open(&path);
    let file = opened.with_context(|| format!("open {}", path.display()))?;
    FileLock::exclusive_within(file, GUARD_WITHIN)
        .with_context(|| format!("lock {}", path.display()))
}

/// Push what the `plan` says, which the human has confirmed, in a process of its own. [`last`]
/// tells how that goes on.
pub fn begin(store: &Store, board: &Board, plan: &PushPlan) -> anyhow::Result<()> {
    let _guard = guard(store, board)?;
    if let Some(last) = last(store, board).filter(|last| last.outcome.is_none()) {
        let place = last.confirmed.place();
        return Err(NotPushed::UnderWay { place }.into());
    }
    let began_at = Timestamp::now();
    let record = Record {
        id: PushId::of(began_at),
        board: board.slug.clone(),
        board_created_at: board.created_at.clone(),
        confirmed: Confirmed::of(plan),
        began_at: began_at.to_string(),
        is_at_work: false,
        outcome: None,
        forgotten: false,
    };
    // What was said about the push before this one is not about this one.
    let log = beside(store, board, "log").context("the database has no file")?;
    match fs::remove_file(&log) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            return Err(error).with_context(|| format!("remove {}", log.display()));
        }
        _ => {}
    }
    record.write(store, board)?;
    start(store, board).inspect_err(|_| record.remove(store, board))
}

#[cfg(not(test))]
fn start(_store: &Store, board: &Board) -> anyhow::Result<()> {
    let args = ["--board", &board.slug, "push", "--confirmed"];
    crate::process::begin_apart(&args).context("start the push")
}

/// The test binary would run all tests once more.
#[cfg(test)]
fn start(store: &Store, board: &Board) -> anyhow::Result<()> {
    let mut store = Store::open(store.path().context("the database has no file")?)?;
    let board = board.clone();
    std::thread::spawn(move || run(&mut store, &board, None).expect("the push"));
    Ok(())
}

/// Do what was confirmed with [`begin`]. `caller_pane` is that of the board on the screen.
pub fn run(store: &mut Store, board: &Board, caller_pane: Option<&str>) -> anyhow::Result<()> {
    let alive = Alive::hold_in_turn(store, &lock(board)).context("lock the push")?;
    // Somebody may be about to forget it, because it has not begun for so long.
    let guard = guard(store, board)?;
    let record = Record::read(store, board).filter(|record| record.outcome.is_none());
    let (Some(_alive), Some(mut record)) = (alive, record) else {
        bail!("nothing was confirmed on the board that is not pushed yet or under way");
    };
    record.is_at_work = true;
    record.write(store, board)?;
    drop(guard);

    let log = beside(store, board, "log").context("the database has no file")?;
    let said = File::create(&log).with_context(|| format!("write {}", log.display()));
    let pushed = said.and_then(|mut said| {
        let plan = record.confirmed.plan(store, board)?;
        push(store, board, &plan, caller_pane, &mut |text| {
            // A full disk must not end the push.
            let _ = said.write_all(text.as_bytes());
        })
    });
    if pushed.is_ok() {
        let _ = fs::remove_file(log);
    }
    record.outcome = Some(match pushed {
        Ok(pushed) => Outcome::Pushed {
            left: pushed.left.commits,
            warnings: pushed.warnings,
        },
        Err(error) => Outcome::Failed(Why::of(error)),
    });
    record.write(store, board)
}

/// The last push that was confirmed on this board, unless it is [forgotten](forget).
pub fn last(store: &Store, board: &Board) -> Option<BoardPush> {
    let (forgotten, push) = read(store, board)?;
    (!forgotten).then_some(push)
}

/// The push with the id `seen`, also if somebody has [forgotten](forget) it already. A window
/// that still shows it as under way asks for what became of it, after another window closed it.
pub fn following(store: &Store, board: &Board, seen: &PushId) -> Option<BoardPush> {
    let (_, push) = read(store, board)?;
    (push.id == *seen).then_some(push)
}

/// What is in the record, and what has become of that push.
fn read(store: &Store, board: &Board) -> Option<(bool, BoardPush)> {
    if !Record::path(store, board)?.exists() {
        return None;
    }
    // The lock comes first: the process writes what has become of the push, and then lets go of it.
    let look = || {
        Some((
            Alive::is_held(store, &lock(board)),
            Record::read(store, board)?,
        ))
    };
    let (mut goes_on, mut record) = look()?;
    if !goes_on && record.is_at_work {
        // It may only have begun between the two.
        (goes_on, record) = look()?;
    }
    let was_ended = !goes_on && !record.may_begin();
    let ended = was_ended.then(|| {
        let place = record.confirmed.place();
        Outcome::Failed(Why::NotPushed(NotPushed::Interrupted { place }))
    });
    let forgotten = record.forgotten;
    let push = BoardPush {
        id: record.id,
        began_at: record.began_at.parse().ok()?,
        outcome: record.outcome.or(ended),
        confirmed: record.confirmed,
    };
    Some((forgotten, push))
}

/// What Git and the hook have written during the push `id`, also if somebody has forgotten it.
pub fn said_of(store: &Store, board: &Board, id: &PushId) -> Said {
    let record = Record::read(store, board);
    if record.is_none_or(|record| record.id != *id) {
        return Said::default();
    }
    log_of(store, board)
}

fn log_of(store: &Store, board: &Board) -> Said {
    let log = beside(store, board, "log");
    // There is none if it did not even come to that.
    log.and_then(|log| Said::of(File::open(log).ok()?).ok())
        .unwrap_or_default()
}

/// The human knows what has become of the push `seen`. If that is not the last one any more, they
/// do not know of that yet, so it stays. One that goes on is not forgotten either.
///
/// The record and the log stay for a window that still shows the push as under way, which has not
/// looked again yet. A new window does not see them, and the next push puts them in their place.
pub fn forget(store: &Store, board: &Board, seen: &PushId) {
    // Without the guard, another push could begin after the look.
    let Ok(_guard) = guard(store, board) else {
        return;
    };
    if last(store, board).is_some_and(|last| last.id == *seen && last.outcome.is_some())
        && let Some(mut record) = Record::read(store, board)
        && !record.forgotten
    {
        record.forgotten = true;
        let _ = record.write(store, board);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use crate::service::bundle::tests::{commit, git};
    use crate::service::push::tests::Desk;
    use crate::test_fake::write_fake;

    /// Push what the plan says, and wait for what becomes of it.
    fn pushed(desk: &Desk, plan: &PushPlan) -> Outcome {
        begin(&desk.store, &desk.board, plan).expect("begin");
        let began = Instant::now();
        loop {
            let last = last(&desk.store, &desk.board).expect("the push");
            assert_eq!(last.confirmed.place(), "origin/main");
            if let Some(outcome) = last.outcome {
                return outcome;
            }
            // Only a push that never ends waits this long.
            assert!(began.elapsed() < Duration::from_secs(60), "it goes on");
            sleep(Duration::from_millis(5));
        }
    }

    fn all(said: &Said) -> String {
        let parts = (0..said.parts()).map(|index| said.part(index).expect("read"));
        parts.collect()
    }

    /// What Git and the hook have written during the last push that nobody has forgotten.
    fn said(store: &Store, board: &Board) -> Said {
        last(store, board).map_or_else(Said::default, |last| said_of(store, board, &last.id))
    }

    fn why(outcome: &Outcome) -> NotPushed {
        let Outcome::Failed(why) = outcome else {
            panic!("{outcome:?}");
        };
        why.error().downcast().expect("a reason")
    }

    #[test]
    fn exactly_what_was_confirmed_is_pushed() {
        let desk = Desk::new(&["one", "two"]);
        let shown = desk.merge("S-1", "--no-ff");
        let plan = desk.plan().expect("a plan");
        desk.merge("S-2", "--no-ff");
        assert_eq!(last(&desk.store, &desk.board), None);
        let (left, warnings) = (2, Vec::new());
        assert_eq!(pushed(&desk, &plan), Outcome::Pushed { left, warnings });
        assert_eq!(desk.at_origin(), shown);
        let note = format!("Test pushed it to origin/main at {}", &shown[..7]);
        assert_eq!(desk.history("S-1"), [note]);

        let (store, board) = (&desk.store, &desk.board);
        let arrived = last(store, board).expect("until somebody has seen it");
        forget(store, board, &arrived.id);
        assert_eq!(last(store, board), None);
    }

    /// Two windows can have the same question open.
    #[test]
    fn nothing_is_pushed_that_was_not_confirmed() {
        let mut desk = Desk::new(&[]);
        let before = desk.at_origin();
        commit(&desk.repo(), "ours");
        let board = desk.board.clone();
        run(&mut desk.store, &board, None).expect_err("nobody has confirmed it");
        assert_eq!(desk.at_origin(), before);

        let plan = desk.plan().expect("a plan");
        pushed(&desk, &plan);
        commit(&desk.repo(), "more");
        let at = desk.at_origin();
        run(&mut desk.store, &board, None).expect_err("it was done already");
        assert_eq!(desk.at_origin(), at);
    }

    /// The reason can be in the first line, with everything else that the hook does after it.
    #[test]
    fn a_hook_that_refuses_is_quoted_from_its_first_line_to_its_last() {
        let desk = Desk::new(&[]);
        let before = desk.at_origin();
        commit(&desk.repo(), "ours");
        let hook = desk.repo().join(".git/hooks/pre-push");
        let lines = "i=0\nwhile [ $i -lt 9999 ]; do echo \"line $i of 测试\"; i=$((i+1)); done";
        write_fake(
            &hook,
            format!("#!/bin/sh\necho 'error: 不通过'\n{lines}\nexit 1\n"),
        );
        let outcome = pushed(&desk, &desk.plan().expect("a plan"));
        assert!(matches!(why(&outcome), NotPushed::Refused { .. }));
        let (store, board) = (&desk.store, &desk.board);
        let text = all(&said(store, board));
        let mut shown = text.lines();
        assert_eq!(shown.next(), Some("error: 不通过"));
        for line in 0..9999 {
            assert_eq!(shown.next(), Some(format!("line {line} of 测试").as_str()));
        }
        assert!(text.contains("failed to push some refs"), "Git has the end");
        assert_eq!(desk.at_origin(), before);

        // It can be tried again at once. What was said before is not about that.
        write_fake(&hook, "#!/bin/sh\necho another\nexit 1\n");
        let again = pushed(&desk, &desk.plan().expect("a plan"));
        assert!(matches!(why(&again), NotPushed::Refused { .. }));
        let another = said(store, board);
        let text = all(&another);
        assert!(text.starts_with("another\n"), "{text}");
        fs::remove_file(hook).expect("remove the hook");
        let again = pushed(&desk, &desk.plan().expect("a plan"));
        assert!(matches!(again, Outcome::Pushed { .. }), "{again:?}");
        assert_eq!(desk.at_origin(), desk.at("main"));
        assert_eq!(said(store, board).parts(), 0);
        assert_eq!(all(&another), text, "whoever reads it can go on");
        assert!(!beside(store, board, "log").expect("a path").exists());
    }

    #[test]
    fn nothing_is_lost_between_two_parts() {
        let part = PART as usize;
        let numbered: String = (0..9_000).map(|line| format!("测试 {line}\n")).collect();
        let progress: String = (0..9_000).map(|done| format!("{done}%\r")).collect();
        for (case, text, parts) in [
            ("nothing", String::new(), 0),
            ("one line", "no\n".to_string(), 1),
            ("lines", numbered.clone(), numbered.len().div_ceil(part)),
            ("blank lines", "\n".repeat(3 * part), 3),
            (
                "lines that end with a part",
                format!("{}\n", "x".repeat(part - 1)).repeat(3),
                3,
            ),
            ("a single line", "试".repeat(part), 3),
            (
                "a long line among others",
                format!("a\n{}\nb", "试".repeat(part)),
                4,
            ),
            (
                "a progress",
                progress.clone(),
                progress.len().div_ceil(part),
            ),
        ] {
            let said = Said::sample(&text);
            assert_eq!(said.parts(), parts as u64, "{case}");
            assert!(all(&said) == text, "{case}");
            for index in 0..said.parts() {
                let read = said.part(index).expect("read");
                assert!(read.len() <= 2 * part, "{case}: {}", read.len());
                let is_whole = read.is_empty() || read.ends_with('\n') || index + 1 == said.parts();
                assert!(is_whole || !case.contains("lines"), "{case} {index}");
            }
        }
    }

    /// One window has closed a failure before another window that still shows the push as under
    /// way has looked again. The other one learns what became of it; a new window does not.
    #[test]
    fn a_failure_that_somebody_has_forgotten_is_still_there_for_a_window_that_follows_it() {
        let desk = Desk::new(&[]);
        commit(&desk.repo(), "ours");
        let plan = desk.plan().expect("a plan");
        write_fake(
            desk.repo().join(".git/hooks/pre-push"),
            "#!/bin/sh\necho FIRST_FAILURE\nexit 1\n",
        );
        let outcome = pushed(&desk, &plan);
        assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
        let (store, board) = (&desk.store, &desk.board);
        let seen = last(store, board).expect("the push");
        forget(store, board, &seen.id);

        assert_eq!(last(store, board), None, "a new window does not see it");
        assert_eq!(said(store, board).parts(), 0);
        let followed = following(store, board, &seen.id).expect("a window that still shows it");
        assert_eq!(followed.outcome, seen.outcome);
        assert!(all(&said_of(store, board, &seen.id)).starts_with("FIRST_FAILURE\n"));
        // The next push puts it in its place.
        let next = pushed(&desk, &plan);
        assert_eq!(last(store, board).and_then(|it| it.outcome), Some(next));
        assert_eq!(following(store, board, &seen.id), None);
        assert_eq!(said_of(store, board, &seen.id).parts(), 0);
    }

    /// Another window has tried it again meanwhile, and nobody has seen what came of that.
    #[test]
    fn only_the_push_that_somebody_has_seen_is_forgotten() {
        let desk = Desk::new(&[]);
        commit(&desk.repo(), "ours");
        let plan = desk.plan().expect("a plan");
        let hook = desk.repo().join(".git/hooks/pre-push");
        let (store, board) = (&desk.store, &desk.board);
        let fail = |text: &str| {
            write_fake(&hook, format!("#!/bin/sh\necho {text}\nexit 1\n"));
            pushed(&desk, &plan);
            last(store, board).expect("the push")
        };
        let first = fail("FIRST_FAILURE");
        let second = fail("SECOND_FAILURE");
        assert_ne!(first.id, second.id);

        forget(store, board, &first.id);
        assert_eq!(last(store, board).as_ref(), Some(&second));
        assert!(all(&said(store, board)).starts_with("SECOND_FAILURE\n"));
        forget(store, board, &second.id);
        assert_eq!(last(store, board), None);
        assert_eq!(said(store, board).parts(), 0);
    }

    /// Between the look whether it is still the same push and the end of its files, and between
    /// the look whether one is under way and the files of the next one.
    #[test]
    fn nobody_comes_between_when_a_push_is_forgotten_or_begun() {
        let desk = Desk::new(&[]);
        commit(&desk.repo(), "ours");
        write_fake(
            desk.repo().join(".git/hooks/pre-push"),
            "#!/bin/sh\nexit 1\n",
        );
        let plan = desk.plan().expect("a plan");
        pushed(&desk, &plan);
        let (store, board) = (&desk.store, &desk.board);
        let path = store.path().expect("a file").to_path_buf();
        // Have another window do `work` while somebody has the guard and does something as well.
        let in_turn = |work: &(dyn Fn(&Store) + Sync), meanwhile: &dyn Fn()| {
            let before = last(store, board);
            let held = guard(store, board).expect("the guard");
            let (sender, begun) = std::sync::mpsc::channel();
            std::thread::scope(|scope| {
                let other = scope.spawn(|| {
                    let store = Store::open(&path).expect("open");
                    sender.send(()).expect("send");
                    work(&store);
                });
                begun.recv().expect("it has begun");
                sleep(Duration::from_millis(50));
                assert_eq!(last(store, board), before, "it has not waited");
                meanwhile();
                drop(held);
                other.join().expect("no panic");
            });
        };

        let first = last(store, board).expect("the push").id;
        let next = PushId::of(Timestamp::now());
        let log = beside(store, board, "log").expect("a path");
        in_turn(&|store| forget(store, board, &first), &|| {
            let mut record = Record::read(store, board).expect("the record");
            record.id = next.clone();
            record.write(store, board).expect("write");
            fs::write(&log, "SECOND_FAILURE\n").expect("write");
        });
        assert_eq!(last(store, board).expect("the next push").id, next);
        assert_eq!(all(&said(store, board)), "SECOND_FAILURE\n");

        in_turn(&|store| begin(store, board, &plan).expect("begin"), &|| {});
        assert_ne!(last(store, board).expect("the third push").id, next);
        let began = Instant::now();
        while last(store, board).is_some_and(|last| last.outcome.is_none()) {
            assert!(began.elapsed() < Duration::from_secs(60), "it goes on");
            sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_remote_that_has_changed_since_gets_nothing() {
        let desk = Desk::new(&[]);
        commit(&desk.repo(), "ours");
        let plan = desk.plan().expect("a plan");
        let elsewhere = desk.dir.path().join("elsewhere.git");
        let elsewhere = elsewhere.to_str().expect("UTF-8");
        git(desk.dir.path(), &["init", "-q", "--bare", elsewhere]);
        git(&desk.repo(), &["remote", "set-url", "origin", elsewhere]);
        let (branch, place) = ("main".to_string(), "origin/main".to_string());
        let another = NotPushed::AnotherPlace { branch, place };
        assert_eq!(why(&pushed(&desk, &plan)), another);
        assert_eq!(git(elsewhere.as_ref(), &["for-each-ref"]), "");
    }

    #[test]
    fn a_push_whose_process_was_killed_has_failed() {
        let desk = Desk::new(&[]);
        commit(&desk.repo(), "ours");
        let (store, board) = (&desk.store, &desk.board);
        let long_ago = Timestamp::now() - BEGINS_WITHIN;
        for (is_at_work, began_at, goes_on) in [
            // A computer with much to do has not begun yet.
            (false, Timestamp::now(), true),
            (false, long_ago, false),
            (true, Timestamp::now(), false),
        ] {
            let record = Record {
                id: PushId::of(began_at),
                board: board.slug.clone(),
                board_created_at: board.created_at.clone(),
                confirmed: Confirmed::of(&desk.plan().expect("a plan")),
                began_at: began_at.to_string(),
                is_at_work,
                outcome: None,
                forgotten: false,
            };
            record.write(store, board).expect("write");
            let log = beside(store, board, "log").expect("a path");
            fs::write(&log, "test 1\n").expect("write");
            let BoardPush { id, outcome, .. } = last(store, board).expect("the push");
            assert_eq!(all(&said(store, board)), "test 1\n", "up to its end");
            let case = format!("{is_at_work} {began_at}");
            assert_eq!(outcome.is_none(), goes_on, "{case}");
            forget(store, board, &id);
            assert_eq!(last(store, board).is_some(), goes_on, "{case}");
            if goes_on {
                assert_eq!(all(&said(store, board)), "test 1\n", "{case}");
            } else {
                // It stays for a window that still shows the push as under way.
                assert_eq!(said(store, board).parts(), 0, "{case}");
                assert_eq!(
                    following(store, board, &id).and_then(|it| it.outcome),
                    outcome
                );
                assert_eq!(all(&said_of(store, board, &id)), "test 1\n", "{case}");
                assert!(log.exists(), "{case}");
            }
            if let Some(outcome) = outcome {
                let place = "origin/main".to_string();
                assert_eq!(why(&outcome), NotPushed::Interrupted { place }, "{case}");
            }
        }

        // The process has the lock for as long as it is at work.
        let alive = Alive::hold(store, &lock(board))
            .expect("lock")
            .expect("free");
        let plan = desk.plan().expect("a plan");
        assert!(begin(store, board, &plan).is_ok(), "no push is known");
        assert_eq!(last(store, board).expect("the push").outcome, None);
        begin(store, board, &plan).expect_err("one is under way");
        drop(alive);
    }
}
