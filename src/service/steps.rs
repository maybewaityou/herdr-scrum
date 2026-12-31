//! The Steps of an item: how a Developer Agent reports them, and what its brief says about that.

use crate::config::Config;
use crate::domain::{Board, Item, Steps};
use crate::herdr::Herdr;
use crate::store::{Store, StoreError};

use super::badges::{refresh_item_badges, refresh_workspace_summary};
use super::finalize::own_command;
use super::start::StartOptions;

/// Take down how far the agent of an item In Progress says that it has come. That changes neither
/// the status nor the history of the item, unless its agent had to get approval for this.
/// `caller_pane` is the Herdr pane the request comes from; see [`Store::report_steps`].
pub fn report_steps(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    steps: Steps,
    caller_pane: Option<&str>,
) -> Result<Item, StoreError> {
    let before = store.get_item(board.id, key)?;
    let item = store.report_steps(board.id, key, steps, caller_pane)?;
    if before.is_some_and(|before| before.status != item.status) {
        // The next sync finds nothing to change, so it would leave the badges as they are.
        let herdr = Herdr::new();
        let mode = config.workspace_mode_of(board, &item);
        refresh_item_badges(&herdr, store, &item, mode);
        refresh_workspace_summary(&herdr, store, board, config.workspace_mode_for(&board.slug));
    }
    Ok(item)
}

/// When an agent is told about its Steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Round {
    /// In its brief.
    New,
    /// It has worked on the item before, and its Steps from then are gone.
    Again,
}

/// The `{steps_instructions}` of a task brief for an agent that works on `item` as `options` say,
/// and the same for a Rework message.
///
/// Empty for an item that another Machine has dispatched to this computer: the Steps would stay
/// here, where nobody looks for them.
pub(super) fn steps_instructions(
    board: &Board,
    item: &Item,
    round: Round,
    options: &StartOptions,
) -> String {
    if options.hub_base.is_some() {
        return String::new();
    }
    let (scrum, slug, key) = (own_command(), &board.slug, &item.key);
    let command = format!("{scrum} --board {slug} item steps {key} 0/N");
    if options.language.is_chinese() {
        instructions_zh(&command, round)
    } else {
        instructions(&command, round)
    }
}

fn instructions(command: &str, round: Round) -> String {
    let start = match round {
        Round::New => "At the start, divide the work",
        Round::Again => {
            "The steps that you reported before are gone, so report them anew: at the start, \
             divide the Rework"
        }
    };
    format!(
        "\
- {start} into 3 to 8 steps and report `0/N` with the command below, where N is how many there are. Report again after each step, for example `1/N` after the first one. The human then sees on the board how far you are. If the command fails, leave it at that and go on with the work:\n  \
{command}\n"
    )
}

fn instructions_zh(command: &str, round: Round) -> String {
    let start = match round {
        Round::New => "开始时把工作分成 3 到 8 步",
        Round::Again => "以前报告的步数已经清掉，请重新报告：开始时把这次返工分成 3 到 8 步",
    };
    format!(
        "\
- {start}，用下面的命令报告 `0/N`（N 是一共几步）；每做完一步再报告一次，例如做完第一步时是 `1/N`。这样人在看板上能看到你做到哪里了。这条命令失败时不用处理，接着工作：\n  \
{command}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_languages_give_the_same_command_in_every_round() {
        let command = "'/opt/scrum' --board demo item steps S-12 0/N";
        for write in [instructions, instructions_zh] {
            let [new, again] = [Round::New, Round::Again].map(|round| write(command, round));
            assert_ne!(new, again);
            for text in [new, again] {
                assert!(text.starts_with("- "), "{text}");
                assert!(text.ends_with(&format!("\n  {command}\n")), "{text}");
                assert!(text.contains("`0/N`") && text.contains("`1/N`"), "{text}");
                assert!(text.contains("3 ") && text.contains(" 8 "), "{text}");
            }
        }
    }
}
