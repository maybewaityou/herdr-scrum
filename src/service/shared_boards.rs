//! Shared Boards on their Main Machine (ADR 0005): which ones the human shares, and the
//! copies that other Machines see.
//!
//! The Hub only gets a copy while another Machine has the board open or has just read it with a
//! command, and only if there is something new in it. That is part of the step that every Machine
//! does at least once a minute, see [`super::hub::check_in`]. Neither the board nor any other
//! command waits for it.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, bail};
use jiff::Timestamp;
use miniz_oxide::deflate::compress_to_vec_zlib;
use serde_json::json;

use super::hub::{self, LIMIT, connection, record_stop};
use super::messages::Exchange;
use super::repo_board::missing_repo;
use super::take_back::guard_nothing_elsewhere;
use super::worktree::configured_or_current_branch;
use crate::config::Config;
use crate::domain::{Board, COPY_INTERVAL, SharedBoard};
use crate::hub::{COPY_FORMAT, Hub, HubError, ListedBoard, Signed, sha256};
use crate::process;
use crate::store::{Store, StoreError};

/// How long all copies of one step may take. A Hub far away needs longer for a whole file
/// than for a question, but the others must not take this Machine for Offline meanwhile. A
/// copy that is not through by then goes on with the next step, unless the board has changed.
/// Messages that are passed on meanwhile have time of their own.
const COPY_LIMIT: Duration = Duration::from_secs(60);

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
    let branch = format!("refs/heads/{branch}");
    let roots = git(&["rev-list", "--max-parents=0", &branch, "--"])
        .with_context(|| format!("look for the first commit of {}", repo.display()))?;
    let root = roots.lines().last();
    Ok(root
        .context("the repository has no commit yet")?
        .to_string())
}

/// Give the Hub a new copy of every Shared Board that another Machine has open and that has
/// changed. Returns how soon this wants to be asked again; `None` leaves it at a minute.
///
/// This is a part of the step, so only one process at a time does it. In the middle of a copy,
/// `exchange` goes on with the messages. What goes wrong with a copy is recorded for `hub
/// status` and for the board. An error is about the Hub as a whole, or about the database.
///
/// `keeps_replaced` says whether the Hub keeps Replaced Copies for a while, see
/// [`SharedBoard::pause_after`].
pub(super) fn hand_over_copies(
    store: &mut Store,
    exchange: &mut Exchange<'_>,
    keeps_replaced: bool,
) -> anyhow::Result<Option<Duration>> {
    let shared = store.shared_boards()?;
    if shared.is_empty() {
        return Ok(None);
    }
    let me = exchange.me;
    let listed = exchange.hub.within(LIMIT).boards()?;
    let mut wanted = Vec::new();
    for board in shared {
        let is_it = |other: &&ListedBoard| other.id == board.hub_id && other.main_machine_id == me;
        let on_hub = listed.iter().find(is_it);
        if let Some(on_hub) = on_hub {
            store.keep_machines(&board.hub_id, &on_hub.machine_ids)?;
        }
        match on_hub {
            Some(on_hub) if on_hub.copy_wanted => wanted.push(board.board_id),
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
                    let problem = board.failed(Timestamp::now(), text, false);
                    store.record_copy_problem(&board, Some(&problem))?;
                }
            }
        }
    }
    if wanted.is_empty() {
        return Ok(None);
    }

    let hub = exchange.hub.within(COPY_LIMIT);
    let mut next = Duration::MAX;
    for id in wanted {
        // The human may have ended it while the copy of another board was on its way.
        let Some(board) = store.shared_board(id)? else {
            continue;
        };
        let wait = board.next_copy_in(Timestamp::now());
        if !wait.is_zero() {
            next = next.min(wait.max(COPY_INTERVAL));
            continue;
        }
        let handed_over = hand_over_copy(store, &hub, exchange, &board, keeps_replaced);
        next = next.min(match handed_over {
            Ok(()) => COPY_INTERVAL,
            Err(error) => {
                // The database may be busy, for example.
                let cause = error.downcast_ref::<HubError>();
                let is_temporary = cause.is_none_or(HubError::is_temporary);
                let now = Timestamp::now();
                let problem = board.failed(now, format!("{error:#}"), is_temporary);
                store.record_copy_problem(&board, Some(&problem))?;
                Duration::try_from(problem.retry_at.duration_since(now))?
            }
        });
    }
    Ok((next < Duration::MAX).then_some(next))
}

/// Give the Hub the board as it is now, unless it has that already.
fn hand_over_copy(
    store: &mut Store,
    hub: &Hub,
    exchange: &mut Exchange<'_>,
    board: &SharedBoard,
    keeps_replaced: bool,
) -> anyhow::Result<()> {
    if !store.may_differ_from_copy(board.board_id)? {
        return Ok(());
    }
    let version = store.data_version()?;
    let at = board.time_of_copy(Timestamp::now());
    let time_left = hub.time_left();
    let copy = store.copy_of_board(board.board_id)?;
    let written = store.own_writes();
    let mut has_changed = false;
    let file = compress_to_vec_zlib(&copy.database, COMPRESSION);
    let name = sha256(&file);
    if board.copied_sha256.as_ref() == Some(&name) {
        // What has changed belongs to another board, or to this computer.
        if board.problem.is_some() {
            store.record_copy_problem(board, None)?;
        }
    } else {
        let payload = json!({
            "format": COPY_FORMAT,
            "made_at": at.to_string(),
            "schema_version": copy.schema_version,
            "program_version": env!("CARGO_PKG_VERSION"),
        })
        .to_string();
        let signed = Signed {
            kind: "copy",
            board_id: &board.hub_id,
            from: exchange.me,
            file: Some(&name),
            payload: &payload,
            ..Signed::default()
        };
        let signature = signed.sign(&exchange.credentials.key)?;
        let mut upload = || {
            hub.upload(&board.hub_id, &name, &file, || {
                hub.meanwhile(|| exchange.keep_up(store));
                true
            })
        };
        upload()?;
        match hub.set_copy(&board.hub_id, &name, &payload, &signature) {
            // The Hub has cleaned up in between.
            Err(HubError::FileIncomplete) => {
                upload()?;
                hub.set_copy(&board.hub_id, &name, &payload, &signature)?;
            }
            result => result?,
        }
        // By a message, which this store has written like everything here.
        has_changed = store.own_writes() != written;
        // Without the messages that were passed on meanwhile, and without what an earlier attempt
        // has sent of the same file.
        let took = time_left.saturating_sub(hub.time_left());
        let pause = board.pause_after(at, file.len(), took, keeps_replaced);
        store.record_copy(board, at, &name, pause)?;
    }
    if !has_changed {
        store.remember_copy(board.board_id, version);
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    use std::sync::Barrier;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::{self, sleep};
    use std::time::Instant;

    use jiff::SignedDuration;
    use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;
    use serde_json::Value;

    use super::super::hub::tests::{Computer, error};
    use crate::domain::{ItemKind, NewItem};
    use crate::hub::Secret;
    use crate::service::live_connection;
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
            machine: None,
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
        assert_eq!(mac.check_in().expect("check in"), SOON);
        let mut again = Store::open(&mac.dir.path().join("scrum.db")).expect("open");
        let next = hub::check_in(&mut again, &Config::default());
        assert_eq!(next.expect("check in"), SOON);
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
            assert!(mac.check_in().expect("check in") >= SOON);
            let next = hub::check_in(&mut other, &Config::default());
            assert!(next.expect("check in") >= SOON);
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
                assert!(next.expect("check in") >= SOON);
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
                live_connection::run_with_minute(
                    &mut store,
                    Config::default,
                    is_over,
                    |_| {},
                    Duration::from_secs(3600),
                )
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
        assert_eq!(mac.check_in().expect("check in"), SOON);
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
        assert_eq!(mac.check_in().expect("check in"), SOON);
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
            assert!(mac.check_in().expect("check in") >= SOON);
        }
        assert_eq!(board.data_version().expect("version"), version);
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

        hub::disconnect(&mut mac.store).expect("disconnect");
        let says = error(share(&mut mac.store, &demo, &config));
        assert!(says.contains("is not connected to a hub"), "{says}");
    }
}
