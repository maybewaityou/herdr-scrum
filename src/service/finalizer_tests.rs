//! `item finalize test`: how a Finalizer runs its tests, so that the board knows that it waits for
//! them (ADR 0003).
//!
//! An agent can run a command in the background and end its turn until that has ended. Herdr then
//! says the same as for one that has stopped. What else goes on in its pane does not tell them
//! apart: a server that somebody has left running looks like a test.
//!
//! So the process that runs the test holds a lock, which the system releases however that process
//! ends. What the test leaves running does not have the lock.

use std::process::{Command, ExitStatus};

use anyhow::{Context, anyhow};

use super::auto_review::tab::Alive;
use super::prepare_ahead;
use crate::config::Config;
use crate::domain::Board;
use crate::herdr::Herdr;
use crate::process;
use crate::store::Store;

fn lock_name(test: i64) -> String {
    format!("finalizer-test-{test}")
}

/// Run a test of the Finalizer that has the `token`, to its end. It has the input, the output and
/// the directory of this process.
///
/// It is when the first one begins that the next item of the Merge Queue can be Prepared Ahead.
pub fn run(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    token: &str,
    command: &[String],
) -> anyhow::Result<ExitStatus> {
    let test = store.new_finalizer_test(board.id, key, token)?;
    // In this order: a test that goes on without the lock looks like one that was killed.
    let alive = Alive::hold(store, &lock_name(test))
        .context("lock the test")?
        .ok_or_else(|| anyhow!("another process has the lock of this test"))?;
    store.begin_finalizer_test(test)?;
    // The sandbox of the Finalizer may not allow that. Then it is up to the next sync.
    let _ = prepare_ahead::prepare_next(store, &Herdr::new(), board, config);
    // `env` takes settings such as `RUST_TEST_THREADS=6` before the command, as a shell does.
    let status = process::status(Command::new("env").arg("--").args(command));
    // If this fails, the next sync finds that nobody has the lock.
    let _ = store.end_finalizer_test(test);
    drop(alive);
    status.context("run the test")
}

/// End the tests whose process is gone. In the database they go on, and their Finalizer would seem
/// to wait for them.
pub(super) fn end_abandoned(store: &Store, board: &Board) -> anyhow::Result<()> {
    for test in store.open_finalizer_tests(board.id)? {
        let lock = lock_name(test);
        if !Alive::is_held(store, &lock) {
            store.end_finalizer_test(test)?;
            Alive::forget(store, &lock);
        }
    }
    Ok(())
}
