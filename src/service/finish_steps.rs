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
    /// that commit, and Automatic Review does not run them again.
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
        steps.extend(self.merged_into.map(|base| merge_step(base, zh)));
        steps.push(check_step(&check, zh));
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
- 报告完工前，先在工作项的检出目录里运行 `git merge {base}`，把基础分支合入工作项的分支，这样合并时通常不用再测一遍。有冲突就解决并提交，保留双方改动的意图；不要变基。\n"
        )
    } else {
        format!(
            "\
- Before you report, run `git merge {base}` in the item's checkout to bring the Base Branch into the item's branch. The final merge then seldom has to be tested again. Resolve conflicts so that both sides keep doing what they were meant to, and commit the result; do not rebase.\n"
        )
    }
}

fn check_step(command: &str, zh: bool) -> String {
    if zh {
        format!(
            "\
- 全部提交之后，运行一次下面的命令，代替自己逐条运行完成定义的校验命令：\n  \
{command}\n  \
它可能要几分钟，有时还要先排队等这台电脑上的其他校验：给它足够的时间（例如调高工具的超时），等它结束，中途不要停下，否则会丢掉排队的位置。没通过就修好、提交，再运行一次；通过后直接报告完工。结果对应到这个提交，看板不会在同一个提交上再跑一遍。\n"
        )
    } else {
        format!(
            "\
- Once everything is committed, run this command once, instead of running the check commands of the Definition of Done yourself:\n  \
{command}\n  \
It can take several minutes, and sometimes it first waits for other checks on this computer: allow it enough time, for example with a longer timeout of your tool, and do not stop it before it ends, or it loses its place in the queue. If a check fails, fix that, commit and run the command again. Once all have passed, report right away: the result counts for this commit, and the board does not run the checks on it again.\n"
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
            };
            let merged = steps(&finish, language);
            assert_eq!(merged.len(), 4, "{merged:?}");
            assert!(merged[2].contains("`git merge release`"), "{merged:?}");
            let command = "\n  '/opt/scrum' --board demo item check S-12\n";
            assert!(merged[3].contains(command), "{merged:?}");

            // Without a Finalizer, nobody tests the merge.
            finish.merged_into = None;
            let mut expected = merged;
            expected.remove(2);
            assert_eq!(steps(&finish, language), expected);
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
                };
                assert_eq!(steps(&finish, language).len(), 1, "{dod:?}");
            }
            for mode in [WorkspaceMode::Shared, WorkspaceMode::PerItem] {
                let finish = Finish {
                    mode,
                    dod: &[entry(Some("cargo test"))],
                    merged_into: Some("main"),
                };
                assert!(steps(&finish, language).is_empty(), "{mode:?}");
            }
        }
    }
}
