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
use std::sync::OnceLock;

use anyhow::Context;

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
            Some(error) if error.kind() != ErrorKind::BrokenPipe => {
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
