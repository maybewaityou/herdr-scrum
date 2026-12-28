//! What has passed the Definition of Done checks on a commit is neither tested again by
//! the Reviewer of that commit nor by the Finalizer that merges it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use crate::auto_accept::{BOTH, FINALIZE, FINALIZER, REVIEWER, status};
use crate::auto_review::{Board, succeeded};
use crate::common::{git, with_git, write_config};
use crate::notifications::finalize;

const WORKTREE: &str = "[boards.demo]\nworkspace_mode = \"worktree\"\n";

/// How each brief begins to say that nothing is to be run again, and what it says
/// otherwise, by language.
const WORDS: [(&str, [&str; 2], [&str; 2]); 2] = [
    (
        "en",
        [
            "do not run these commands again",
            "do not test it again, and run finish",
        ],
        [
            "run the check commands yourself",
            "Test even if it says Already up to date",
        ],
    ),
    (
        "zh",
        ["不要再运行这些命令", "不要再测试，直接运行 finish"],
        [
            "有校验命令的请亲自运行",
            "即使显示 Already up to date 也要测试",
        ],
    ),
];

/// S-1 in progress with one commit in a worktree of its own.
struct Item {
    board: Board,
    checkout: PathBuf,
    commit: String,
}

impl Item {
    /// The second check passes once `ok` exists. Both leave a line in [`Item::ran`].
    fn started(language: &str, enforce: &str, more: &str) -> Self {
        let board = Board::with_an_item("");
        let ran = format!("{}.ran", board.log.display());
        // The language comes before every section.
        let config = format!(
            "agent_language = \"{language}\"\n{more}{WORKTREE}
[dod]
enforce = \"{enforce}\"
items = [
  {{ text = \"lint clean\", check = \"echo lint >> {ran}\" }},
  {{ text = \"docs updated\" }},
  {{ text = \"tests pass\", check = \"echo test >> {ran}; test -f ok\" }},
]
"
        );
        write_config(&board.temp.path().join("config"), &config);
        board.ok(&["item", "start", "S-1", "--agent", "claude"]);
        let checkout = PathBuf::from(format!("{}.state", board.log.display())).join("wt-checkout");
        let commit = commit(&checkout, "ok");
        Self {
            board,
            checkout,
            commit,
        }
    }

    fn ran(&self) -> String {
        let ran = format!("{}.ran", self.board.log.display());
        let ran = fs::read_to_string(ran).unwrap_or_default();
        ran.lines().collect::<Vec<_>>().join(" ")
    }

    /// The briefs that the Reviewer and the Finalizer would get now.
    fn briefs(&self) -> [String; 2] {
        ["review", "finalize"].map(|step| {
            self.board.ok(&[
                "item",
                step,
                "start",
                "S-1",
                "--agent",
                "claude",
                "--dry-run",
            ])
        })
    }

    /// Approve or reject the item with these verdicts on the Definition of Done.
    fn verdict(&self, verdict: &str, dod: Option<Value>) -> Command {
        let mut command = self.board.verdict(verdict, "looked at it");
        if let Some(dod) = dod {
            command.args(["--dod-json", &dod.to_string()]);
        }
        command
    }

    /// Run the Git command of the Finalizer's brief, and return the commit it ends on.
    fn merge_as_briefed(&self) -> String {
        let brief = self.board.prompts(FINALIZER).pop().expect("a brief");
        let command = brief.lines().find_map(|line| {
            let line = line.trim_start();
            line.starts_with("git -C ").then_some(line)
        });
        let mut shell = with_git("sh");
        shell.args(["-c", command.expect("a merge command")]);
        for role in ["AUTHOR", "COMMITTER"] {
            shell.env(format!("GIT_{role}_NAME"), "t");
            shell.env(format!("GIT_{role}_EMAIL"), "t@example.com");
        }
        let output = succeeded(shell.output().expect("merge"));
        output.lines().last().expect("a commit").to_string()
    }
}

fn commit(checkout: &Path, file: &str) -> String {
    fs::write(checkout.join(file), "").expect("write");
    git(checkout, &["add", "."]);
    git(checkout, &["commit", "--quiet", "-m", file]);
    git(checkout, &["rev-parse", "HEAD"])
}

#[test]
fn the_checks_run_once_between_the_report_and_the_merge() {
    for (language, [not_reviewed, not_merged], again) in WORDS {
        let item = Item::started(language, "block", &format!("{BOTH}{FINALIZE}"));
        let Item { board, commit, .. } = &item;
        board.report();
        succeeded(board.run_tab());
        assert_eq!(item.ran(), "lint test");

        let brief = board.prompts(REVIEWER).pop().expect("a brief");
        for part in [&commit[..7], "lint clean", "tests pass", not_reviewed] {
            assert!(brief.contains(part), "{part} in {brief}");
        }
        let left = r#"--dod-json '[{"text":"docs updated","met":true,"note":"..."}]'"#;
        assert!(brief.contains(left), "{brief}");
        assert!(!brief.contains(again[0]), "{brief}");

        // The entry without a check is still up to the Reviewer.
        let silent = item.verdict("approved", None).output().expect("finish");
        let error = String::from_utf8_lossy(&silent.stderr).into_owned();
        assert!(error.contains("missing: docs updated;"), "{error}");
        let docs = json!([{"text": "docs updated", "met": true, "note": "README"}]);
        let output = item.verdict("approved", Some(docs)).output();
        let output = succeeded(output.expect("finish"));
        let filled_in = format!(
            "[x] tests pass — filled in: its check passed on commit {}",
            &commit[..7]
        );
        assert!(output.contains(&filled_in), "{output}");
        let recorded = json!([
            {"text": "docs updated", "met": true, "note": "README"},
            {"text": "lint clean", "met": true, "checked_commit": commit},
            {"text": "tests pass", "met": true, "checked_commit": commit},
        ]);
        assert_eq!(board.review()["dod"], recorded);
        let shown = board.ok(&["item", "show", "S-1"]);
        for part in [
            "[x] docs updated  (review met)",
            "[x] tests pass  (check passed)",
        ] {
            assert!(shown.contains(part), "{part} in {shown}");
        }

        succeeded(board.run_tab());
        let brief = board.prompts(FINALIZER).pop().expect("a brief");
        for part in [commit.as_str(), not_merged] {
            assert!(brief.contains(part), "{part} in {brief}");
        }
        assert!(!brief.contains(again[1]), "{brief}");
        assert_eq!(&item.merge_as_briefed(), commit);
        let output = finalize(board, "finish", "merged");
        assert_eq!(status(board), "done", "{output:?}");
        assert_eq!(item.ran(), "lint test");
    }
}

#[test]
fn the_reviewer_can_judge_a_passed_check_unmet() {
    let item = Item::started("en", "block", "");
    let board = &item.board;
    board.report();
    board.ok(&["item", "check", "S-1"]);
    board.ok(&["item", "review", "start", "S-1", "--agent", "codex"]);
    let unmet = json!([
        {"text": "docs updated", "met": true},
        {"text": "tests pass", "met": false, "note": "nothing tests the retry"},
    ]);

    let refused = item.verdict("approved", Some(unmet.clone())).output();
    let error = String::from_utf8_lossy(&refused.expect("finish").stderr).into_owned();
    assert!(error.contains("is unmet: tests pass;"), "{error}");

    succeeded(item.verdict("rejected", Some(unmet)).output().unwrap());
    let dod = board.review()["dod"].clone();
    assert_eq!(dod[1]["met"], false, "{dod}");
    assert!(dod[1].get("checked_commit").is_none(), "{dod}");
    assert_eq!(dod[2]["checked_commit"], item.commit, "{dod}");
    let entry = board.show()["dod"]["entries"][2].clone();
    assert_eq!(
        (&entry["review"], &entry["check_passed"]),
        (&json!(false), &json!(true))
    );
}

#[test]
fn without_a_result_for_the_commit_both_are_told_to_test() {
    for (language, settled, again) in WORDS {
        let expect = |item: &Item, wanted: [&str; 2], when: &str| {
            for (brief, wanted) in item.briefs().iter().zip(wanted) {
                assert!(brief.contains(wanted), "{when}: {wanted} in {brief}");
                let others = settled.iter().chain(&again).filter(|it| **it != wanted);
                for other in others {
                    assert!(!brief.contains(other), "{when}: {other} in {brief}");
                }
            }
        };
        let item = Item::started(language, "warn", "");
        let Item {
            board, checkout, ..
        } = &item;
        board.report();
        expect(&item, again, "no result");
        board.ok(&["item", "check", "S-1"]);
        expect(&item, settled, "passed");

        fs::write(checkout.join("draft"), "").expect("write");
        expect(&item, again, "uncommitted changes");
        fs::remove_file(checkout.join("draft")).expect("remove");
        expect(&item, settled, "clean again");

        git(checkout, &["rm", "--quiet", "ok"]);
        git(checkout, &["commit", "--quiet", "-m", "broken"]);
        expect(&item, again, "a new commit");
        board.run(&["item", "check", "S-1"]);
        expect(&item, again, "failed");

        // The work is reviewed on its own, but merged with what is new.
        commit(checkout, "ok");
        board.ok(&["item", "check", "S-1"]);
        commit(&board.project, "theirs");
        expect(
            &item,
            [settled[0], again[1]],
            "the Base Branch has moved on",
        );
    }
}

/// `item check` also has results without a worktree, where agents share the checkout.
#[test]
fn a_shared_checkout_is_tested_again() {
    for mode in ["shared", "per-item"] {
        let config = format!(
            "{}[dod]\nitems = [{{ text = \"lint\", check = \"true\" }}]\n",
            WORKTREE.replace("worktree", mode)
        );
        let board = Board::new(&config);
        board.commit("work");
        board.report();
        board.ok(&["item", "check", "S-1"]);
        let brief = board.ok(&["item", "review", "start", "S-1", "--dry-run"]);
        let [_, again] = [WORDS[0].1[0], WORDS[0].2[0]];
        assert!(brief.contains(again), "{mode}: {brief}");
        board.ok(&["item", "review", "start", "S-1"]);
        assert!(board.review().get("dod").is_none(), "{mode}");
    }
}

#[test]
fn what_is_committed_after_the_brief_is_noticed() {
    let started = || {
        let item = Item::started("en", "block", FINALIZE);
        item.board.report();
        item.board.ok(&["item", "move", "S-1", "done"]);
        let brief = item.board.prompts(FINALIZER).pop().expect("a brief");
        assert!(brief.contains(WORDS[0].1[1]), "{brief}");
        item
    };
    // By another item that was merged, and by somebody on the item's branch.
    let item = started();
    commit(&item.board.project, "theirs");
    assert_ne!(item.merge_as_briefed(), item.commit);
    let item = started();
    let late = commit(&item.checkout, "late");
    assert_eq!(item.merge_as_briefed(), late);
}
