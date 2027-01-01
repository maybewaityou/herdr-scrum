//! `item review test`, `item finalize test` and `item test`: how a Reviewer, a Finalizer and a
//! Developer Agent run what they wait for, so that the board knows that they do (ADR 0002 and ADR
//! 0003).
//!
//! An agent can run a command in the background and end its turn until that has ended. Herdr then
//! says the same as for one that has stopped. What else goes on in its pane does not tell them
//! apart: a server that somebody has left running looks like a test.
//!
//! So the process that runs the test holds a lock, which the system releases however that process
//! ends. What the test leaves running does not have the lock.

use std::collections::HashSet;
use std::process::{Command, ExitStatus};

use anyhow::{Context, anyhow};

use super::after_checks;
use super::auto_review::tab::Alive;
use super::prepare_ahead;
use crate::config::{AgentLanguage, Config};
use crate::domain::Board;
use crate::herdr::Herdr;
use crate::process;
use crate::store::{AgentStateUpdate, Store, StoreError, Tester};

/// Like the table, it is named after the Finalizer, which was the first to have tests. One that
/// goes on during an update still counts, because the name has stayed.
fn lock_name(test: i64) -> String {
    format!("finalizer-test-{test}")
}

/// The test counts from now on, until [`end`] or the end of this process.
fn begin(store: &Store, test: i64) -> anyhow::Result<Alive> {
    // In this order: a test that goes on without the lock looks like one that was killed.
    let alive = Alive::hold(store, &lock_name(test))
        .context("lock the test")?
        .ok_or_else(|| anyhow!("another process has the lock of this test"))?;
    store.begin_agent_test(test)?;
    Ok(alive)
}

fn end(
    store: &Store,
    board: &Board,
    config: &Config,
    item_id: Option<i64>,
    test: i64,
    alive: Alive,
) {
    // If this fails, the next sync finds that nobody has the lock.
    let ended = store.end_agent_test(test);
    drop(alive);
    if ended.is_ok()
        && let Some(item_id) = item_id
    {
        let _ = after_checks::checks_ended(store, board, config, item_id);
    }
}

/// The item that the test belongs to, while it can be found.
fn item_of(store: &Store, board: &Board, key: &str) -> Option<i64> {
    store
        .get_item(board.id, key)
        .ok()
        .flatten()
        .map(|item| item.id)
}

/// Run a command to its end, with the input, the output and the directory of this process.
fn execute(command: &[String]) -> anyhow::Result<ExitStatus> {
    // `env` takes settings such as `RUST_TEST_THREADS=6` before the command, as a shell does.
    process::status(Command::new("env").arg("--").args(command)).context("run the test")
}

/// Run a test of the agent that has the `token`, as [`execute`] does.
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
    let item_id = item_of(store, board, key);
    let test = store.new_agent_test(board.id, tester, key, token)?;
    let alive = begin(store, test)?;
    if tester == Tester::Finalizer {
        // Its sandbox may not allow that. Then it is up to the next sync.
        let _ = prepare_ahead::prepare_next(store, &Herdr::new(), board, config);
    }
    let status = execute(command);
    end(store, board, config, item_id, test, alive);
    status
}

/// Run what the Developer Agent of the item `key` waits for, as [`execute`] does. `place` is the
/// board, if that could be opened.
///
/// The command is part of the work, whatever the board says. So it runs without a word if nobody
/// can take it down, as in a sandbox, or if nobody works on the item. The agent then counts as
/// stopped when it ends its turn, as it would without this.
pub fn run_for_item(
    place: Option<(Store, Board)>,
    config: &Config,
    key: &str,
    command: &[String],
) -> anyhow::Result<ExitStatus> {
    let begun = place.and_then(|(mut store, board)| {
        let item_id = item_of(&store, &board, key);
        let test = store.new_item_test(board.id, key).ok()??;
        let alive = begin(&store, test).ok()?;
        Some((store, board, item_id, test, alive))
    });
    let status = execute(command);
    if let Some((store, board, item_id, test, alive)) = begun {
        end(&store, &board, config, item_id, test, alive);
    }
    status
}

/// The items of a board whose Developer Agents, which Herdr lists like this now, have ended their
/// turn to wait for what they run with [`run_for_item`].
pub(super) fn awaited_by_developers(
    store: &Store,
    board: &Board,
    updates: &[AgentStateUpdate],
    config: &Config,
) -> Result<HashSet<i64>, StoreError> {
    let tests = store.agents_waiting_for_tests(board.id, updates, config.agent_test_limit())?;
    // No sync may have seen yet that a process is gone.
    let running = tests
        .into_iter()
        .filter(|(_, test)| Alive::is_held(store, &lock_name(*test)));
    Ok(running.map(|(item_id, _)| item_id).collect())
}

/// End the tests whose process is gone. In the database they go on, and their agent would seem to
/// wait for them.
pub(super) fn end_abandoned(store: &Store, board: &Board, config: &Config) -> anyhow::Result<()> {
    for (test, item_id) in store.open_agent_tests_with_items(board.id)? {
        let lock = lock_name(test);
        if !Alive::is_held(store, &lock) {
            store.end_agent_test(test)?;
            Alive::forget(store, &lock);
            let _ = after_checks::checks_ended(store, board, config, item_id);
        }
    }
    Ok(())
}

/// The rule for tests in the brief of an agent. `test_command` is the command that it runs each of
/// them with, up to the `--`. `max_mins` is how long the board waits for one, and only another
/// time than the default is named.
pub(super) fn brief_rule(
    tester: Tester,
    test_command: &str,
    language: &AgentLanguage,
    max_mins: u64,
) -> String {
    let limit = limit_sentence(language, max_mins);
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
自己不会结束的命令（例如开发服务器）不要这样运行。{limit}"
        );
    }
    let otherwise = match tester {
        Tester::Reviewer => "ends the automatic review and leaves the item to the human",
        Tester::Finalizer => "tells the human and starts to merge the next item",
    };
    let limit = if limit.is_empty() {
        limit
    } else {
        format!(" {limit}")
    };
    format!(
        "Run each test or build command like this, also in the background:\n  \
{test_command} <command>\n  \
The board then knows that you wait for it, even if you end your turn meanwhile. Go on within a \
minute after it has ended. Otherwise the board takes you for stopped, {otherwise}. Output and \
exit code are those of the command. Write shell syntax such as a pipe as `sh -c '...'`. Do not run \
anything like this that does not end by itself, such as a server.{limit}"
    )
}

/// The sentence that a brief adds about how long the board waits for a test, when the human has
/// set another time than the default. Empty otherwise, so that the brief does not get longer for
/// those who did not set it.
pub(super) fn limit_sentence(language: &AgentLanguage, max_mins: u64) -> String {
    if max_mins == crate::config::DEFAULT_AGENT_TEST_MAX_MINS {
        return String::new();
    }
    if language.is_chinese() {
        format!("看板最多等它 {max_mins} 分钟。")
    } else {
        format!("The board waits for it for at most {max_mins} minutes.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DEFAULT_AGENT_TEST_MAX_MINS;

    #[test]
    fn the_brief_names_the_limit_only_when_it_is_not_the_default() {
        for language in [AgentLanguage::English, AgentLanguage::Chinese] {
            for tester in [Tester::Reviewer, Tester::Finalizer] {
                let default = brief_rule(
                    tester,
                    "item test S-1 --",
                    &language,
                    DEFAULT_AGENT_TEST_MAX_MINS,
                );
                assert!(!default.contains("60"), "{default}");
                let custom = brief_rule(tester, "item test S-1 --", &language, 90);
                assert!(custom.contains("90"), "{custom}");
                assert!(custom.len() > default.len(), "{custom}");
            }
        }
    }
}
