//! Whether the board still has its terminal, and how it gets it back.
//!
//! The terminal goes when its window is closed, SSH loses the connection or the pane
//! disappears. Usually the system tells that with a SIGHUP, but only the first process of a
//! terminal and the ones in its foreground. Whoever else only notices it when reading: from
//! then on, there is always the end of the input to read.
//!
//! A SIGTERM ends the board in the same way as a lost terminal: it tidies up and gives the
//! terminal back.
//!
//! A SIGTSTP stops the process in the background. Before it stops, it gives the terminal back
//! like it does for an editor, and it takes the terminal again once it goes on after a SIGCONT.
//! No handler gets the SIGTSTP: it would have to stop the process by itself, and a SIGCONT that
//! came shortly before that would be lost. Instead all threads block the signal, and the board
//! looks for it between two frames, see [`stop_if_asked`].

use std::io;
use std::mem;
use std::os::fd::{AsFd, BorrowedFd};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::{Errno, retry_on_intr};
use rustix::stdio::{stdin, stdout};
use rustix::termios::{OptionalActions, Termios, tcgetattr, tcsetattr};
use signal_hook::consts::{SIGHUP, SIGTERM};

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
/// Whether the board has just come back from the background, so it has to draw again.
static RESUMED: AtomicBool = AtomicBool::new(false);
/// Whether there was a SIGCONT since [`stop_if_asked`] has begun to look for a SIGTSTP.
static CONTINUED: AtomicBool = AtomicBool::new(false);

/// From now on, a SIGHUP or a SIGTERM does not kill this process, and [`is_gone`] has to be
/// asked again and again. A SIGTSTP has to wait for [`stop_if_asked`]. What this process starts
/// still gets the signals as usual.
///
/// This has to come before any other thread starts: one that does not block SIGTSTP would let it
/// stop the process at once.
///
/// `enter` and `leave` are the sequences that take the screen from the shell and give it back.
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
    hold_sigtstp()
}

/// Whether the threads of this process hold a SIGTSTP back, and so would all that they start.
pub fn holds_sigtstp() -> bool {
    SCREEN.get().is_some()
}

/// Have a SIGTSTP do what it does to every program while this thread does `work`, which is to wait
/// for an editor. Many editors send it to all that runs in their terminal, also to the board: if
/// that comes from a shell, both have to stop before the shell takes the terminal.
///
/// Threads that start in there do not hold the signal back either, so none may outlive it.
pub fn with_usual_sigtstp<T>(work: impl FnOnce() -> T) -> T {
    if !holds_sigtstp() {
        return work();
    }
    let _ = release_sigtstp();
    let result = work();
    let _ = hold_sigtstp();
    result
}

/// From now on, a SIGTSTP waits until this thread calls [`stop_if_asked`]. So the board always has
/// the time to give its terminal back.
pub fn hold_sigtstp() -> io::Result<()> {
    set_sigtstp_mask(libc::SIG_BLOCK)
}

/// From now on, a SIGTSTP does what it does to every program, also one that has been waiting.
pub fn release_sigtstp() -> io::Result<()> {
    set_sigtstp_mask(libc::SIG_UNBLOCK)
}

fn set_sigtstp_mask(how: libc::c_int) -> io::Result<()> {
    // SAFETY: `sigemptyset` makes a valid set of the zeros, and all of these functions may be
    // called at any time, also between fork and exec.
    let error = unsafe {
        let mut signals: libc::sigset_t = mem::zeroed();
        libc::sigemptyset(&raw mut signals);
        libc::sigaddset(&raw mut signals, libc::SIGTSTP);
        libc::pthread_sigmask(how, &raw const signals, ptr::null_mut())
    };
    if error == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(error))
    }
}

/// Whether a SIGTSTP waits, and no SIGCONT has come after it.
fn is_asked_to_stop() -> bool {
    // SAFETY: as above.
    unsafe {
        let mut signals: libc::sigset_t = mem::zeroed();
        libc::sigemptyset(&raw mut signals);
        libc::sigpending(&raw mut signals) == 0
            && libc::sigismember(&raw const signals, libc::SIGTSTP) == 1
    }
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

/// Whether the board has just come back from the background. Clears it.
pub fn take_resumed() -> bool {
    RESUMED.swap(false, Ordering::AcqRel)
}

/// Whether the terminal is gone for good, or this process was told so. Always `false` in a
/// command that does not [`watch`]: its input may be a pipe, which ends without any harm.
pub fn is_gone() -> bool {
    GONE.get()
        .is_some_and(|gone| gone.load(Ordering::Relaxed) || has_hung_up(io::stdin().as_fd(), NOW))
}

const NOW: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 0,
};

/// Whether the terminal hangs up within `limit`, or before the next signal.
fn has_hung_up(terminal: BorrowedFd<'_>, limit: Timespec) -> bool {
    // macOS only reports what it is asked for.
    let mut fds = [PollFd::from_borrowed_fd(terminal, PollFlags::HUP)];
    let asked = poll(&mut fds, Some(&limit));
    asked.is_ok() && fds[0].revents().contains(PollFlags::HUP)
}

/// If there was a SIGTSTP, give the terminal back, stop until a SIGCONT and take the terminal
/// again. Returns whether that has happened; then [`take_resumed`] says so as well.
///
/// A SIGCONT without a SIGTSTP of ours comes after a SIGSTOP, which cannot be caught, or from
/// another program. The shell may have taken the terminal meanwhile, so this process takes it
/// again in raw mode and draws once more, as after a SIGTSTP.
///
/// No SIGCONT gets lost, however soon it comes after the SIGTSTP. With it, the system drops a
/// SIGTSTP that still waits, so this process either has not stopped yet and never does, or it has
/// stopped already and goes on.
pub fn stop_if_asked() -> bool {
    let Some(screen) = SCREEN.get() else {
        return false;
    };
    // Before it looks: a SIGCONT from before the SIGTSTP does not count, and none has come
    // since if that still waits.
    let continued = CONTINUED.swap(false, Ordering::AcqRel);
    if !is_asked_to_stop() {
        if !continued || is_gone() {
            return false;
        }
        set_modes(RAW.get());
        write(&screen.enter);
        RESUMED.store(true, Ordering::Release);
        return true;
    }
    set_modes(ORIGINAL.get());
    write(&screen.leave);
    // It stops in here, for as long as nobody wants it to go on.
    let _ = release_sigtstp();
    let _ = hold_sigtstp();
    // If there is no shell that could have it go on, as in a pane of its own, the system does not
    // stop any process for a SIGTSTP. Then it waits for the SIGCONT by itself.
    while !CONTINUED.load(Ordering::Acquire) && !is_gone() {
        // A signal ends this. One that comes right before it is noticed soon enough.
        has_hung_up(io::stdin().as_fd(), LOOK);
    }
    // It has used that SIGCONT; the next one is for a stop of its own.
    CONTINUED.store(false, Ordering::Release);
    if !is_gone() {
        set_modes(RAW.get());
        write(&screen.enter);
        RESUMED.store(true, Ordering::Release);
    }
    true
}

/// How often a board that waits for a SIGCONT looks for it, if it has just missed the signal.
const LOOK: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 100_000_000,
};

fn set_modes(modes: Option<&Termios>) {
    if let Some(modes) = modes {
        // In the background, it stops here until it is in the foreground.
        let _ = retry_on_intr(|| tcsetattr(stdin(), OptionalActions::Now, modes));
    }
}

/// Write all of `bytes` to the terminal.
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

        assert!(!has_hung_up(terminal.as_fd(), NOW));
        rustix::io::write(&user, b"unread\n").expect("press keys");
        assert!(
            !has_hung_up(terminal.as_fd(), NOW),
            "there is something to read"
        );
        drop(user);
        // Another test may just be starting a process, which has it until it is replaced.
        // The deadline only keeps a broken test from hanging; a busy machine can take long.
        let start = std::time::Instant::now();
        while !has_hung_up(terminal.as_fd(), NOW) {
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
