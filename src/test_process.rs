//! A debug build that tests start ends with the process of the tests, however that one ends.

use std::thread;
use std::time::Duration;

// The module is compiled only into a debug build.
use rustix::process::{Signal, getpid, kill_process};

/// The process of the tests that has started this one. Only a debug build reads it.
pub const TEST_PID: &str = "HERDR_SCRUM_TEST_PID";

/// How often to look whether that process is still there. The tests require that this one ends
/// within ten seconds after it is killed.
const LOOK: Duration = Duration::from_millis(200);

/// How long a SIGTERM may take before this process ends anyhow.
const GRACE: Duration = Duration::from_secs(1);

/// Have this process end once the process of the tests that has started it is gone.
///
/// Nothing happens without [`TEST_PID`] or when it is not the number of a process: a program that
/// no test has started goes on as before. This is only called by a debug build; a release build
/// does not compile the module.
pub fn end_with_test() {
    let Some(test) = std::env::var(TEST_PID)
        .ok()
        .and_then(|pid| pid.parse().ok())
    else {
        return;
    };
    if test == getpid().as_raw_nonzero().get().unsigned_abs() {
        return;
    }
    // The board blocks SIGTSTP in all of its threads, see `terminal::watch`, and a thread
    // inherits the mask of the one that starts it. So this one blocks it while the thread begins.
    let _ = crate::terminal::hold_sigtstp();
    let _ = thread::Builder::new()
        .name("the test process".to_string())
        .spawn(move || {
            while crate::process_list::read(test).is_some() {
                thread::sleep(LOOK);
            }
            // A board that watches its terminal ends cleanly on a SIGTERM.
            let _ = kill_process(getpid(), Signal::TERM);
            thread::sleep(GRACE);
            // If the signal did not end it, it has to end in any case.
            std::process::exit(0);
        });
    let _ = crate::terminal::release_sigtstp();
}
