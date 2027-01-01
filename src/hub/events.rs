//! The event stream: how a Machine that stays connected hears that there is something new.
//!
//! An event only says that something is there to be asked for. So none of them is ever
//! missed for good: whoever connects again asks for everything.

use std::io::{BufRead, BufReader, Read};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use ureq::BodyReader;
use ureq::http::Response;
use ureq::http::header::CONTENT_TYPE;

use super::client::{Hub, PROTOCOL, Pauses};
use super::code::HubUrl;
use super::error::HubError;
use super::secret::Secret;

/// More than any event has. Without an end, one could fill the memory.
const LONGEST_EVENT: usize = 64 * 1024;

/// How long a [`Listener`] waits for what.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// For the Hub to accept the connection and begin to answer.
    pub answer: Duration,
    /// With nothing at all from the Hub for so long, the connection is taken for broken.
    pub silence: Duration,
    /// For a temporary error: at first, and at most.
    pub first_pause: Duration,
    pub longest_pause: Duration,
    /// For an answer that will not get better, which may concern only the event stream while
    /// the rest of the Hub works: longer at first, and longer each time up to the longest.
    pub permanent_first_pause: Duration,
    pub permanent_longest_pause: Duration,
}

impl Pace {
    /// As the protocol wants it.
    pub const REAL: Self = Self {
        answer: Duration::from_secs(10),
        silence: Duration::from_secs(60),
        first_pause: Pauses::FIRST,
        longest_pause: Pauses::LONGEST,
        permanent_first_pause: Duration::from_secs(60),
        permanent_longest_pause: Duration::from_secs(60 * 60),
    };
}

/// An event, as far as it matters here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    /// There may be something to ask for.
    News,
    /// The connection still works.
    Ping,
}

impl Event {
    /// `None` for what this build does not know, which the protocol wants to be ignored.
    fn parse(data: &str) -> Option<Self> {
        let data: Value = serde_json::from_str(data).ok()?;
        match data["json"]["type"].as_str()? {
            "hello" | "message" | "copy" | "copy_wanted" | "machine" => Some(Self::News),
            "ping" => Some(Self::Ping),
            _ => None,
        }
    }
}

/// An open event stream.
struct Events {
    hub: Hub,
    reader: BufReader<BodyReader<'static>>,
}

impl Hub {
    /// Open the event stream. The time that is left is for that. Afterwards it may go on
    /// forever, unless nothing comes for `silence`.
    fn events(self, silence: Duration) -> Result<Events, HubError> {
        let limit = Some(self.time_left());
        let response = self
            .agent
            .get(format!("{}/api/v1/trpc/events.stream", self.url))
            .header("accept", "text/event-stream")
            .header("authorization", self.bearer())
            .header("x-hub-protocol", PROTOCOL.to_string())
            .config()
            .timeout_resolve(limit)
            .timeout_connect(limit)
            .timeout_recv_response(limit)
            .timeout_per_read(Some(silence))
            .build()
            .call();
        let response = response.map_err(|error| self.failed(&error))?;
        let (head, body) = response.into_parts();
        let kind = head.headers.get(CONTENT_TYPE);
        let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or_default();
        if !kind.starts_with("text/event-stream") {
            let status = head.status.as_u16();
            // An error, or an answer to something else.
            self.data_of(Response::from_parts(head, body))?;
            return Err(HubError::NotAHub(format!("HTTP {status}")));
        }
        Ok(Events {
            hub: self,
            reader: BufReader::new(body.into_reader()),
        })
    }

    /// The error that a stream has ended with. The status of the answer says nothing: it was
    /// sent before that.
    fn refusal(&self, data: &str) -> HubError {
        let data: Value = serde_json::from_str(data).unwrap_or_default();
        let error = &data["json"];
        let details = &error["data"];
        // The code of the protocol, and only if there is none, what is behind it.
        let code = details["appCode"].as_str().or(details["code"].as_str());
        let Some(code) = code else {
            return HubError::NotAHub("its error has another form".to_string());
        };
        let status = details["httpStatus"].as_u64();
        let status = status.and_then(|status| u16::try_from(status).ok());
        let message = error["message"].as_str().unwrap_or_default();
        let (code, message) = (self.shown(code), self.shown(message));
        HubError::from_code(&code, status.unwrap_or(500), &message, None)
    }
}

impl Events {
    /// Wait for the next event. The stream has no other end than an error.
    fn next(&mut self) -> Result<Event, HubError> {
        let (mut name, mut data) = (String::new(), String::new());
        loop {
            let line = self.line()?;
            if line.is_empty() {
                match name.as_str() {
                    "" => {
                        if let Some(event) = Event::parse(&data) {
                            return Ok(event);
                        }
                    }
                    "serialized-error" => return Err(self.hub.refusal(&data)),
                    "return" => return Err(ended()),
                    // Such as `connected`.
                    _ => {}
                }
                name.clear();
                data.clear();
                continue;
            }
            let (field, value) = line.split_once(':').unwrap_or((&line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "event" => name = value.to_string(),
                "data" if data.len() + value.len() <= LONGEST_EVENT => data.push_str(value),
                "data" => return Err(too_long()),
                _ => {}
            }
        }
    }

    fn line(&mut self) -> Result<String, HubError> {
        let mut line = Vec::new();
        let mut reader = self.reader.by_ref().take(LONGEST_EVENT as u64);
        let read = reader.read_until(b'\n', &mut line);
        read.map_err(|error| self.hub.failed(&error.into()))?;
        match line.pop() {
            Some(b'\n') => {}
            Some(_) if line.len() + 1 == LONGEST_EVENT => return Err(too_long()),
            // In the middle of a line or not: nothing more will come.
            _ => return Err(ended()),
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        Ok(String::from_utf8_lossy(&line).into_owned())
    }
}

fn ended() -> HubError {
    HubError::Unreachable("it has closed the connection".to_string())
}

fn too_long() -> HubError {
    HubError::NotAHub("its events have no end".to_string())
}

/// What a [`Listener`] has to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    /// From now on every event is heard. Whatever came before may have been missed.
    Connected,
    /// There may be something to ask for.
    News,
    /// There is no connection. What is temporary is tried again soon; what is not, later and
    /// less and less often, in case it concerns only the event stream.
    Lost(HubError),
}

/// Stays connected to the event stream, in a thread of its own, until this is dropped.
#[derive(Debug)]
pub struct Listener {
    signals: Receiver<Signal>,
    /// A message asks the thread to try the stream again at once; the thread notices when it
    /// is dropped.
    wanted: Sender<()>,
}

/// The thread has ended although it was still wanted.
#[derive(Debug, thiserror::Error)]
#[error("the thread that listens to the hub has ended")]
pub struct ListenerEnded;

impl Listener {
    pub fn start(url: &HubUrl, token: &Secret, pace: Pace) -> Self {
        let (tell, signals) = channel();
        let (wanted, asked) = channel();
        let (url, token) = (url.clone(), token.clone());
        thread::spawn(move || listen(&url, &token, pace, &tell, &asked));
        Self { signals, wanted }
    }

    /// Try the event stream again at once, instead of waiting for the next pause. Does
    /// nothing while it is connected or trying to connect already.
    pub fn retry_now(&self) {
        let _ = self.wanted.send(());
    }

    /// The next signal, or `None` if there is none within `limit`.
    pub fn wait(&self, limit: Duration) -> Result<Option<Signal>, ListenerEnded> {
        match self.signals.recv_timeout(limit) {
            Ok(signal) => Ok(Some(signal)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(ListenerEnded),
        }
    }
}

/// Connect again and again, until nobody wants to hear of it any more.
fn listen(url: &HubUrl, token: &Secret, pace: Pace, tell: &Sender<Signal>, wanted: &Receiver<()>) {
    let mut temporary = Pauses::new(pace.first_pause, pace.longest_pause);
    let mut permanent = Pauses::new(pace.permanent_first_pause, pace.permanent_longest_pause);
    loop {
        let mut connected: Option<Instant> = None;
        let hub = Hub::new(url, token, pace.answer);
        let Err(error) = follow(hub, pace.silence, tell, wanted, &mut connected) else {
            return;
        };
        if let Some(connected) = connected {
            let lasted = connected.elapsed();
            temporary.reset_after(lasted);
            permanent.reset_after(lasted);
        }
        let pause = if error.is_temporary() {
            // The rest may be repaired some day, but not within a second.
            temporary.next()
        } else {
            // What will not get better may be about the event stream alone, while the rest of
            // the Hub answers. Try it again later, and less and less often, so that it comes
            // back by itself once the stream works again. If nobody can help, the step stops
            // and drops this listener.
            permanent.next()
        };
        // A message through `wanted` asks for the next attempt at once; only the end of the
        // sender ends this thread.
        if tell.send(Signal::Lost(error)).is_err()
            || matches!(
                wanted.recv_timeout(pause),
                Err(RecvTimeoutError::Disconnected)
            )
        {
            return;
        }
    }
}

/// Connect once, and pass on what comes until the connection breaks, which is an error.
/// `Ok` if nobody wants to hear of it any more.
fn follow(
    hub: Hub,
    silence: Duration,
    tell: &Sender<Signal>,
    wanted: &Receiver<()>,
    connected: &mut Option<Instant>,
) -> Result<(), HubError> {
    let mut events = hub.events(silence)?;
    loop {
        let event = events.next()?;
        let signal = match event {
            _ if connected.is_none() => {
                *connected = Some(Instant::now());
                Signal::Connected
            }
            Event::News => Signal::News,
            Event::Ping if wanted.try_recv() == Err(TryRecvError::Disconnected) => return Ok(()),
            Event::Ping => continue,
        };
        if tell.send(signal).is_err() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    use crate::test_hub::{Fault, STREAM, TestHub};

    /// More than any machine needs. It is only the limit of a wait for something that has to
    /// happen: a busy machine can take long, and a program that does nothing fails instead of
    /// waiting forever.
    const LONG: Duration = Duration::from_secs(60);

    /// Fast, except for what is not to happen in a test.
    const PACE: Pace = Pace {
        answer: LONG,
        silence: LONG,
        first_pause: Duration::from_millis(20),
        longest_pause: Duration::from_millis(80),
        permanent_first_pause: Duration::from_millis(40),
        permanent_longest_pause: Duration::from_millis(120),
    };

    fn start(hub: &TestHub, token: &str, pace: Pace) -> Listener {
        let url = HubUrl::parse(&hub.url()).expect("url");
        Listener::start(&url, &Secret::new(token), pace)
    }

    #[track_caller]
    fn next(listener: &Listener) -> Signal {
        let signal = listener.wait(LONG).expect("the thread runs");
        signal.expect("a signal")
    }

    #[track_caller]
    fn lost(listener: &Listener) -> HubError {
        match next(listener) {
            Signal::Lost(error) => error,
            other => panic!("{other:?} instead of an error"),
        }
    }

    fn error(code: &str, status: u16) -> Fault {
        Fault::Error {
            code: code.to_string(),
            status,
            data: Value::Null,
        }
    }

    #[test]
    fn it_hears_every_event_and_nothing_else() {
        let hub = TestHub::start();
        let listener = start(&hub, &hub.first_token("mac"), PACE);
        assert_eq!(next(&listener), Signal::Connected);
        for (event, is_news) in [
            (json!({"type": "ping"}), false),
            (json!({"type": "message"}), true),
            // From a later version of the protocol.
            (json!({"type": "weather", "is": "fine"}), false),
            (json!({"type": "copy", "boardId": "b_1"}), true),
            (
                json!({"type": "copy_wanted", "boardId": "b_1", "new": 1}),
                true,
            ),
            (json!("hello"), false),
            (
                json!({"type": "machine", "machineId": "m_2", "online": false}),
                true,
            ),
        ] {
            hub.send(&event);
            if is_news {
                assert_eq!(next(&listener), Signal::News, "{event}");
            }
        }
        let more = listener.wait(Duration::ZERO).expect("the thread runs");
        assert_eq!(more, None);
        assert_eq!(hub.requests(), [STREAM], "all of that in one connection");
    }

    #[test]
    fn it_connects_again_after_a_restart_and_after_silence() {
        let hub = TestHub::start();
        let token = hub.first_token("mac");
        let listener = start(&hub, &token, PACE);
        assert_eq!(next(&listener), Signal::Connected);
        // Such as while it starts again.
        hub.fail_streams(Some(Fault::Disconnect));
        hub.end_streams();
        for _ in 0..3 {
            assert!(matches!(lost(&listener), HubError::Unreachable(_)));
        }
        hub.fail_streams(Some(Fault::Text(502, "<html>Bad Gateway</html>")));
        while lost(&listener) != HubError::Unavailable(502) {}
        hub.fail_streams(None);
        while next(&listener) != Signal::Connected {}
        hub.send(&json!({"type": "message"}));
        assert_eq!(next(&listener), Signal::News);
        // Without a word, as after a crash.
        hub.close_streams();
        assert!(matches!(lost(&listener), HubError::Unreachable(_)));
        assert_eq!(next(&listener), Signal::Connected);

        // A connection that still seems to be there.
        let silence = Duration::from_millis(300);
        let listener = start(&hub, &token, Pace { silence, ..PACE });
        // On a busy machine, even the first word can take longer than that.
        let connects = || while next(&listener) != Signal::Connected {};
        connects();
        // What it says decides; `next`'s LONG only keeps a listener that never notices
        // from hanging the test.
        assert_eq!(lost(&listener), HubError::TimedOut);
        connects();
    }

    #[test]
    fn it_tries_again_later_what_will_not_get_better() {
        let hub = TestHub::start();
        hub.fail(Some(Fault::Text(404, "<html>Not Found</html>")));
        let listener = start(&hub, &hub.first_token("mac"), PACE);
        for _ in 0..5 {
            assert!(matches!(lost(&listener), HubError::NotAHub(_)));
        }
        let times = hub.times(STREAM);
        let pauses = times.windows(2).map(|pair| pair[1] - pair[0]);
        // A busy machine only makes them longer: this is a lower bound, never an upper one.
        for (pause, least) in pauses.zip([40, 80, 120, 120]) {
            assert!(pause >= Duration::from_millis(least), "{pause:?} < {least}");
        }
        // The stream works again, and the listener connects by itself.
        hub.fail(None);
        assert_eq!(next(&listener), Signal::Connected);
    }

    #[test]
    fn it_tries_the_stream_again_at_once_when_asked() {
        let hub = TestHub::start();
        let token = hub.first_token("mac");
        let slow = Pace {
            permanent_first_pause: LONG,
            permanent_longest_pause: LONG,
            ..PACE
        };
        hub.fail_streams(Some(Fault::Text(404, "")));
        let listener = start(&hub, &token, slow);
        assert!(matches!(lost(&listener), HubError::NotAHub(_)));
        let asked = hub.times(STREAM).len();
        listener.retry_now();
        // The pause would be a minute without the request; this fails within seconds.
        let signal = listener
            .wait(Duration::from_secs(5))
            .expect("the thread runs");
        assert!(matches!(signal, Some(Signal::Lost(HubError::NotAHub(_)))));
        assert!(hub.times(STREAM).len() > asked);
    }

    #[test]
    fn it_waits_longer_after_each_attempt() {
        let hub = TestHub::start();
        hub.fail(Some(error("INTERNAL_SERVER_ERROR", 500)));
        let listener = start(&hub, &hub.first_token("mac"), PACE);
        for _ in 0..6 {
            assert_eq!(lost(&listener), HubError::Unavailable(500));
        }
        let times = hub.times(STREAM);
        let pauses = times.windows(2).map(|pair| pair[1] - pair[0]);
        // A busy machine only makes them longer: this is a lower bound, never an upper one.
        for (pause, least) in pauses.zip([20, 40, 80, 80, 80]) {
            assert!(pause >= Duration::from_millis(least), "{pause:?} < {least}");
        }

        assert_eq!(Pace::REAL.first_pause, Duration::from_secs(1));
        assert_eq!(Pace::REAL.longest_pause, Duration::from_secs(60));
        assert_eq!(Pace::REAL.permanent_first_pause, Duration::from_secs(60));
        assert_eq!(
            Pace::REAL.permanent_longest_pause,
            Duration::from_secs(60 * 60)
        );
        assert_eq!(Pace::REAL.silence, Duration::from_secs(60));
    }

    #[test]
    fn the_reason_is_the_one_of_the_protocol() {
        let hub = TestHub::start();
        let token = hub.first_token("mac");
        let unknown = HubError::Refused {
            code: "BAD_REQUEST".to_string(),
            message: "no".to_string(),
        };
        let unsupported = HubError::ProtocolUnsupported {
            min: None,
            max: None,
        };
        for (fault, expected) in [
            (error("MACHINE_REVOKED", 401), HubError::Revoked),
            (error("PROTOCOL_UNSUPPORTED", 400), unsupported),
            (error("TOO_MANY_REQUESTS", 429), HubError::TooManyRequests),
            (error("BAD_REQUEST", 400), unknown),
            (Fault::Text(503, ""), HubError::Unavailable(503)),
            (
                Fault::Text(404, "<html>Not Found</html>"),
                HubError::NotAHub("HTTP 404".to_string()),
            ),
            // Not a stream, whatever else it is.
            (
                Fault::Text(200, "{\"hello\": \"world\"}"),
                HubError::NotAHub("HTTP 200".to_string()),
            ),
        ] {
            hub.fail(Some(fault));
            assert_eq!(lost(&start(&hub, &token, PACE)), expected);
        }
        hub.fail(None);
        let listener = start(&hub, "hub_wrong", PACE);
        assert_eq!(lost(&listener), HubError::Revoked);

        // The example of the protocol, and errors without a code of its own or any at all.
        let url = HubUrl::parse(&hub.url()).expect("url");
        let client = Hub::new(&url, &Secret::new(&token), LONG);
        for (data, expected) in [
            (
                r#"{"json":{"message":"机器令牌无效或已撤销","code":-32001,"data":{"code":"UNAUTHORIZED","httpStatus":401,"path":"events.stream","appCode":"MACHINE_REVOKED"}}}"#,
                HubError::Revoked,
            ),
            (
                r#"{"json":{"message":"x","code":-32603,"data":{"code":"INTERNAL_SERVER_ERROR","httpStatus":503}}}"#,
                HubError::Unavailable(503),
            ),
            (
                r#"{"json":{"message":"x"}}"#,
                HubError::NotAHub("its error has another form".to_string()),
            ),
        ] {
            assert_eq!(client.refusal(data), expected);
        }
    }

    #[test]
    fn a_machine_that_is_revoked_hears_it_at_once() {
        let hub = TestHub::start();
        let listener = start(&hub, &hub.first_token("mac"), PACE);
        assert_eq!(next(&listener), Signal::Connected);
        // There is only one first machine.
        hub.first_token("mac-2");
        assert_eq!(lost(&listener), HubError::Revoked);
    }

    #[test]
    fn too_many_streams_are_a_reason_to_wait() {
        let hub = TestHub::start();
        let token = hub.first_token("mac");
        let others = [(); 3].map(|()| {
            let listener = start(&hub, &token, PACE);
            assert_eq!(next(&listener), Signal::Connected);
            listener
        });
        let listener = start(&hub, &token, PACE);
        assert_eq!(lost(&listener), HubError::TooManyRequests);
        drop(others);
        hub.send(&json!({"type": "ping"}));
        hub.close_streams();
        while next(&listener) != Signal::Connected {}
    }

    #[test]
    fn an_event_without_an_end_is_not_read_to_its_end() {
        let hub = TestHub::start();
        let listener = start(&hub, &hub.first_token("mac"), PACE);
        assert_eq!(next(&listener), Signal::Connected);
        hub.send(&json!({"type": "message", "text": "x".repeat(2 * LONGEST_EVENT)}));
        assert!(matches!(lost(&listener), HubError::NotAHub(_)));
    }

    /// For example after `hub connect` with a new token.
    #[test]
    fn it_ends_when_nobody_wants_it_any_more() {
        let hub = TestHub::start();
        let token = hub.first_token("mac");
        let listener = start(&hub, &token, PACE);
        assert_eq!(next(&listener), Signal::Connected);
        drop(listener);
        let begun = Instant::now();
        while hub.streams() > 0 {
            // It notices with the next event.
            hub.send(&json!({"type": "ping"}));
            // LONG is only a guard so that a listener that never ends this fails instead of
            // hanging the test.
            assert!(begun.elapsed() < LONG, "it is still connected");
            thread::sleep(Duration::from_millis(10));
        }

        // Not even in the middle of a long pause.
        hub.fail(Some(Fault::Text(404, "")));
        let longest_pause = Duration::from_millis(500);
        let listener = start(
            &hub,
            &token,
            Pace {
                longest_pause,
                ..PACE
            },
        );
        lost(&listener);
        drop(listener);
        let requests = hub.requests().len();
        thread::sleep(longest_pause * 2);
        // One may have been under way when nobody wanted it any more.
        assert!(hub.requests().len() <= requests + 1);
    }
}
