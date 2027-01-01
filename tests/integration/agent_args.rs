//! `[agent_args]` and `[extra_agent_args]`: every agent gets the arguments of its kind, and then
//! those for what it is started for. How that goes on another machine is in [`crate::received`].

use std::fs;

use crate::auto_review::{Board, succeeded};
use crate::common::herdr_scrum;
use crate::start_queue::{ONE, Queue};

const COMMON: &str = "[agent_args]\nclaude = [\"--yes\"]\npi = [\"--pi\"]\n";

/// Those of `codex` are only here to show that nobody mixes up the kinds.
const EXTRA: &str = "[agent_args]\nclaude = [\"--yes\"]\npi = [\"--pi\"]\n\
                     [extra_agent_args.claude]\neasy = [\"--effort\", \"low\"]\n\
                     medium = [\"--effort\", \"medium\"]\nhard = [\"--effort\", \"max\"]\n\
                     review = [\"--review\"]\nfinalize = [\"--finalize\"]\n\
                     [extra_agent_args.pi]\nmedium = [\"--work\"]\nreview = [\"--thinking\", \"high\"]\n\
                     [extra_agent_args.codex]\nmedium = [\"-x\"]\nreview = [\"-x\"]\nfinalize = [\"-x\"]\n";

/// The agents that were started since the last call: the name, the kind and the arguments of each.
fn started(board: &Board) -> Vec<String> {
    let log = fs::read_to_string(&board.log).unwrap_or_default();
    fs::write(&board.log, "").expect("empty the log");
    let calls = log
        .lines()
        .filter_map(|line| line.strip_prefix("agent start "));
    let mut agents: Vec<String> = calls
        .map(|call| {
            let (call, args) = call.split_once(" -- ").unwrap_or((call, ""));
            let words: Vec<&str> = call.split(' ').collect();
            let kind = words.iter().skip_while(|word| **word != "--kind").nth(1);
            let kind = kind.expect("a kind");
            format!("{} {kind} {args}", words[0]).trim_end().to_string()
        })
        .collect();
    // Several start at the same time.
    agents.sort();
    agents
}

/// S-1 is easy, S-2 medium and S-3 hard. Nobody has said how hard S-4 is.
fn of_every_difficulty(config: &str) -> Queue {
    let queue = Queue::new(4, config);
    for (key, difficulty) in [("S-1", "easy"), ("S-2", "medium"), ("S-3", "hard")] {
        queue
            .board
            .ok(&["item", "edit", key, "--difficulty", difficulty]);
    }
    queue
}

const EACH: [&str; 4] = [
    "scrum-demo-s-1 claude --yes --effort low",
    "scrum-demo-s-2 claude --yes --effort medium",
    "scrum-demo-s-3 claude --yes --effort max",
    "scrum-demo-s-4 claude --yes --effort medium",
];

#[test]
fn every_item_of_a_start_gets_the_arguments_for_its_own_difficulty() {
    let all = ["item", "start", "S-1", "S-2", "S-3", "S-4"];
    for how in [&[][..], &["--queue"]] {
        let queue = of_every_difficulty(EXTRA);
        let start = [&all, how].concat();
        let planned = queue.board.ok(&[&start[..], &["--dry-run"]].concat());
        let args = planned
            .lines()
            .filter_map(|line| line.strip_prefix("agent args: "));
        let args: Vec<&str> = args.collect();
        let expected = ["low", "medium", "max", "medium"];
        assert_eq!(args, expected.map(|it| format!("--yes --effort {it}")));
        assert_eq!(started(&queue.board), [""; 0]);

        queue.board.ok(&start);
        assert_eq!(started(&queue.board), EACH, "{how:?}");
    }

    let queue = of_every_difficulty(COMMON);
    queue.board.ok(&all);
    let each = [1, 2, 3, 4].map(|at| format!("scrum-demo-s-{at} claude --yes"));
    assert_eq!(started(&queue.board), each, "as without the other table");
}

#[test]
fn arguments_on_the_command_line_take_the_place_of_both_tables() {
    for how in [&[][..], &["--queue"]] {
        let queue = of_every_difficulty(EXTRA);
        let start = ["item", "start", "S-1", "S-3", "--agent-arg=--own"];
        queue.board.ok(&[&start, how].concat());
        let expected = ["scrum-demo-s-1 claude --own", "scrum-demo-s-3 claude --own"];
        assert_eq!(started(&queue.board), expected, "{how:?}");
    }
}

/// The turn of S-3 comes when S-1 is in Review.
#[test]
fn a_queued_item_starts_with_the_arguments_for_the_difficulty_that_it_has_then() {
    let queue = of_every_difficulty(&format!("{EXTRA}{ONE}"));
    queue.queue(&[1, 3]);
    assert_eq!(started(&queue.board), EACH[..1]);
    queue
        .board
        .ok(&["item", "edit", "S-3", "--difficulty", "easy"]);
    queue.board.report();
    succeeded(queue.board.run_tab());
    assert_eq!(
        started(&queue.board),
        ["scrum-demo-s-3 claude --yes --effort low"]
    );
}

#[test]
fn a_new_agent_after_a_rework_gets_those_for_the_difficulty() {
    for (config, expected) in [
        (COMMON, "scrum-demo-s-1 claude --yes"),
        (EXTRA, "scrum-demo-s-1 claude --yes --effort max"),
    ] {
        let board = Board::new(config);
        board.ok(&["item", "edit", "S-1", "--difficulty", "hard"]);
        board.report();
        board.ok(&["item", "unlink", "S-1"]);
        board.ok(&["item", "rework", "S-1", "no tests"]);
        assert_eq!(started(&board), [expected]);
    }
}

#[test]
fn a_reviewer_and_a_finalizer_get_their_own_whatever_the_difficulty() {
    let settings = "[finalize]\nagent = \"claude\"\n[review]\nagent = \"claude\"\n";
    for (config, extra) in [(COMMON, ["", ""]), (EXTRA, [" --review", " --finalize"])] {
        let [review, finalize] = extra;
        let board = Board::new(&format!("{config}{settings}"));
        board.ok(&["item", "edit", "S-1", "--difficulty", "hard"]);
        board.report();
        for (args, expected) in [
            (&[][..], format!("claude --yes{review}")),
            (&["--agent-arg=--own"], "claude --own".to_string()),
        ] {
            board.ok(&[&["item", "review", "start", "S-1"], args].concat());
            assert_eq!(started(&board), [format!("review-demo-s-1 {expected}")]);
            board.ok(&["item", "review", "cancel", "S-1"]);
        }

        let accept = ["item", "finalize", "start", "S-1"];
        for (args, expected) in [
            (&["--agent-arg=--own"][..], "claude --own".to_string()),
            (&["--agent", "pi"], "pi --pi".to_string()),
            (&["--agent", "claude"], format!("claude --yes{finalize}")),
            (&[], format!("claude --yes{finalize}")),
        ] {
            board.ok(&[&accept, args].concat());
            assert_eq!(started(&board), [format!("finalize-demo-s-1 {expected}")]);
            board.ok(&["item", "finalize", "cancel", "S-1"]);
        }
    }
}

#[test]
fn a_wrong_name_in_the_table_is_reported_with_the_right_ones() {
    let board = Board::with_an_item("[extra_agent_args.claude]\nhardd = [\"--effort\", \"max\"]\n");
    let names = "expected one of `easy`, `medium`, `hard`, `review`, `finalize`";
    for args in [&["doctor"][..], &["item", "start", "S-1", "--dry-run"]] {
        let output = board.run(args);
        let said = [output.stdout, output.stderr].concat();
        let said = String::from_utf8(said).expect("UTF-8");
        assert!(said.contains("has no setting `hardd`"), "{said}");
        assert!(said.contains(names), "{said}");
    }
}

/// Unlike `[agent_args]`, `[extra_agent_args]` takes a section for each kind; a list or a string
/// written directly is told which section to write.
#[test]
fn a_kind_written_directly_under_extra_agent_args_is_told_its_section() {
    let expected = "`[extra_agent_args]` has no setting `claude`; write a section \
                    `[extra_agent_args.claude]` with `easy`, `medium`, `hard`, `review` or \
                    `finalize`";
    for written in ["[\"--effort\", \"high\"]", "\"--effort high\""] {
        let board = Board::with_an_item(&format!("[extra_agent_args]\nclaude = {written}\n"));
        for args in [&["doctor"][..], &["item", "start", "S-1", "--dry-run"]] {
            let output = board.run(args);
            let said = String::from_utf8([output.stdout, output.stderr].concat()).expect("UTF-8");
            assert!(said.contains(expected), "{said}");
            // `[notifications]` comes first in the test's file.
            assert!(said.contains("TOML parse error at line 5, "), "{said}");
        }
    }
}

/// The help says that `--agent-arg` takes the value itself; a `--` before it would make the
/// argument an item key instead.
#[test]
fn the_help_names_agent_arg_as_the_value_not_after_a_double_dash() {
    for command in [
        vec!["item", "start"],
        vec!["item", "rework"],
        vec!["item", "review", "start"],
        vec!["item", "finalize", "start"],
    ] {
        let output = herdr_scrum()
            .args(&command)
            .arg("--help")
            .output()
            .expect("run");
        let help = String::from_utf8(output.stdout).expect("UTF-8");
        assert!(help.contains("--agent-arg"), "{command:?}: {help}");
        assert!(!help.contains("after `--`"), "{command:?}: {help}");
    }
}
