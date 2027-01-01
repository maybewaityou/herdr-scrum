//! `review.fallback_agent`: who reviews while Codex is short of its quota.
//!
//! The Codex here is a stand-in. No test may ask the real one.

use std::fs;

use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

use crate::auto_review::{Board, PANE, succeeded};
use crate::common::{git, link_script, list_agents};

const FALLBACK: &str =
    "[review]\nauto = true\nagent = \"codex\"\nfallback_agent = \"pi\"\nmax_rework = 2\n";
const REVIEWER: &str = "review-demo-s-1";
const SECOND_REVIEWER: &str = "review-demo-s-1-2";

/// What the answer has besides the numbers, and nobody may find anywhere else.
const ACCOUNT: &str = "acct-0123456789";

/// Answers what is in `quota` next to it, and fails without that. Every question leaves a line in
/// `asked`.
const CODEX: &str = r#"#!/bin/sh
dir=${0%/*}
echo "$*" >> "$dir/asked"
read -r hello
echo '{"id":1,"result":{}}'
read -r initialized
read -r question
cat "$dir/quota"
"#;

/// 2026-12-31T13:52:50Z and 2027-01-07T08:52:50Z
const RESETS_AT: (i64, i64) = (1_798_725_170, 1_799_311_970);

/// The second `hours` from now, as the stand-in gives the renewal of a window.
fn resets_in(hours: i64) -> (i64, i64) {
    let at = (Timestamp::now() + SignedDuration::from_hours(hours)).as_second();
    (at, at)
}

fn time_of(seconds: i64) -> String {
    Timestamp::from_second(seconds).expect("a time").to_string()
}

/// A `PATH` with the programs that `doctor` and the fake Herdr need, and no `codex`, whatever
/// this computer has installed.
fn path_without_codex(dir: &std::path::Path) -> String {
    let bin = dir.join("safe-bin");
    fs::create_dir_all(&bin).expect("create the safe bin directory");
    let own = std::env::var("PATH").unwrap_or_default();
    let own: Vec<_> = std::env::split_paths(&own).collect();
    for name in [
        "cat", "git", "mkdir", "mv", "perl", "rm", "rmdir", "sh", "sleep", "tail",
    ] {
        if let Some(found) = own
            .iter()
            .map(|dir| dir.join(name))
            .find(|candidate| candidate.is_file())
        {
            std::os::unix::fs::symlink(found, bin.join(name)).expect("link the program");
        }
    }
    bin.display().to_string()
}

struct Codex {
    board: Board,
}

impl Codex {
    fn new(config: &str) -> Self {
        let board = Board::new(config);
        fs::create_dir_all(board.bin()).expect("create the directory");
        link_script(&board.bin().join("codex"), CODEX);
        Self { board }
    }

    /// The Reviewer is a Codex that has enough of its quota, and at work.
    fn under_review() -> Self {
        let codex = Self::new(FALLBACK);
        codex.has_used(true, 40, 10);
        codex.board.report();
        succeeded(codex.board.run_tab());
        assert_eq!(codex.board.review()["agent_kind"], "codex");
        codex
    }

    fn has_used(&self, is_usable: bool, five_hours: u32, week: u32) {
        self.has_used_until(is_usable, five_hours, week, RESETS_AT);
    }

    fn has_used_until(&self, is_usable: bool, five_hours: u32, week: u32, resets_at: (i64, i64)) {
        let window = |used: u32, minutes: u32, resets_at: i64| json!({ "usedPercent": used, "windowDurationMins": minutes, "resetsAt": resets_at });
        let reached = (!is_usable).then_some("rate_limit_reached");
        let answer = json!({ "id": 2, "result": {
            "ordinaryUsageAllowed": is_usable,
            "accountId": ACCOUNT,
            "rateLimits": {
                "limitId": ACCOUNT, "planType": ACCOUNT, "rateLimitReachedType": reached,
                "primary": window(five_hours, 300, resets_at.0),
                "secondary": window(week, 10_080, resets_at.1),
            },
        }});
        fs::write(self.board.bin().join("quota"), format!("{answer}\n")).expect("write");
    }

    fn does_not_answer(&self) {
        fs::remove_file(self.board.bin().join("quota")).expect("remove");
    }

    fn refuses(&self) {
        let answer = r#"{"id":2,"error":{"code":-32600,"message":"not logged in"}}"#;
        fs::write(self.board.bin().join("quota"), format!("{answer}\n")).expect("write");
    }

    /// How often it was asked for its quota.
    fn asked(&self) -> usize {
        let asked = fs::read_to_string(self.board.bin().join("asked")).unwrap_or_default();
        assert!(asked.lines().all(|args| args == "app-server"), "{asked}");
        asked.lines().count()
    }

    /// The Reviewer `name` has stopped without a verdict, long enough ago. Returns what the next
    /// sync says.
    fn stops(&self, name: &str) -> String {
        let pane = self.board.review()["reviewer_pane"].clone();
        let pane = pane.as_str().expect("a pane");
        let agents = [("dev", PANE, "done"), (name, pane, "idle")];
        list_agents(&self.board.log, &agents);
        self.sync_later()
    }

    fn sync_later(&self) -> String {
        self.board.age("item_review", "requested_at", 60);
        self.board.age("auto_review", "opened_at", 60);
        self.board.ok(&["sync"])
    }

    fn rounds(&self) -> Vec<Value> {
        let shown = self.board.ok(&["item", "review", "show", "S-1", "--json"]);
        let shown: Value = serde_json::from_str(&shown).expect("valid json");
        shown["reviews"].as_array().expect("rounds").clone()
    }

    /// Nothing of the account is in the database, the output of a command or a log.
    fn keeps_the_account_to_itself(&self) {
        let mut dirs = vec![self.board.temp.path().to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(dir).expect("list") {
                let path = entry.expect("an entry").path();
                let is_own = path.starts_with(self.board.bin());
                if path.is_dir() && !is_own {
                    dirs.push(path);
                } else if !is_own {
                    let content = fs::read(&path).unwrap_or_default();
                    let found = content
                        .windows(ACCOUNT.len())
                        .any(|part| part == ACCOUNT.as_bytes());
                    assert!(!found, "{}", path.display());
                }
            }
        }
    }
}

#[test]
fn the_quota_decides_anew_who_reviews_each_time() {
    let codex = Codex::new(FALLBACK);
    let board = &codex.board;
    let [five_hours, week] = ["2026-12-31T13:52:50Z", "2027-01-07T08:52:50Z"];
    for (round, (is_usable, used, expected)) in [
        (true, (89, 89), None),
        (true, (90, 10), Some((300, 90, five_hours))),
        // Its quota is there again, and nobody had to change a setting.
        (true, (2, 11), None),
        (true, (3, 95), Some((10_080, 95, week))),
        (false, (100, 16), Some((300, 100, five_hours))),
        (true, (0, 17), None),
    ]
    .into_iter()
    .enumerate()
    {
        codex.has_used(is_usable, used.0, used.1);
        board.commit(&format!("work-{round}"));
        board.report();
        assert_eq!(codex.asked(), round, "a report does not wait for the quota");
        let transcript = succeeded(board.run_tab());
        assert_eq!(codex.asked(), round + 1);

        let review = board.review();
        let expected = expected.map(|(minutes, percent, resets_at)| {
            json!({ "agent_kind": "codex", "used_up": !is_usable, "used_percent": percent,
                    "window_minutes": minutes, "resets_at": resets_at })
        });
        let kind = if expected.is_some() { "pi" } else { "codex" };
        assert_eq!(review["agent_kind"], kind, "{used:?}");
        assert_eq!(review["instead_of"], json!(expected), "{used:?}");
        assert_eq!(
            transcript.contains("is pi, because codex has used"),
            expected.is_some()
        );
        let log = fs::read_to_string(&board.log).expect("the log");
        let started = log
            .lines()
            .rfind(|line| line.starts_with("agent start review-"));
        let started = started.expect("a Reviewer");
        assert!(started.contains(&format!("--kind {kind} ")), "{started}");

        // The human takes it back, so that no limit of Reworks counts.
        board.ok(&["item", "review", "cancel", "S-1"]);
        board.ok(&["item", "move", "S-1", "in-progress"]);
    }
    codex.keeps_the_account_to_itself();
}

#[test]
fn the_fallback_reviews_the_same_commit_when_the_quota_is_used_up_on_the_way() {
    for has_exited in [false, true] {
        let codex = Codex::under_review();
        let board = &codex.board;
        codex.has_used(false, 100, 16);
        let output = if has_exited {
            list_agents(&board.log, &[("dev", PANE, "done")]);
            codex.sync_later()
        } else {
            codex.stops(REVIEWER)
        };
        assert!(output.contains("checking its quota in tab"), "{output}");
        assert_eq!(board.step(), "checking_quota");
        assert_eq!(codex.asked(), 1, "a sync does not wait for the quota");

        let transcript = succeeded(board.run_tab());
        assert!(transcript.contains("codex has used 100% of its 5-hour quota"));
        assert_eq!(codex.asked(), 2, "what is known is not asked again");
        assert_eq!(board.step(), "reviewing");
        let rounds = codex.rounds();
        let [first, second] = &rounds[..] else {
            panic!("two rounds: {rounds:?}");
        };
        assert_eq!(first["state"], "cancelled");
        assert_eq!(
            (&second["state"], &second["agent_kind"]),
            (&json!("pending"), &json!("pi"))
        );
        assert_eq!(second["instead_of"]["resets_at"], "2026-12-31T13:52:50Z");
        assert_eq!(first["commit"], second["commit"]);
        let head = git(&board.project, &["rev-parse", "HEAD"]);
        assert_eq!(second["commit"], head.as_str());

        // It is nobody's turn, and no Rework.
        assert_eq!(board.notifications(), "");
        for kind in ["auto_review_stopped", "auto_rework_requested"] {
            assert_eq!(board.events(kind), 0, "{kind}");
        }

        // There is no third one.
        let name = second["reviewer_agent"].as_str().expect("a name");
        let output = codex.stops(name);
        let why = format!("S-1 needs you: {name} ended without a verdict");
        assert!(output.contains(&why), "{output}");
        assert_eq!((board.step(), codex.asked()), ("stopped".to_string(), 2));
        assert_eq!(codex.rounds().len(), 2);
        assert_eq!(board.notifications(), format!("herdr-scrum · demo|{why}\n"));
        codex.keeps_the_account_to_itself();
    }
}

#[test]
fn the_verdict_of_the_fallback_counts_like_any_other() {
    let codex = Codex::under_review();
    let board = &codex.board;
    codex.has_used(false, 100, 16);
    codex.stops(REVIEWER);
    succeeded(board.run_tab());
    assert_eq!(board.review()["reviewer_agent"], SECOND_REVIEWER);
    let verdict = board.verdict("rejected", "no tests").output();
    succeeded(verdict.expect("finish"));
    succeeded(board.run_tab());
    assert_eq!(board.show()["item"]["status"], "in_progress");
    assert_eq!(board.events("auto_rework_requested"), 1);
}

#[test]
fn a_reviewer_that_stops_for_another_reason_still_needs_the_human() {
    // It is short, but could have gone on; and nobody knows.
    for is_known in [true, false] {
        let codex = Codex::under_review();
        let board = &codex.board;
        if is_known {
            codex.has_used(true, 95, 16);
        } else {
            codex.does_not_answer();
        }
        codex.stops(REVIEWER);
        assert_eq!(board.notifications(), "");
        succeeded(board.run_tab());
        assert_eq!(board.step(), "stopped");
        let why = format!("S-1 needs you: {REVIEWER} ended without a verdict");
        assert_eq!(board.notifications(), format!("herdr-scrum · demo|{why}\n"));
        assert_eq!(codex.rounds().len(), 1);
        assert_eq!(board.review()["state"], "pending", "it can still judge");
    }
}

#[test]
fn an_unknown_quota_does_not_keep_codex_from_reviewing() {
    let codex = Codex::new(FALLBACK);
    codex.board.report();
    succeeded(codex.board.run_tab());
    assert_eq!(codex.asked(), 1);
    let review = codex.board.review();
    assert_eq!(
        (&review["agent_kind"], &review["instead_of"]),
        (&json!("codex"), &Value::Null)
    );
}

/// Codex cannot say how much of its quota is left, and a review recorded a shortage whose
/// renewal is still ahead: the fallback reviews, with the recorded reason and time. Once Codex
/// can tell its quota again, its answer decides as before.
#[test]
fn an_unknown_quota_follows_the_last_recorded_shortage_until_it_is_renewed() {
    let codex = Codex::new(FALLBACK);
    let board = &codex.board;
    let (renewal, _) = resets_in(2);
    let at = time_of(renewal);

    // The first round records a shortage of Codex that lasts two more hours.
    codex.has_used_until(false, 100, 16, (renewal, renewal));
    board.report();
    succeeded(board.run_tab());
    assert_eq!(board.review()["agent_kind"], "pi");
    board.ok(&["item", "review", "cancel", "S-1"]);

    // Now Codex cannot be asked, but the recorded renewal is still ahead.
    codex.does_not_answer();
    let output = board.ok(&["item", "review", "start", "S-1"]);
    assert!(
        output.contains("is pi, because codex has used 100%"),
        "{output}"
    );
    let review = board.review();
    let expected = json!({ "agent_kind": "codex", "used_up": true, "used_percent": 100,
                           "window_minutes": 300, "resets_at": at });
    assert_eq!(review["agent_kind"], "pi");
    assert_eq!(review["instead_of"], expected);
    let why = format!("codex has used 100% of its 5-hour quota, which is renewed at {at}");
    let shown = board.ok(&["item", "show", "S-1"]);
    assert!(shown.contains(&format!("    fallback: {why}\n")), "{shown}");
    let rounds = board.ok(&["item", "review", "show", "S-1"]);
    assert!(
        rounds.contains(&format!("     fallback: {why}\n")),
        "{rounds}"
    );
    board.ok(&["item", "review", "cancel", "S-1"]);
    board.ok(&["item", "move", "S-1", "in-progress"]);

    // The same after a report.
    board.commit("unknown-quota");
    board.report();
    succeeded(board.run_tab());
    let review = board.review();
    assert_eq!(review["agent_kind"], "pi");
    assert_eq!(review["instead_of"], expected);
    board.ok(&["item", "review", "cancel", "S-1"]);
    board.ok(&["item", "move", "S-1", "in-progress"]);

    // When Codex can tell its quota again and has enough, it reviews, whatever was recorded.
    codex.has_used(true, 40, 10);
    board.commit("enough-quota");
    board.report();
    succeeded(board.run_tab());
    let review = board.review();
    assert_eq!(
        (&review["agent_kind"], &review["instead_of"]),
        (&json!("codex"), &Value::Null)
    );
}

/// The recorded shortage has already been renewed when Codex cannot be asked: Codex reviews.
#[test]
fn an_unknown_quota_after_the_recorded_renewal_goes_to_codex() {
    let codex = Codex::new(FALLBACK);
    let board = &codex.board;
    let (renewal, _) = resets_in(-2);
    codex.has_used_until(false, 100, 16, (renewal, renewal));
    board.report();
    succeeded(board.run_tab());
    assert_eq!(board.review()["agent_kind"], "pi");
    board.ok(&["item", "review", "cancel", "S-1"]);
    board.ok(&["item", "move", "S-1", "in-progress"]);

    codex.does_not_answer();
    board.commit("after-renewal");
    board.report();
    succeeded(board.run_tab());
    let review = board.review();
    assert_eq!(
        (&review["agent_kind"], &review["instead_of"]),
        (&json!("codex"), &Value::Null)
    );
}

/// Codex stops without a verdict and cannot be asked about its quota, but a review recorded a
/// shortage whose renewal is still ahead: the fallback reviews the same commit, once.
#[test]
fn an_unknown_quota_after_a_reviewer_stops_uses_the_recorded_shortage() {
    let codex = Codex::new(FALLBACK);
    let board = &codex.board;
    let (renewal, _) = resets_in(2);

    // A first fallback round records a shortage of Codex that lasts two more hours.
    codex.has_used_until(false, 100, 16, (renewal, renewal));
    board.report();
    succeeded(board.run_tab());
    assert_eq!(board.review()["agent_kind"], "pi");
    board.ok(&["item", "review", "cancel", "S-1"]);
    board.ok(&["item", "move", "S-1", "in-progress"]);

    // Codex has enough and reviews; then it stops without a verdict and cannot be asked.
    codex.has_used(true, 40, 10);
    board.commit("work");
    board.report();
    succeeded(board.run_tab());
    let review = board.review();
    assert_eq!(review["agent_kind"], "codex");
    let name = review["reviewer_agent"]
        .as_str()
        .expect("a name")
        .to_string();
    let head = git(&board.project, &["rev-parse", "HEAD"]);

    codex.does_not_answer();
    let output = codex.stops(&name);
    assert!(output.contains("checking its quota in tab"), "{output}");
    assert_eq!(board.step(), "checking_quota");
    assert_eq!(codex.asked(), 2, "a sync does not wait for the quota");

    let transcript = succeeded(board.run_tab());
    assert!(
        transcript.contains("is pi, because codex has used 100%"),
        "{transcript}"
    );
    assert_eq!(board.step(), "reviewing");
    assert_eq!(codex.asked(), 3);
    let rounds = codex.rounds();
    assert_eq!(rounds.len(), 3, "{rounds:?}");
    let before = &rounds[1];
    let last = &rounds[2];
    assert_eq!(before["state"], "cancelled");
    assert_eq!(
        (&last["state"], &last["agent_kind"]),
        (&json!("pending"), &json!("pi"))
    );
    assert_eq!(last["instead_of"]["resets_at"], time_of(renewal));
    assert_eq!(last["instead_of"]["used_percent"], 100);
    assert_eq!(before["commit"], last["commit"]);
    assert_eq!(last["commit"], head.as_str());

    // It is nobody's turn, and no Rework.
    assert_eq!(board.notifications(), "");
    for kind in ["auto_review_stopped", "auto_rework_requested"] {
        assert_eq!(board.events(kind), 0, "{kind}");
    }

    // Only once: when the fallback stops too, the human is needed.
    let fallback = last["reviewer_agent"].as_str().expect("a name");
    let output = codex.stops(fallback);
    let why = format!("S-1 needs you: {fallback} ended without a verdict");
    assert!(output.contains(&why), "{output}");
    assert_eq!((board.step(), codex.asked()), ("stopped".to_string(), 3));
    assert_eq!(codex.rounds().len(), 3);
    assert_eq!(board.notifications(), format!("herdr-scrum · demo|{why}\n"));
}

#[test]
fn without_a_fallback_nobody_asks_for_the_quota() {
    for config in [
        "[review]\nauto = true\nagent = \"codex\"\n".to_string(),
        "[review]\nauto = true\nagent = \"claude\"\nfallback_agent = \"pi\"\n".to_string(),
        format!("{FALLBACK}[boards.demo.review]\nfallback_agent = \"\"\n"),
    ] {
        let codex = Codex::new(&config);
        codex.has_used(false, 100, 100);
        codex.board.report();
        succeeded(codex.board.run_tab());
        assert_ne!(codex.board.review()["agent_kind"], "pi");
        let output = codex.stops(REVIEWER);
        assert!(output.contains("ended without a verdict"), "{output}");
        assert_eq!(codex.asked(), 0, "{config}");
    }
}

#[test]
fn whoever_chooses_an_agent_gets_that_one() {
    let codex = Codex::new("[review]\nagent = \"codex\"\nfallback_agent = \"pi\"\n");
    let board = &codex.board;
    codex.has_used(false, 100, 16);
    board.report();
    for (args, kind, asked) in [
        (&["--agent", "codex"][..], "codex", 0),
        (&["--agent-arg=--search"], "codex", 0),
        (&["--agent", "claude"], "claude", 0),
        (&[], "pi", 1),
    ] {
        let output = board.ok(&[&["item", "review", "start", "S-1"], args].concat());
        assert_eq!(board.review()["agent_kind"], kind, "{args:?}");
        assert_eq!(
            output.contains("is pi, because codex has used 100%"),
            kind == "pi"
        );
        assert_eq!(codex.asked(), asked, "{args:?}");
        board.ok(&["item", "review", "cancel", "S-1"]);
    }
}

/// The quota ran out while the Reviewer was at work, and was there again before the board
/// looked, for example after the computer slept for hours. The configured Reviewer reviews the
/// same commit once more, and only once.
#[test]
fn a_quota_that_is_there_again_has_the_same_reviewer_review_once_more() {
    let codex = Codex::under_review();
    let board = &codex.board;
    // The quota is there again when the board looks.
    codex.has_used(true, 40, 10);
    codex.stops(REVIEWER);
    assert_eq!(board.step(), "checking_quota");
    assert_eq!(codex.asked(), 1, "a sync does not wait for the quota");

    let transcript = succeeded(board.run_tab());
    assert!(
        transcript.contains("asking codex once more"),
        "{transcript}"
    );
    assert_eq!(board.step(), "reviewing");
    assert_eq!(
        codex.asked(),
        2,
        "the same Reviewer is asked without a look again"
    );
    let rounds = codex.rounds();
    let [first, second] = &rounds[..] else {
        panic!("two rounds: {rounds:?}");
    };
    assert_eq!(first["state"], "cancelled");
    assert_eq!(
        (
            &second["state"],
            &second["agent_kind"],
            &second["instead_of"]
        ),
        (&json!("pending"), &json!("codex"), &Value::Null)
    );
    assert_eq!(first["commit"], second["commit"]);
    assert_eq!(board.notifications(), "");

    // It stops once more without a verdict: now it is the human's turn.
    let name = second["reviewer_agent"].as_str().expect("a name");
    let output = codex.stops(name);
    assert!(output.contains("checking its quota in tab"), "{output}");
    succeeded(board.run_tab());
    assert_eq!(board.step(), "stopped");
    let why = format!("S-1 needs you: {name} ended without a verdict");
    assert_eq!(board.notifications(), format!("herdr-scrum · demo|{why}\n"));
    assert_eq!(codex.rounds().len(), 2);
    codex.keeps_the_account_to_itself();
}

/// The item is hard, but that is only for the agent that works on it.
#[test]
fn the_fallback_gets_the_arguments_of_its_own_kind_for_a_review() {
    let extra = |kind: &str| {
        format!(
            "[extra_agent_args.{kind}]\nhard = [\"--{kind}-hard\"]\nreview = [\"--{kind}-review\"]\n"
        )
    };
    let args = format!(
        "{FALLBACK}[agent_args]\ncodex = [\"--search\"]\npi = [\"--yes\"]\n{}{}",
        extra("codex"),
        extra("pi")
    );
    for (used, expected) in [
        (40, "--kind codex --pane w9:p2 -- --search --codex-review"),
        (95, "--kind pi --pane w9:p2 -- --yes --pi-review"),
    ] {
        let codex = Codex::new(&args);
        let board = &codex.board;
        board.ok(&["item", "edit", "S-1", "--difficulty", "hard"]);
        codex.has_used(true, used, 10);
        board.report();
        succeeded(board.run_tab());
        let log = fs::read_to_string(&board.log).expect("read");
        let started = log.lines().find(|line| line.starts_with("agent start "));
        let expected = format!("agent start {REVIEWER} {expected}");
        assert_eq!(started, Some(&*expected));
    }
}

#[test]
fn the_commands_say_who_reviews_why_and_until_when() {
    let codex = Codex::new(FALLBACK);
    let board = &codex.board;
    codex.has_used(true, 93, 16);
    board.report();
    succeeded(board.run_tab());
    let why = "codex has used 93% of its 5-hour quota, which is renewed at 2026-12-31T13:52:50Z";
    let shown = board.ok(&["item", "show", "S-1"]);
    let review = format!("  review:      reviewing · {REVIEWER} (pi)\n    fallback: {why}\n");
    assert!(shown.contains(&review), "{shown}");
    let event = format!("reviewer {REVIEWER} is pi, because {why}");
    assert!(shown.contains(&event), "{shown}");
    assert_eq!(board.show()["review"]["instead_of"]["used_percent"], 93);
    let rounds = board.ok(&["item", "review", "show", "S-1"]);
    assert!(rounds.contains(&format!("{REVIEWER} (pi) · ")), "{rounds}");
    assert!(
        rounds.contains(&format!("     fallback: {why}\n")),
        "{rounds}"
    );
}

#[test]
fn doctor_says_who_reviews_next() {
    let codex = Codex::new(FALLBACK);
    let board = &codex.board;
    let line = |config: &str| {
        board.configure(config);
        let output = board.ok(&["doctor"]);
        let mut lines = output.lines().filter(|line| line.contains("fallback"));
        let line = lines.next().unwrap_or_default().to_string();
        assert_eq!(lines.next(), None, "{output}");
        line
    };
    codex.has_used(true, 40, 10);
    let enough = line(FALLBACK);
    assert!(
        enough.starts_with("[review]: OK (the next Reviewer is codex"),
        "{enough}"
    );
    codex.has_used(true, 40, 91);
    assert_eq!(
        line(FALLBACK),
        "[review]: the next Reviewer is the fallback pi, because codex has used 91% of its \
         weekly quota, which is renewed at 2027-01-07T08:52:50Z"
    );
    codex.does_not_answer();
    let unknown = line(FALLBACK);
    assert!(
        unknown.contains("WARNING the next Reviewer is codex"),
        "{unknown}"
    );
    assert!(
        unknown.ends_with("codex ended without an answer"),
        "{unknown}"
    );

    let asked = codex.asked();
    let claude = "[review]\nagent = \"claude\"\nfallback_agent = \"pi\"\n";
    let same = "[review]\nagent = \"codex\"\nfallback_agent = \"codex\"\n";
    for config in [claude, same] {
        let useless = line(config);
        assert!(useless.contains("has no effect"), "{useless}");
    }
    assert_eq!(line("[review]\nagent = \"codex\"\n"), "");
    assert_eq!(codex.asked(), asked);
}

#[test]
fn doctor_uses_the_recorded_shortage_when_the_quota_is_unknown() {
    let codex = Codex::new(FALLBACK);
    let board = &codex.board;
    let (renewal, _) = resets_in(2);
    let at = time_of(renewal);
    codex.has_used_until(false, 100, 16, (renewal, renewal));
    board.report();
    succeeded(board.run_tab());
    assert_eq!(board.review()["agent_kind"], "pi");
    board.ok(&["item", "review", "cancel", "S-1"]);

    let line_of = |output: &str| {
        let mut lines = output.lines().filter(|line| line.contains("fallback"));
        let line = lines.next().unwrap_or_default().to_string();
        assert_eq!(lines.next(), None, "{output}");
        line
    };
    let line = || line_of(&board.ok(&["doctor"]));
    let expected = format!(
        "[review]: the next Reviewer is the fallback pi, because codex has used 100% of its \
         5-hour quota, which is renewed at {at}"
    );
    codex.does_not_answer();
    assert_eq!(line(), expected);
    codex.refuses();
    assert_eq!(line(), expected);
    // A PATH with no codex at all, so that Codex is not installed and the real one on this
    // computer cannot be asked.
    let safe = path_without_codex(board.temp.path());
    let output = board
        .command(&["doctor"])
        .env("PATH", &safe)
        .output()
        .expect("run doctor");
    assert!(output.status.success(), "{output:?}");
    let output = String::from_utf8_lossy(&output.stdout);
    assert_eq!(line_of(&output), expected);
}
