//! Requests to the Hub: sending them, trying again within a limit of time, and checking in,
//! inviting and revoking Machines.

use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use ureq::http::Response;
use ureq::tls::TlsConfig;
use ureq::{Agent, Body, Proxy};

use super::code::HubUrl;
use super::error::HubError;
use super::secret::Secret;
use crate::domain::{Machine, machine_name};

/// The version of the protocol that is spoken here.
pub const PROTOCOL: u32 = 1;

/// The longest answer that is read. As many messages as the Hub hands over at once have to fit,
/// each as long as it may be, also after JSON has been put into JSON.
const LONGEST_ANSWER: u64 = 64 * 1024 * 1024;

/// The longest text of the Hub that is shown.
const LONGEST_TEXT: usize = 200;

/// The Hub, as one Machine talks to it for a limited time.
#[derive(Debug)]
pub struct Hub {
    pub(super) agent: Agent,
    pub(super) url: HubUrl,
    token: Secret,
    deadline: Cell<Instant>,
    /// Whether what is temporary is tried again, as long as there is time.
    tries_again: bool,
}

/// What the Hub says to a Machine that checks in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedIn {
    pub machine_id: String,
    pub name: String,
    pub can_invite: bool,
    /// By how much the clock of this computer is ahead of that of the Hub.
    pub clock_ahead: SignedDuration,
    /// For how long the others can still get a Replaced Copy. Zero if the Hub is from before it
    /// kept them.
    pub keeps_replaced_for: Duration,
}

/// A new Machine, whose token the Hub tells only once.
#[derive(Debug, Clone, Deserialize)]
pub struct Invited {
    pub token: Secret,
}

pub(super) enum Request {
    Query(Value),
    Mutation(Value),
}

/// What every answer looks like.
#[derive(Deserialize)]
struct Answer {
    code: String,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    data: Option<Value>,
}

/// How long to wait before each further attempt.
#[derive(Debug)]
pub(super) struct Pauses {
    first: Duration,
    next: Duration,
    longest: Duration,
}

impl Pauses {
    /// As the protocol wants it.
    pub(super) const FIRST: Duration = Duration::from_secs(1);
    pub(super) const LONGEST: Duration = Duration::from_secs(60);

    pub(super) fn new(first: Duration, longest: Duration) -> Self {
        Self {
            first,
            next: first,
            longest,
        }
    }

    pub(super) fn next(&mut self) -> Duration {
        let pause = self.next;
        self.next = (pause * 2).min(self.longest);
        pause
    }

    /// Begin again with the first one, now that a connection has lasted for so long. One
    /// that breaks at once has not shown that the Hub works again.
    pub(super) fn reset_after(&mut self, lasted: Duration) {
        if lasted > self.next {
            self.next = self.first;
        }
    }
}

impl Hub {
    /// The Hub at `url`. All that is asked of it takes no longer than `limit` together,
    /// further attempts included.
    // Deprecated because it has no post-quantum algorithms yet. The one that has them
    // brings along a library with well over a thousand files in C, which everybody who
    // installs the plugin would have to build.
    #[expect(deprecated)]
    pub fn new(url: &HubUrl, token: &Secret, limit: Duration) -> Self {
        let crypto = Arc::new(rustls::crypto::ring::default_provider());
        let tls = TlsConfig::builder().unversioned_rustls_crypto_provider(crypto);
        // A proxy would look for this computer on its own.
        let proxy = (!url.is_loopback()).then(Proxy::try_from_env).flatten();
        let config = Agent::config_builder()
            .tls_config(tls.build())
            .proxy(proxy)
            .https_only(!url.is_loopback())
            // The token must not follow to another address.
            .max_redirects(0)
            // The answer says more than its status.
            .http_status_as_error(false)
            .user_agent(concat!("herdr-scrum/", env!("CARGO_PKG_VERSION")));
        Self {
            agent: config.build().new_agent(),
            url: url.clone(),
            token: token.clone(),
            deadline: Cell::new(Instant::now() + limit),
            tries_again: true,
        }
    }

    /// The same Hub for somebody who does not wait until it works again.
    pub fn without_retries(self) -> Self {
        Self {
            tries_again: false,
            ..self
        }
    }

    /// The same Hub, with `limit` from now on for all that is asked of it through this one.
    pub fn within(&self, limit: Duration) -> Self {
        Self {
            agent: self.agent.clone(),
            url: self.url.clone(),
            token: self.token.clone(),
            deadline: Cell::new(Instant::now() + limit),
            tries_again: self.tries_again,
        }
    }

    /// Do something else in the middle of what is asked of this one. The time that it takes
    /// does not count.
    pub fn meanwhile<T>(&self, work: impl FnOnce() -> T) -> T {
        let begun = Instant::now();
        let done = work();
        self.deadline.set(self.deadline.get() + begun.elapsed());
        done
    }

    /// Say that this computer is online, and learn who it is to the Hub.
    pub fn check_in(&self) -> Result<CheckedIn, HubError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Data {
            machine_id: String,
            name: String,
            can_invite: bool,
            server_time: String,
            replaced_copy_seconds: Option<u64>,
        }

        let begun = Timestamp::now();
        let input = json!({ "programVersion": env!("CARGO_PKG_VERSION"), "platform": platform() });
        let data: Data = self.ask("machines.checkIn", &Request::Mutation(input))?;
        let took = Timestamp::now().duration_since(begun);
        let server_time: Timestamp = data.server_time.parse().map_err(not_understood)?;
        Ok(CheckedIn {
            machine_id: data.machine_id,
            name: machine_name(&data.name).map_err(not_understood)?,
            can_invite: data.can_invite,
            clock_ahead: (begun + took / 2).duration_since(server_time),
            keeps_replaced_for: Duration::from_secs(data.replaced_copy_seconds.unwrap_or(0)),
        })
    }

    /// All Machines, in the order of their names.
    pub fn machines(&self) -> Result<Vec<Machine>, HubError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Data {
            id: String,
            name: String,
            platform: Option<String>,
            program_version: Option<String>,
            last_seen_at: Option<String>,
            online: bool,
            /// An older Hub does not say it.
            live: Option<bool>,
        }

        let now = Timestamp::now();
        let data: Vec<Data> = self.ask("machines.list", &Request::Query(json!({})))?;
        let machines = data.into_iter().map(|machine| {
            let last_seen_at = machine.last_seen_at.map(|at| at.parse());
            Ok(Machine {
                id: machine.id,
                name: machine_name(&machine.name).map_err(not_understood)?,
                platform: machine.platform.as_deref().map(plain),
                program_version: machine.program_version.as_deref().map(plain),
                last_seen_at: last_seen_at.transpose().map_err(not_understood)?,
                online: machine.online,
                is_live: machine.live,
                without_live_since: (machine.online && machine.live == Some(false)).then_some(now),
                ..Machine::default()
            })
        });
        let mut machines = machines.collect::<Result<Vec<_>, HubError>>()?;
        machines.sort_by(|one, other| one.name.cmp(&other.name));
        Ok(machines)
    }

    /// Register a new Machine.
    ///
    /// There is only one attempt: if the first one did arrive, a second would be refused
    /// because of the name, and nobody would ever learn the token.
    pub fn invite(&self, name: &str) -> Result<Invited, HubError> {
        let input = Request::Mutation(json!({ "name": name }));
        read(self.send("machines.invite", &input)?)
    }

    /// Have the Hub accept nothing any more from the Machine with this id.
    pub fn revoke(&self, machine_id: &str) -> Result<(), HubError> {
        let input = Request::Mutation(json!({ "machineId": machine_id }));
        self.repeat("machines.revoke", &input).map(|_| ())
    }

    pub(super) fn ask<T: DeserializeOwned>(
        &self,
        procedure: &str,
        request: &Request,
    ) -> Result<T, HubError> {
        read(self.repeat(procedure, request)?)
    }

    /// Like [`Self::ask`], but only once: for whoever comes back later by itself.
    pub(super) fn ask_once<T: DeserializeOwned>(
        &self,
        procedure: &str,
        request: &Request,
    ) -> Result<T, HubError> {
        read(self.send(procedure, request)?)
    }

    /// Send a request, and again after what is temporary, as long as there is time and unless
    /// [`Self::without_retries`] says otherwise.
    pub(super) fn repeat(
        &self,
        procedure: &str,
        request: &Request,
    ) -> Result<Option<Value>, HubError> {
        let mut pauses = Pauses::new(Pauses::FIRST, Pauses::LONGEST);
        loop {
            let result = self.send(procedure, request);
            let pause = match &result {
                Err(error) if self.tries_again && error.is_temporary() => pauses.next(),
                _ => return result,
            };
            if pause >= self.time_left() {
                return result;
            }
            self.wait(pause);
        }
    }

    #[cfg(not(test))]
    fn wait(&self, pause: Duration) {
        std::thread::sleep(pause);
    }

    /// Tests only act as if so much time had passed. There are as many attempts as otherwise.
    #[cfg(test)]
    fn wait(&self, pause: Duration) {
        self.deadline.set(self.deadline.get() - pause);
    }

    /// How much is left of its time. What was done [`Self::meanwhile`] has taken none of it.
    pub fn time_left(&self) -> Duration {
        self.deadline
            .get()
            .saturating_duration_since(Instant::now())
    }

    pub(super) fn send(
        &self,
        procedure: &str,
        request: &Request,
    ) -> Result<Option<Value>, HubError> {
        let limit = self.time_left();
        if limit.is_zero() {
            return Err(HubError::TimedOut);
        }
        let url = format!("{}/api/v1/std/{procedure}", self.url);
        let token = self.bearer();
        let response = match request {
            Request::Query(input) => self
                .agent
                .get(url)
                .query("input", input.to_string())
                .header("authorization", token)
                .header("x-hub-protocol", PROTOCOL.to_string())
                .config()
                .timeout_global(Some(limit))
                .build()
                .call(),
            Request::Mutation(input) => self
                .agent
                .post(url)
                .header("authorization", token)
                .header("x-hub-protocol", PROTOCOL.to_string())
                .content_type("application/json")
                .config()
                .timeout_global(Some(limit))
                .build()
                .send(input.to_string()),
        };
        self.data_of(response.map_err(|error| self.failed(&error))?)
    }

    /// What each request has to say about who sends it.
    pub(super) fn bearer(&self) -> String {
        format!("Bearer {}", self.token.expose())
    }

    pub(super) fn data_of(&self, response: Response<Body>) -> Result<Option<Value>, HubError> {
        let (head, mut body) = response.into_parts();
        let status = head.status.as_u16();
        let text = body
            .with_config()
            .limit(LONGEST_ANSWER)
            .read_to_string()
            .map_err(|error| self.failed(&error))?;
        match serde_json::from_str::<Answer>(&text) {
            Ok(answer) if answer.code == "OK" && head.status.is_success() => Ok(answer.data),
            Ok(answer) => {
                let message = self.shown(answer.message.as_deref().unwrap_or_default());
                let code = self.shown(&answer.code);
                let data = answer.data.as_ref();
                Err(HubError::from_code(&code, status, &message, data))
            }
            // What stands before the Hub answers for it while it is down.
            Err(_) if head.status.is_server_error() => Err(HubError::Unavailable(status)),
            Err(_) => Err(HubError::NotAHub(format!("HTTP {status}"))),
        }
    }

    pub(super) fn failed(&self, error: &ureq::Error) -> HubError {
        let tls = match error {
            ureq::Error::Timeout(_) => return HubError::TimedOut,
            ureq::Error::Rustls(error) => Some(error),
            ureq::Error::Io(error) => error.get_ref().and_then(|error| error.downcast_ref()),
            _ => None,
        };
        match tls {
            Some(rustls::Error::InvalidCertificate(reason)) => {
                HubError::Certificate(self.shown(&reason.to_string()))
            }
            _ => HubError::Unreachable(self.shown(&error.to_string())),
        }
    }

    /// `text`, which comes from elsewhere, as it can be shown.
    pub(super) fn shown(&self, text: &str) -> String {
        plain(&text.replace(self.token.expose(), "…"))
    }
}

fn read<T: DeserializeOwned>(data: Option<Value>) -> Result<T, HubError> {
    // The reason may quote the answer, and that of an invitation has a token.
    serde_json::from_value(data.unwrap_or_default()).map_err(not_understood)
}

/// For an answer in the form of the protocol that has something else in it.
pub(super) fn not_understood<E>(_: E) -> HubError {
    HubError::NotAHub("its answer has another form".to_string())
}

/// A text without what a terminal could take for a command, and not too long.
fn plain(text: &str) -> String {
    let shown = text.chars().filter(|symbol| !symbol.is_control());
    shown.take(LONGEST_TEXT).collect()
}

/// This computer, as in `macos-aarch64`.
fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::test_hub::{Fault, TestHub};

    const LIMIT: Duration = Duration::from_secs(20);

    pub fn client(hub: &TestHub, token: &str, limit: Duration) -> Hub {
        let url = HubUrl::parse(&hub.url()).expect("url");
        Hub::new(&url, &Secret::new(token), limit)
    }

    #[test]
    fn a_machine_checks_in_and_sees_the_others() {
        let hub = TestHub::start();
        let first = client(&hub, &hub.first_token("mac"), LIMIT);
        let me = first.check_in().expect("check in");
        assert_eq!((me.name.as_str(), me.can_invite), ("mac", true));
        assert!(me.clock_ahead.abs() < SignedDuration::from_mins(1));
        assert_eq!(me.keeps_replaced_for, Duration::from_secs(300));
        hub.delete_replaced_copies();
        let older = first.check_in().expect("check in");
        assert_eq!(older.keeps_replaced_for, Duration::ZERO);

        let token = first.invite("air").expect("invite").token;
        let machines = first.machines().expect("machines");
        let names: Vec<_> = machines.iter().map(|machine| &*machine.name).collect();
        assert_eq!(names, ["air", "mac"], "in the order of their names");
        assert_eq!((&machines[0].platform, machines[0].online), (&None, false));
        assert_eq!(machines[0].last_seen_at, None);
        assert_eq!(machines[1].platform, Some(platform()));
        assert_eq!(
            machines[1].program_version.as_deref(),
            Some(env!("CARGO_PKG_VERSION"))
        );
        assert!(machines[1].online && machines[1].last_seen_at.is_some());
        let without_live = |machines: Vec<Machine>| {
            let since = machines.iter().map(|it| it.without_live_since.is_some());
            since.collect::<Vec<_>>()
        };
        assert_eq!(without_live(machines.clone()), [false, true], "air is off");
        hub.hide_live(true);
        let machines = first.machines().expect("machines");
        assert_eq!(without_live(machines.clone()), [false, false], "unknown");
        hub.hide_live(false);

        let second = client(&hub, token.expose(), LIMIT);
        assert!(!second.check_in().expect("check in").can_invite);
        let refused = second.invite("vps").expect_err("not the first machine");
        assert_eq!(refused, HubError::NotFirstMachine);
        for _ in 0..2 {
            first
                .revoke(&machines[0].id)
                .expect("the second time as well");
        }
        assert_eq!(second.check_in(), Err(HubError::Revoked));
        assert_eq!(first.machines().expect("machines").len(), 1);
    }

    /// What the table of the protocol says about each error.
    #[test]
    fn only_what_is_temporary_is_tried_again() {
        let error = |code: &str, status| Fault::Error {
            code: code.to_string(),
            status,
            data: Value::Null,
        };
        for (fault, is_temporary) in [
            (error("MACHINE_REVOKED", 401), false),
            (error("PROTOCOL_UNSUPPORTED", 400), false),
            (error("NOT_JOINED", 403), false),
            (error("MACHINE_NAME_TAKEN", 409), false),
            (error("NOT_FOUND", 404), false),
            (error("TOO_MANY_REQUESTS", 429), true),
            (error("INTERNAL_SERVER_ERROR", 500), true),
            (Fault::Text(502, "<html>Bad Gateway</html>"), true),
            (Fault::Text(404, "<html>Not Found</html>"), false),
            (Fault::Text(200, "{\"hello\": \"world\"}"), false),
            (Fault::Text(301, ""), false),
            (Fault::Disconnect, true),
        ] {
            let hub = TestHub::start();
            let token = hub.first_token("mac");
            hub.fail_once(fault.clone());
            let result = client(&hub, &token, LIMIT).check_in();
            assert_eq!(result.is_ok(), is_temporary, "{fault:?}: {result:?}");
            let attempts = if is_temporary { 2 } else { 1 };
            assert_eq!(hub.requests().len(), attempts, "{fault:?}");
        }
    }

    /// The stand-in has the limits of the protocol. Without them, no test would notice that the
    /// program does what the real Hub refuses.
    #[test]
    fn a_request_has_one_megabyte_at_most() {
        let hub = TestHub::start();
        let mac = client(&hub, &hub.first_token("mac"), LIMIT);
        let send = |size: usize| {
            let mut input = json!({ "programVersion": "1", "platform": "macos", "more": "" });
            let more = "x".repeat(size - input.to_string().len());
            input["more"] = json!(more);
            assert_eq!(input.to_string().len(), size);
            mac.send("machines.checkIn", &Request::Mutation(input))
        };
        let taken = send(1024 * 1024).expect("not too large").expect("data");
        assert_eq!(taken["name"], "mac");
        let error = send(1024 * 1024 + 1).expect_err("too large");
        assert!(
            matches!(&error, HubError::Refused { code, .. } if code == "PAYLOAD_TOO_LARGE"),
            "{error:?}"
        );
        assert!(!error.is_temporary(), "it would be the same again");
    }

    #[test]
    fn a_machine_calls_600_times_a_minute_at_most() {
        let hub = TestHub::start();
        let mac = client(&hub, &hub.first_token("mac"), LIMIT).without_retries();
        let token = mac.invite("mini").expect("invite").token;
        hub.has_called("mac", 599);
        mac.check_in().expect("the last one");
        assert_eq!(mac.check_in(), Err(HubError::TooManyRequests));
        let mini = client(&hub, token.expose(), LIMIT).without_retries();
        mini.check_in().expect("each machine has its own");
    }

    #[test]
    fn what_a_machine_says_about_itself_and_the_names_of_others_are_short() {
        let hub = TestHub::start();
        let mac = client(&hub, &hub.first_token("mac"), LIMIT);
        let check_in = |platform: &str| {
            let input = json!({ "programVersion": "1", "platform": platform });
            mac.send("machines.checkIn", &Request::Mutation(input))
        };
        check_in(&"x".repeat(64)).expect("not too long");
        check_in(&"x".repeat(65)).expect_err("too long");
        mac.invite(&"x".repeat(32)).expect("not too long");
        for name in [&*"x".repeat(33), "", "Mini", "mi ni"] {
            let error = mac.invite(name).expect_err("not a name");
            assert!(matches!(error, HubError::Refused { .. }), "{name}: {error}");
        }
    }

    #[test]
    fn a_hub_that_does_not_answer_takes_no_longer_than_the_limit() {
        let hub = TestHub::start();
        let token = hub.first_token("mac");
        let limit = Duration::from_millis(300);
        hub.fail(Some(Fault::Silence));
        let silent = client(&hub, &token, limit);
        // The hub never answers. `TimedOut` is what the command says when its own time is
        // up. In another thread, so that a command that never gives up fails this test after
        // a while instead of holding it up. A busy computer may take a while to return, but
        // not that long: this wait only keeps the test from waiting forever.
        let (tell, said) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let answers = (silent.check_in(), silent.machines());
            let _ = tell.send(answers);
        });
        let waited = Duration::from_secs(60);
        let (checked, listed) = said
            .recv_timeout(waited)
            .expect("it has given up on a hub that does not answer");
        assert_eq!(checked, Err(HubError::TimedOut));
        // The time is for all requests together.
        assert_eq!(listed, Err(HubError::TimedOut));
        // The hub may be slower than that to take it.
        let begun = Instant::now();
        while hub.requests().is_empty() {
            // The same guard as above: the request may be slow to be taken, not forever.
            assert!(begun.elapsed() < waited, "it has asked nobody");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(hub.requests().len(), 1);

        // Not that of a hub that has ended: a process that another test starts at this
        // moment may hold it open for a little longer.
        let nobody = HubUrl::parse("http://127.0.0.1:1").expect("url");
        let gone = Hub::new(&nobody, &Secret::new(token), LIMIT).without_retries();
        let error = gone.check_in().expect_err("nobody listens");
        assert!(matches!(error, HubError::Unreachable(_)), "{error:?}");
        assert!(error.to_string().contains("refused"), "{error}");
    }

    #[test]
    fn a_certificate_that_is_not_valid_is_not_a_problem_of_the_network() {
        use rustls::CertificateError::{Expired, UnknownIssuer};

        let url = HubUrl::parse("https://hub.example.com").expect("url");
        let hub = Hub::new(&url, &Secret::new("hub_a"), LIMIT);
        let invalid = rustls::Error::InvalidCertificate;
        for error in [
            ureq::Error::Rustls(invalid(Expired)),
            ureq::Error::Io(std::io::Error::other(invalid(UnknownIssuer))),
        ] {
            let error = hub.failed(&error);
            assert!(matches!(error, HubError::Certificate(_)), "{error:?}");
        }
        let other = ureq::Error::Rustls(rustls::Error::HandshakeNotComplete);
        assert!(matches!(hub.failed(&other), HubError::Unreachable(_)));
    }

    /// The name would be taken after the first of two attempts.
    #[test]
    fn a_machine_is_invited_only_once() {
        let hub = TestHub::start();
        let first = client(&hub, &hub.first_token("mac"), LIMIT);
        hub.fail_once(Fault::Disconnect);
        let error = first.invite("mini").expect_err("no answer");
        assert!(error.is_temporary(), "{error}");
        assert_eq!(hub.requests().len(), 1);

        first.invite("air").expect("invite");
        assert!(matches!(
            first.invite("air"),
            Err(HubError::MachineNameTaken)
        ));
    }

    #[test]
    fn the_pauses_double_up_to_a_minute() {
        let mut pauses = Pauses::new(Pauses::FIRST, Pauses::LONGEST);
        let seconds = [(); 8].map(|()| pauses.next().as_secs());
        assert_eq!(seconds, [1, 2, 4, 8, 16, 32, 60, 60]);

        for (lasted, next) in [(0, 60), (60, 60), (61, 1), (0, 2), (4, 4), (5, 8), (17, 1)] {
            pauses.reset_after(Duration::from_secs(lasted));
            assert_eq!(pauses.next().as_secs(), next, "after {lasted} s");
        }
    }

    #[test]
    fn what_the_hub_says_is_shown_without_the_token_or_commands() {
        let hub = TestHub::start();
        let token = hub.first_token("mac");
        hub.fail_once(Fault::Message(format!("no \x1b[31m{token}")));
        let error = client(&hub, &token, LIMIT).check_in().expect_err("refused");
        assert_eq!(
            error.to_string(),
            "the hub refused: no [31m… (BAD_REQUEST); check the address in the connection code, \
             and whether the hub is up to date; if this computer is no longer accepted, get a new \
             connection code and run `herdr-scrum hub connect CODE`"
        );
    }
}
