//! What the commands print, and what becomes of a command whose output cannot be written.
//!
//! The `println!` of the standard library panics then, which stops the command halfway:
//! `herdr-scrum ... | head -1` could leave a merged item with its workspace open. Here the
//! macros of the same names never fail. A stream that cannot be written to stays quiet
//! from then on, the command finishes its work, and [`finish`] tells whether anything went
//! wrong. That nobody reads on is fine; a full disk is not.
//!
//! `clippy.toml` keeps the rest of the code from going around this module.

use std::fmt;
use std::io::{self, ErrorKind, IsTerminal, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context;
use rustix::event::{PollFd, PollFlags, Timespec, poll};

use crate::terminal;

// These have the names of the standard library's macros, and are used instead of those in
// every module that comes after this one in `main.rs`.
macro_rules! print {
    ($($arg:tt)*) => { $crate::output::stdout().print(format_args!($($arg)*)) };
}
macro_rules! println {
    () => { $crate::output::stdout().print(format_args!("\n")) };
    ($($arg:tt)*) => {
        $crate::output::stdout().print(format_args!("{}\n", format_args!($($arg)*)))
    };
}
macro_rules! eprint {
    ($($arg:tt)*) => { $crate::output::stderr().print(format_args!($($arg)*)) };
}
macro_rules! eprintln {
    () => { $crate::output::stderr().print(format_args!("\n")) };
    ($($arg:tt)*) => {
        $crate::output::stderr().print(format_args!("{}\n", format_args!($($arg)*)))
    };
}

/// stdout or stderr. Writing to it always succeeds; see the module.
#[derive(Clone, Copy)]
pub enum Stream {
    Stdout,
    Stderr,
}

pub fn stdout() -> Stream {
    Stream::Stdout
}

pub fn stderr() -> Stream {
    Stream::Stderr
}

#[expect(clippy::disallowed_methods, reason = "all others get them from here")]
impl Stream {
    pub fn is_terminal(self) -> bool {
        match self {
            Self::Stdout => io::stdout().is_terminal(),
            Self::Stderr => io::stderr().is_terminal(),
        }
    }

    /// Whether something could not be written, so that nobody sees what is printed now.
    pub fn is_lost(self) -> bool {
        self.loss().get().is_some()
    }

    /// Wait for `time`, or until nobody reads this any more. Returns whether somebody does.
    ///
    /// Unlike [`is_lost`](Self::is_lost), it notices that without anything to print.
    pub fn wait_while_read(self, time: Duration) -> bool {
        match self {
            Self::Stdout => wait_while_read(io::stdout().as_fd(), time),
            Self::Stderr => wait_while_read(io::stderr().as_fd(), time),
        }
    }

    /// For the macros, which have no result to ignore.
    pub fn print(self, text: fmt::Arguments<'_>) {
        self.attempt(|out| out.write_fmt(text));
    }

    /// Why it cannot be written to any more.
    fn loss(self) -> &'static OnceLock<io::Error> {
        static STDOUT: OnceLock<io::Error> = OnceLock::new();
        static STDERR: OnceLock<io::Error> = OnceLock::new();
        match self {
            Self::Stdout => &STDOUT,
            Self::Stderr => &STDERR,
        }
    }

    fn attempt(self, write: impl FnOnce(&mut dyn Write) -> io::Result<()>) {
        if self.is_lost() {
            return;
        }
        let written = match self {
            Self::Stdout => write(&mut io::stdout().lock()),
            Self::Stderr => write(&mut io::stderr().lock()),
        };
        if let Err(error) = written {
            // Another thread may have been faster, and the first reason is the one to tell.
            let _ = self.loss().set(error);
        }
    }

    /// Write what is left. An error if not everything could be written, unless that is only
    /// because nobody reads it.
    fn finish(self) -> anyhow::Result<()> {
        self.attempt(|out| out.flush());
        let name = match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        };
        match self.loss().get() {
            Some(error) if error.kind() != ErrorKind::BrokenPipe && !terminal::is_gone() => {
                Err(error).with_context(|| format!("could not write to {name}"))
            }
            _ => Ok(()),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.attempt(|out| out.write_all(bytes));
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.attempt(|out| out.flush());
        Ok(())
    }
}

fn wait_while_read(out: BorrowedFd<'_>, time: Duration) -> bool {
    // When the reader of a pipe is gone, Linux reports `ERR` and macOS `HUP`.
    let gone = PollFlags::ERR | PollFlags::HUP;
    let reported = |asked: PollFlags, limit: Duration| {
        let mut fds = [PollFd::from_borrowed_fd(out, asked)];
        // Without a limit it could wait forever.
        let limit = Timespec::try_from(limit).unwrap_or_default();
        match poll(&mut fds, Some(&limit)) {
            Ok(_) => fds[0].revents(),
            // Such as a signal. The next call finds out what this one has missed.
            Err(_) => PollFlags::empty(),
        }
    };
    let start = Instant::now();
    // macOS reports only what it is asked for. Asking for `OUT` would not wait, because there is
    // usually room to write. It only makes sure: macOS also reports `HUP` for a socket whose
    // other end no longer writes but still reads, unless it is asked for `OUT`.
    if reported(PollFlags::HUP, time).intersects(gone)
        && reported(PollFlags::OUT, Duration::ZERO).intersects(gone)
    {
        return false;
    }
    // `poll` can return early, on macOS always for `/dev/null`.
    thread::sleep(time.saturating_sub(start.elapsed()));
    true
}

/// The result of a command, which also fails if its output could not be written.
pub fn finish(done: anyhow::Result<()>) -> anyhow::Result<()> {
    let Err(unwritten) = stdout().finish().and(stderr().finish()) else {
        return done;
    };
    match done {
        // Whoever reads this should not run the command again.
        Ok(()) => Err(unwritten.context("the command did its work, but its output is incomplete")),
        Err(error) => {
            eprintln!("warning: the output is incomplete: {unwritten:#}");
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::net::Shutdown;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    use super::*;

    /// A test only waits for this long if it fails; a busy machine can take long, and this
    /// only keeps a broken wait from running forever.
    const LONG: Duration = Duration::from_secs(60);

    fn waits(out: impl AsFd, time: Duration) -> (bool, Duration) {
        let start = Instant::now();
        let is_read = wait_while_read(out.as_fd(), time);
        (is_read, start.elapsed())
    }

    #[test]
    fn it_waits_in_full_while_the_output_goes_somewhere() {
        let (_reader, pipe) = io::pipe().expect("a pipe");
        let (_other, socket) = UnixStream::pair().expect("a socket");
        let (only_reads, half_open) = UnixStream::pair().expect("a socket");
        only_reads.shutdown(Shutdown::Write).expect("shut down");
        let file = tempfile::tempfile().expect("a file");
        let null = File::options().write(true).open("/dev/null");
        let outputs: [(&str, OwnedFd); 5] = [
            ("pipe", pipe.into()),
            ("socket", socket.into()),
            ("half open socket", half_open.into()),
            ("file", file.into()),
            ("/dev/null", null.expect("/dev/null").into()),
        ];
        let time = Duration::from_millis(50);
        for (name, out) in outputs {
            let (is_read, waited) = waits(out, time);
            assert!(is_read, "{name}");
            // A lower bound: a busy machine only waits longer.
            assert!(waited >= time, "{name}: {waited:?}");
        }
    }

    #[test]
    fn it_does_not_wait_without_a_reader() {
        let (reader, pipe) = io::pipe().expect("a pipe");
        let (other, socket) = UnixStream::pair().expect("a socket");
        drop((reader, other));
        let outputs: [(&str, OwnedFd); 2] = [("pipe", pipe.into()), ("socket", socket.into())];
        for (name, out) in outputs {
            let (is_read, _) = waits(out, LONG);
            assert!(!is_read, "{name}");
        }
    }

    #[test]
    fn it_stops_waiting_when_the_reader_leaves() {
        let (reader, pipe) = io::pipe().expect("a pipe");
        let leaving = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            drop(reader);
        });
        let (is_read, _) = waits(pipe, LONG);
        assert!(!is_read);
        leaving.join().expect("the reader");
    }
}
