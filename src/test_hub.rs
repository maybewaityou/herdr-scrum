//! A stand-in for the Hub: it keeps everything in memory and speaks the protocol of
//! `docs/protocol.md` in the project herdr-scrum-hub, as far as herdr-scrum uses it. The
//! integration tests include this file as well.

// Neither of the two needs all of it.
#![allow(dead_code)]

use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

#[path = "test_hub/changes.rs"]
pub mod changes;

const PROTOCOL: &str = "1";
const ONLINE_FOR: SignedDuration = SignedDuration::from_secs(150);
/// A Machine that has a board open asks for its copy at least once in this time.
const WANTED_FOR: SignedDuration = SignedDuration::from_secs(150);
/// The file of a Replaced Copy can be got for this long.
const REPLACED_FOR: SignedDuration = SignedDuration::from_secs(300);
const LARGEST_REQUEST: usize = 1024 * 1024;
const LARGEST_FILE: usize = 64 * 1024 * 1024;
const CHUNK: usize = 512 * 1024;
const LARGEST_PAYLOAD: usize = 256 * 1024;
const LONGEST_SIGNATURE: usize = 256;
/// So many calls of one machine are answered in a minute.
const CALLS_A_MINUTE: usize = 600;
/// As many messages can be got or acknowledged at once.
const MESSAGES_AT_ONCE: usize = 100;
const PING_EVERY: Duration = Duration::from_secs(20);
const STREAMS_AT_ONCE: usize = 3;
/// The procedure that answers with events for as long as it is connected.
pub const STREAM: &str = "events.stream";

/// What the Hub does instead of answering a request.
#[derive(Debug, Clone)]
pub enum Fault {
    Error {
        code: String,
        status: u16,
        data: Value,
    },
    /// An error with a code that the protocol does not list.
    Message(String),
    /// An answer that is not in the form of the protocol.
    Text(u16, &'static str),
    /// It takes the request and never answers.
    Silence,
    Disconnect,
}

pub struct TestHub {
    address: SocketAddr,
    state: Arc<Mutex<State>>,
    listener: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct State {
    machines: Vec<Machine>,
    /// The ids of those that were revoked.
    revoked: Vec<String>,
    /// How many there have been, revoked ones included.
    registered: usize,
    boards: Vec<Board>,
    /// How many there have been, unshared ones included.
    shared: usize,
    /// Those that are void are gone, and those that are done with stay.
    messages: Vec<Message>,
    /// How many there have been.
    sent: u64,
    /// The kinds of those that nobody gets yet.
    held_back: Vec<String>,
    /// The kinds of those that may say anything.
    unchecked: Vec<String>,
    /// If it is not the one of the protocol.
    chunk_size: Option<usize>,
    /// How many of the next uploads arrive damaged.
    damages: usize,
    /// Clean up all files before the next copy is set.
    cleans_up: bool,
    /// Whether it is from before Replaced Copies were kept.
    deletes_replaced: bool,
    /// Whether it is from before Main Machines confirmed their copies.
    knows_no_times: bool,
    /// Whether Main Machines cannot learn its time from the list of the boards.
    hides_time: bool,
    fault: Option<Fault>,
    faults: VecDeque<Fault>,
    /// For the next requests for one procedure, after that many others.
    later: BTreeMap<String, (usize, Fault)>,
    /// After how many more requests nothing works any more, and whether the next one is still
    /// done.
    cut: Option<(usize, bool)>,
    /// Only for the event stream.
    stream_fault: Option<Fault>,
    streams: Vec<EventStream>,
    /// Do not say which machines have one.
    hides_live: bool,
    /// The ids of those that are said to have one in any case.
    live: Vec<String>,
    /// How many streams there have been.
    opened: usize,
    /// Do what the next request for this procedure asks for, but do not answer.
    lost: Option<String>,
    /// How long each request for a procedure is on its way.
    slow: BTreeMap<String, Duration>,
    /// The procedures whose requests wait for the test.
    held: BTreeMap<String, Held>,
    /// How often [`TestHub::hold`] has begun.
    holds: usize,
    clock_ahead: SignedDuration,
    requests: Vec<String>,
    /// When each of them came.
    asked_at: Vec<Instant>,
    /// Connections that never get an answer.
    silent: Vec<TcpStream>,
    is_closing: bool,
}

struct Held {
    number: usize,
    /// How many requests wait now, and how many of them may go on.
    waiting: usize,
    let_through: usize,
}

struct EventStream {
    number: usize,
    machine_id: String,
    connection: TcpStream,
}

struct Machine {
    id: String,
    name: String,
    token: String,
    is_first: bool,
    platform: Option<String>,
    program_version: Option<String>,
    last_seen_at: Option<Timestamp>,
    /// When it has called in the last minute.
    calls: Vec<Instant>,
}

struct Board {
    id: String,
    slug: String,
    name: String,
    root_commit: String,
    /// The ids of Machines.
    main: String,
    joined: Vec<String>,
    asked_at: Option<Timestamp>,
    copies: Vec<Copy>,
    /// By their SHA-256.
    files: BTreeMap<String, File>,
    /// Which of them belong to Replaced Copies, and since when.
    replaced: BTreeMap<String, Timestamp>,
}

impl Board {
    /// Delete the files of the copies that were replaced so long ago.
    fn forget_replaced(&mut self, now: Timestamp, kept_for: SignedDuration) {
        let files = &mut self.files;
        self.replaced.retain(|file, at| {
            let stays = now.duration_since(*at) < kept_for;
            if !stays {
                files.remove(file);
            }
            stays
        });
    }

    fn is_wanted(&self, now: Timestamp) -> bool {
        self.asked_at
            .is_some_and(|at| now.duration_since(at) <= WANTED_FOR)
    }
}

/// What the Main Machine has said about a copy of its board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    pub at: Timestamp,
    /// The Main Machine has read the board after this. `None` if it has not said so.
    pub as_of: Option<Timestamp>,
    /// The SHA-256 of the file.
    pub file: String,
    pub payload: String,
    pub signature: String,
}

impl Copy {
    /// Since when it is known to be the newest. After the clock was set back, a time in the future
    /// says nothing any more.
    fn known_as_of(&self, now: Timestamp) -> Option<Timestamp> {
        self.as_of.filter(|at| *at <= now)
    }
}

/// A message, as the machine has sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub seq: u64,
    pub id: String,
    /// The id of the board.
    pub board: String,
    /// The ids of the machines.
    pub from: String,
    pub to: String,
    pub kind: String,
    pub sent_at: String,
    pub file: Option<String>,
    pub payload: String,
    pub signature: String,
    /// Whether the other machine has got it at least once.
    pub is_taken: bool,
    /// Whether the other machine has acknowledged it.
    pub is_done: bool,
    pub is_withdrawn: bool,
}

impl Message {
    /// The payload, or `null` if that is not JSON.
    pub fn contents(&self) -> Value {
        serde_json::from_str(&self.payload).unwrap_or_default()
    }
}

struct File {
    size: usize,
    chunk_size: usize,
    chunks: Vec<Option<Vec<u8>>>,
}

impl File {
    fn missing(&self) -> Vec<usize> {
        let chunks = self.chunks.iter().enumerate();
        let missing = chunks.filter(|(_, chunk)| chunk.is_none());
        missing.map(|(index, _)| index).collect()
    }

    fn contents(&self) -> Option<Vec<u8>> {
        let chunks: Option<Vec<_>> = self.chunks.iter().cloned().collect();
        chunks.map(|chunks| chunks.concat())
    }
}

impl State {
    fn now(&self) -> Timestamp {
        Timestamp::now() + self.clock_ahead
    }

    fn revoke(&mut self, is_meant: impl Fn(&Machine) -> bool) {
        let revoked = self.machines.extract_if(.., |machine| is_meant(machine));
        let revoked: Vec<_> = revoked.map(|machine| machine.id).collect();
        self.boards.retain(|board| !revoked.contains(&board.main));
        self.messages
            .retain(|it| !revoked.contains(&it.from) && !revoked.contains(&it.to));
        for board in &mut self.boards {
            board.joined.retain(|id| !revoked.contains(id));
        }
        for id in revoked {
            let error = stream_error("MACHINE_REVOKED", 401);
            self.end_streams(&error, |of| of == id);
            self.send_presence(&id, false);
            self.revoked.push(id);
        }
    }

    /// End the streams of those that `is_meant` accepts with this.
    fn end_streams(&mut self, last: &str, is_meant: impl Fn(&str) -> bool) {
        self.streams.retain_mut(|open| {
            let ends = is_meant(&open.machine_id);
            if ends {
                // Whoever has gone does not need it.
                let _ = chunk(&mut open.connection, last);
                let _ = chunk(&mut open.connection, "");
            }
            !ends
        });
    }

    /// Take down that somebody has the board open, and tell its Main Machine if that is new.
    fn wanted(&mut self, board: usize) {
        let now = self.now();
        let board = &mut self.boards[board];
        let was_wanted = board.is_wanted(now);
        board.asked_at = Some(now);
        if !was_wanted {
            let event = json!({ "type": "copy_wanted", "boardId": board.id });
            let main = board.main.clone();
            self.send(&event, |to| to == main);
        }
    }

    fn send_presence(&mut self, id: &str, online: bool) {
        let event = json!({ "type": "machine", "machineId": id, "online": online });
        self.send(&event, |to| to != id);
    }

    /// Send an event to those that `is_meant` accepts, by the ids of their machines.
    fn send(&mut self, event: &Value, is_meant: impl Fn(&str) -> bool) {
        let text = format!("data: {}\n\n\n", json!({ "json": event }));
        // Whoever cannot be reached has gone.
        self.streams
            .retain_mut(|to| !is_meant(&to.machine_id) || chunk(&mut to.connection, &text).is_ok());
    }

    /// Take down when a machine was last heard from, and tell the others if it is online
    /// or offline since.
    fn seen(&mut self, machine: usize, at: Timestamp) {
        let now = self.now();
        let is_online =
            |at: Option<Timestamp>| at.is_some_and(|at| now.duration_since(at) <= ONLINE_FOR);
        let machine = &mut self.machines[machine];
        let before = is_online(machine.last_seen_at.replace(at));
        let online = is_online(Some(at));
        if before != online {
            let id = machine.id.clone();
            self.send_presence(&id, online);
            if !online {
                self.end_streams(RETURN, |of| of == id);
            }
        }
    }

    fn register(&mut self, name: &str, is_first: bool) -> &Machine {
        self.registered += 1;
        let number = self.registered;
        self.machines.push(Machine {
            id: format!("m_{number}"),
            name: name.to_string(),
            // As long as a real one, and easy to look for.
            token: format!("hub_{:-<43}", format!("token-{number}-of-{name}-")),
            is_first,
            platform: None,
            program_version: None,
            last_seen_at: None,
            calls: Vec::new(),
        });
        self.machines.last().expect("the new one")
    }
}

impl TestHub {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let address = listener.local_addr().expect("the address");
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        let listener = thread::spawn(move || {
            for stream in listener.incoming() {
                if shared.lock().expect("the state").is_closing {
                    return;
                }
                let shared = Arc::clone(&shared);
                thread::spawn(move || {
                    // Whoever asked may be gone already.
                    let _ = serve(&shared, stream?);
                    std::io::Result::Ok(())
                });
            }
        });
        Self {
            address,
            state,
            listener: Some(listener),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("the state")
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Register the first machine, as a human does with a command of the Hub. There is
    /// only one at a time, so this revokes the one before.
    pub fn first_token(&self, name: &str) -> String {
        let mut state = self.state();
        state.revoke(|machine| machine.is_first);
        state.register(name, true).token.clone()
    }

    /// The same, as the connection code that the command prints. It has no key.
    pub fn first_code(&self, name: &str) -> String {
        let token = self.first_token(name);
        code(&json!({ "url": self.url(), "name": name, "token": token }))
    }

    /// Fail every request like this from now on, or none any more.
    pub fn fail(&self, fault: Option<Fault>) {
        self.state().fault = fault;
    }

    /// Fail the next request like this. Several calls are for as many requests.
    pub fn fail_once(&self, fault: Fault) {
        self.state().faults.push_back(fault);
    }

    /// Fail the requests for `procedure` like this from now on, after `count` more that do
    /// not. `None` ends that.
    pub fn fail_after(&self, count: usize, procedure: &str, fault: Option<Fault>) {
        let later = &mut self.state().later;
        later.remove(procedure);
        if let Some(fault) = fault {
            later.insert(procedure.to_string(), (count, fault));
        }
    }

    /// Act as if the computer that asks were switched off after `count` more requests: all others
    /// fail at once. If `is_done`, the first of them is still done, and only its answer is lost.
    /// `None` ends that.
    pub fn cut_off(&self, after: Option<(usize, bool)>) {
        self.state().cut = after;
    }

    /// Whether [`Self::cut_off`] has had an effect on any request.
    pub fn is_cut_off(&self) -> bool {
        self.state().cut == Some((0, false))
    }

    /// Have files in smaller chunks than the protocol says, for one that is small.
    pub fn set_chunk_size(&self, bytes: usize) {
        self.state().chunk_size = Some(bytes);
    }

    /// Have the next files arrive damaged, however often they are sent.
    pub fn damage_uploads(&self, count: usize) {
        self.state().damages = count;
    }

    /// Delete the files of all boards right before the next copy is set.
    pub fn clean_up_before_copy(&self) {
        self.state().cleans_up = true;
    }

    /// Act like a version from before Replaced Copies were kept: delete the file of a copy as soon
    /// as there is another one, and say nothing of `replacedCopySeconds`.
    pub fn delete_replaced_copies(&self) {
        self.state().deletes_replaced = true;
    }

    /// Act like a version from before Main Machines confirmed their copies: say nothing of
    /// `serverTime`, `asOf` and `askedAt`, and do not know `boards.confirmCopy`.
    pub fn forget_times_of_copies(&self) {
        self.state().knows_no_times = true;
    }

    /// Act as if all Main Machines were from before that. They ignore `serverTime`, so it is the
    /// same as if they did not get it.
    pub fn have_old_main_machines(&self) {
        self.state().hides_time = true;
    }

    /// Act as if all copies that are replaced by now had been for as long as they are kept.
    pub fn let_replaced_copies_expire(&self) {
        for board in &mut self.state().boards {
            for at in board.replaced.values_mut() {
                *at -= REPLACED_FOR;
            }
        }
    }

    /// The slugs of the Shared Boards, in the order in which they were shared.
    pub fn boards(&self) -> Vec<String> {
        let state = self.state();
        state.boards.iter().map(|b| b.slug.clone()).collect()
    }

    /// What the Hub was told about a Shared Board: its id, its name and its first commit.
    pub fn board(&self, slug: &str) -> [String; 3] {
        self.with_board(slug, |board| {
            [&board.id, &board.name, &board.root_commit].map(String::clone)
        })
    }

    /// Have the Hub list a Shared Board under another slug from now on.
    pub fn set_slug(&self, before: &str, after: &str) {
        self.with_board(before, |board| board.slug = after.to_string());
    }

    /// Act as if another Machine had just opened the board, or closed it for long.
    pub fn watch(&self, slug: &str, is_open: bool) {
        let mut state = self.state();
        let index = state.boards.iter().position(|board| board.slug == slug);
        let index = index.expect("a shared board");
        if is_open {
            state.wanted(index);
        } else {
            state.boards[index].asked_at = None;
        }
    }

    /// The copies that the Hub got of a board, oldest first. A real one only offers the last.
    pub fn copies(&self, slug: &str) -> Vec<Copy> {
        self.with_board(slug, |board| board.copies.clone())
    }

    /// Have the Hub offer this from now on, as if the Main Machine had said so.
    pub fn offer(&self, slug: &str, copy: Copy) {
        self.with_board(slug, |board| board.copies.push(copy));
    }

    /// Have the Hub send this in place of the file with this SHA-256.
    pub fn replace_file(&self, slug: &str, sha256: &str, contents: &[u8]) {
        self.with_board(slug, |board| {
            let file = File {
                size: contents.len(),
                chunk_size: contents.len(),
                chunks: vec![Some(contents.to_vec())],
            };
            board.files.insert(sha256.to_string(), file);
        });
    }

    /// The names of the machines that have joined a board, in that order.
    pub fn joined(&self, slug: &str) -> Vec<String> {
        let ids = self.with_board(slug, |board| board.joined.clone());
        let state = self.state();
        let name = |id: &String| state.machines.iter().find(|machine| machine.id == *id);
        let machines = ids.iter().filter_map(name);
        machines.map(|machine| machine.name.clone()).collect()
    }

    /// The file with this SHA-256.
    pub fn file(&self, slug: &str, sha256: &str) -> Vec<u8> {
        self.with_board(slug, |board| {
            let file = board.files.get(sha256).expect("a file");
            file.contents().expect("a complete file")
        })
    }

    fn with_board<T>(&self, slug: &str, look: impl FnOnce(&mut Board) -> T) -> T {
        let mut state = self.state();
        let board = state.boards.iter_mut().find(|board| board.slug == slug);
        look(board.expect("a shared board"))
    }

    /// The id of the machine with this name.
    pub fn machine_id(&self, name: &str) -> String {
        let state = self.state();
        let machine = state.machines.iter().find(|machine| machine.name == name);
        machine.expect("a machine").id.clone()
    }

    /// Give each of two machines the name of the other, as somebody could who controls the Hub.
    pub fn swap_names(&self, one: &str, other: &str) {
        for machine in &mut self.state().machines {
            let name = match &*machine.name {
                name if name == one => other,
                name if name == other => one,
                _ => continue,
            };
            machine.name = name.to_string();
        }
    }

    /// Have a machine join a board, as if it had asked for that. Returns the id of the board.
    pub fn join(&self, slug: &str, name: &str) -> String {
        let machine = self.machine_id(name);
        self.with_board(slug, |board| {
            board.joined.push(machine);
            board.id.clone()
        })
    }

    /// Have a machine leave a board. Its messages about it are void then.
    pub fn leave(&self, slug: &str, name: &str) {
        let machine = self.machine_id(name);
        let id = self.with_board(slug, |board| {
            board.joined.retain(|joined| *joined != machine);
            board.id.clone()
        });
        let is_void = |it: &Message| it.board == id && (it.from == machine || it.to == machine);
        self.state().messages.retain(|it| !is_void(it));
    }

    /// Have the Hub lose a board and all that it has of it, as when its data was cleared.
    pub fn forget_board(&self, slug: &str) {
        let mut state = self.state();
        if let Some(index) = state.boards.iter().position(|board| board.slug == slug) {
            let id = state.boards.remove(index).id;
            state.messages.retain(|it| it.board != id);
        }
    }

    /// All messages that the Hub has got, in this order, also those that are done with.
    pub fn messages(&self) -> Vec<Message> {
        self.state().messages.clone()
    }

    /// What was said about the agent of the item `key` so far, one message after the other:
    /// `[status, steps, check]`, with `null` for what a message does not have.
    pub fn told_about(&self, key: &str) -> Vec<Value> {
        let messages = self.messages().into_iter();
        let agents = messages.filter(|message| message.kind == "agent");
        let payloads = agents.map(|message| message.contents());
        payloads
            .filter(|payload| payload["key"] == key)
            .map(|payload| json!([payload["status"], payload["steps"], payload["check"]]))
            .collect()
    }

    /// Give the Hub a message as nobody could send it, and tell the machine that it is for.
    pub fn put_message(&self, message: Message) {
        self.state().put_message(message);
    }

    /// Check a message about changes that a test has written itself, as the Hub checks one that a
    /// machine sends. A kind that [`Self::leave_unchecked`] has is taken whatever it says.
    pub fn check_change(&self, message: &Message) -> Result<(), String> {
        let state = self.state();
        if !changes::is_about_change(&message.kind) || state.unchecked.contains(&message.kind) {
            return Ok(());
        }
        let is_main = (state.boards.iter())
            .find(|board| board.id == message.board)
            .is_some_and(|board| board.main == message.from);
        state.check_change(message, is_main)
    }

    /// Do something to the messages that a Hub must not do.
    pub fn change_messages(&self, change: impl FnMut(&mut Message)) {
        self.state().messages.iter_mut().for_each(change);
    }

    /// Have messages of this kind arrive later than those that were written after them, until
    /// [`Self::deliver`].
    pub fn hold_back(&self, kind: &str) {
        self.state().held_back.push(kind.to_string());
    }

    /// Hand over what was held back.
    pub fn deliver(&self, kind: &str) {
        let mut state = self.state();
        state.held_back.retain(|held| held != kind);
        state.send(&json!({ "type": "message" }), |_| true);
    }

    /// Take messages about changes of this kind whatever they say, as a real Hub does: for what only
    /// a later version would send, or one with a mistake.
    pub fn leave_unchecked(&self, kind: &str) {
        self.state().unchecked.push(kind.to_string());
    }

    /// Have the file with this SHA-256 be something else, or gone.
    pub fn set_file(&self, slug: &str, sha256: &str, contents: Option<&[u8]>) {
        self.with_board(slug, |board| match contents {
            Some(contents) => {
                let file = File {
                    size: contents.len(),
                    chunk_size: contents.len(),
                    chunks: vec![Some(contents.to_vec())],
                };
                board.files.insert(sha256.to_string(), file);
            }
            None => {
                board.files.remove(sha256);
            }
        });
    }

    /// Have each request for `procedure` be on its way for so long, one that [`Self::hold`] has
    /// kept once it goes on. Others do not wait for it.
    pub fn set_slow(&self, procedure: &str, by: Duration) {
        self.state().slow.insert(procedure.to_string(), by);
    }

    /// Have each request for `procedure` wait for [`Self::let_through`]. So a test can do
    /// something while one is on its way, no matter how long that takes. It counts as called
    /// only when it goes on.
    pub fn hold(&self, procedure: &str) {
        let mut state = self.state();
        state.holds += 1;
        let number = state.holds;
        // Whatever waits already goes on waiting.
        state.held.entry(procedure.to_string()).or_insert(Held {
            number,
            waiting: 0,
            let_through: 0,
        });
    }

    /// Whether a request for `procedure` waits. That can also be one whose sender has given up.
    pub fn holds(&self, procedure: &str) -> bool {
        let state = self.state();
        let held = state.held.get(procedure);
        held.is_some_and(|held| held.waiting > held.let_through)
    }

    /// Let one request go on, the one that waits or the next one.
    pub fn let_through(&self, procedure: &str) {
        let mut state = self.state();
        let held = state.held.get_mut(procedure).expect("`hold` comes first");
        held.let_through += 1;
    }

    /// Let all of them go on, and those that come later too.
    pub fn stop_holding(&self, procedure: &str) {
        self.state().held.remove(procedure);
    }

    /// Fail like this whenever somebody wants the event stream, and nothing else.
    pub fn fail_streams(&self, fault: Option<Fault>) {
        self.state().stream_fault = fault;
    }

    /// End all event streams, as before a restart.
    pub fn end_streams(&self) {
        self.state().end_streams(RETURN, |_| true);
    }

    /// Close all event streams without a word, as in a crash.
    pub fn close_streams(&self) {
        self.state().streams.clear();
    }

    /// Send this event to all machines that are connected.
    pub fn send(&self, event: &Value) {
        self.state().send(event, |_| true);
    }

    /// How many event streams are open, as far as this side knows.
    pub fn streams(&self) -> usize {
        self.state().streams.len()
    }

    /// Do what the next request for `procedure` asks for, and have its answer get lost.
    pub fn lose_answer(&self, procedure: &str) {
        self.state().lost = Some(procedure.to_string());
    }

    /// Have the clock of the Hub be that far ahead of the real time.
    pub fn set_clock_ahead(&self, by: SignedDuration) {
        self.state().clock_ahead = by;
    }

    /// Answer like an older version, which does not say who has an event stream.
    pub fn hide_live(&self, hides: bool) {
        self.state().hides_live = hides;
    }

    /// Say that this machine has an event stream although nothing listens there, or stop that.
    pub fn pretend_live(&self, name: &str, is_live: bool) {
        let id = self.machine_id(name);
        let mut state = self.state();
        state.live.retain(|live| *live != id);
        if is_live {
            state.live.push(id);
        }
    }

    /// Act as if this machine had last been heard from so long ago.
    pub fn last_seen(&self, name: &str, ago: SignedDuration) {
        let mut state = self.state();
        let at = state.now() - ago;
        let machine = state.machines.iter().position(|other| other.name == name);
        state.seen(machine.expect("a machine"), at);
    }

    /// When the Hub last heard from this machine, as it wrote it down.
    pub fn last_seen_at(&self, name: &str) -> Option<Timestamp> {
        let state = self.state();
        let machine = state.machines.iter().find(|other| other.name == name);
        machine.expect("a machine").last_seen_at
    }

    /// Act as if this machine had just called so many times.
    pub fn has_called(&self, name: &str, times: usize) {
        let mut state = self.state();
        let machine = state.machines.iter_mut().find(|other| other.name == name);
        machine.expect("a machine").calls = vec![Instant::now(); times];
    }

    /// The names of the machines, in the order in which they were registered.
    pub fn machines(&self) -> Vec<String> {
        let state = self.state();
        state.machines.iter().map(|m| m.name.clone()).collect()
    }

    /// The procedures that were called, whatever became of it, such as `machines.list`.
    pub fn requests(&self) -> Vec<String> {
        self.state().requests.clone()
    }

    /// When this procedure was called.
    pub fn times(&self, procedure: &str) -> Vec<Instant> {
        let state = self.state();
        let all = state.requests.iter().zip(&state.asked_at);
        let meant = all.filter(|(name, _)| *name == procedure);
        meant.map(|(_, at)| *at).collect()
    }
}

impl Drop for TestHub {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.lock() {
            state.is_closing = true;
            state.silent.clear();
            state.streams.clear();
        }
        // It only looks at that with the next connection.
        let _ = TcpStream::connect(self.address);
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }
}

/// A connection code with this in it.
pub fn code(contents: &Value) -> String {
    format!("hsc1.{}", URL_SAFE_NO_PAD.encode(contents.to_string()))
}

/// What is in a connection code.
pub fn contents(code: &str) -> Value {
    let encoded = code.trim().strip_prefix("hsc1.").expect("a code");
    let json = URL_SAFE_NO_PAD.decode(encoded).expect("base64url");
    serde_json::from_slice(&json).expect("json")
}

struct Request {
    method: String,
    /// Without the part that all procedures have in common.
    procedure: String,
    query: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Request {
    fn header(&self, name: &str) -> &str {
        let header = self.headers.iter().find(|(other, _)| other == name);
        header.map_or("", |(_, value)| value)
    }

    fn input(&self) -> Option<Value> {
        let text = match self.method.as_str() {
            "GET" => decode(self.query.strip_prefix("input=")?),
            "POST" if self.header("content-type").starts_with("application/json") => {
                self.body.clone()
            }
            _ => return None,
        };
        serde_json::from_str(&text).ok()
    }
}

/// An answer that is not `OK`.
struct Refusal(u16, &'static str, Value);

fn serve(state: &Mutex<State>, mut stream: TcpStream) -> std::io::Result<()> {
    let request = read(&stream)?;
    let mut shared = state.lock().expect("the state");
    let mut held_by = None;
    while let Some(held) = shared.held.get_mut(&request.procedure) {
        if held_by.is_none() {
            held.waiting += 1;
        }
        if *held_by.get_or_insert(held.number) != held.number {
            // That hold is over, and this one is for those that come later.
            break;
        }
        if held.let_through > 0 {
            held.let_through -= 1;
            held.waiting -= 1;
            break;
        }
        drop(shared);
        thread::sleep(Duration::from_millis(5));
        shared = state.lock().expect("the state");
        if shared.is_closing {
            return Ok(());
        }
    }
    if let Some(slow) = shared.slow.get(&request.procedure).copied() {
        drop(shared);
        thread::sleep(slow);
        shared = state.lock().expect("the state");
    }
    shared.requests.push(request.procedure.clone());
    shared.asked_at.push(Instant::now());
    let later = match shared.later.get_mut(&request.procedure) {
        Some((0, fault)) => Some(fault.clone()),
        Some((count, _)) => {
            *count -= 1;
            None
        }
        None => None,
    };
    match &mut shared.cut {
        Some((0, is_done)) => {
            if std::mem::take(is_done) {
                let _ = answer(&mut shared, &request);
            }
            // Unlike after an error that is temporary, nobody asks again soon. It is a known
            // error, so the connection is not taken for a wrong address and stops for good.
            let text = refused("MACHINE_NAME_TAKEN", "no", &Value::Null);
            return write!(
                stream,
                "HTTP/1.1 409 Conflict\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                text.len()
            );
        }
        Some((count, _)) => *count -= 1,
        None => {}
    }
    // What was asked for one by one comes first, and what is for all requests last.
    let mut fault = shared.faults.pop_front().or(later);
    fault = fault.or_else(|| shared.fault.clone());
    if request.procedure == STREAM {
        fault = fault.or_else(|| shared.stream_fault.clone());
        let refused = match &fault {
            None => listener(&shared, &request).map_err(|Refusal(status, code, _)| (status, code)),
            Some(Fault::Error { code, status, .. }) => Err((*status, code.as_str())),
            Some(Fault::Message(_)) => Err((400, "BAD_REQUEST")),
            Some(Fault::Text(..) | Fault::Silence | Fault::Disconnect) => Ok(0),
        };
        match (refused, &fault) {
            (Err((status, code)), _) => return refuse_stream(stream, status, code),
            (Ok(caller), None) => {
                let number = open_stream(&mut shared, caller, stream)?;
                drop(shared);
                keep_awake(state, number);
                return Ok(());
            }
            _ => {}
        }
    }
    let (status, body) = match fault {
        Some(Fault::Silence) => {
            shared.silent.push(stream);
            return Ok(());
        }
        Some(Fault::Disconnect) => return Ok(()),
        Some(Fault::Text(status, text)) => (status, text.to_string()),
        Some(Fault::Message(text)) => (400, refused("BAD_REQUEST", &text, &Value::Null)),
        Some(Fault::Error { code, status, data }) => (status, refused(&code, "no", &data)),
        None => match answer(&mut shared, &request) {
            Ok(Value::Null) if request.procedure != "boards.getCopy" => {
                (200, json!({"code": "OK", "message": "ok"}).to_string())
            }
            Ok(data) => (
                200,
                json!({"code": "OK", "message": "ok", "data": data}).to_string(),
            ),
            Err(Refusal(status, code, data)) => (status, refused(code, "no", &data)),
        },
    };
    if shared
        .lost
        .take_if(|lost| *lost == request.procedure)
        .is_some()
    {
        return Ok(());
    }
    drop(shared);
    write!(
        stream,
        "HTTP/1.1 {status} Status\r\ncontent-type: application/json\r\n\
         content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn chunk(connection: &mut TcpStream, text: &str) -> std::io::Result<()> {
    write!(connection, "{:x}\r\n{text}\r\n", text.len())
}

/// Also for a stream that is refused: the error is in the stream, not in the status.
fn begin_stream(connection: &mut TcpStream) -> std::io::Result<()> {
    write!(
        connection,
        "HTTP/1.1 200 Status\r\ncontent-type: text/event-stream\r\n\
         transfer-encoding: chunked\r\n\r\n"
    )?;
    chunk(connection, "event: connected\ndata: {}\n\n\n")
}

/// The last event of a stream that the Hub ends, as before a restart.
const RETURN: &str = "event: return\ndata: \n\n\n";

/// The last event of a stream that ends with an error. What only the protocol knows, such as
/// `MACHINE_REVOKED`, is the `appCode`; the `code` is the general one that belongs to it.
fn stream_error(code: &str, status: u16) -> String {
    let general = match (status, code) {
        (_, "MACHINE_REVOKED") => "UNAUTHORIZED",
        (_, "PROTOCOL_UNSUPPORTED") => "BAD_REQUEST",
        _ => code,
    };
    let mut data = json!({ "code": general, "httpStatus": status, "path": STREAM });
    if general != code {
        data["appCode"] = json!(code);
    }
    let error = json!({ "json": { "message": "no", "code": -32001, "data": data } });
    format!("event: serialized-error\ndata: {error}\n\n\n")
}

fn refuse_stream(mut connection: TcpStream, status: u16, code: &str) -> std::io::Result<()> {
    begin_stream(&mut connection)?;
    chunk(&mut connection, &stream_error(code, status))?;
    chunk(&mut connection, "")
}

/// Returns the number of the stream.
fn open_stream(
    state: &mut State,
    caller: usize,
    mut connection: TcpStream,
) -> std::io::Result<usize> {
    begin_stream(&mut connection)?;
    chunk(
        &mut connection,
        "data: {\"json\":{\"type\":\"hello\"}}\n\n\n",
    )?;
    state.opened += 1;
    let machine_id = state.machines[caller].id.clone();
    state.streams.push(EventStream {
        number: state.opened,
        machine_id,
        connection,
    });
    Ok(state.opened)
}

/// Send a ping now and then, for as long as the stream is open.
fn keep_awake(state: &Mutex<State>, number: usize) {
    loop {
        thread::sleep(PING_EVERY);
        let mut state = state.lock().expect("the state");
        let is_open = |state: &State| state.streams.iter().any(|open| open.number == number);
        if !is_open(&state) {
            return;
        }
        let ping = "data: {\"json\":{\"type\":\"ping\"}}\n\n\n";
        state
            .streams
            .retain_mut(|open| open.number != number || chunk(&mut open.connection, ping).is_ok());
    }
}

fn refused(code: &str, message: &str, data: &Value) -> String {
    json!({"code": code, "message": message, "data": data}).to_string()
}

fn read(stream: &TcpStream) -> std::io::Result<Request> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace().map(str::to_string);
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let mut request = Request {
        method,
        procedure: path
            .replace("/api/v1/std/", "")
            .replace("/api/v1/trpc/", ""),
        query: query.to_string(),
        headers: Vec::new(),
        body: String::new(),
    };
    loop {
        line.clear();
        reader.read_line(&mut line)?;
        let Some((name, value)) = line.split_once(':') else {
            break;
        };
        let header = (name.to_ascii_lowercase(), value.trim().to_string());
        request.headers.push(header);
    }
    let length = request.header("content-length").parse().unwrap_or(0);
    reader.take(length).read_to_string(&mut request.body)?;
    Ok(request)
}

/// Undo the encoding of a query.
fn decode(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(match byte {
            b'%' => {
                let digits: String = rest.by_ref().take(2).map(char::from).collect();
                u8::from_str_radix(&digits, 16).expect("two digits")
            }
            b'+' => b' ',
            byte => byte,
        });
    }
    String::from_utf8(bytes).expect("utf-8")
}

/// The machine that sends a request. It is only known by its token.
fn caller(state: &State, request: &Request) -> Result<usize, Refusal> {
    if request.header("x-hub-protocol") != PROTOCOL {
        let supported = json!({"min":1,"max":1});
        return Err(Refusal(400, "PROTOCOL_UNSUPPORTED", supported));
    }
    let token = request.header("authorization").strip_prefix("Bearer ");
    let token = token.filter(|token| token.starts_with("hub_"));
    let token = token.ok_or(Refusal(401, "UNAUTHORIZED", Value::Null))?;
    let caller = state.machines.iter().position(|m| m.token == token);
    caller.ok_or(Refusal(401, "MACHINE_REVOKED", Value::Null))
}

/// The machine that wants the event stream. That does not count as being heard from.
fn listener(state: &State, request: &Request) -> Result<usize, Refusal> {
    let caller = caller(state, request)?;
    let id = &state.machines[caller].id;
    let open = state.streams.iter().filter(|open| open.machine_id == *id);
    if open.count() >= STREAMS_AT_ONCE {
        return Err(Refusal(429, "TOO_MANY_REQUESTS", Value::Null));
    }
    Ok(caller)
}

/// Do what a request asks for.
fn answer(state: &mut State, request: &Request) -> Result<Value, Refusal> {
    if request.body.len() > LARGEST_REQUEST {
        return Err(Refusal(413, "PAYLOAD_TOO_LARGE", Value::Null));
    }
    let caller = caller(state, request)?;
    // With smaller chunks than the real ones, a file takes far more calls than it really would.
    if state.chunk_size.is_none() {
        let calls = &mut state.machines[caller].calls;
        calls.retain(|at| at.elapsed() < Duration::from_secs(60));
        if calls.len() >= CALLS_A_MINUTE {
            return Err(Refusal(429, "TOO_MANY_REQUESTS", Value::Null));
        }
        calls.push(Instant::now());
    }
    let now = state.now();
    state.seen(caller, now);
    for board in &mut state.boards {
        board.forget_replaced(now, REPLACED_FOR);
    }
    let input = request
        .input()
        .ok_or(Refusal(400, "BAD_REQUEST", Value::Null))?;
    let text = |name: &str| match input[name].as_str() {
        Some(text) => Ok(text.to_string()),
        None => Err(Refusal(400, "BAD_REQUEST", Value::Null)),
    };
    let is_first = state.machines[caller].is_first;
    match (request.method.as_str(), request.procedure.as_str()) {
        ("POST", "machines.checkIn") => {
            let [platform, version] = [text("platform")?, text("programVersion")?];
            if [&platform, &version]
                .iter()
                .any(|it| it.chars().count() > 64)
            {
                return Err(Refusal(400, "BAD_REQUEST", Value::Null));
            }
            let machine = &mut state.machines[caller];
            machine.platform = Some(platform);
            machine.program_version = Some(version);
            let mut answer = json!({
                "machineId": machine.id,
                "name": machine.name,
                "canInvite": is_first,
                "serverTime": now.to_string(),
            });
            if !state.deletes_replaced {
                answer["replacedCopySeconds"] = json!(REPLACED_FOR.as_secs());
            }
            Ok(answer)
        }
        ("GET", "machines.list") => {
            let machines = state.machines.iter().map(|machine| {
                let online = |at| now.duration_since(at) <= ONLINE_FOR;
                let mut streams = state.streams.iter();
                let mut data = json!({
                    "id": machine.id,
                    "name": machine.name,
                    "platform": machine.platform,
                    "programVersion": machine.program_version,
                    "lastSeenAt": machine.last_seen_at.map(|at| at.to_string()),
                    "online": machine.last_seen_at.is_some_and(online),
                    "live": streams.any(|open| open.machine_id == machine.id)
                        || state.live.contains(&machine.id),
                    "boardIds": boards_of(&state.boards, &machine.id),
                });
                if state.hides_live {
                    data.as_object_mut().expect("an object").remove("live");
                }
                data
            });
            Ok(machines.collect())
        }
        ("POST", "machines.invite" | "machines.revoke") if !is_first => {
            Err(Refusal(403, "NOT_FIRST_MACHINE", Value::Null))
        }
        ("POST", "machines.invite") => {
            let name = text("name")?;
            let is_allowed = |it: u8| it.is_ascii_lowercase() || it.is_ascii_digit() || it == b'-';
            if !(1..=32).contains(&name.len()) || !name.bytes().all(is_allowed) {
                return Err(Refusal(400, "BAD_REQUEST", Value::Null));
            }
            if state.machines.iter().any(|machine| machine.name == name) {
                return Err(Refusal(409, "MACHINE_NAME_TAKEN", Value::Null));
            }
            let machine = state.register(&name, false);
            Ok(json!({ "machineId": machine.id, "token": machine.token }))
        }
        ("POST", "machines.revoke") => {
            let id = text("machineId")?;
            if state.machines[caller].id == id {
                return Err(Refusal(400, "BAD_REQUEST", Value::Null));
            }
            state.revoke(|machine| machine.id == id);
            if !state.revoked.contains(&id) {
                return Err(Refusal(404, "NOT_FOUND", Value::Null));
            }
            Ok(Value::Null)
        }
        // What is a query there is not a mutation, and the other way round.
        (method, procedure)
            if (procedure.starts_with("boards.") || procedure.starts_with("blobs."))
                && (method == "GET")
                    != ["boards.list", "boards.getCopy", "blobs.get"].contains(&procedure) =>
        {
            Err(Refusal(405, "METHOD_NOT_SUPPORTED", Value::Null))
        }
        (_, procedure) if procedure.starts_with("boards.") => {
            let caller = state.machines[caller].id.clone();
            answer_about_boards(state, request, &input, &caller)
        }
        (_, procedure) if procedure.starts_with("messages.") => {
            let caller = state.machines[caller].id.clone();
            answer_about_messages(state, request, &input, &caller)
        }
        (_, procedure) if procedure.starts_with("blobs.") => {
            let caller = state.machines[caller].id.clone();
            answer_about_files(state, request, &input, &caller)
        }
        _ => Err(Refusal(404, "NOT_FOUND", Value::Null)),
    }
}

/// The ids of the boards that a Machine takes part in.
fn boards_of(boards: &[Board], machine: &str) -> Vec<String> {
    let takes_part = |board: &&Board| {
        board.main == machine || board.joined.iter().any(|joined| joined == machine)
    };
    let boards = boards.iter().filter(takes_part);
    boards.map(|board| board.id.clone()).collect()
}

/// The `asOf` that a Main Machine sends, if there is one. The time of the Hub is `now`.
fn as_of(input: &Value, now: Timestamp) -> Result<Option<Timestamp>, Refusal> {
    let bad = || Refusal(400, "BAD_REQUEST", Value::Null);
    let Some(text) = input.get("asOf") else {
        return Ok(None);
    };
    let at: Timestamp = text
        .as_str()
        .and_then(|it| it.parse().ok())
        .ok_or_else(bad)?;
    if at > now {
        return Err(bad());
    }
    Ok(Some(at))
}

fn answer_about_boards(
    state: &mut State,
    request: &Request,
    input: &Value,
    caller: &str,
) -> Result<Value, Refusal> {
    let bad = || Refusal(400, "BAD_REQUEST", Value::Null);
    let text = |name: &str| input[name].as_str().map(str::to_string).ok_or_else(bad);
    let now = state.now();
    let is_first = state.machines.iter().any(|m| m.is_first && m.id == caller);
    if request.procedure == "boards.list" {
        let boards = state.boards.iter().map(|board| {
            let mut data = json!({
                "boardId": board.id,
                "slug": board.slug,
                "name": board.name,
                "rootCommit": board.root_commit,
                "mainMachineId": board.main,
                "machineIds": board.joined,
                "copyWanted": board.is_wanted(now),
            });
            if !state.knows_no_times && !state.hides_time {
                data["serverTime"] = json!(now.to_string());
            }
            data
        });
        return Ok(boards.collect());
    }
    if request.procedure == "boards.confirmCopy" && state.knows_no_times {
        return Err(Refusal(404, "NOT_FOUND", Value::Null));
    }
    if request.procedure == "boards.share" {
        let [slug, name, root_commit] = [text("slug")?, text("name")?, text("rootCommit")?];
        let is_commit = [40, 64].contains(&root_commit.len())
            && root_commit
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        let is_short = |text: &str| (1..=255).contains(&text.encode_utf16().count());
        if !is_commit || !is_short(&slug) || !is_short(&name) {
            return Err(bad());
        }
        let known = state.boards.iter().position(|board| board.slug == slug);
        let index = match known {
            Some(index) if state.boards[index].main != caller => {
                return Err(Refusal(409, "ALREADY_SHARED", Value::Null));
            }
            Some(index) => index,
            None => {
                state.shared += 1;
                state.boards.push(Board {
                    id: format!("b_{}", state.shared),
                    slug,
                    name: String::new(),
                    root_commit: String::new(),
                    main: caller.to_string(),
                    joined: Vec::new(),
                    asked_at: None,
                    copies: Vec::new(),
                    files: BTreeMap::new(),
                    replaced: BTreeMap::new(),
                });
                state.boards.len() - 1
            }
        };
        let board = &mut state.boards[index];
        (board.name, board.root_commit) = (name, root_commit);
        return Ok(json!({ "boardId": board.id }));
    }

    let id = text("boardId")?;
    let index = state.boards.iter().position(|board| board.id == id);
    let refused = |status, code| Err(Refusal(status, code, Value::Null));
    match (request.procedure.as_str(), index) {
        // What is over already is no error.
        ("boards.unshare" | "boards.leave", None) => return Ok(Value::Null),
        ("boards.join", None) => return refused(404, "NOT_FOUND"),
        (_, None) => return refused(403, "NOT_JOINED"),
        (_, Some(_)) => {}
    }
    let index = index.expect("a board");
    let board = &mut state.boards[index];
    let is_main = board.main == caller;
    match request.procedure.as_str() {
        "boards.unshare" if is_main || is_first => {
            state.boards.remove(index);
            state.messages.retain(|message| message.board != id);
            Ok(Value::Null)
        }
        "boards.unshare" => refused(403, "NOT_MAIN_MACHINE"),
        "boards.join" | "boards.leave" if is_main => Err(bad()),
        "boards.join" => {
            if !board.joined.iter().any(|joined| joined == caller) {
                board.joined.push(caller.to_string());
            }
            Ok(Value::Null)
        }
        "boards.leave" => {
            board.joined.retain(|joined| joined != caller);
            let is_void = |it: &Message| it.board == id && (it.from == caller || it.to == caller);
            state.messages.retain(|it| !is_void(it));
            Ok(Value::Null)
        }
        "boards.getCopy" => {
            if !board.joined.iter().any(|joined| joined == caller) {
                return refused(403, "NOT_JOINED");
            }
            state.wanted(index);
            let board = &state.boards[index];
            let copy = board.copies.last().map(|copy| {
                let mut data = json!({
                    "file": copy.file,
                    "size": board.files[&copy.file].size,
                    "payload": copy.payload,
                    "signature": copy.signature,
                });
                if !state.knows_no_times {
                    data["asOf"] = json!(copy.known_as_of(now).map(|at| at.to_string()));
                    data["askedAt"] = json!(now.to_string());
                }
                data
            });
            Ok(copy.unwrap_or(Value::Null))
        }
        "boards.confirmCopy" if !is_main => refused(403, "NOT_MAIN_MACHINE"),
        "boards.confirmCopy" => {
            let file = text("file")?;
            let as_of = as_of(input, now)?.ok_or_else(bad)?;
            match board.copies.last_mut() {
                Some(copy) if copy.file == file => {
                    // One that comes late has no effect.
                    copy.as_of = copy.known_as_of(now).max(Some(as_of));
                    Ok(Value::Null)
                }
                _ => refused(409, "NOT_CURRENT_COPY"),
            }
        }
        "boards.setCopy" if !is_main => refused(403, "NOT_MAIN_MACHINE"),
        "boards.setCopy" => {
            if std::mem::take(&mut state.cleans_up) {
                board.files.clear();
                board.replaced.clear();
            }
            let as_of = match state.knows_no_times {
                true => None,
                false => as_of(input, now)?,
            };
            let copy = Copy {
                at: now,
                as_of,
                file: text("file")?,
                payload: text("payload")?,
                signature: text("signature")?,
            };
            let is_valid =
                |text: &str, longest| (1..=longest).contains(&text.len()) && !text.contains('\0');
            if !is_valid(&copy.payload, LARGEST_PAYLOAD)
                || !is_valid(&copy.signature, LONGEST_SIGNATURE)
            {
                return Err(bad());
            }
            let file = board.files.get(&copy.file);
            if file.is_none_or(|file| !file.missing().is_empty()) {
                return refused(412, "FILE_INCOMPLETE");
            }
            let last = board.copies.last();
            if let Some(last) = last.filter(|last| {
                let known = last.known_as_of(now);
                copy.as_of.is_some() && copy.as_of < known
            }) {
                // It was sent again, or it is late and would bring back what is over.
                return match last.file == copy.file {
                    true => Ok(Value::Null),
                    false => refused(409, "NOT_CURRENT_COPY"),
                };
            }
            // What was said about the ones before stays for the tests.
            let before = board.copies.last().map(|copy| copy.file.clone());
            if let Some(before) = before.filter(|before| *before != copy.file) {
                board.replaced.insert(before, now);
            }
            // The same content is in use again.
            board.replaced.remove(&copy.file);
            if state.deletes_replaced {
                board.forget_replaced(now, SignedDuration::ZERO);
            }
            board.copies.push(copy);
            let event = json!({ "type": "copy", "boardId": board.id });
            let joined = board.joined.clone();
            state.send(&event, |to| joined.iter().any(|joined| joined == to));
            Ok(Value::Null)
        }
        _ => refused(404, "NOT_FOUND"),
    }
}

fn answer_about_messages(
    state: &mut State,
    request: &Request,
    input: &Value,
    caller: &str,
) -> Result<Value, Refusal> {
    let refused = |status, code| Err(Refusal(status, code, Value::Null));
    let bad = || Refusal(400, "BAD_REQUEST", Value::Null);
    let text = |name: &str| input[name].as_str().map(str::to_string).ok_or_else(bad);
    match (request.method.as_str(), request.procedure.as_str()) {
        ("POST", "messages.send") => {
            let message = Message {
                seq: 0,
                id: text("id")?,
                board: text("boardId")?,
                from: caller.to_string(),
                to: text("to")?,
                kind: text("kind")?,
                sent_at: text("sentAt")?,
                file: match input.get("file") {
                    Some(Value::Null) => None,
                    _ => Some(text("file")?),
                },
                payload: text("payload")?,
                signature: text("signature")?,
                is_taken: false,
                is_done: false,
                is_withdrawn: false,
            };
            state.send_message(message)
        }
        ("GET", "messages.pending") => {
            let limit = input["limit"]
                .as_u64()
                .and_then(|it| usize::try_from(it).ok());
            let limit = limit.filter(|limit| (1..=MESSAGES_AT_ONCE).contains(limit));
            let limit = limit.ok_or_else(bad)?;
            let held_back = &state.held_back;
            let waits = |it: &&mut Message| {
                it.to == caller && !it.is_done && !it.is_withdrawn && !held_back.contains(&it.kind)
            };
            let messages = state.messages.iter_mut().filter(waits).take(limit);
            let messages = messages.map(|message| {
                message.is_taken = true;
                json!({
                    "seq": message.seq,
                    "id": message.id,
                    "boardId": message.board,
                    "from": message.from,
                    "kind": message.kind,
                    "sentAt": message.sent_at,
                    "file": message.file,
                    "payload": message.payload,
                    "signature": message.signature,
                })
            });
            Ok(messages.collect())
        }
        ("POST", "messages.ack") => {
            let ids = input["ids"].as_array().ok_or_else(bad)?;
            if ids.len() > MESSAGES_AT_ONCE {
                return Err(bad());
            }
            for message in &mut state.messages {
                let is_meant = ids.iter().any(|id| *id == message.id);
                message.is_done |= is_meant && message.to == caller && message.is_taken;
            }
            state.remove_files();
            Ok(Value::Null)
        }
        ("POST", "messages.withdraw") => {
            let id = text("id")?;
            let mut messages = state.messages.iter_mut();
            let message = messages.find(|it| it.id == id && it.from == caller);
            let message = message.ok_or(Refusal(404, "NOT_FOUND", Value::Null))?;
            message.is_withdrawn |= !message.is_taken;
            Ok(json!({ "withdrawn": message.is_withdrawn }))
        }
        _ => refused(404, "NOT_FOUND"),
    }
}

impl State {
    /// Remove the files of messages that are done with. A real Hub may keep them for a day.
    fn remove_files(&mut self) {
        for board in &mut self.boards {
            let of_board = |it: &&Message| it.board == board.id;
            let (done, others): (Vec<_>, Vec<_>) = (self.messages.iter())
                .filter(of_board)
                .partition(|message| message.is_done || message.is_withdrawn);
            board.files.retain(|name, _| {
                let is_of = |it: &&Message| it.file.as_ref() == Some(name);
                !done.iter().any(is_of) || others.iter().any(is_of)
            });
        }
    }

    fn send_message(&mut self, message: Message) -> Result<Value, Refusal> {
        let refused = |status, code| Err(Refusal(status, code, Value::Null));
        let is_uuid = message.id.len() == 36
            && message.id.char_indices().all(|(index, it)| match index {
                8 | 13 | 18 | 23 => it == '-',
                _ => it.is_ascii_hexdigit(),
            });
        let is_kind = (1..=64).contains(&message.kind.len())
            && (message.kind.chars())
                .all(|it| it.is_ascii_lowercase() || it.is_ascii_digit() || it == '_');
        if !is_uuid
            || !is_kind
            || message.sent_at.len() > 64
            || message.payload.len() > LARGEST_PAYLOAD
        {
            return refused(400, "BAD_REQUEST");
        }
        if let Some(known) = self.messages.iter().find(|it| it.id == message.id) {
            let same = Message {
                seq: known.seq,
                is_taken: known.is_taken,
                is_done: known.is_done,
                is_withdrawn: known.is_withdrawn,
                ..message
            };
            return match same == *known {
                true => Ok(Value::Null),
                false => refused(409, "CONFLICT"),
            };
        }
        let board = self.boards.iter().find(|board| board.id == message.board);
        let has = |board: &Board, id: &String| board.main == *id || board.joined.contains(id);
        let is_in = |it: &&Board| has(it, &message.from) && has(it, &message.to);
        let Some(board) = board.filter(is_in) else {
            return refused(403, "NOT_JOINED");
        };
        // One of the two has to be the Main Machine, and it does not write to itself.
        if (board.main == message.from) == (board.main == message.to) {
            return refused(400, "BAD_REQUEST");
        }
        if let Some(file) = &message.file {
            let file = board.files.get(file);
            if file.is_none_or(|file| !file.missing().is_empty()) {
                return refused(412, "FILE_INCOMPLETE");
            }
        }
        if !self.is_as_agreed(&message, board.main == message.from) {
            return refused(400, "NOT_AS_IN_THE_PROTOCOL");
        }
        if message.kind == "agent"
            && let Err(problem) = self.check_agent(&message)
        {
            let about = json!({ "problem": problem });
            return Err(Refusal(400, "NOT_AS_IN_THE_PROTOCOL", about));
        }
        if changes::is_about_change(&message.kind)
            && !self.unchecked.contains(&message.kind)
            && let Err(problem) = self.check_change(&message, board.main == message.from)
        {
            // Nobody else would say it: the machine only shows that the Hub has refused it.
            #[allow(clippy::disallowed_macros, reason = "only for a test that has failed")]
            {
                std::eprintln!("{} is not as in the protocol: {problem}", message.kind);
            }
            let about = json!({ "problem": problem });
            return Err(Refusal(400, "NOT_AS_IN_THE_PROTOCOL", about));
        }
        self.put_message(message);
        Ok(Value::Null)
    }

    /// Whether a message that is about showing an agent (`focus` and its answers) is as the protocol
    /// says. A real Hub does not look into the messages. Here a test notices what the other version
    /// of a computer would not understand.
    fn is_as_agreed(&self, message: &Message, is_from_main: bool) -> bool {
        let kind = &*message.kind;
        if !matches!(kind, "focus" | "focused" | "not_focused") {
            return true;
        }
        let Ok(payload) = serde_json::from_str::<Value>(&message.payload) else {
            return false;
        };
        let is_text = |name: &str| payload[name].is_string();
        // Only the Main Machine knows the Dispatch when it asks, and gets it back.
        let has_dispatch = is_from_main == (kind == "focus");
        let dispatch = &payload["dispatch"];
        let is_dispatch = if has_dispatch {
            dispatch.is_string()
        } else {
            dispatch.is_null()
        };
        if message.file.is_some() || payload["format"] != 1 || !is_text("key") || !is_dispatch {
            return false;
        }
        if kind == "focus" {
            let until = payload["expires_at"].as_str().map(str::parse::<Timestamp>);
            // The clocks are compared to within the time that a request takes.
            let longest = self.now() + SignedDuration::from_secs(32);
            return until.is_some_and(|until| until.is_ok_and(|until| until <= longest));
        }
        let asked = self.messages.iter().find(|it| payload["message"] == *it.id);
        let is_answer = asked.is_some_and(|asked| {
            let about = serde_json::from_str::<Value>(&asked.payload).unwrap_or_default();
            asked.kind == "focus"
                && (&asked.from, &asked.to) == (&message.to, &message.from)
                && ["key", "dispatch"]
                    .iter()
                    .all(|name| about[name] == payload[name])
        });
        let is_told_why = is_text("code") && is_text("reason");
        is_answer
            && match kind {
                "focused" => is_text("machine") && payload.get("code").is_none(),
                _ => is_told_why && (is_text("machine") || payload["machine"].is_null()),
            }
    }

    fn check_change(&self, message: &Message, is_main: bool) -> Result<(), String> {
        let sender = self.machines.iter().find(|it| it.id == message.from);
        let name = sender.map_or("", |sender| &sender.name);
        let sender = changes::Sender { name, is_main };
        changes::check(message, &sender, &self.messages, self.now())
    }

    /// Whether an `agent` message says what the protocol lets it say. The machine that
    /// gets it would only pass over what is wrong, and no test would notice.
    fn check_agent(&self, message: &Message) -> Result<(), &'static str> {
        let payload = message.contents();
        let fields = payload.as_object().ok_or("it is no object")?;
        let known = [
            "format", "key", "dispatch", "status", "at", "steps", "check",
        ];
        if !fields.keys().all(|name| known.contains(&&**name)) {
            return Err("the protocol has no such field");
        }
        if payload["format"] != 1 || !payload["key"].is_string() {
            return Err("it does not say which item it is about");
        }
        let status = payload["status"].as_str().unwrap_or_default();
        if !["working", "blocked", "idle", "unknown", "gone"].contains(&status) {
            return Err("the protocol has no such status");
        }
        if let Some(steps) = fields.get("steps") {
            let number = |name: &str| steps[name].as_u64();
            let total = number("total").filter(|total| (1..=99).contains(total));
            let total = total.ok_or("the number of steps is wrong")?;
            if number("done").is_none_or(|done| done > total) {
                return Err("the steps that are done are wrong");
            }
        }
        if let Some(check) = fields.get("check") {
            let is_right = match check["state"].as_str() {
                Some("running") => check.get("ahead").is_none(),
                Some("queued") => check["ahead"].as_u64().is_some_and(|ahead| ahead > 0),
                _ => false,
            };
            if !is_right {
                return Err("it does not say how the checks are");
            }
            if ["idle", "gone"].contains(&status) {
                return Err("an agent that is through waits for no checks");
            }
        }
        let time = |payload: &Value| payload["at"].as_str()?.parse::<Timestamp>().ok();
        let at = time(&payload).ok_or("it does not say when it was written")?;
        let mut earlier = self.messages.iter().filter_map(|other| {
            let other = (other.kind == "agent").then(|| other.contents())?;
            (other["dispatch"] == payload["dispatch"]).then(|| time(&other))?
        });
        match earlier.any(|earlier| earlier >= at) {
            true => Err("it is not later than the one before"),
            false => Ok(()),
        }
    }

    fn put_message(&mut self, mut message: Message) {
        self.sent += 1;
        message.seq = self.sent;
        let to = message.to.clone();
        self.messages.push(message);
        self.send(&json!({ "type": "message" }), |id| id == to);
    }
}

fn answer_about_files(
    state: &mut State,
    request: &Request,
    input: &Value,
    caller: &str,
) -> Result<Value, Refusal> {
    let bad = || Refusal(400, "BAD_REQUEST", Value::Null);
    let text = |name: &str| input[name].as_str().map(str::to_string).ok_or_else(bad);
    let number = |name: &str| {
        let number = input[name].as_u64().and_then(|it| usize::try_from(it).ok());
        number.ok_or_else(bad)
    };
    let [id, sha256] = [text("boardId")?, text("sha256")?];
    let chunk_size = state.chunk_size.unwrap_or(CHUNK);
    let board = state.boards.iter_mut().find(|board| {
        board.id == id && (board.main == caller || board.joined.iter().any(|it| it == caller))
    });
    let board = board.ok_or(Refusal(403, "NOT_JOINED", Value::Null))?;
    let is_hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    if sha256.len() != 64 || !sha256.bytes().all(is_hex) {
        return Err(bad());
    }
    if request.procedure == "blobs.begin" {
        let size = number("size")?;
        if size == 0 || size > LARGEST_FILE {
            return Err(bad());
        }
        if let Some(file) = board.files.get(&sha256)
            && file.size != size
        {
            if file.missing().is_empty() {
                return Err(bad());
            }
            board.files.remove(&sha256);
        }
        let file = board.files.entry(sha256).or_insert_with(|| File {
            size,
            chunk_size,
            chunks: vec![None; size.div_ceil(chunk_size)],
        });
        return Ok(json!({ "chunkSize": file.chunk_size, "missing": file.missing() }));
    }

    let index = number("index")?;
    let file = board.files.get_mut(&sha256);
    let file = file.ok_or(Refusal(404, "NOT_FOUND", Value::Null))?;
    if index >= file.chunks.len() {
        return Err(bad());
    }
    match request.procedure.as_str() {
        "blobs.put" => {
            let data = STANDARD.decode(text("data")?).map_err(|_| bad())?;
            let rest = file.size - index * file.chunk_size;
            if data.len() != rest.min(file.chunk_size) {
                return Err(bad());
            }
            file.chunks[index] = Some(data);
            if let Some(contents) = file.contents() {
                let digest = ring::digest::digest(&ring::digest::SHA256, &contents);
                let digest = digest.as_ref().iter().map(|byte| format!("{byte:02x}"));
                let is_damaged = state.damages > 0;
                state.damages = state.damages.saturating_sub(1);
                if is_damaged || digest.collect::<String>() != sha256 {
                    file.chunks.fill(None);
                    return Err(Refusal(400, "FILE_MISMATCH", Value::Null));
                }
            }
            Ok(json!({ "missing": file.missing() }))
        }
        "blobs.get" => {
            let chunk = file.chunks[index].as_ref();
            let chunk = chunk.ok_or(Refusal(412, "FILE_INCOMPLETE", Value::Null))?;
            Ok(json!({
                "data": STANDARD.encode(chunk),
                "chunks": file.chunks.len(),
                "size": file.size,
            }))
        }
        _ => Err(Refusal(404, "NOT_FOUND", Value::Null)),
    }
}
