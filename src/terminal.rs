//! Whether the board still has its terminal, and how it gets it back.
//!
//! The terminal goes when its window is closed, SSH loses the connection or the pane
//! disappears. Usually the system tells that with a SIGHUP, but only the first process of a
//! terminal and the ones in its foreground. Whoever else only notices it when reading: from
//! then on, there is always the end of the input to read.
//!
//! A SIGTERM ends the board in the same way as a lost terminal: it tidies up and gives the
//! terminal back. A SIGTSTP stops the process in the background. Before it stops, it gives the
//! terminal back like it does for an editor, and it takes the terminal again once the process
//! goes on after a SIGCONT. If that comes before the process has stopped, it does not stop.

use std::io;
use std::mem;
use std::os::fd::{AsFd, BorrowedFd};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::{Signal, getpid, kill_process};
use rustix::stdio::{stdin, stdout};
use rustix::termios::{OptionalActions, Termios, tcgetattr, tcsetattr};
use signal_hook::consts::{SIGHUP, SIGTERM, SIGTSTP};

/// Whether there was a SIGHUP or a SIGTERM. Not set in a command that does not [`watch`].
static GONE: OnceLock<Arc<AtomicBool>> = OnceLock::new();

/// The sequences that take the screen from the shell and give it back.
struct Screen {
    enter: Box<[u8]>,
    leave: Box<[u8]>,
}

static SCREEN: OnceLock<Screen> = OnceLock::new();
/// The modes of the terminal before the board took it, and its modes while the board has it.
static ORIGINAL: OnceLock<Termios> = OnceLock::new();
static RAW: OnceLock<Termios> = OnceLock::new();
/// Whether the board has the terminal in raw mode and on its screen. The handler of SIGTSTP
/// reads it.
static ON_SCREEN: AtomicBool = AtomicBool::new(false);
/// Whether the board has just come back from the background, so it has to draw again.
static RESUMED: AtomicBool = AtomicBool::new(false);
/// Whether there was a SIGCONT since the last SIGTSTP.
static CONTINUED: AtomicBool = AtomicBool::new(false);

/// From now on, a SIGHUP or a SIGTERM does not kill this process, and [`is_gone`] has to be
/// asked again and again. A SIGTSTP gives the terminal back and stops the process until a
/// SIGCONT; then [`take_resumed`] says that the board has to draw again. What this process
/// starts still gets the signals as usual.
///
/// `enter` and `leave` are the sequences that [`screen_on`] and [`screen_off`] stand for, to
/// be written straight to the terminal while no other code can run.
pub fn watch(enter: Vec<u8>, leave: Vec<u8>) -> io::Result<()> {
    let original = tcgetattr(stdin())?;
    let mut raw = original.clone();
    raw.make_raw();
    let _ = ORIGINAL.set(original);
    let _ = RAW.set(raw);
    let _ = SCREEN.set(Screen {
        enter: enter.into_boxed_slice(),
        leave: leave.into_boxed_slice(),
    });
    let gone = GONE.get_or_init(Arc::default);
    signal_hook::flag::register(SIGHUP, gone.clone())?;
    signal_hook::flag::register(SIGTERM, gone.clone())?;
    notice_sigcont()?;
    // SAFETY: the handler reads only statics that are set before and never change, or are
    // atomic, and writes, restores modes and stops the process with direct system calls. It
    // neither allocates nor takes a lock nor panics.
    unsafe {
        signal_hook::low_level::register(SIGTSTP, stop_and_resume)?;
    }
    Ok(())
}

/// From now on, a SIGCONT sets [`CONTINUED`].
///
/// Unlike a handler of signal-hook, this one does not block its signal while it runs. macOS
/// suspends a process a moment after it counts as stopped. If a SIGCONT comes in between, the
/// process is suspended although it does not count as stopped, and if that is at the beginning
/// of the handler in its only thread, a SIGCONT that is blocked there never wakes it again.
fn notice_sigcont() -> io::Result<()> {
    extern "C" fn continued(_: libc::c_int) {
        CONTINUED.store(true, Ordering::Release);
    }
    // SAFETY: zeros are a valid `sigaction` that blocks no signal, and the handler does nothing
    // but to set an atomic.
    let done = unsafe {
        let mut action: libc::sigaction = mem::zeroed();
        action.sa_sigaction = continued as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART | libc::SA_NODEFER;
        libc::sigaction(libc::SIGCONT, &raw const action, ptr::null_mut())
    };
    if done == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// From now on, the board has the terminal in raw mode and its screen, until [`screen_off`].
pub fn screen_on() {
    ON_SCREEN.store(true, Ordering::Release);
}

/// From now on, the board does not have the terminal, for example because an editor has it.
pub fn screen_off() {
    ON_SCREEN.store(false, Ordering::Release);
}

/// Whether the board has just come back from the background. Clears it.
pub fn take_resumed() -> bool {
    RESUMED.swap(false, Ordering::AcqRel)
}

/// Whether the terminal is gone for good, or this process was told so. Always `false` in a
/// command that does not [`watch`]: its input may be a pipe, which ends without any harm.
pub fn is_gone() -> bool {
    GONE.get()
        .is_some_and(|gone| gone.load(Ordering::Relaxed) || has_hung_up(io::stdin().as_fd()))
}

fn has_hung_up(terminal: BorrowedFd<'_>) -> bool {
    // macOS only reports what it is asked for.
    let mut fds = [PollFd::from_borrowed_fd(terminal, PollFlags::HUP)];
    let asked = poll(&mut fds, Some(&Timespec::default()));
    asked.is_ok() && fds[0].revents().contains(PollFlags::HUP)
}

/// Gives the terminal back, stops until a SIGCONT, and takes the terminal again. Without the
/// terminal, as while an editor has it, it only stops.
fn stop_and_resume() {
    CONTINUED.store(false, Ordering::Release);
    if !ON_SCREEN.load(Ordering::Acquire) {
        stop();
        return;
    }
    set_modes(ORIGINAL.get());
    if let Some(screen) = SCREEN.get() {
        write(&screen.leave);
    }
    stop();
    set_modes(RAW.get());
    if let Some(screen) = SCREEN.get() {
        write(&screen.enter);
    }
    RESUMED.store(true, Ordering::Release);
}

/// Stops until a SIGCONT, unless there was one since the SIGTSTP. By itself, it only counts for a
/// process that has stopped already, and this one would wait for another one. To give the
/// terminal back takes a while, above all if nobody reads what is written there.
fn stop() {
    if !CONTINUED.load(Ordering::Acquire) {
        // SIGSTOP cannot be caught, so it stops this process where it is.
        let _ = kill_process(getpid(), Signal::STOP);
    }
}

fn set_modes(modes: Option<&Termios>) {
    if let Some(modes) = modes {
        let _ = tcsetattr(stdin(), OptionalActions::Now, modes);
    }
}

/// Write all of `bytes` to the terminal, also from a signal handler.
fn write(mut bytes: &[u8]) {
    while !bytes.is_empty() {
        match rustix::io::write(stdout(), bytes) {
            Ok(0) => break,
            Ok(written) => bytes = &bytes[written..],
            Err(Errno::INTR) => {}
            Err(_) => break,
        }
    }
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

    /// A board that hangs because of that is too rare for a test to wait for.
    #[test]
    fn a_sigcont_is_not_blocked_while_another_one_is_handled() {
        notice_sigcont().expect("handle it");
        // SAFETY: this only asks for the handler, into a `sigaction` that zeros are valid for.
        let action = unsafe {
            let mut action: libc::sigaction = mem::zeroed();
            let asked = libc::sigaction(libc::SIGCONT, ptr::null(), &raw mut action);
            assert_eq!(asked, 0);
            action
        };
        assert_ne!(action.sa_flags & libc::SA_NODEFER, 0);
    }

    #[test]
    fn a_command_that_does_not_watch_never_loses_its_terminal() {
        assert!(!is_gone());
    }
}
