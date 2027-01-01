//! What a brief says about the end of the work on an item, before it is reported: the
//! commit, the merge of the Base Branch and the checks.

use crate::config::{AgentLanguage, WorkspaceMode};
use crate::domain::DodItem;

/// What the steps depend on.
pub(super) struct Finish<'a> {
    pub mode: WorkspaceMode,
    pub dod: &'a [DodItem],
    /// The Base Branch, if a Finalizer will merge the item into it.
    pub merged_into: Option<&'a str>,
    /// Whether the agent merges the Base Branch before anything else, as after a merge that has
    /// failed. The Rework says so, and these steps do not ask for it a second time.
    pub is_merged_first: bool,
}

impl Finish<'_> {
    /// The steps, each one or more lines that begin with a dash. `scrum` is the command
    /// that runs this build, see `own_command`.
    ///
    /// Only `worktree` mode has any. There the reviewer diff and the finalize merge read
    /// the item's branch, so uncommitted work is invisible to both. `shared` and
    /// `per-item` work in the board's checkout, where the reviewer reads the working tree
    /// and finalize has no branch to merge, so a commit is optional (and forcing one could
    /// sweep in another item's in-flight changes).
    ///
    /// With checks, the agent runs them once, on its last commit: their result counts for
    /// that commit, and Automatic Review does not run them again. It merges the Base Branch
    /// once before that, and does not follow what is new there afterwards: each time, all
    /// checks would run again, and the Finalizer merges and tests the newest one anyway. The
    /// price is that a conflict with that only shows then.
    pub fn steps(
        &self,
        scrum: &str,
        board_slug: &str,
        key: &str,
        language: &AgentLanguage,
    ) -> Vec<String> {
        if self.mode != WorkspaceMode::Worktree {
            return Vec::new();
        }
        let zh = language.is_chinese();
        let commit = if zh { COMMIT_ZH } else { COMMIT }.to_string();
        if self.dod.iter().all(|entry| entry.check().is_none()) {
            return vec![commit];
        }
        let check = format!("{scrum} --board {board_slug} item check {key}");
        let mut steps = vec![
            if zh { FEW_TESTS_ZH } else { FEW_TESTS }.to_string(),
            commit,
        ];
        let to_merge = self.merged_into.filter(|_| !self.is_merged_first);
        steps.extend(to_merge.map(|base| merge_step(base, zh)));
        let mut check = check_step(&check, zh);
        if let Some(base) = self.merged_into {
            check.push_str(&no_second_merge(base, zh));
        }
        steps.push(check);
        steps
    }
}

const COMMIT: &str = "\
- Commit the completed work on the item's branch with a clear message; the review and finalize merge are based on commits, not the working tree. Stage only files that belong to this item.\n";

const COMMIT_ZH: &str = "\
- 用清晰的提交信息把已完成的工作提交到该工作项的分支上；审核与终结合并基于提交而非工作区。只暂存属于该工作项的文件。\n";

const FEW_TESTS: &str = "\
- While you work, run only the tests that have to do with your changes. All checks of the Definition of Done run together once, at the end.\n";

const FEW_TESTS_ZH: &str = "\
- 改的过程中只运行和改动有关的测试。完成定义的全部校验留到最后一起运行一次。\n";

fn merge_step(base: &str, zh: bool) -> String {
    if zh {
        format!(
            "\
- 提交之后、校验之前，在工作项的检出目录里运行一次 `git merge {base}`，把基础分支合入工作项的分支，这样校验的是合在一起的代码。有冲突就解决并提交，保留双方改动的意图；不要变基。次序是：提交 → 合并一次 → 校验 → 马上报告。\n"
        )
    } else {
        format!(
            "\
- After the commit and before the checks, run `git merge {base}` once in the item's checkout. It brings the Base Branch into the item's branch, so that the checks run on both together. Resolve conflicts so that both sides keep doing what they were meant to, and commit the result; do not rebase. The order is: commit, merge once, check, report right away.\n"
        )
    }
}

fn check_step(command: &str, zh: bool) -> String {
    if zh {
        format!(
            "\
- 全部提交之后，运行一次下面的命令，代替自己逐条运行完成定义的校验命令：\n  \
{command}\n  \
它可能要几分钟，有时还要先排队等这台电脑上的其他校验：给它足够的时间（例如调高工具的超时），等它结束，中途不要停下，否则会丢掉排队的位置。有一条没通过就会停下，后面的不运行。没通过就修好、提交，再运行一次；通过后直接报告完工。结果对应到这个提交，看板不会在同一个提交上再跑一遍。\n"
        )
    } else {
        format!(
            "\
- Once everything is committed, run this command once, instead of running the check commands of the Definition of Done yourself:\n  \
{command}\n  \
It can take several minutes, and sometimes it first waits for other checks on this computer: allow it enough time, for example with a longer timeout of your tool, and do not stop it before it ends, or it loses its place in the queue. It stops at the first check that fails, and the checks after it do not run. If a check fails, fix that, commit and run the command again. Once all have passed, report right away: the result counts for this commit, and the board does not run the checks on it again.\n"
        )
    }
}

/// What [`check_step`] says in addition if the agent has merged `base` before the checks.
fn no_second_merge(base: &str, zh: bool) -> String {
    if zh {
        format!(
            "  \
没通过时，修好、提交以后直接再运行，不用再合并 `{base}`。只有两种情况再合并一次：失败的原因在 `{base}` 上已经修好，或者工作项写明要等另一项的内容。\n  \
通过后马上报告。即使 `{base}` 这期间又有了新提交，也不要再合并、再校验：以后合并这个工作项时，本来就会合入最新的提交并测试，有冲突也在那时处理。\n"
        )
    } else {
        format!(
            "  \
After a failed check, do not merge `{base}` again: fix it, commit and run the command. Merge once more in two cases only: the cause is already fixed on `{base}`, or the item says that it waits for what another item brings.\n  \
Once all have passed, do not merge and check again, even if `{base}` has new commits by then: when the item is merged later on, the newest commits are brought in and tested anyway, and conflicts are dealt with then.\n"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANGUAGES: [AgentLanguage; 2] = [AgentLanguage::English, AgentLanguage::Chinese];

    fn entry(check: Option<&str>) -> DodItem {
        DodItem {
            text: "tests pass".to_string(),
            check: check.map(str::to_string),
        }
    }

    fn steps(finish: &Finish<'_>, language: &AgentLanguage) -> Vec<String> {
        let steps = finish.steps("'/opt/scrum'", "demo", "S-12", language);
        for step in &steps {
            assert!(step.starts_with("- ") && step.ends_with('\n'), "{step}");
        }
        steps
    }

    #[test]
    fn the_checks_run_once_after_the_last_commit_and_the_merge() {
        let dod = [entry(None), entry(Some("cargo test"))];
        for language in &LANGUAGES {
            let mut finish = Finish {
                mode: WorkspaceMode::Worktree,
                dod: &dod,
                merged_into: Some("release"),
                is_merged_first: false,
            };
            let merged = steps(&finish, language);
            assert_eq!(merged.len(), 4, "{merged:?}");
            assert!(merged[2].contains("`git merge release`"), "{merged:?}");
            let command = "\n  '/opt/scrum' --board demo item check S-12\n";
            assert!(merged[3].contains(command), "{merged:?}");

            // The Rework has asked for the merge already.
            finish.is_merged_first = true;
            let mut expected = merged;
            expected.remove(2);
            assert_eq!(steps(&finish, language), expected);

            // Without a Finalizer, nobody tests the merge, so there is none.
            finish.merged_into = None;
            finish.is_merged_first = false;
            let without = steps(&finish, language);
            assert_eq!(without[..2], expected[..2]);
            let rule = expected[2].strip_prefix(&without[2]);
            assert!(rule.is_some_and(|rule| !rule.is_empty()), "{expected:?}");
            for word in ["merge", "合并", "合入", "release"] {
                assert!(!without[2].contains(word), "{without:?}");
            }
        }
    }

    #[test]
    fn the_base_branch_is_merged_once_and_what_has_passed_is_reported() {
        let dod = [entry(Some("cargo test"))];
        let finish = Finish {
            mode: WorkspaceMode::Worktree,
            dod: &dod,
            merged_into: Some("release"),
            is_merged_first: false,
        };
        let [english, chinese] = LANGUAGES.map(|language| steps(&finish, &language).concat());
        let in_order = [
            (
                &english,
                [
                    "Commit the completed work",
                    "before the checks, run `git merge release` once",
                    "The order is: commit, merge once, check, report right away.",
                    "item check S-12",
                    "It stops at the first check that fails, and the checks after it do not run.",
                    "After a failed check, do not merge `release` again: fix it, commit and run",
                    "Merge once more in two cases only",
                    "already fixed on `release`",
                    "waits for what another item brings",
                    "do not merge and check again, even if `release` has new commits",
                    "the newest commits are brought in and tested anyway",
                ],
            ),
            (
                &chinese,
                [
                    "把已完成的工作提交到",
                    "校验之前，在工作项的检出目录里运行一次 `git merge release`",
                    "次序是：提交 → 合并一次 → 校验 → 马上报告。",
                    "item check S-12",
                    "有一条没通过就会停下，后面的不运行。",
                    "没通过时，修好、提交以后直接再运行，不用再合并 `release`",
                    "只有两种情况再合并一次",
                    "在 `release` 上已经修好",
                    "要等另一项的内容",
                    "即使 `release` 这期间又有了新提交，也不要再合并、再校验",
                    "本来就会合入最新的提交并测试",
                ],
            ),
        ];
        for (text, parts) in in_order {
            let mut rest = text.as_str();
            for part in parts {
                let at = rest.find(part);
                let at = at.unwrap_or_else(|| panic!("{part} is not next in {text}"));
                rest = &rest[at + part.len()..];
            }
            assert_eq!(text.matches("`git merge ").count(), 1, "{text}");
        }
    }

    #[test]
    fn without_checks_only_the_commit_is_left_and_in_the_other_modes_nothing() {
        for language in &LANGUAGES {
            for dod in [vec![], vec![entry(None), entry(Some(" "))]] {
                let finish = Finish {
                    mode: WorkspaceMode::Worktree,
                    dod: &dod,
                    merged_into: Some("main"),
                    is_merged_first: false,
                };
                assert_eq!(steps(&finish, language).len(), 1, "{dod:?}");
            }
            for mode in [WorkspaceMode::Shared, WorkspaceMode::PerItem] {
                let finish = Finish {
                    mode,
                    dod: &[entry(Some("cargo test"))],
                    merged_into: Some("main"),
                    is_merged_first: false,
                };
                assert!(steps(&finish, language).is_empty(), "{mode:?}");
            }
        }
    }
}
