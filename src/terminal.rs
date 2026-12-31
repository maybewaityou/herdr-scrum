//! Whether the board still has its terminal.
//!
//! The terminal goes when its window is closed, SSH loses the connection or the pane
//! disappears. Usually the system tells that with a SIGHUP, but only the first process of a
//! terminal and the ones in its foreground. Whoever else only notices it when reading: from
//! then on, there is always the end of the input to read.

use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use signal_hook::consts::SIGHUP;

/// Whether there was a SIGHUP. Not set in a command that does not [`watch`].
static HANGUP: OnceLock<Arc<AtomicBool>> = OnceLock::new();

/// From now on, a SIGHUP does not kill this process, and [`is_gone`] has to be asked again and
/// again. What this process starts still gets the signal as usual.
pub fn watch() -> io::Result<()> {
    let hangup = HANGUP.get_or_init(Arc::default);
    signal_hook::flag::register(SIGHUP, hangup.clone())?;
    Ok(())
}

/// Whether the terminal is gone for good, or this process was told so. Always `false` in a
/// command that does not [`watch`]: its input may be a pipe, which ends without any harm.
pub fn is_gone() -> bool {
    HANGUP
        .get()
        .is_some_and(|hangup| hangup.load(Ordering::Relaxed) || has_hung_up(io::stdin().as_fd()))
}

fn has_hung_up(terminal: BorrowedFd<'_>) -> bool {
    // macOS only reports what it is asked for.
    let mut fds = [PollFd::from_borrowed_fd(terminal, PollFlags::HUP)];
    let asked = poll(&mut fds, Some(&Timespec::default()));
    asked.is_ok() && fds[0].revents().contains(PollFlags::HUP)
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

    use super::*;

    #[test]
    fn a_terminal_has_hung_up_once_its_other_end_is_closed() {
        let user = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).expect("a pty");
        grantpt(&user).expect("grant the pty");
        unlockpt(&user).expect("unlock the pty");
        let name = ptsname(&user, Vec::new()).expect("its name");
        let name = name.to_str().expect("utf-8");
        let mut options = File::options();
        let terminal = options.read(true).write(true).open(name).expect("open it");

        assert!(!has_hung_up(terminal.as_fd()));
        rustix::io::write(&user, b"unread\n").expect("press keys");
        assert!(!has_hung_up(terminal.as_fd()), "there is something to read");
        drop(user);
        // Another test may just be starting a process, which has it until it is replaced.
        // The deadline only keeps a broken test from hanging; a busy machine can take long.
        let start = std::time::Instant::now();
        while !has_hung_up(terminal.as_fd()) {
            assert!(start.elapsed().as_secs() < 120, "it has not hung up");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn a_command_that_does_not_watch_never_loses_its_terminal() {
        assert!(!is_gone());
    }
}
