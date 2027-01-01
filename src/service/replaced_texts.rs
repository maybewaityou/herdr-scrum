//! What the review brief says about a description or acceptance criteria that somebody has changed
//! after the work on the item had begun.
//!
//! Anybody can edit an item at any time, also the agent whose work is judged by its criteria. With
//! `review.auto_done`, nobody but the Reviewer would notice if it has made them weaker.

use crate::config::AgentLanguage;
use crate::domain::{EditedField, Replaced, quoted};

/// The earlier texts, for the Reviewer to judge whether the changes are justified. Empty without
/// any. `show_item` is the command that shows the history of the item.
pub(super) fn review_brief_section(
    replaced: &[Replaced],
    show_item: &str,
    language: &AgentLanguage,
) -> String {
    if replaced.is_empty() {
        return String::new();
    }
    let zh = language.is_chinese();
    let mut section = if zh {
        "开始之后的改动：这个工作项开始之后，上面的验收标准或描述被改过。下面是改之前的内容，\
         每一行都以 `>` 开头：\n\n"
    } else {
        "Changed after the start: the acceptance criteria or the description above were changed \
         after the work on this item had begun. This is what they said before, each line with a \
         `>` in front:\n\n"
    }
    .to_string();
    for change in replaced {
        let field = match (change.field, zh) {
            (EditedField::Acceptance, true) => "验收标准",
            (EditedField::Acceptance, false) => "Acceptance criteria",
            (_, true) => "描述",
            (_, false) => "Description",
        };
        let by = match (change.by_human, zh) {
            (true, true) => "由人修改",
            (true, false) => "by a human",
            (false, true) => "由 Agent 修改，不是人",
            (false, false) => "by an agent, not by a human",
        };
        let none = if zh { "（无）" } else { "(none)" };
        let before = quoted(change.before.as_deref().unwrap_or(none));
        let at = &change.at;
        section.push_str(&if zh {
            format!("{field}（{at} {by}）之前：\n{before}\n\n")
        } else {
            format!("{field} before the change at {at} {by}:\n{before}\n\n")
        });
    }
    section.push_str(&if zh {
        format!(
            "请判断这些改动是否合理；改动的历史见 `{show_item}`。人做的改动是人的决定，按现在的内容审核。\
             Agent 做的改动要有你能核实的理由；“工作没有达到原来的要求”不是理由。\
             如果它放宽或去掉了要求而没有这样的理由，就按改之前的内容审核：没有达到时驳回，\
             并在 `--note` 里写明是哪一条要求。\n\n"
        )
    } else {
        format!(
            "Judge whether these changes are justified; `{show_item}` has their history. A change by \
             a human is their decision: review against the text as it is now. A change by an agent \
             needs a reason that you can verify, and \"the work does not meet the earlier text\" is \
             not one. If it made a requirement weaker or dropped it without such a reason, review \
             against the earlier text: reject the work if it does not meet that, and name the \
             requirement in the `--note`.\n\n"
        )
    });
    section
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replaced(field: EditedField, before: Option<&str>, by_human: bool) -> Replaced {
        Replaced {
            field,
            before: before.map(str::to_string),
            by_human,
            at: "2027-01-01T10:00:00Z".to_string(),
        }
    }

    #[test]
    fn the_reviewer_reads_each_earlier_text_and_who_changed_it() {
        let changes = [
            replaced(
                EditedField::Acceptance,
                Some("- fast\n\nRules:\n- safe"),
                false,
            ),
            replaced(EditedField::Acceptance, None, true),
            replaced(EditedField::Description, Some("why"), false),
        ];
        for (language, parts) in [
            (
                AgentLanguage::English,
                [
                    "\n\nAcceptance criteria before the change at 2027-01-01T10:00:00Z by an \
                     agent, not by a human:\n> - fast\n>\n> Rules:\n> - safe\n\n",
                    "\n\nAcceptance criteria before the change at 2027-01-01T10:00:00Z by a \
                     human:\n> (none)\n\n",
                    "\n\nDescription before the change at 2027-01-01T10:00:00Z by an agent, \
                     not by a human:\n> why\n\n",
                    "`scrum item show S-1` has their history",
                    "review against the earlier text",
                ],
            ),
            (
                AgentLanguage::Chinese,
                [
                    "\n\n验收标准（2027-01-01T10:00:00Z 由 Agent 修改，不是人）之前：\n\
                     > - fast\n>\n> Rules:\n> - safe\n\n",
                    "\n\n验收标准（2027-01-01T10:00:00Z 由人修改）之前：\n> （无）\n\n",
                    "\n\n描述（2027-01-01T10:00:00Z 由 Agent 修改，不是人）之前：\n> why\n\n",
                    "历史见 `scrum item show S-1`",
                    "按改之前的内容审核",
                ],
            ),
        ] {
            let show = "scrum item show S-1";
            assert_eq!(review_brief_section(&[], show, &language), "");
            let section = review_brief_section(&changes, show, &language);
            let at = parts.map(|part| {
                let at = section.find(part);
                at.unwrap_or_else(|| panic!("no {part} in {section}"))
            });
            assert!(at.is_sorted(), "{at:?}: {section}");
            assert!(section.ends_with("\n\n"), "{section}");
        }
    }
}
