//! The signal handlers of the processes that tests start. The integration tests include
//! this file as well.

use std::io;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::OnceLock;

/// The signals that a non-interactive shell leaves ignored in a command that runs in the
/// background, or that `nohup` adds.
const SIGNALS: [libc::c_int; 4] = [libc::SIGINT, libc::SIGHUP, libc::SIGTERM, libc::SIGQUIT];

/// Have `command` start with the default handler for the signals that a background shell or
/// `nohup` lets the tests ignore: `INT`, `HUP`, `TERM` and `QUIT`.
///
/// A non-interactive shell leaves the commands that it starts in the background with `INT`
/// and `QUIT` ignored, and `nohup` adds `HUP`. A program keeps an ignored signal when it
/// runs another one. So a test that runs in the background, such as `(cargo test …) &`, gives
/// its children these signals ignored, and a test that sends one of them waits for an end
/// that never comes.
///
/// Only when this process ignores one of them is anything done. Otherwise the children
/// inherit the default handler anyway, and leaving `pre_exec` alone lets the standard library
/// start them with `posix_spawn` on Linux: with `pre_exec` it has to `fork`, and every child
/// copies the memory of the whole test process while the other threads wait.
pub fn restore_default_handlers(command: &mut Command) {
    if !any_ignored() {
        return;
    }
    // SAFETY: between fork and exec only async-signal-safe functions may be called.
    // `sigaction` and `sigemptyset` are, and turning an error into an `io::Error` allocates
    // nothing.
    unsafe {
        command.pre_exec(|| {
            for signal in SIGNALS {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = libc::SIG_DFL;
                libc::sigemptyset(&mut action.sa_mask);
                if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

/// Whether this process ignores any of [`SIGNALS`]. Asked once: what a process ignores stays
/// the same while it runs.
fn any_ignored() -> bool {
    static IGNORED: OnceLock<bool> = OnceLock::new();
    *IGNORED.get_or_init(|| {
        SIGNALS.into_iter().any(|signal| {
            // SAFETY: a query with a null action only writes the current one into `old`.
            let mut old: libc::sigaction = unsafe { std::mem::zeroed() };
            let asked = unsafe { libc::sigaction(signal, std::ptr::null(), &mut old) };
            asked == 0 && old.sa_sigaction == libc::SIG_IGN
        })
    })
}
