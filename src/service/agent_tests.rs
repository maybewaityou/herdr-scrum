//! `item review test` and `item finalize test`: how a Reviewer and a Finalizer run their tests, so
//! that the board knows that they wait for them (ADR 0002 and ADR 0003).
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
use crate::config::{AgentLanguage, Config};
use crate::domain::Board;
use crate::herdr::Herdr;
use crate::process;
use crate::store::{Store, Tester};

/// Like the table, it is named after the Finalizer, which was the first to have tests. One that
/// goes on during an update still counts, because the name has stayed.
fn lock_name(test: i64) -> String {
    format!("finalizer-test-{test}")
}

/// Run a test of the agent that has the `token`, to its end. It has the input, the output and the
/// directory of this process.
///
/// It is when the first one of a merge begins that the next item of the Merge Queue can be
/// Prepared Ahead.
pub fn run(
    store: &mut Store,
    board: &Board,
    config: &Config,
    tester: Tester,
    key: &str,
    token: &str,
    command: &[String],
) -> anyhow::Result<ExitStatus> {
    let test = store.new_agent_test(board.id, tester, key, token)?;
    // In this order: a test that goes on without the lock looks like one that was killed.
    let alive = Alive::hold(store, &lock_name(test))
        .context("lock the test")?
        .ok_or_else(|| anyhow!("another process has the lock of this test"))?;
    store.begin_agent_test(test)?;
    if tester == Tester::Finalizer {
        // Its sandbox may not allow that. Then it is up to the next sync.
        let _ = prepare_ahead::prepare_next(store, &Herdr::new(), board, config);
    }
    // `env` takes settings such as `RUST_TEST_THREADS=6` before the command, as a shell does.
    let status = process::status(Command::new("env").arg("--").args(command));
    // If this fails, the next sync finds that nobody has the lock.
    let _ = store.end_agent_test(test);
    drop(alive);
    status.context("run the test")
}

/// End the tests whose process is gone. In the database they go on, and their agent would seem to
/// wait for them.
pub(super) fn end_abandoned(store: &Store, board: &Board) -> anyhow::Result<()> {
    for test in store.open_agent_tests(board.id)? {
        let lock = lock_name(test);
        if !Alive::is_held(store, &lock) {
            store.end_agent_test(test)?;
            Alive::forget(store, &lock);
        }
    }
    Ok(())
}

/// The rule for tests in the brief of an agent. `test_command` is the command that it runs each of
/// them with, up to the `--`.
pub(super) fn brief_rule(tester: Tester, test_command: &str, language: &AgentLanguage) -> String {
    if language.is_chinese() {
        let otherwise = match tester {
            Tester::Reviewer => "停止自动审核，并交给人处理",
            Tester::Finalizer => "告诉人，并开始合并下一项",
        };
        return format!(
            "每条测试或构建命令都这样运行，放在后台也一样：\n  \
{test_command} <命令>\n  \
这样看板知道你在等它，等它时结束这一轮也不算停下；它结束后，你要在一分钟内继续。\
否则看板会当成你停下了：{otherwise}。\
它的输出和退出码就是那条命令的。管道等 shell 语法写成 `sh -c '...'`。\
自己不会结束的命令（例如开发服务器）不要这样运行。"
        );
    }
    let otherwise = match tester {
        Tester::Reviewer => "ends the automatic review and leaves the item to the human",
        Tester::Finalizer => "tells the human and starts to merge the next item",
    };
    format!(
        "Run each test or build command like this, also in the background:\n  \
{test_command} <command>\n  \
The board then knows that you wait for it, even if you end your turn meanwhile. Go on within a \
minute after it has ended. Otherwise the board takes you for stopped, {otherwise}. Output and \
exit code are those of the command. Write shell syntax such as a pipe as `sh -c '...'`. Do not run \
anything like this that does not end by itself, such as a server."
    )
}
