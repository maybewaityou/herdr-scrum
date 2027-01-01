//! The Check Queue: with `[dod] max_running`, the runs of checks on this computer take turns, of
//! whichever board they are. What tells their order is what the checks write, not how long
//! anything takes.

use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::auto_review::{AUTO, Board, PANE, succeeded};
use crate::common::{PATIENCE, git, git_init, list_agent, start, wait_until};
use crate::screen::Screen;

/// A check that goes on while `hold-NAME` exists next to the repository NAME.
fn check() -> String {
    let tests = std::process::id();
    format!(
        r#"
items = [{{ text = "tests pass", check = """
name=$(basename "$PWD"); echo "begin $name" >> ../ran
while test -f "../hold-$name" && kill -0 {tests} 2>/dev/null; do sleep 0.02; done; echo "end $name" >> ../ran""" }}]
"#
    )
}

/// `[dod]` with [`check`] and `more`, for all boards.
fn dod(more: &str) -> String {
    format!("[dod]\n{more}{}", check())
}

const ONE: &str = "max_running = 1";

/// A repository and a board for each of the names, with S-1 in progress. That of `demo` has the
/// agent in [`PANE`].
struct Boards {
    demo: Board,
}

impl Boards {
    fn new(config: &str, others: &[&str]) -> Self {
        let boards = Self {
            demo: Board::new(config),
        };
        for name in others {
            let project = boards.path(name);
            fs::create_dir(&project).expect("project");
            git_init(&project);
            boards.ok(name, &["item", "new", "work"]);
            boards.ok(name, &["item", "move", "S-1", "ready"]);
            boards.ok(name, &["item", "move", "S-1", "in-progress"]);
        }
        boards
    }

    fn path(&self, name: &str) -> PathBuf {
        self.demo.temp.path().join(name)
    }

    fn command(&self, name: &str, args: &[&str]) -> Command {
        let mut command = self.demo.command(args);
        command.current_dir(self.path(name));
        command
    }

    fn ok(&self, name: &str, args: &[&str]) -> String {
        succeeded(self.command(name, args).output().expect("run herdr-scrum"))
    }

    fn show(&self, name: &str) -> Value {
        self.show_key(name, "S-1")
    }

    fn show_key(&self, name: &str, key: &str) -> Value {
        let shown = self.ok(name, &["item", "show", key, "--json"]);
        serde_json::from_str(&shown).expect("JSON")
    }

    /// The state of the round of S-1, and how many runs are before it in the queue.
    fn round(&self, name: &str) -> (String, Option<u64>) {
        self.round_of(name, "S-1")
    }

    fn round_of(&self, name: &str, key: &str) -> (String, Option<u64>) {
        let round = self.show_key(name, key)["check_round"].clone();
        let state = round["state"].as_str().unwrap_or_default().to_string();
        (state, round["ahead"].as_u64())
    }

    fn hold(&self, name: &str) {
        fs::write(self.path(&format!("hold-{name}")), "").expect("hold the check");
    }

    fn let_go(&self, name: &str) {
        fs::remove_file(self.path(&format!("hold-{name}"))).expect("let it end");
    }

    /// Run `item check S-1`, whose check goes on until [`Self::let_go`].
    fn check(&self, name: &str) -> Run {
        self.hold(name);
        self.start(self.command(name, &["item", "check", "S-1"]))
    }

    /// The same, from the moment on when it waits behind `ahead` others.
    fn queued(&self, name: &str, ahead: u64) -> Run {
        let run = self.check(name);
        self.wait_for_place(name, ahead);
        run
    }

    fn start(&self, mut command: Command) -> Run {
        let command = command.stdout(Stdio::piped()).stderr(Stdio::piped());
        Run(Some(command.spawn().expect("start herdr-scrum")))
    }

    fn wait_for_place(&self, name: &str, ahead: u64) {
        let place = ("pending".to_string(), Some(ahead));
        wait_until(&format!("{name} is behind {ahead}"), || {
            self.round(name) == place
        });
    }

    /// `ran` lists the names with a `+` when their check begins and a `-` when it ends.
    fn wait_until_ran(&self, ran: &str) {
        let ran = ran.replace('+', "begin ").replace('-', "end ");
        self.demo.wait_until_ran(&ran);
    }
}

fn running() -> (String, Option<u64>) {
    ("running".to_string(), None)
}

/// A process that does not outlive a failed test.
struct Run(Option<Child>);

impl Run {
    fn end(mut self) -> Output {
        let child = self.0.take().expect("a process");
        child.wait_with_output().expect("wait")
    }

    /// Ctrl-C sends `INT`.
    #[track_caller]
    fn signal(mut self, signal: &str) {
        let mut child = self.0.take().expect("a process");
        let pid = child.id();
        let kill = start("kill")
            .args(["-s", signal, &pid.to_string()])
            .status();
        assert!(kill.expect("kill").success());
        let begun = Instant::now();
        loop {
            if let Some(status) = child.try_wait().expect("wait") {
                assert_eq!(status.code(), None, "it was not {signal}: {status:?}");
                return;
            }
            // PATIENCE only keeps a signal that does nothing from hanging the test.
            if begun.elapsed() >= PATIENCE {
                let _ = child.kill();
                let _ = child.wait();
                panic!("process {pid} did not end after {signal} within {PATIENCE:?}");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[test]
fn runs_of_all_boards_take_turns_in_the_order_in_which_they_came() {
    let boards = Boards::new(&dod(ONE), &["a", "b"]);
    let first = boards.check("demo");
    boards.wait_until_ran("+demo");
    assert_eq!(boards.round("demo"), running());
    let second = boards.queued("b", 1);
    let third = boards.queued("a", 2);
    let text = boards.ok("a", &["item", "show", "S-1"]);
    let line = "  dod checks:  queued to be checked (2 ahead)\n";
    assert!(text.contains(line), "{text}");
    assert_eq!(boards.show("a")["item"]["status"], "in_progress");

    // A second run of the same item does not get a place of its own.
    let again = boards.command("a", &["item", "check", "S-1"]).output();
    let again = String::from_utf8(again.expect("run").stderr).expect("UTF-8");
    let refused = "the checks of S-1 are already waiting for their turn";
    assert!(again.contains(refused), "{again}");

    // Nothing holds these two up but the first one.
    boards.let_go("a");
    boards.let_go("b");
    boards.wait_until_ran("+demo");
    boards.let_go("demo");
    for run in [first, second] {
        succeeded(run.end());
    }
    let said = succeeded(third.end());
    let waited = "waiting for other checks on this computer: 2 ahead\n";
    assert!(said.starts_with(waited), "{said}");
    assert!(said.contains("1/1 DoD checks passed"), "{said}");
    boards.wait_until_ran("+demo -demo +b -b +a -a");
    assert_eq!(boards.round("a"), ("passed".to_string(), None));
}

#[test]
fn as_many_run_at_the_same_time_as_the_setting_says() {
    // The setting of a board is about nothing.
    let config = format!(
        "{}\n[boards.a.dod]\nmax_running = 9{}",
        dod("max_running = 2"),
        check()
    );
    let boards = Boards::new(&config, &["a", "b"]);
    let _first = boards.check("demo");
    boards.wait_until_ran("+demo");
    let second = boards.check("b");
    boards.wait_until_ran("+demo +b");
    let _third = boards.queued("a", 2);
    assert_eq!(boards.round("b"), running());

    // The one that began later may end earlier.
    boards.let_go("b");
    succeeded(second.end());
    boards.wait_until_ran("+demo +b -b +a");
    assert_eq!(boards.round("demo"), running());
    assert_eq!(boards.round("a"), running());
}

#[test]
fn without_the_setting_nobody_waits() {
    let boards = Boards::new(&dod(""), &["a", "b"]);
    let _runs = ["demo", "a", "b"].map(|name| {
        let run = boards.check(name);
        wait_until(name, || boards.round(name) == running());
        run
    });
    wait_until("all of them run", || {
        let ran = boards.demo.ran();
        ran.matches("begin").count() == 3
    });
    assert!(!boards.demo.ran().contains("end"));
    assert!(!boards.path("state/scrum.check-queue").exists());
}

#[test]
fn whoever_gives_up_or_is_killed_lets_the_next_one_go_on() {
    for signal in ["INT", "KILL"] {
        let boards = Boards::new(&dod(ONE), &["a", "b"]);
        let first = boards.check("demo");
        boards.wait_until_ran("+demo");
        let second = boards.queued("a", 1);
        let third = boards.queued("b", 2);
        second.signal(signal);
        // Nobody has to tidy up for that.
        boards.wait_for_place("b", 1);

        // The same for one that runs its checks, which end with it.
        first.signal(signal);
        boards.wait_until_ran("+demo +b");
        boards.let_go("b");
        succeeded(third.end());

        // The database learns of it with the next sync, and nothing waits for a result.
        boards.ok("a", &["sync"]);
        let round = boards.show("a")["check_round"].clone();
        assert_eq!(round["state"], "cancelled", "{signal}");
        assert_eq!(round["note"], "they were stopped before the end");
        let again = boards.check("a");
        boards.wait_until_ran("+demo +b -b +a");
        boards.let_go("a");
        succeeded(again.end());
    }
}

#[test]
fn an_item_that_is_moved_away_leaves_the_queue() {
    let boards = Boards::new(&dod(ONE), &["a", "b"]);
    let _first = boards.check("demo");
    boards.wait_until_ran("+demo");
    let second = boards.queued("a", 1);
    let _third = boards.queued("b", 2);
    boards.ok("a", &["item", "move", "S-1", "ready"]);
    let output = second.end();
    assert!(!output.status.success(), "{output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    let why = "the checks of S-1 have no result: it is Ready now";
    assert!(error.contains(why), "{error}");
    boards.wait_for_place("b", 1);
    boards.wait_until_ran("+demo");
}

/// The limit of a check begins with the check.
#[test]
fn the_time_in_the_queue_does_not_count() {
    let board = format!("[boards.a.dod]\ntimeout_secs = 3{}", check());
    let boards = Boards::new(&format!("{}{board}", dod(ONE)), &["a"]);
    let first = boards.check("demo");
    boards.wait_until_ran("+demo");
    let second = boards.queued("a", 1);
    boards.let_go("a");
    std::thread::sleep(Duration::from_secs(4));
    boards.wait_until_ran("+demo");
    boards.let_go("demo");
    succeeded(first.end());
    let said = succeeded(second.end());
    assert!(said.contains("1/1 DoD checks passed"), "{said}");
}

#[test]
fn what_has_passed_waits_for_nobody() {
    let boards = Boards::new(&dod(ONE), &["a"]);
    let first = boards.check("demo");
    boards.let_go("demo");
    succeeded(first.end());
    let _other = boards.check("a");
    boards.wait_until_ran("+demo -demo +a");
    let said = boards.ok("demo", &["item", "check", "S-1"]);
    assert!(said.contains("passed earlier on this commit"), "{said}");
    assert!(!said.contains("waiting"), "{said}");
}

/// What the board says about S-1 of `demo` and its agent.
struct Seen {
    status: Value,
    agent: Value,
    your_turn: Value,
}

/// The agent has ended its turn a while ago, and a sync looks at it.
fn agent_rests(boards: &Boards) -> Seen {
    let demo = &boards.demo;
    list_agent(&demo.log, "dev", PANE, "idle");
    demo.age("item", "updated_at", 60);
    demo.ok(&["sync"]);
    let read = |args: &[&str]| -> Value { serde_json::from_str(&demo.ok(args)).expect("JSON") };
    let mine = read(&["boards", "--json"]);
    let mine = mine.as_array().expect("boards").iter();
    let mut mine = mine.filter(|board| board["slug"] == "demo");
    Seen {
        status: demo.show()["item"]["status"].clone(),
        agent: read(&["standup", "--json"])["today"][0]["agent_status"].clone(),
        your_turn: mine.next().expect("demo")["your_turn"].clone(),
    }
}

#[test]
fn an_agent_that_ends_its_turn_while_its_checks_are_queued_has_not_stopped() {
    let config = format!("[wip_limits]\nin_progress = 1\n{}", dod(ONE));
    let boards = Boards::new(&config, &["a"]);
    let demo = &boards.demo;
    demo.ok(&["item", "new", "next"]);
    demo.ok(&["item", "move", "S-2", "ready"]);
    demo.ok(&["item", "start", "S-2", "--queue", "--agent", "claude"]);
    let other = boards.check("a");
    boards.wait_until_ran("+a");
    list_agent(&demo.log, "dev", PANE, "working");
    boards.hold("demo");
    let mut check = boards.command("demo", &["item", "check", "S-1"]);
    check.env("HERDR_PANE_ID", PANE);
    let check = boards.start(check);
    boards.wait_for_place("demo", 1);

    // However long that takes.
    demo.age("item_check", "opened_at", 600);
    let seen = agent_rests(&boards);
    assert_eq!(seen.status, "in_progress");
    assert_eq!(seen.agent, "queued");
    assert_eq!(seen.your_turn, 0);
    boards.wait_for_place("demo", 1);

    boards.let_go("a");
    succeeded(other.end());
    boards.wait_until_ran("+a -a +demo");
    let seen = agent_rests(&boards);
    assert_eq!(seen.status, "in_progress");
    assert_eq!(seen.agent, "checking");
    assert_eq!(seen.your_turn, 0);
    boards.let_go("demo");
    succeeded(check.end());
    assert_eq!(demo.show()["completion_report"], Value::Null);
    assert_eq!(demo.tab_commands(), [""; 0], "S-2 has no room yet");
    assert_eq!(demo.notifications(), "");
}

#[test]
fn an_agent_does_not_wait_forever_for_a_queued_run_that_was_killed() {
    let boards = Boards::new(&dod(ONE), &["a"]);
    let _other = boards.check("a");
    boards.wait_until_ran("+a");
    boards.queued("demo", 1).signal("KILL");
    let seen = agent_rests(&boards);
    assert_eq!(seen.status, "in_progress", "it may start over");
    assert_eq!(seen.agent, "idle");
    assert_eq!(boards.round("demo"), ("cancelled".to_string(), None));
    boards.demo.age("item_check", "finished_at", 60);
    let seen = agent_rests(&boards);
    assert_eq!(seen.status, "review");
    assert_eq!(seen.your_turn, 1);
}

#[test]
fn a_report_while_the_run_is_queued_waits_for_that_run() {
    for killed in [false, true] {
        let boards = Boards::new(&format!("{AUTO}{}", dod(ONE)), &["a"]);
        let demo = &boards.demo;
        let other = boards.check("a");
        boards.wait_until_ran("+a");
        let check = boards.queued("demo", 1);
        demo.report();
        demo.age("item_check", "opened_at", 600);
        demo.ok(&["sync"]);
        assert_eq!(demo.tab_commands(), [""; 0], "it needs no other one");
        assert_eq!(demo.step(), "checking");
        boards.wait_for_place("demo", 1);

        if killed {
            check.signal("KILL");
            let said = demo.ok(&["sync"]);
            assert!(said.contains("running the DoD checks in tab"), "{said}");
            continue;
        }
        boards.let_go("demo");
        boards.let_go("a");
        succeeded(other.end());
        succeeded(check.end());
        boards.wait_until_ran("+a -a +demo -demo");
        assert_eq!(demo.step(), "asking");
    }
}

#[test]
fn the_checks_of_an_automatic_review_wait_for_their_turn_as_well() {
    let boards = Boards::new(&format!("{AUTO}{}", dod(ONE)), &["a"]);
    let demo = &boards.demo;
    let other = boards.check("a");
    boards.wait_until_ran("+a");
    demo.report();
    let tab = boards.start(demo.tab());
    boards.wait_for_place("demo", 1);

    // Its tab was opened long ago, and still it is not taken for one that never ran them.
    demo.age("item_check", "opened_at", 600);
    demo.ok(&["sync"]);
    boards.wait_for_place("demo", 1);
    assert_eq!(demo.step(), "checking");
    let error = demo.fails(&["item", "move", "S-1", "done"]);
    let refused = "the DoD checks of S-1 are waiting for their turn; wait for them, \
                   or pass --force to accept without them (recorded)";
    assert!(error.contains(refused), "{error}");

    boards.let_go("a");
    succeeded(other.end());
    succeeded(tab.end());
    boards.wait_until_ran("+a -a +demo -demo");
    assert_eq!(demo.step(), "reviewing");
}

#[test]
fn a_tab_that_is_closed_while_it_waits_says_so_at_once() {
    let boards = Boards::new(&format!("{AUTO}{}", dod(ONE)), &["a"]);
    let demo = &boards.demo;
    let _other = boards.check("a");
    boards.wait_until_ran("+a");
    demo.report();
    let tab = boards.start(demo.tab());
    boards.wait_for_place("demo", 1);
    tab.signal("HUP");
    demo.ok(&["sync"]);
    let shown = demo.show();
    assert_eq!(shown["auto_review"]["stop_cause"], "no_check_result");
    let why = "they were stopped before the end";
    assert_eq!(shown["auto_review"]["note"], why);
}

#[test]
fn accepting_waits_until_it_may_run_what_has_not_passed() {
    let boards = Boards::new(&dod(ONE), &["a"]);
    let demo = &boards.demo;
    demo.report();
    let other = boards.check("a");
    boards.wait_until_ran("+a");
    let mut accept = boards.start(demo.command(&["item", "move", "S-1", "done"]));
    let stderr = accept.0.as_mut().and_then(|child| child.stderr.take());
    let mut stderr = std::io::BufReader::new(stderr.expect("piped"));
    let mut said = String::new();
    std::io::BufRead::read_line(&mut stderr, &mut said).expect("read");
    assert_eq!(said, "waiting for other checks on this computer: 1 ahead\n");
    let shown = demo.show();
    assert_eq!(shown["item"]["status"], "review");
    assert_eq!(shown["acceptance_ahead"], 1);
    let text = demo.ok(&["item", "show", "S-1"]);
    assert!(
        text.contains("  dod checks:  queued to be checked (1 ahead)\n"),
        "{text}"
    );
    boards.wait_until_ran("+a");
    boards.let_go("a");
    succeeded(other.end());
    succeeded(accept.end());
    assert_eq!(demo.show()["item"]["status"], "done");
    boards.wait_until_ran("+a -a +demo -demo");
}

/// Without a limit for `demo`, its acceptance would run next to the check of `a`.
#[test]
fn an_automatic_acceptance_waits_for_its_turn_before_it_takes_the_checkout() {
    let config = format!("[review]\nauto_done = true\n{}", dod(ONE));
    let boards = Boards::new(&config, &["a"]);
    let demo = &boards.demo;
    list_agent(&demo.log, "dev", PANE, "done");
    demo.commit("work");
    demo.report();
    demo.ok(&["item", "review", "start", "S-1"]);
    let mut verdict = demo.verdict("approved", "fine");
    verdict.args(["--dod-json", r#"[{"text": "tests pass", "met": true}]"#]);
    succeeded(verdict.output().expect("finish"));
    assert_eq!(demo.step(), "accepting");

    let other = boards.check("a");
    boards.wait_until_ran("+a");
    let mut tab = boards.start(demo.tab());
    let stdout = tab.0.as_mut().and_then(|child| child.stdout.take());
    let mut stdout = std::io::BufReader::new(stdout.expect("piped"));
    let mut said = String::new();
    while !said.contains("waiting for other checks on this computer: 1 ahead\n") {
        let read = std::io::BufRead::read_line(&mut stdout, &mut said);
        assert!(read.expect("read") > 0, "{said}");
    }
    let shown = demo.show();
    assert_eq!(shown["acceptance_ahead"], 1);
    let text = demo.ok(&["item", "show", "S-1"]);
    assert!(
        text.contains("  dod checks:  queued to be checked (1 ahead)\n"),
        "{text}"
    );
    boards.let_go("a");
    succeeded(other.end());
    std::io::Read::read_to_string(&mut stdout, &mut said).expect("read");
    assert!(said.contains("S-1 is Done"), "{said}");
    assert!(tab.end().status.success());
    boards.wait_until_ran("+a -a +demo -demo");
}

#[test]
fn the_card_and_the_details_say_how_many_runs_come_first() {
    let config = format!("{}\n[ui]\nrefresh_secs = 300\n", dod(ONE));
    let boards = Boards::new(&config, &["a", "b"]);
    let _first = boards.check("a");
    boards.wait_until_ran("+a");
    let second = boards.queued("b", 1);
    let mut command = boards.command("demo", &["board"]);
    command.env_remove("NO_COLOR");
    let mut screen = Screen::show(command, boards.demo.temp.path());
    screen.wait_to_see("retry");
    let third = boards.check("demo");
    // A card has two lines for that here.
    screen.wait_until("its place", |shown| {
        shown.contains("check queue ·") && shown.contains("2 ahead")
    });
    // From the Backlog, In Progress is the second column to the right.
    screen.send("ll\r");
    screen.wait_to_see("queued to be checked · 2 ahead");
    // Nobody writes that into the database.
    second.signal("KILL");
    screen.wait_to_see("queued to be checked · 1 ahead");

    boards.let_go("a");
    boards.wait_until_ran("+a -a +demo");
    screen.wait_until("the checks have begun", |shown| {
        shown.contains("checking") && !shown.contains("queued to be checked")
    });
    boards.let_go("demo");
    succeeded(third.end());
    screen.wait_to_see("checks passed");
}

#[test]
fn the_card_and_item_show_say_how_many_runs_are_before_an_acceptance() {
    let config = format!("{}\n[ui]\nrefresh_secs = 300\n", dod(ONE));
    let boards = Boards::new(&config, &["a"]);
    let demo = &boards.demo;
    demo.report();
    let other = boards.check("a");
    boards.wait_until_ran("+a");
    let accept = boards.start(demo.command(&["item", "move", "S-1", "done"]));
    wait_until("the acceptance waits", || {
        demo.show()["acceptance_ahead"] == 1
    });
    let text = demo.ok(&["item", "show", "S-1"]);
    assert!(
        text.contains("  dod checks:  queued to be checked (1 ahead)\n"),
        "{text}"
    );
    let mut command = demo.command(&["board"]);
    command.env_remove("NO_COLOR");
    let screen = Screen::show(command, demo.temp.path());
    screen.wait_to_see("retry");
    screen.wait_until("the card says how many come first", |shown| {
        shown.contains("check +1")
            || shown.contains("check · 1 ahead")
            || shown.contains("check queue · 1 ahead")
    });
    boards.let_go("a");
    succeeded(other.end());
    succeeded(accept.end());
    boards.wait_until_ran("+a -a +demo -demo");
}

#[test]
fn a_run_that_waits_for_a_shared_checkout_takes_no_place() {
    let boards = Boards::new(&dod("max_running = 2"), &["a"]);
    let demo = &boards.demo;
    demo.ok(&["item", "new", "second"]);
    demo.ok(&["item", "move", "S-2", "ready"]);
    demo.ok(&["item", "move", "S-2", "in-progress"]);
    // S-1 runs in the checkout that S-2 of the same board uses.
    let first = boards.check("demo");
    boards.wait_until_ran("+demo");
    let second = boards.start(boards.command("demo", &["item", "check", "S-2"]));
    wait_until("S-2 waits for the shared checkout", || {
        boards.round_of("demo", "S-2") == ("pending".to_string(), Some(1))
    });
    // The other board has a checkout of its own, so it may go on before S-2.
    let other = boards.check("a");
    boards.wait_until_ran("+demo +a");
    // S-2 still waits for the checkout.
    assert_eq!(
        boards.round_of("demo", "S-2"),
        ("pending".to_string(), Some(1))
    );
    boards.let_go("demo");
    boards.wait_until_ran("+demo +a -demo +demo -demo");
    succeeded(second.end());
    boards.let_go("a");
    boards.wait_until_ran("+demo +a -demo +demo -demo -a");
    succeeded(other.end());
    succeeded(first.end());
}

#[test]
fn in_worktree_mode_each_item_has_its_own_checkout() {
    let config = format!(
        "[boards.demo]\nworkspace_mode = \"worktree\"\n{}",
        dod("max_running = 2")
    );
    let boards = Boards::new(&config, &[]);
    let demo = &boards.demo;
    demo.ok(&["item", "new", "second"]);
    demo.ok(&["item", "move", "S-2", "ready"]);
    demo.ok(&["item", "move", "S-2", "in-progress"]);
    for (place, branch) in [("one", "scrum/demo/s-1"), ("two", "scrum/demo/s-2")] {
        let dir = demo.temp.path().join(place);
        git(&demo.project, &["branch", branch]);
        git(
            &demo.project,
            &["worktree", "add", dir.to_str().expect("path"), branch],
        );
    }
    boards.hold("one");
    let first = boards.start(boards.command("demo", &["item", "check", "S-1"]));
    boards.wait_until_ran("+one");
    boards.hold("two");
    let second = boards.start(boards.command("demo", &["item", "check", "S-2"]));
    boards.wait_until_ran("+one +two");
    assert_eq!(boards.round_of("demo", "S-1"), running());
    assert_eq!(boards.round_of("demo", "S-2"), running());
    boards.let_go("one");
    boards.let_go("two");
    succeeded(first.end());
    succeeded(second.end());
}

#[test]
fn doctor_names_the_limit_and_warns_of_one_that_has_no_effect() {
    let config = format!("{}\n[boards.a.dod]\nmax_running = 2{}", dod(ONE), check());
    let boards = Boards::new(&config, &["a"]);
    let said = boards.ok("demo", &["doctor"]);
    let limit = "check queue: at most 1 run of checks at a time on this computer\n";
    assert!(said.contains(limit), "{said}");
    let ignored = "[boards.a.dod]: WARNING max_running has no effect here: it is about all \
                   boards, so set it under [dod]\n";
    assert!(said.contains(ignored), "{said}");
    assert_eq!(boards.show("demo")["check_round"], json!(null));
}
