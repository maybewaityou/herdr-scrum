//! What the agent briefs say about the Completion Report: how a Developer
//! Agent gives one, and what the Reviewer learns from it.

use crate::config::AgentLanguage;
use crate::domain::Completion;

/// The `{report_instructions}` steps of a task brief.
///
/// `scrum` is the command that runs this build (see `own_command`). The board
/// is named because a worktree does not lead the CLI to the right one.
pub(super) fn report_instructions(
    scrum: &str,
    board_slug: &str,
    key: &str,
    language: &AgentLanguage,
) -> String {
    let item = format!("{scrum} --board {board_slug} item");
    if language.is_chinese() {
        format!(
            "\
- 完工后，最后一步运行下面的命令报告完工。它把工作项移到 Review，并保存给审核者看的总结（改了什么、如何验证、还有什么遗留）：\n  \
{item} move {key} review --summary \"...\"\n  \
总结有多行，或含有引号、反引号、`$` 时，改用 `--summary-file -` 从标准输入传入。\n\
- 如果受阻或需要答复，先运行下面的命令记录原因，再提出明确的问题并等待：\n  \
{item} block {key} --reason \"...\"\n  \
得到答复后，先运行下面的命令，再继续工作：\n  \
{item} unblock {key}\n\
- 停下之前必须运行上述命令之一，否则看板会把工作项移到 Review，并标明没有完工报告（Completion Report）。\n"
        )
    } else {
        format!(
            "\
- When the work is finished, report it as your last step. This command moves the item to Review and stores your summary for the reviewer (what you changed, how you verified it, what is left open):\n  \
{item} move {key} review --summary \"...\"\n  \
If the summary has several lines, quotes, backticks or `$`, pass it on stdin with `--summary-file -` instead.\n\
- If you are blocked or need an answer, record the reason first, then ask a clear question and wait:\n  \
{item} block {key} --reason \"...\"\n  \
Once you have the answer, run this before you continue:\n  \
{item} unblock {key}\n\
- Always run one of these commands before you stop. Otherwise the board moves the item to Review and marks it as having no Completion Report.\n"
        )
    }
}

/// The Completion Report as the review brief shows it.
pub(super) fn review_section(completion: Option<&Completion>, language: &AgentLanguage) -> String {
    let zh = language.is_chinese();
    match completion {
        Some(Completion::Reported { summary, .. }) if zh => {
            format!("完工报告（Completion Report；实现 Agent 的自述，需要你核实）：\n{summary}")
        }
        Some(Completion::Reported { summary, .. }) => {
            format!(
                "Completion Report (the implementing agent's own claims, for you to verify):\n{summary}"
            )
        }
        Some(Completion::Missing) if zh => {
            "完工报告（Completion Report）：\n（无）实现 Agent 没有报告完工就停下了，工作可能没有做完。"
                .to_string()
        }
        Some(Completion::Missing) => "Completion Report:\n(none) The implementing agent stopped \
             without reporting completion, so the work may be unfinished."
            .to_string(),
        None if zh => "完工报告（Completion Report）：\n（无）".to_string(),
        None => "Completion Report:\n(none)".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_languages_give_the_same_commands() {
        for language in [AgentLanguage::English, AgentLanguage::Chinese] {
            let text = report_instructions("'/opt/scrum'", "demo", "S-12", &language);
            for command in [
                "\n  '/opt/scrum' --board demo item move S-12 review --summary \"...\"\n",
                "\n  '/opt/scrum' --board demo item block S-12 --reason \"...\"\n",
                "\n  '/opt/scrum' --board demo item unblock S-12\n",
                "`--summary-file -`",
            ] {
                assert!(text.contains(command), "{command} in {text}");
            }
            assert!(text.starts_with("- ") && text.ends_with('\n'), "{text}");
        }
    }

    #[test]
    fn the_reviewer_reads_the_report_or_that_there_is_none() {
        let reported = Completion::Reported {
            event_id: 1,
            at: "2026-12-26T00:00:00Z".to_string(),
            summary: "added a retry".to_string(),
        };
        for (language, none) in [
            (AgentLanguage::English, "(none)"),
            (AgentLanguage::Chinese, "（无）"),
        ] {
            assert!(review_section(Some(&reported), &language).ends_with("\nadded a retry"));
            assert!(review_section(None, &language).ends_with(none));
            let missing = review_section(Some(&Completion::Missing), &language);
            assert!(missing.contains(none) && !missing.ends_with(none));
        }
    }
}
