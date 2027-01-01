//! How far the work on an item has come at another Machine, on its way to the Main Machine and to
//! the branch of the item, with a stand-in for the Hub. Each computer has a clone of the
//! repository.
//!
//! The processes that look at the worktree and keep the commits are functions here, which the
//! tests call themselves.

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use rusqlite::Connection;

use super::bundle::Destination;
use super::bundle::tests::{commit, everything_in, git, identify, path};
use super::earlier_work::EarlierWork;
use super::flow::{cancel_sprint, close_sprint};
use super::hub::tests::Computer;
use super::hub::{check_in_with, connect, invite, status};
use super::messages::{Handler, Handlers};
use super::shared_boards::tests::{add_item, main_machine};
use super::take_back::{TakenBack, take_back};
use super::{progress_back, saved_progress};
use crate::config::{Config, TEST_HERDR_BIN};
use crate::domain::dispatch::SavedProgress;
use crate::domain::{Board, EventKind, Incoming, Item, Outcome, Status, short_commit};
use crate::store::{Handling, NewJoin, StoreError};
use crate::test_dispatch::{AGENT, PANE, TestDispatch, dispatched, received};
use crate::test_fake::write_fake;
use crate::test_hub::{Message, TestHub};

const BRANCH: &str = "scrum/demo/s-1";
const SAVED: &str = "refs/scrum/saved/s-1";

/// S-1 of `mac` is at `mini`, whose agent is at work there.
pub(super) struct Pair {
    pub hub: TestHub,
    pub mac: Computer,
    pub mini: Computer,
    demo: Board,
    dispatch: TestDispatch,
    base: String,
}

pub(super) fn database(computer: &Computer) -> Connection {
    Connection::open(computer.dir.path().join("scrum.db")).expect("open")
}

fn repo(computer: &Computer) -> PathBuf {
    computer.dir.path().join("repo")
}

pub(super) fn worktree(computer: &Computer) -> PathBuf {
    computer.dir.path().join("s-1")
}

/// A Herdr in which the agent of S-1 runs, and that does all it is told.
pub(super) fn herdr_with_the_agent() -> String {
    format!(
        "#!/bin/sh\ncase \"$1 $2\" in\n  \"agent list\") echo '{{\"result\":{{\"agents\":[\
         {{\"name\":\"{AGENT}\",\"pane_id\":\"{PANE}\"}}]}}}}' ;;\n  \
         *) echo '{{\"result\":{{}}}}' ;;\nesac\n"
    )
}

impl Pair {
    pub fn new() -> Self {
        let hub = TestHub::start();
        let (mut mac, demo) = main_machine(&hub);
        let origin = repo(&mac);
        fs::create_dir(&origin).expect("mkdir");
        git(&origin, &["init", "-q", "-b", "main"]);
        identify(&origin);
        let base = commit(&origin, "first");
        let root = "UPDATE board SET repo_root = ?1";
        let root = database(&mac).execute(root, [path(&origin)]);
        root.expect("the repository");
        let demo = mac.store.board_by_id(demo.id).expect("look up");
        let demo = demo.expect("demo");

        let invitation = invite(&mut mac.store, "mini").expect("invite");
        let mut mini = Computer::new();
        connect(&mut mini.store, &invitation.code).expect("connect");
        let clone = repo(&mini);
        let from = ["clone", "-q", path(&origin), path(&clone)];
        git(mini.dir.path(), &from);
        identify(&clone);
        let board = hub.join("demo", "mini");
        let main_machine_id = hub.machine_id("mac");
        let joins = NewJoin {
            hub_id: &board,
            slug: "demo",
            name: "Demo",
            main_machine_id: &main_machine_id,
            main_machine: "mac",
        };
        let joined = mini.store.join_board(None, &clone, joins).expect("join");
        let own = mini.store.board_by_id(joined.board_id).expect("look up");
        add_item(&mut mac.store, &demo, "work");
        add_item(&mut mini.store, &own.expect("a board"), "work");

        let herdr = mini.dir.path().join("herdr");
        write_fake(&herdr, herdr_with_the_agent());
        TEST_HERDR_BIN.set(herdr.to_string_lossy().into_owned());
        let place = worktree(&mini);
        let add = ["worktree", "add", "-q", "-b", BRANCH, path(&place)];
        git(&clone, &add);
        let mut pair = Self {
            hub,
            dispatch: dispatched(&database(&mac), "S-1", "mini"),
            mac,
            mini,
            demo,
            base,
        };
        pair.has_arrived();
        pair
    }

    /// Both computers know the commit that the last Dispatch begins with, and the agent has
    /// started on `mini`.
    fn has_arrived(&mut self) {
        let values = [&self.base, &self.dispatch.id];
        let base = "UPDATE dispatch SET base_commit = ?1 WHERE id = ?2";
        database(&self.mac).execute(base, values).expect("the base");
        let mini = database(&self.mini);
        received(&mini, &self.dispatch);
        let base = "UPDATE received_dispatch
                    SET payload = json_set(payload, '$.base.commit', ?1) WHERE id = ?2";
        mini.execute(base, values).expect("the base");
    }

    /// The item goes to `mini` once more.
    fn dispatch_again(&mut self) {
        let ready = "UPDATE item SET status = 'ready' WHERE key = 'S-1'";
        for computer in [&self.mac, &self.mini] {
            database(computer).execute(ready, []).expect("ready");
        }
        let earlier = "UPDATE received_dispatch SET superseded_at = received_at";
        database(&self.mini).execute(earlier, []).expect("earlier");
        self.dispatch = dispatched(&database(&self.mac), "S-1", "mini");
        self.has_arrived();
    }

    /// The same with Earlier Work, which the agent has in its worktree.
    fn dispatch_again_with(&mut self, commit: &str, changes: Option<&str>) {
        self.dispatch_again();
        // The commits come with the message.
        let all = format!("+{}:refs/scrum/incoming/s-1", changes.unwrap_or(commit));
        let origin = repo(&self.mac);
        git(&repo(&self.mini), &["fetch", "-q", path(&origin), &all]);
        let work = serde_json::json!({ "from": "mini", "commit": commit, "changes": changes });
        let continues = "UPDATE received_dispatch
                         SET payload = json_set(payload, '$.format', 2, '$.continue', json(?1))
                         WHERE id = ?2";
        let values = [&work.to_string(), &self.dispatch.id];
        let changed = database(&self.mini).execute(continues, values);
        assert_eq!(changed.expect("the earlier work"), 1);
    }

    /// The last message says that everything is as `mac` has sent it, and brings no file.
    fn assert_is_as_given(&self, commit: &str, changes: Option<&str>) {
        let payload = self.payload();
        assert_eq!(payload["commit"], commit);
        assert_eq!(payload["changes"].as_str(), changes);
        assert_eq!(self.messages().pop().expect("a message").file, None);
    }

    pub fn write(&self, name: &str, content: &str) {
        fs::write(worktree(&self.mini).join(name), content).expect("write");
    }

    fn tip(&self) -> String {
        git(&worktree(&self.mini), &["rev-parse", "HEAD"])
    }

    /// `mini` looks at its worktree, and writes a message if there is something new.
    pub fn tell(&mut self) -> usize {
        progress_back::tell(&mut self.mini.store).expect("look")
    }

    /// The same some minutes later.
    fn tell_later(&mut self) -> usize {
        let past = "UPDATE sent_progress SET sent_at = strftime('%Y-%m-%dT%H:%M:%SZ', sent_at,
                                                                '-121 seconds'),
                                             look_again_at = NULL";
        database(&self.mini).execute(past, []).expect("time passes");
        self.tell()
    }

    /// What `mini` has told goes to `mac`, which keeps it.
    pub fn pass_on(&mut self) {
        self.mini.check_in().expect("send");
        self.mac.check_in().expect("receive");
        saved_progress::keep(&mut self.mac.store).expect("keep");
    }

    /// `mac` hears that `mini` is there.
    fn is_online(&mut self) {
        self.hub.last_seen("mini", SignedDuration::ZERO);
        status(&mut self.mac.store).expect("status");
    }

    fn is_offline(&mut self) {
        self.hub.last_seen("mini", SignedDuration::from_mins(12));
        status(&mut self.mac.store).expect("status");
    }

    fn take_back(&mut self) -> TakenBack {
        let keys = [self.dispatch.key.clone()];
        let config = Config::default();
        take_back(&mut self.mac.store, &self.demo, &config, &keys).expect("take back")
    }

    /// `mini` hears that, stops the agent and tells what it had done last.
    fn hears_of_it(&mut self) -> usize {
        self.mac.check_in().expect("send");
        self.mini.check_in().expect("stop the agent");
        self.tell()
    }

    pub fn item(&self) -> Item {
        let item = self.mac.store.get_item(self.demo.id, "S-1");
        item.expect("look up").expect("S-1")
    }

    pub fn saved(&self) -> Option<SavedProgress> {
        let saved = self.mac.store.saved_progress(self.item().id);
        saved.expect("look up")
    }

    /// The commit that `reference` is at on `mac`, if there is one.
    fn on_mac(&self, reference: &str) -> Option<String> {
        let format = ["for-each-ref", "--format=%(objectname)", reference];
        Some(git(&repo(&self.mac), &format)).filter(|commit| !commit.is_empty())
    }

    fn branch(&self) -> Option<String> {
        self.on_mac(&format!("refs/heads/{BRANCH}"))
    }

    /// The content of a file in what is saved on `mac`.
    pub fn file(&self, name: &str) -> String {
        git(&repo(&self.mac), &["show", &format!("{SAVED}:{name}")])
    }

    /// The messages about the progress that the Hub got.
    pub fn messages(&self) -> Vec<Message> {
        let mut messages = self.hub.messages();
        messages.retain(|message| message.kind == "progress");
        messages
    }

    /// Those that the Hub still has for `mac`.
    fn on_the_hub(&self) -> usize {
        let waits = |message: &&Message| !message.is_taken && !message.is_withdrawn;
        self.messages().iter().filter(waits).count()
    }

    fn payload(&self) -> serde_json::Value {
        let last = self.messages().pop().expect("a message");
        serde_json::from_str(&last.payload).expect("json")
    }

    /// What `mac` tells in the history of the item about its progress.
    fn history(&self) -> Vec<String> {
        let events = self.mac.store.events_for_item(self.item().id);
        let events = events.expect("the history").into_iter();
        events
            .filter(|event| event.kind == EventKind::ProgressSaved.as_str())
            .map(|event| event.note.expect("a note"))
            .collect()
    }

    /// What the convention with whoever goes on with the item says: the branch has all that is
    /// committed, and the ref what is not, on top of the branch.
    fn assert_can_go_on(&self, commit: &str) {
        assert_eq!(self.branch().as_deref(), Some(commit));
        let saved = self.saved().expect("something is saved");
        assert_eq!(saved.commit, commit);
        assert_eq!(self.on_mac(SAVED).as_deref(), Some(saved.tip()));
        if saved.changes.is_some() {
            let parents = git(&repo(&self.mac), &["log", "-1", "--format=%P", SAVED]);
            assert_eq!(parents, commit);
        }
        assert!(self.item().always_worktree);
    }
}

/// `size` bytes that cannot be compressed.
fn noise(size: usize) -> Vec<u8> {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut bytes = Vec::with_capacity(size + 8);
    while bytes.len() < size {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.extend(state.to_le_bytes());
    }
    bytes.truncate(size);
    bytes
}

const MB: usize = 1024 * 1024;

#[test]
fn what_is_not_committed_is_on_the_main_machine_a_little_later() {
    let mut pair = Pair::new();
    let first = commit(&worktree(&pair.mini), "one");
    pair.write("one", "changed");
    pair.write("new", "new");
    let before = everything_in(&worktree(&pair.mini));
    let refs = |pair: &Pair| git(&repo(&pair.mini), &["for-each-ref"]);
    let refs_before = refs(&pair);
    let begun = Timestamp::now();

    assert_eq!(pair.tell(), 1);
    pair.pass_on();

    assert!(everything_in(&worktree(&pair.mini)) == before);
    assert_eq!(refs(&pair), refs_before);
    assert_eq!(pair.file("one"), "changed");
    assert_eq!(pair.file("new"), "new");
    let saved = pair.saved().expect("saved");
    assert_eq!((&saved.commit, saved.last), (&first, false));
    assert_eq!(saved.machine, "mini");
    assert_eq!(saved.changes, pair.on_mac(SAVED));
    // Written during `tell` and `pass_on`, to the second. A busy machine only makes the
    // program's time later, never earlier than the seconds before this began.
    let ended = Timestamp::now();
    assert!(
        saved.at >= begun - SignedDuration::from_secs(1) && saved.at <= ended,
        "{:?} not in {begun:?}..={ended:?}",
        saved.at
    );
    // It is still at `mini`, whose report brings the branch.
    assert_eq!(pair.branch(), None);
    assert_eq!(pair.item().status, Status::InProgress);
    assert_eq!(pair.history(), [""; 0]);
    let payload = pair.payload();
    assert_eq!(payload["last"], false);
    assert!(payload.get("changes_left_out").is_none(), "{payload}");

    // Only the newest is kept.
    pair.write("new", "newer");
    assert_eq!(pair.tell(), 0, "it has told something a moment ago");
    assert_eq!(pair.tell_later(), 1);
    pair.pass_on();
    assert_eq!(pair.file("new"), "newer");
    let refs = git(&repo(&pair.mac), &["for-each-ref", "refs/scrum"]);
    assert_eq!(refs.lines().count(), 1, "{refs}");
}

#[test]
fn if_nothing_has_changed_nothing_is_sent() {
    let mut pair = Pair::new();
    assert_eq!(pair.tell(), 0, "the agent has not done anything yet");
    pair.write("new", "new");
    assert_eq!(pair.tell_later(), 1);
    pair.pass_on();
    // The same content, written once more.
    pair.write("new", "new");
    assert_eq!(pair.tell_later(), 0);

    // What was not committed is committed now, and then gone again.
    let worktree = worktree(&pair.mini);
    git(&worktree, &["add", "."]);
    git(&worktree, &["commit", "-q", "-m", "new"]);
    assert_eq!(pair.tell_later(), 1);
    pair.pass_on();
    let saved = pair.saved().expect("saved");
    assert_eq!((saved.commit, saved.changes), (pair.tip(), None));
    assert_eq!(pair.tell_later(), 0);
    git(&worktree, &["reset", "-q", "--hard", &pair.base]);
    assert_eq!(pair.tell_later(), 1);
    pair.pass_on();
    assert_eq!(pair.saved().expect("saved").commit, pair.base);
    assert_eq!(pair.payload()["commit"], pair.base.as_str());
    assert_eq!(pair.messages().pop().expect("a message").file, None);
}

#[test]
fn the_hub_has_one_message_that_waits_and_never_none() {
    let mut pair = Pair::new();
    for count in 1..=3 {
        pair.write("new", &count.to_string());
        assert_eq!(pair.tell_later(), 1);
        pair.mini.check_in().expect("send");
        assert_eq!(pair.messages().len(), count);
        assert_eq!(pair.on_the_hub(), 1);
    }
    // The next one is there before the one before it is withdrawn.
    let asked = pair.hub.requests();
    let of = |name: &str| asked.iter().filter(|it| it.contains(name)).count();
    assert_eq!(of("messages.withdraw"), 2, "{asked:?}");
    let last = |name: &str| asked.iter().rposition(|it| it.contains(name));
    assert!(last("messages.send") < last("messages.withdraw"));

    pair.mac.check_in().expect("receive");
    saved_progress::keep(&mut pair.mac.store).expect("keep");
    assert_eq!(pair.file("new"), "3");

    // `mac` has got this one, so there is nothing to withdraw.
    pair.write("new", "4");
    assert_eq!(pair.tell_later(), 1);
    pair.pass_on();
    assert_eq!(pair.file("new"), "4");
    let status = pair.mini.store.message_status().expect("status");
    assert_eq!((status.unsent, status.last_problem), (0, None));
}

/// The Hub was not there for a while.
#[test]
fn a_message_that_was_not_sent_yet_is_not_followed_by_others() {
    let mut pair = Pair::new();
    pair.write("new", "one");
    assert_eq!(pair.tell(), 1);
    pair.write("new", "two");
    assert_eq!(pair.tell_later(), 0);
    let status = pair.mini.store.message_status().expect("status");
    assert_eq!(status.unsent, 1);
    pair.mini.check_in().expect("send");
    assert_eq!(pair.tell_later(), 1);
    pair.pass_on();
    assert_eq!(pair.file("new"), "two");
}

#[test]
fn if_it_is_too_large_only_the_commits_are_sent() {
    let mut pair = Pair::new();
    let first = commit(&worktree(&pair.mini), "one");
    let mut video = noise(17 * MB);
    fs::write(worktree(&pair.mini).join("video"), &video).expect("write");
    assert_eq!(pair.tell(), 1);
    pair.pass_on();

    let saved = pair.saved().expect("saved");
    assert_eq!((&saved.commit, &saved.changes), (&first, &None));
    assert!(saved.changes_left_out);
    assert_eq!(pair.payload()["changes_left_out"], true);
    assert_eq!(pair.on_mac(SAVED), Some(first.clone()));
    let why = |pair: &Pair| pair.mini.store.progress_not_sent().expect("look up");
    let [text] = &why(&pair)[..] else {
        panic!("{:?}", why(&pair));
    };
    assert!(
        text.starts_with("S-1: what is not committed is only here") && text.contains("16 MB"),
        "{text}"
    );
    // A change to what is left out anyway is no news.
    video[0] ^= 1;
    fs::write(worktree(&pair.mini).join("video"), &video).expect("write");
    assert_eq!(pair.tell_later(), 0);

    // Now not even the commits can go. `mac` keeps what it has.
    commit(&worktree(&pair.mini), "two");
    git(&worktree(&pair.mini), &["add", "."]);
    git(&worktree(&pair.mini), &["commit", "-q", "-m", "video"]);
    let begun = Timestamp::now();
    assert_eq!(pair.tell_later(), 0);
    let text = why(&pair).pop().expect("a reason");
    assert!(text.contains("nothing newer was sent"), "{text}");
    pair.pass_on();
    assert_eq!(pair.on_mac(SAVED), Some(first.clone()));
    // Making it again takes a while, so that is not tried with every step. The time is from
    // after this began, so a busy machine only makes the distance larger.
    let next = "SELECT look_again_at FROM sent_progress";
    let next: String = database(&pair.mini)
        .query_row(next, [], |row| row.get(0))
        .expect("the next time");
    let next: Timestamp = next.parse().expect("a time");
    assert!(
        next >= begun + SignedDuration::from_mins(4),
        "{next:?} is not later than {begun:?} by four minutes"
    );

    // It says so until that is over.
    git(&worktree(&pair.mini), &["reset", "-q", "--hard", &first]);
    pair.write("new", "new");
    assert_eq!(pair.tell_later(), 1);
    assert_eq!(why(&pair), [""; 0]);
    pair.pass_on();
    assert!(!pair.saved().expect("saved").changes_left_out);
    assert_eq!(pair.file("new"), "new");
}

#[test]
fn a_machine_that_is_online_sends_its_last_changes_when_the_item_is_taken_back() {
    let mut pair = Pair::new();
    let first = commit(&worktree(&pair.mini), "one");
    pair.write("draft", "half");
    pair.tell();
    pair.pass_on();
    // `mac` has nothing of this yet.
    let second = commit(&worktree(&pair.mini), "two");
    pair.write("draft", "nearly");
    pair.is_online();

    let taken = pair.take_back();

    // Nothing waits for `mini`: the item can go on at once, with what was here.
    assert_eq!(taken.items[0].status, Status::Ready);
    assert!(taken.items[0].always_worktree);
    pair.assert_can_go_on(&first);
    assert_eq!(pair.file("draft"), "half");
    let [(key, note)] = &taken.saved[..] else {
        panic!("{:?}", taken.saved);
    };
    let note = note.to_string();
    let expected = format!(
        "the work from mini is on the branch {BRANCH}, at {}; what was not committed is kept at \
         {SAVED}",
        short_commit(&first)
    );
    assert_eq!((key.as_str(), &note), ("S-1", &expected));
    let awaited = |pair: &Pair| {
        let elsewhere = pair.mac.store.progress_elsewhere_of(pair.item().id);
        elsewhere.expect("look up").awaited_from
    };
    assert_eq!(awaited(&pair).as_deref(), Some("mini"));

    assert_eq!(pair.hears_of_it(), 1);
    pair.pass_on();
    pair.assert_can_go_on(&second);
    assert_eq!(pair.file("draft"), "nearly");
    assert!(pair.saved().expect("saved").last);
    assert_eq!(awaited(&pair), None);
    assert_eq!(pair.history().len(), 2);
    assert_eq!(pair.item().status, Status::Ready);
    // The next agent goes on with all of it.
    let (item, origin) = (pair.item(), repo(&pair.mac));
    let demo = pair.mac.store.board_by_id(pair.demo.id).expect("look up");
    let demo = demo.expect("demo");
    let earlier = EarlierWork::find(&pair.mac.store, &demo, &item, &origin, &pair.base);
    let mut earlier = earlier.expect("look").expect("earlier work");
    assert_eq!(
        earlier.message("S-1").to_string(),
        format!("S-1 goes on with the commits and the uncommitted changes on {BRANCH}")
    );
    let place = worktree(&pair.mac);
    git(&origin, &["worktree", "add", "-q", path(&place), BRANCH]);
    earlier.restore(&place).expect("restore");
    let draft = fs::read_to_string(place.join("draft"));
    assert_eq!(draft.expect("the draft"), "nearly");
    assert_eq!(git(&place, &["status", "--porcelain"]), "?? draft");
    assert_eq!(pair.branch(), Some(second.clone()));
    // That was the last one, and `mini` keeps everything.
    pair.write("draft", "changed by somebody");
    assert_eq!(pair.tell_later(), 0);
    assert_eq!(pair.tip(), second);
}

#[test]
fn the_last_message_comes_even_if_nothing_has_changed() {
    let mut pair = Pair::new();
    pair.write("draft", "half");
    pair.tell();
    pair.pass_on();
    pair.is_online();
    pair.take_back();
    assert_eq!(pair.hears_of_it(), 1);
    pair.pass_on();
    assert_eq!(pair.payload()["last"], true);
    let base = pair.base.clone();
    pair.assert_can_go_on(&base);
    assert_eq!(pair.file("draft"), "half");

    // The agent was at work, but had not done anything.
    let mut pair = Pair::new();
    pair.is_online();
    pair.take_back();
    assert_eq!(pair.hears_of_it(), 1);
    pair.pass_on();
    let payload = pair.payload();
    assert_eq!(payload["commit"], pair.base.as_str());
    assert_eq!(payload["changes"], serde_json::Value::Null);
    assert_eq!(pair.messages().pop().expect("a message").file, None);
    // A branch without anything on it would only be in the way.
    assert_eq!(pair.branch(), None);
    assert!(!pair.item().always_worktree);
    assert_eq!(pair.history(), [""; 0]);
}

/// What is in the worktree then does not belong to the commit that the branch is at.
#[test]
fn an_agent_that_is_stopped_in_a_rebase_leaves_its_files_there() {
    let mut pair = Pair::new();
    let first = commit(&worktree(&pair.mini), "one");
    let stop = "sequence.editor=echo break >";
    let rebase = ["-c", stop, "rebase", "-q", "-i", "HEAD~1"];
    git(&worktree(&pair.mini), &rebase);
    pair.write("draft", "half");
    // It may be over soon.
    assert_eq!(pair.tell(), 0);

    pair.is_online();
    pair.take_back();
    assert_eq!(pair.hears_of_it(), 1);
    pair.pass_on();
    pair.assert_can_go_on(&first);
    let saved = pair.saved().expect("saved");
    assert!(saved.changes.is_none() && saved.changes_left_out);
    let why = pair.mini.store.progress_not_sent().expect("look up");
    assert_eq!(
        why,
        ["S-1: what is not committed is only here: a rebase of its branch is not finished"]
    );
}

/// Its worktree may not even be there yet.
#[test]
fn an_agent_that_has_not_started_yet_has_nothing_new() {
    let mut pair = Pair::new();
    let waits = "UPDATE received_dispatch SET step = 'waiting'";
    database(&pair.mini).execute(waits, []).expect("waits");
    pair.write("draft", "of an earlier attempt");
    assert_eq!(pair.tell(), 0);
    pair.is_online();
    pair.take_back();
    assert_eq!(pair.hears_of_it(), 1);
    pair.pass_on();
    let payload = pair.payload();
    assert_eq!(payload["commit"], pair.base.as_str());
    assert_eq!(payload["changes"], serde_json::Value::Null);
}

/// The Main Machine has that already: it is what it has sent itself.
#[test]
fn earlier_work_is_only_sent_back_once_it_has_changed() {
    let mut pair = Pair::new();
    let first = commit(&worktree(&pair.mini), "one");
    pair.write("draft", "half");
    pair.tell();
    pair.pass_on();
    pair.is_offline();
    pair.take_back();
    let changes = pair.on_mac(SAVED).expect("saved");
    // The worktree on `mini` is as the agent there has left it, and so as `mac` has it.
    pair.dispatch_again_with(&first, Some(&changes));
    assert_eq!(pair.tell(), 0);

    pair.write("draft", "nearly");
    assert_eq!(pair.tell_later(), 1);
    pair.pass_on();
    assert_eq!(pair.file("draft"), "nearly");

    pair.write("draft", "half");
    assert_eq!(pair.tell_later(), 1);
    pair.pass_on();
    pair.assert_is_as_given(&first, Some(&changes));
    assert_eq!(pair.payload()["last"], false);
    assert_eq!(pair.tell_later(), 0);

    pair.is_online();
    pair.take_back();
    assert_eq!(pair.hears_of_it(), 1);
    pair.pass_on();
    pair.assert_is_as_given(&first, Some(&changes));
    assert_eq!(pair.payload()["last"], true);
    pair.assert_can_go_on(&first);
    assert_eq!(pair.file("draft"), "half");

    // The agent has thrown the draft away, which is news as well.
    pair.dispatch_again_with(&first, Some(&changes));
    fs::remove_file(worktree(&pair.mini).join("draft")).expect("remove");
    assert_eq!(pair.tell(), 1);
    pair.pass_on();
    assert_eq!(pair.payload()["commit"], first.as_str());
    assert_eq!(pair.payload()["changes"], serde_json::Value::Null);
    assert_eq!(pair.on_mac(SAVED), Some(first));
}

/// Nobody has put the work into the worktree there yet, so that must not count as thrown away.
#[test]
fn earlier_work_stays_if_the_next_agent_has_not_started_yet() {
    let mut pair = Pair::new();
    let first = commit(&worktree(&pair.mini), "one");
    pair.write("draft", "half");
    pair.tell();
    pair.pass_on();
    pair.is_offline();
    pair.take_back();
    let changes = pair.on_mac(SAVED).expect("saved");
    pair.dispatch_again_with(&first, Some(&changes));
    let waits = "UPDATE received_dispatch SET step = 'waiting' WHERE superseded_at IS NULL";
    database(&pair.mini).execute(waits, []).expect("waits");
    fs::remove_file(worktree(&pair.mini).join("draft")).expect("remove");

    pair.is_online();
    pair.take_back();
    assert_eq!(pair.hears_of_it(), 1);
    pair.pass_on();
    pair.assert_is_as_given(&first, Some(&changes));
    pair.assert_can_go_on(&first);
    assert_eq!(pair.file("draft"), "half");
}

#[test]
fn what_was_saved_before_is_used_if_the_machine_is_offline() {
    let mut pair = Pair::new();
    let first = commit(&worktree(&pair.mini), "one");
    pair.write("draft", "half");
    pair.tell();
    pair.pass_on();
    pair.write("draft", "nobody will know");
    pair.is_offline();
    pair.take_back();
    pair.assert_can_go_on(&first);
    assert_eq!(pair.file("draft"), "half");

    // It is there again. Nobody has asked for more.
    assert_eq!(pair.hears_of_it(), 0);
    let stop = pair.hub.messages().into_iter().find(|it| it.kind == "stop");
    let stop = stop.expect("a stop message").payload;
    assert!(!stop.contains("save"), "{stop}");
    pair.assert_can_go_on(&first);
}

#[test]
fn a_branch_with_other_commits_stays_as_it_is() {
    let mut pair = Pair::new();
    commit(&worktree(&pair.mini), "one");
    pair.tell();
    pair.pass_on();
    let mac = repo(&pair.mac);
    git(&mac, &["checkout", "-q", "-b", BRANCH]);
    let own = commit(&mac, "of the human");
    git(&mac, &["checkout", "-q", "main"]);
    pair.is_offline();

    let taken = pair.take_back();

    assert_eq!(pair.branch(), Some(own));
    let expected = format!(
        "the work from mini is kept at {SAVED}; the branch {BRANCH} stays as it is, because it \
         has commits that are not part of that work"
    );
    assert_eq!(taken.saved[0].1.to_string(), expected);
    assert_eq!(pair.history(), [expected]);
    // Whoever goes on can still have it.
    assert_eq!(pair.on_mac(SAVED), Some(pair.tip()));
}

/// The Main Machine may have an older report of the same work.
#[test]
fn the_branch_goes_forward_from_what_was_reported() {
    let mut pair = Pair::new();
    let first = commit(&worktree(&pair.mini), "one");
    let mac = repo(&pair.mac);
    let fetch = format!("{BRANCH}:{BRANCH}");
    git(&mac, &["fetch", "-q", path(&repo(&pair.mini)), &fetch]);
    assert_eq!(pair.branch(), Some(first));
    let second = commit(&worktree(&pair.mini), "two");
    pair.tell();
    pair.pass_on();
    pair.is_offline();
    pair.take_back();
    pair.assert_can_go_on(&second);
}

#[test]
fn what_comes_after_somebody_has_gone_on_with_the_item_has_no_effect() {
    let mut pair = Pair::new();
    let first = commit(&worktree(&pair.mini), "one");
    pair.tell();
    pair.pass_on();
    pair.is_online();
    pair.take_back();
    commit(&worktree(&pair.mini), "too late");
    pair.write("draft", "too late");

    // It has started on `mac`.
    let demo = pair.demo.id;
    let store = &mut pair.mac.store;
    let started = store.move_item(demo, "S-1", Status::InProgress);
    started.expect("start");
    let event = "INSERT INTO item_event (item_id, at, kind)
                 SELECT id, '2026-12-28T08:30:00Z', 'started' FROM item WHERE key = 'S-1'";
    database(&pair.mac).execute(event, []).expect("start");
    let before = (pair.on_mac(SAVED), pair.history());
    assert_eq!(pair.hears_of_it(), 1);
    pair.pass_on();

    assert_eq!(pair.branch(), Some(first));
    assert_eq!((pair.on_mac(SAVED), pair.history()), before);
    assert_eq!(pair.item().status, Status::InProgress);
    assert!(is_ignored(&pair.mac));
}

/// Whether the last message about progress has had no effect on `mac`.
fn is_ignored(mac: &Computer) -> bool {
    let state = "SELECT state FROM incoming_message WHERE kind = 'progress'
                 ORDER BY seq DESC LIMIT 1";
    let state: String = database(mac)
        .query_row(state, [], |row| row.get(0))
        .expect("a message");
    state == "ignored"
}

#[test]
fn an_earlier_dispatch_cannot_change_what_belongs_to_the_next_one() {
    let mut pair = Pair::new();
    let first = commit(&worktree(&pair.mini), "one");
    assert_eq!(pair.tell(), 1);
    pair.mini.check_in().expect("send");
    // `mac` has not got it when the item is taken back and dispatched again.
    pair.is_offline();
    pair.take_back();
    pair.dispatch = dispatched(&database(&pair.mac), "S-1", "mini");
    pair.mac.check_in().expect("receive");
    saved_progress::keep(&mut pair.mac.store).expect("keep");
    assert!(is_ignored(&pair.mac));
    assert_eq!((pair.saved(), pair.on_mac(SAVED)), (None, None));
    assert_eq!(pair.branch(), None);
    assert_eq!(pair.tip(), first);
}

/// The same item is there again, and the last state of the time before is still to be written:
/// the next agent would work in the same worktree.
#[test]
fn an_item_that_comes_back_waits_until_the_last_message_is_written() {
    let mut pair = Pair::new();
    pair.write("draft", "half");
    pair.is_online();
    pair.take_back();
    pair.mac.check_in().expect("send");
    pair.mini.check_in().expect("stop the agent");
    let message = Incoming {
        id: "m-start".to_string(),
        board: pair.dispatch.board.clone(),
        from: pair.dispatch.main_machine.clone(),
        kind: "start".to_string(),
        sent_at: "2026-12-28T08:30:00Z".to_string(),
        file: None,
        payload: pair.dispatch.start(),
        problem: None,
    };
    let waits = |pair: &mut Pair| {
        let store = &mut pair.mini.store;
        let waits = store.in_one_transaction(|handling| handling.is_being_stopped(&message));
        waits.expect("look up")
    };
    assert!(waits(&mut pair));
    assert_eq!(pair.tell(), 1);
    assert!(!waits(&mut pair));
}

#[test]
fn the_ref_goes_when_the_item_is_done_or_cancelled() {
    let done = &[Status::Review, Status::Done][..];
    for steps in [done, &[Status::Cancelled]] {
        let mut pair = Pair::new();
        commit(&worktree(&pair.mini), "one");
        pair.tell();
        pair.pass_on();
        assert!(pair.on_mac(SAVED).is_some());
        let demo = pair.demo.id;
        for status in steps {
            let moved = pair.mac.store.move_item(demo, "S-1", *status);
            moved.expect("move");
        }
        assert_eq!(pair.saved(), None, "{steps:?}");
        saved_progress::keep(&mut pair.mac.store).expect("keep");
        assert_eq!(pair.on_mac(SAVED), None, "{steps:?}");
        let left = pair.mac.store.progress_to_remove().expect("look up");
        assert!(left.is_empty());
    }

    // Also if somebody has gone on with it here after it was taken back.
    let mut pair = Pair::new();
    commit(&worktree(&pair.mini), "one");
    pair.tell();
    pair.pass_on();
    pair.is_offline();
    pair.take_back();
    let demo = pair.demo.id;
    for status in [Status::InProgress, Status::Review, Status::Done] {
        let moved = pair.mac.store.move_item(demo, "S-1", status);
        moved.expect("move");
        assert_eq!(pair.on_mac(SAVED), Some(pair.tip()));
    }
    saved_progress::remove(&mut pair.mac.store).expect("remove");
    assert_eq!(pair.on_mac(SAVED), None);
    assert_eq!(pair.branch(), Some(pair.tip()));
}

#[test]
fn a_sprint_that_ends_brings_the_work_back_as_well() {
    for is_cancelled in [false, true] {
        let mut pair = Pair::new();
        let first = commit(&worktree(&pair.mini), "one");
        pair.tell();
        pair.pass_on();
        let second = commit(&worktree(&pair.mini), "two");
        pair.is_online();
        let demo = pair.demo.id;
        let store = &mut pair.mac.store;
        store.start_sprint(demo, "s1", 14, None).expect("sprint");
        let sprint = store.current_sprint(demo).expect("look up").expect("s1");
        let plan = "UPDATE item SET sprint_id = ?1 WHERE key = 'S-1'";
        database(&pair.mac)
            .execute(plan, [sprint.id])
            .expect("plan");
        let store = &mut pair.mac.store;
        let ended = if is_cancelled {
            cancel_sprint(store, &pair.demo, "the goal is obsolete")
        } else {
            close_sprint(store, &pair.demo, None, None)
        };
        let ended = ended.expect("end the sprint");
        assert_eq!(ended.saved.len(), 1);
        assert_eq!(pair.item().status, Status::Backlog);
        pair.assert_can_go_on(&first);
        assert_eq!(pair.hears_of_it(), 1);
        pair.pass_on();
        pair.assert_can_go_on(&second);
    }
}

/// `mac` from before there were such messages.
struct Older;

impl Handler for Older {
    fn knows(&self, kind: &str, format: u64) -> bool {
        kind != "progress" && Handlers.knows(kind, format)
    }

    fn handle(&self, message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
        Handlers.handle(message, handling)
    }
}

#[test]
fn a_main_machine_that_does_not_know_the_message_gets_no_other_one() {
    let mut pair = Pair::new();
    pair.write("draft", "half");
    pair.tell();
    pair.mini.check_in().expect("send");
    check_in_with(&mut pair.mac.store, &Config::default(), &Older).expect("receive");
    pair.mini.check_in().expect("hear of it");
    pair.write("draft", "nearly");
    assert_eq!(pair.tell_later(), 0);
    let not_sent = pair.mini.store.progress_not_sent().expect("look up");
    assert_eq!(not_sent, [""; 0]);
    // Everything else goes on.
    assert_eq!(pair.mini.store.open_received().expect("list").len(), 1);
    assert_eq!(pair.item().status, Status::InProgress);

    // With the next dispatch it tries again: `mac` may have been updated.
    pair.is_offline();
    pair.take_back();
    pair.mac.check_in().expect("send");
    pair.mini.check_in().expect("stop");
    pair.dispatch_again();
    assert_eq!(pair.tell_later(), 1);
}

/// The network is slow, and the file takes its time.
#[test]
fn other_messages_do_not_wait_for_the_file() {
    let mut pair = Pair::new();
    fs::write(worktree(&pair.mini).join("large"), noise(3 * MB)).expect("write");
    assert_eq!(pair.tell(), 1);
    let (hub, mini) = (&pair.hub, &mut pair.mini);
    let database = database(mini);
    hub.hold("blobs.put");
    thread::scope(|scope| {
        let step = scope.spawn(|| mini.check_in().expect("send"));
        let wait_for = |done: &dyn Fn() -> bool| {
            while !done() {
                assert!(!step.is_finished(), "the file has several chunks");
                thread::sleep(Duration::from_millis(5));
            }
        };
        wait_for(&|| hub.holds("blobs.put"));
        // The agent asks something.
        let payload = r#"{"format":1,"key":"S-1","dispatch":"d","agent":"blocked","note":"?"}"#;
        let ask = "INSERT INTO outgoing_message (id, hub_board_id, to_machine, kind, payload,
                                                 sent_at)
                   VALUES ('0b0e5c1a-0000-4000-8000-00000000000f', ?1, ?2, 'status', ?3,
                           '2026-12-28T08:30:00Z')";
        let values = [&pair.dispatch.board, &pair.dispatch.main_machine, payload];
        database.execute(ask, values).expect("write");
        let has_come = || hub.messages().iter().any(|it| it.kind == "status");
        // Between two chunks it looks for other messages, but no more often than this. This
        // waits for the program's own interval to pass, so a busy machine only waits longer.
        let is_time = || {
            let asked = hub.times("messages.pending").pop();
            asked.is_some_and(|at| at.elapsed() > Duration::from_millis(1100))
        };
        while !has_come() {
            wait_for(&|| has_come() || hub.holds("blobs.put") && is_time());
            hub.let_through("blobs.put");
        }
        assert!(!hub.messages().iter().any(|it| it.kind == "progress"));
        hub.stop_holding("blobs.put");
        step.join().expect("no panic");
    });
    assert_eq!(pair.messages().len(), 1);
}

#[test]
fn a_file_that_is_not_what_the_message_says_changes_nothing() {
    let mut pair = Pair::new();
    let first = commit(&worktree(&pair.mini), "one");
    pair.tell();
    pair.pass_on();
    let good = pair.saved();

    // The payload is about another commit than the file.
    let other = commit(&worktree(&pair.mini), "two");
    assert_eq!(pair.tell_later(), 1);
    let wrong = "UPDATE outgoing_message SET payload = json_set(payload, '$.commit', ?1)";
    let mut changed = first.clone().into_bytes();
    changed[0] = if changed[0] == b'0' { b'1' } else { b'0' };
    let changed = String::from_utf8(changed).expect("ASCII");
    database(&pair.mini)
        .execute(wrong, [&changed])
        .expect("change");
    pair.pass_on();
    assert_eq!(pair.on_mac(SAVED), Some(first));
    let problems = pair.mac.store.progress_not_saved().expect("look up");
    let [problem] = &problems[..] else {
        panic!("{problems:?}");
    };
    assert!(
        problem.starts_with("S-1, from mini: ") && problem.contains(&changed[..7]),
        "{problem}"
    );
    assert_eq!(pair.saved(), good);

    // The next one is all right.
    pair.write("draft", "half");
    assert_eq!(pair.tell_later(), 1);
    pair.pass_on();
    assert_eq!(pair.saved().expect("saved").commit, other);
    let problems = pair.mac.store.progress_not_saved().expect("look up");
    assert_eq!(problems, [""; 0]);
}

/// Every message brings a file, and there can be a new one every few minutes for days.
#[test]
fn the_files_of_earlier_messages_do_not_pile_up() {
    let mut pair = Pair::new();
    let files = |computer: &Computer| {
        let all = everything_in(computer.dir.path());
        let ours = all.into_iter().filter(|(path, content)| {
            let is_ours =
                !path.starts_with(repo(computer)) && !path.starts_with(worktree(computer));
            is_ours && content.starts_with(b"# v2 git bundle")
        });
        ours.count()
    };
    for count in 0..4 {
        pair.write("new", &count.to_string());
        assert_eq!(pair.tell_later(), 1);
        pair.pass_on();
        assert_eq!(files(&pair.mac), 0);
        assert!(files(&pair.mini) <= 1);
    }
}

#[test]
fn a_repository_that_is_gone_leaves_the_rest_as_it_is() {
    let mut pair = Pair::new();
    commit(&worktree(&pair.mini), "one");
    pair.tell();
    pair.pass_on();
    let gone = pair.mac.dir.path().join("moved");
    fs::rename(repo(&pair.mac), &gone).expect("move it away");
    pair.is_offline();
    let taken = pair.take_back();
    assert_eq!(taken.items[0].status, Status::Ready);
    let note = taken.saved[0].1.to_string();
    assert!(
        note.contains(&format!("{BRANCH} stays as it is: ")),
        "{note}"
    );
}

#[test]
fn the_ref_is_named_as_whoever_uses_it_expects() {
    assert_eq!(Destination::Saved("S-1").reference(), SAVED);
}
