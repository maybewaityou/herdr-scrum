//! A stand-in for the Hub: it keeps everything in memory and speaks the protocol of
//! `docs/protocol.md` in the project herdr-scrum-hub, as far as herdr-scrum uses it. The
//! integration tests include this file as well.

// Neither of the two needs all of it.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

const PROTOCOL: &str = "1";
const ONLINE_FOR: SignedDuration = SignedDuration::from_secs(150);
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
    fault: Option<Fault>,
    faults: VecDeque<Fault>,
    /// Only for the event stream.
    stream_fault: Option<Fault>,
    streams: Vec<EventStream>,
    /// How many streams there have been.
    opened: usize,
    /// Do what the next request for this procedure asks for, but do not answer.
    lost: Option<String>,
    clock_ahead: SignedDuration,
    requests: Vec<String>,
    /// When each of them came.
    asked_at: Vec<Instant>,
    /// Connections that never get an answer.
    silent: Vec<TcpStream>,
    is_closing: bool,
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
}

impl State {
    fn now(&self) -> Timestamp {
        Timestamp::now() + self.clock_ahead
    }

    fn revoke(&mut self, is_meant: impl Fn(&Machine) -> bool) {
        let revoked = self.machines.extract_if(.., |machine| is_meant(machine));
        let revoked: Vec<_> = revoked.map(|machine| machine.id).collect();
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

    /// Register the first machine, as a human does on the web page of the Hub. There is
    /// only one at a time, so this revokes the one before.
    pub fn first_token(&self, name: &str) -> String {
        let mut state = self.state();
        state.revoke(|machine| machine.is_first);
        state.register(name, true).token.clone()
    }

    /// The same, as the connection code that the web page shows. It has no key.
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

    /// Act as if this machine had last been heard from so long ago.
    pub fn last_seen(&self, name: &str, ago: SignedDuration) {
        let mut state = self.state();
        let at = state.now() - ago;
        let machine = state.machines.iter().position(|other| other.name == name);
        state.seen(machine.expect("a machine"), at);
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
    shared.requests.push(request.procedure.clone());
    shared.asked_at.push(Instant::now());
    let mut fault = shared.faults.pop_front().or_else(|| shared.fault.clone());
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
            Ok(Value::Null) => (200, json!({"code": "OK", "message": "ok"}).to_string()),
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
    let caller = caller(state, request)?;
    let now = state.now();
    state.seen(caller, now);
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
            let machine = &mut state.machines[caller];
            machine.platform = Some(text("platform")?);
            machine.program_version = Some(text("programVersion")?);
            Ok(json!({
                "machineId": machine.id,
                "name": machine.name,
                "canInvite": is_first,
                "serverTime": now.to_string(),
            }))
        }
        ("GET", "machines.list") => {
            let machines = state.machines.iter().map(|machine| {
                let online = |at| now.duration_since(at) <= ONLINE_FOR;
                json!({
                    "id": machine.id,
                    "name": machine.name,
                    "platform": machine.platform,
                    "programVersion": machine.program_version,
                    "lastSeenAt": machine.last_seen_at.map(|at| at.to_string()),
                    "online": machine.last_seen_at.is_some_and(online),
                    "boardIds": [],
                })
            });
            Ok(machines.collect())
        }
        ("POST", "machines.invite" | "machines.revoke") if !is_first => {
            Err(Refusal(403, "NOT_FIRST_MACHINE", Value::Null))
        }
        ("POST", "machines.invite") => {
            let name = text("name")?;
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
        _ => Err(Refusal(404, "NOT_FOUND", Value::Null)),
    }
}
