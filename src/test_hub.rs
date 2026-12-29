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

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

const PROTOCOL: &str = "1";
const ONLINE_FOR: SignedDuration = SignedDuration::from_secs(150);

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
    /// Do what the next request for this procedure asks for, but do not answer.
    lost: Option<String>,
    clock_ahead: SignedDuration,
    requests: Vec<String>,
    /// Connections that never get an answer.
    silent: Vec<TcpStream>,
    is_closing: bool,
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
        self.revoked.extend(revoked.map(|machine| machine.id));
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
        let machine = state.machines.iter_mut().find(|other| other.name == name);
        machine.expect("a machine").last_seen_at = Some(at);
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
}

impl Drop for TestHub {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.lock() {
            state.is_closing = true;
            state.silent.clear();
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
    let fault = shared.faults.pop_front().or_else(|| shared.fault.clone());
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
        procedure: path.replace("/api/v1/std/", ""),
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

/// Do what a request asks for. Every machine is only known by its token.
fn answer(state: &mut State, request: &Request) -> Result<Value, Refusal> {
    if request.header("x-hub-protocol") != PROTOCOL {
        let supported = json!({"min":1,"max":1});
        return Err(Refusal(400, "PROTOCOL_UNSUPPORTED", supported));
    }
    let token = request.header("authorization").strip_prefix("Bearer ");
    let token = token.filter(|token| token.starts_with("hub_"));
    let token = token.ok_or(Refusal(401, "UNAUTHORIZED", Value::Null))?;
    let caller = state.machines.iter().position(|m| m.token == token);
    let caller = caller.ok_or(Refusal(401, "MACHINE_REVOKED", Value::Null))?;
    let now = state.now();
    state.machines[caller].last_seen_at = Some(now);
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
