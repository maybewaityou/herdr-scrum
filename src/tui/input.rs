//! Reading keys while the terminal may still have to say what its background is.
//!
//! crossterm does not know that answer. It takes `ESC ] 11;rgb:1a1a/1b1b/2626 ESC \`
//! for Alt-], `1`, `1`, `;`, `r` and so on, which are keys of the board. So everything
//! is read through [`Input`], which takes the answer out, however late it comes.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use rustix::io::ioctl_fionread;
use rustix::termios::{OptionalActions, tcgetattr, tcsetattr};

/// Red, green and blue.
pub type Rgb = (u8, u8, u8);

const QUESTION: &str = "\x1b]11;?\x1b\\";
const ANSWER: &str = "\x1b]11;";
const ENDS: [&str; 2] = ["\x1b\\", "\x07"];
/// Longer than any colour.
const LONGEST_ANSWER: usize = 64;

/// How much later the board may start because of the question. Timers are not exact,
/// and it must not become 200 ms.
const PATIENCE: Duration = Duration::from_millis(120);
/// For how long after the question the terminal is not handed on without an answer:
/// it would end up in whatever runs there next.
const HANDOVER: Duration = Duration::from_secs(1);

/// When an event came, as far as the board can tell. The terminal keeps what comes while
/// the board is busy, for example with a reload.
#[derive(Debug, Clone, Copy)]
pub struct Came {
    /// It did not come before this.
    pub after: Instant,
    /// When the board got it.
    pub read: Instant,
}

/// What the user does in the terminal.
#[derive(Default)]
pub struct Input {
    ready: VecDeque<Event>,
    /// When there was last nothing to read. All that has been waiting since came later.
    empty_at: Option<Instant>,
    /// Set until the terminal has answered, which some never do.
    question: Option<Question>,
}

impl Input {
    /// The next event, if there is one within `timeout`.
    pub fn next(&mut self, timeout: Duration) -> io::Result<Option<(Event, Came)>> {
        self.wait_until(Instant::now())?;
        if self.ready.is_empty() {
            self.wait_until(Instant::now() + timeout)?;
            self.empty_at = Some(Instant::now());
        }
        let read = Instant::now();
        let after = self.empty_at.unwrap_or(read);
        let event = self.ready.pop_front();
        Ok(event.map(|event| (event, Came { after, read })))
    }

    fn wait_until(&mut self, deadline: Instant) -> io::Result<()> {
        while self.ready.is_empty() {
            self.read(deadline)?;
            if Instant::now() >= deadline {
                break;
            }
        }
        Ok(())
    }

    /// Ask the terminal for its background. `None` if it does not say in time. Raw
    /// mode has to be on, or the terminal shows the answer.
    pub fn ask_background(&mut self, terminal: &mut impl Write) -> io::Result<Option<Rgb>> {
        terminal.write_all(QUESTION.as_bytes())?;
        terminal.flush()?;
        let question = self.question.insert(Question::new());
        let deadline = question.asked + PATIENCE;
        self.wait_for_answer(deadline)
    }

    /// Call this before another program gets the terminal.
    pub fn hand_over(&mut self) {
        if let Some(question) = &self.question {
            let deadline = question.asked + HANDOVER;
            let _ = self.wait_for_answer(deadline);
        }
    }

    fn wait_for_answer(&mut self, deadline: Instant) -> io::Result<Option<Rgb>> {
        while self.question.is_some() && Instant::now() < deadline {
            if let Some(answer) = self.read(deadline)? {
                return Ok(answer.background);
            }
        }
        Ok(None)
    }

    /// Wait for one event until `deadline`, and put into `ready` what is not part of
    /// the answer.
    fn read(&mut self, deadline: Instant) -> io::Result<Option<Answer>> {
        let mut timeout = deadline.saturating_duration_since(Instant::now());
        if let Some(left) = self.question.as_ref().and_then(Question::left) {
            timeout = timeout.min(left);
        }
        let event = poll(timeout)?.then(event::read).transpose()?;
        let Some(question) = &mut self.question else {
            self.ready.extend(event);
            return Ok(None);
        };
        let Some(event) = event else {
            if question.left() == Some(Duration::ZERO) {
                self.ready.extend(question.give_up());
            }
            return Ok(None);
        };
        let answer = question.take(event, &mut self.ready);
        if answer.is_some() {
            self.question = None;
        }
        Ok(answer)
    }
}

/// Whether there is an event within `timeout`.
///
/// crossterm reads about 1000 bytes at once, and hears of the rest on Linux only when more
/// comes. So a key after many events of the mouse, or after a long paste, would wait for the
/// next key: <https://github.com/crossterm-rs/crossterm/issues/1142>.
fn poll(timeout: Duration) -> io::Result<bool> {
    if cfg!(target_os = "linux") && !event::poll(Duration::ZERO)? {
        announce_what_is_unread();
    }
    event::poll(timeout)
}

/// Linux does that when the mode of a terminal is set, even to what it is already.
fn announce_what_is_unread() {
    let terminal = io::stdin();
    if ioctl_fionread(&terminal).is_ok_and(|unread| unread > 0)
        && let Ok(mode) = tcgetattr(&terminal)
    {
        let _ = tcsetattr(&terminal, OptionalActions::Now, &mode);
    }
}

/// `background` is `None` if the answer is not a colour that we can read.
#[derive(Debug, PartialEq)]
struct Answer {
    background: Option<Rgb>,
}

/// A question to the terminal, and what may be the beginning of the answer.
struct Question {
    asked: Instant,
    text: String,
    /// The events that `text` was read from.
    held: Vec<Event>,
    last: Instant,
}

impl Question {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            asked: now,
            text: String::new(),
            held: Vec::new(),
            last: now,
        }
    }

    /// Take the next event. What turns out not to be part of the answer goes to
    /// `ready`, in the order in which it came.
    fn take(&mut self, event: Event, ready: &mut VecDeque<Event>) -> Option<Answer> {
        // It comes from a signal, so it can get in between.
        if matches!(event, Event::Resize(..)) {
            ready.push_back(event);
            return None;
        }
        let text = text_of(&event);
        if !text.as_ref().is_some_and(|text| self.continues(text)) {
            ready.extend(self.give_up());
        }
        let Some(text) = text.filter(|text| self.continues(text)) else {
            ready.push_back(event);
            return None;
        };
        self.text.push_str(&text);
        self.held.push(event);
        self.last = Instant::now();

        let answer = self.text.strip_prefix(ANSWER)?;
        let color = ENDS.iter().find_map(|end| answer.strip_suffix(end))?;
        Some(Answer {
            background: parse_color(color),
        })
    }

    /// Whether the text so far and `more` are how an answer begins.
    fn continues(&self, more: &str) -> bool {
        let text = format!("{}{more}", self.text);
        let Some(answer) = text.strip_prefix(ANSWER) else {
            return ANSWER.starts_with(&text);
        };
        let color = ENDS.iter().find_map(|end| answer.strip_suffix(end));
        let color = color.or_else(|| answer.strip_suffix('\x1b'));
        let color = color.unwrap_or(answer);
        color.len() <= LONGEST_ANSWER && color.chars().all(|it| it.is_ascii_graphic())
    }

    /// Stop waiting for the rest of what was held back. It was typed, unless it is
    /// certain to be an answer: that is dropped.
    fn give_up(&mut self) -> Vec<Event> {
        let text = std::mem::take(&mut self.text);
        let held = std::mem::take(&mut self.held);
        if text.starts_with(ANSWER) {
            Vec::new()
        } else {
            held
        }
    }

    /// For how much longer to hold back what may be an answer. `None` if there is
    /// nothing. Esc is also a key, which must not feel slow.
    fn left(&self) -> Option<Duration> {
        self.left_at(Instant::now())
    }

    /// The same at `now`, so that a test can ask without waiting.
    fn left_at(&self, now: Instant) -> Option<Duration> {
        if self.text.is_empty() {
            return None;
        }
        let patience = if self.text.starts_with(ANSWER) {
            Duration::from_secs(1)
        } else {
            Duration::from_millis(25)
        };
        Some(patience.saturating_sub(now.saturating_duration_since(self.last)))
    }
}

/// What the terminal sent for this event, as far as an answer can contain it.
fn text_of(event: &Event) -> Option<String> {
    let Event::Key(key) = event else {
        return None;
    };
    if key.kind != KeyEventKind::Press {
        return None;
    }
    match (key.code, key.modifiers - KeyModifiers::SHIFT) {
        (KeyCode::Esc, KeyModifiers::NONE) => Some("\x1b".to_string()),
        (KeyCode::Char(it), KeyModifiers::NONE) => Some(it.to_string()),
        (KeyCode::Char(it), KeyModifiers::ALT) => Some(format!("\x1b{it}")),
        (KeyCode::Char('g'), KeyModifiers::CONTROL) => Some("\x07".to_string()),
        _ => None,
    }
}

/// `rgb:1a1a/1b1b/2626`, or `rgba:` with a fourth number. Each has one to four
/// hexadecimal digits, of which `f`, `ff` and `ffff` all mean the most.
fn parse_color(text: &str) -> Option<Rgb> {
    let (kind, numbers) = text.split_once(':')?;
    let channels: Vec<u8> = numbers
        .split('/')
        .map(parse_channel)
        .collect::<Option<_>>()?;
    match (kind, channels.as_slice()) {
        ("rgb", &[red, green, blue]) | ("rgba", &[red, green, blue, _]) => Some((red, green, blue)),
        _ => None,
    }
}

fn parse_channel(digits: &str) -> Option<u8> {
    if !(1..=4).contains(&digits.len()) {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    let most = 16u32.pow(u32::try_from(digits.len()).ok()?) - 1;
    u8::try_from(value * 255 / most).ok()
}

#[cfg(test)]
mod tests {
    use crossterm::event::KeyEvent;

    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(code, modifiers))
    }

    /// The keys for which crossterm takes `text`. It only sees that Esc belongs to
    /// the next character if both arrive together.
    fn keys(text: &str, together: bool) -> Vec<Event> {
        let mut keys = Vec::new();
        let mut escaped = false;
        for it in text.chars() {
            let modifiers = if std::mem::take(&mut escaped) {
                KeyModifiers::ALT
            } else {
                KeyModifiers::NONE
            };
            match it {
                '\x1b' if together => escaped = true,
                '\x1b' => keys.push(key(KeyCode::Esc, modifiers)),
                '\x07' => keys.push(key(KeyCode::Char('g'), KeyModifiers::CONTROL)),
                'A'..='Z' => keys.push(key(KeyCode::Char(it), modifiers | KeyModifiers::SHIFT)),
                _ => keys.push(key(KeyCode::Char(it), modifiers)),
            }
        }
        keys
    }

    /// What gets through, and the answer.
    fn take_all(question: &mut Question, events: Vec<Event>) -> (Vec<Event>, Option<Answer>) {
        let mut ready = VecDeque::new();
        let mut answer = None;
        for event in events {
            answer = question.take(event, &mut ready).or(answer);
        }
        (ready.into(), answer)
    }

    #[test]
    fn an_answer_is_taken_out_from_between_the_keys() {
        for (text, background) in [
            ("\x1b]11;rgb:e1e1/e2e2/e7e7\x1b\\", Some((0xe1, 0xe2, 0xe7))),
            ("\x1b]11;rgb:1A1A/1B1B/2626\x07", Some((0x1a, 0x1b, 0x26))),
            ("\x1b]11;rgba:ff/0/8000/ffff\x07", Some((255, 0, 127))),
            ("\x1b]11;white\x07", None),
            ("\x1b]11;rgb:12345/0/0\x07", None),
            ("\x1b]11;rgb:1/2\x1b\\", None),
        ] {
            for together in [true, false] {
                let resize = Event::Resize(80, 24);
                let mut events = keys("n", together);
                events.extend(keys(text, together));
                events.insert(6, resize.clone());

                let (ready, answer) = take_all(&mut Question::new(), events);
                assert_eq!(answer, Some(Answer { background }), "{text:?}");
                let mut expected = keys("n", together);
                expected.push(resize);
                assert_eq!(ready, expected, "{text:?}");
            }
        }
    }

    #[test]
    fn keys_that_are_no_answer_all_get_through_in_order() {
        let mut events = keys("\x1b]1", true);
        events.extend(keys("\x1b\x1b]12;x", false));
        events.push(Event::Paste("\x1b]11;".to_string()));
        events.push(key(KeyCode::Enter, KeyModifiers::NONE));
        events.push(key(KeyCode::Char('c'), KeyModifiers::CONTROL));

        let (ready, answer) = take_all(&mut Question::new(), events.clone());
        assert_eq!(ready, events);
        assert_eq!(answer, None);
    }

    #[test]
    fn esc_is_held_back_only_for_a_moment() {
        let mut question = Question::new();
        assert_eq!(question.left(), None);
        let esc = keys("\x1b", false);
        assert_eq!(take_all(&mut question, esc.clone()), (Vec::new(), None));
        let last = question.last;
        assert_eq!(
            question.left_at(last),
            Some(Duration::from_millis(25)),
            "held back"
        );
        assert_eq!(
            question.left_at(last + Duration::from_millis(26)),
            Some(Duration::ZERO),
            "let go after its moment"
        );
        assert_eq!(question.give_up(), esc);
        assert_eq!(question.left(), None);
    }

    #[test]
    fn half_an_answer_never_becomes_keys() {
        for rest in [Vec::new(), vec![key(KeyCode::Enter, KeyModifiers::NONE)]] {
            let mut question = Question::new();
            let half = keys("\x1b]11;rgb:e1e1/e2", true);
            assert_eq!(take_all(&mut question, half), (Vec::new(), None));
            let last = question.last;
            assert_eq!(
                question.left_at(last),
                Some(Duration::from_secs(1)),
                "held back"
            );
            assert_eq!(
                question.left_at(last + Duration::from_secs(1)),
                Some(Duration::ZERO),
                "let go after its second"
            );
            assert_eq!(take_all(&mut question, rest.clone()), (rest, None));
            assert_eq!(question.give_up(), Vec::new());
        }

        // It is too long for a colour, so the keys after it count again.
        let mut question = Question::new();
        let endless = keys(&format!("\x1b]11;{}", "1".repeat(LONGEST_ANSWER)), true);
        assert_eq!(take_all(&mut question, endless), (Vec::new(), None));
        let next = keys("n", true);
        assert_eq!(take_all(&mut question, next.clone()), (next, None));
    }
}
