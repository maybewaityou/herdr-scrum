//! The signal handlers of the processes that tests start. The integration tests include
//! this file as well.

use std::io;
use std::os::unix::process::CommandExt;
use std::process::Command;

/// Have `command` start with the default handler for the signals that a background shell or
/// `nohup` lets the tests ignore: `INT`, `HUP`, `TERM` and `QUIT`.
///
/// A non-interactive shell leaves the commands that it starts in the background with `INT`
/// and `QUIT` ignored, and `nohup` adds `HUP`. A program keeps an ignored signal when it
/// runs another one. So a test that runs in the background, such as `(cargo test …) &`, gives
/// its children these signals ignored, and a test that sends one of them waits for an end
/// that never comes.
pub fn restore_default_handlers(command: &mut Command) {
    // SAFETY: between fork and exec only async-signal-safe functions may be called.
    // `sigaction` and `sigemptyset` are, and turning an error into an `io::Error` allocates
    // nothing.
    unsafe {
        command.pre_exec(|| {
            for signal in [libc::SIGINT, libc::SIGHUP, libc::SIGTERM, libc::SIGQUIT] {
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
