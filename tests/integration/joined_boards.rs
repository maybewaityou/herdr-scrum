//! `boards join`: a computer that shows the board of another one, against a stand-in for the
//! hub.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::auto_review::succeeded;
use crate::common::*;
use crate::dispatches::database;
use crate::screen::Screen;
use crate::test_dispatch::{AGENT, PANE, dispatched, received};
use crate::test_hub::{Fault, TestHub};
use crate::watch::Home;

/// `hub run`, for as long as the test needs it. Its Herdr writes to [`herdr_log`].
pub struct LiveConnection(Child);

impl LiveConnection {
    pub fn of(home: &Home) -> Self {
        Self::start(home, home.command(&["hub", "run"]))
    }

    /// The same in the Herdr session of `socket`.
    pub fn in_session(home: &Home, socket: &Path) -> Self {
        let mut command = home.command(&["hub", "run"]);
        command.env("HERDR_SOCKET_PATH", socket);
        Self::start(home, command)
    }

    fn start(home: &Home, mut command: Command) -> Self {
        without_own_steps(&mut command);
        command.env("FAKE_HERDR_LOG", herdr_log(home));
        let command = command.stdout(Stdio::null()).stderr(Stdio::null());
        let process = Self(command.spawn().expect("start"));
        wait_until("connected", || {
            json_of(home, &["hub", "status", "--json"])["live_connection"]["state"] == "connected"
        });
        process
    }
}

/// What the stand-in for Herdr on this computer was asked for.
pub fn herdr_log(home: &Home) -> PathBuf {
    home.path("herdr.log")
}

impl Drop for LiveConnection {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The board `demo` of the computer `mac`, and the computer `mini` with a clone of its
/// repository.
pub struct Machines {
    pub hub: TestHub,
    pub mac: Home,
    pub mini: Home,
}

impl Machines {
    /// `mac` has S-1 and S-2, and shares its board.
    pub fn new() -> Self {
        let machines = Self {
            hub: TestHub::start(),
            mac: Home::new(),
            mini: Home::new(),
        };
        let Self { hub, mac, mini } = &machines;
        git_init(&mac.path("demo"));
        mac.ok(&["item", "new", "first on mac"]);
        mac.ok(&["item", "new", "second on mac"]);
        mac.ok(&["hub", "connect", &hub.first_code("mac")]);
        mac.ok(&["boards", "share"]);
        let code = mac.ok(&["hub", "invite", "mini"]);
        mini.ok(&["hub", "connect", code.trim()]);
        machines
    }

    fn clone_with(&self, options: &[&str]) {
        self.clone_for(&self.mini, options);
    }

    /// Give another computer a clone of the repository of `mac`.
    pub fn clone_for(&self, home: &Home, options: &[&str]) {
        self.clone_to(&home.path("demo"), options);
    }

    fn clone_to(&self, dir: &Path, options: &[&str]) {
        let from = format!("file://{}", self.mac.path("demo").display());
        let mut args = vec!["clone", "--quiet"];
        args.extend(options);
        args.extend([from.as_str(), "."]);
        git_run(dir, &args);
    }

    /// Both are connected, and `mini` shows the board.
    pub fn joined() -> (Self, [LiveConnection; 2]) {
        let machines = Self::new();
        let live = machines.join_in(&machines.mini.path("demo"));
        (machines, live)
    }

    /// Have `mini` join in a clone at `dir`, which is empty.
    pub fn join_in(&self, dir: &Path) -> [LiveConnection; 2] {
        self.clone_to(dir, &[]);
        let live = [&self.mac, &self.mini].map(LiveConnection::of);
        let mut join = self.mini.command(&["boards", "join"]);
        let joined = succeeded(join.current_dir(dir).output().expect("join"));
        assert!(joined.contains("the copy here is as of "), "{joined}");
        live
    }
}

pub fn json_of(home: &Home, args: &[&str]) -> Value {
    serde_json::from_str(&home.ok(args)).expect("json")
}

pub fn refused(home: &Home, args: &[&str]) -> String {
    let output = home.run(args);
    assert!(!output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stderr).expect("utf-8")
}

/// Run a command that reads the board `demo` of `mac` until it calls that up to date, and return
/// what is wrong with it.
///
/// It waits for three seconds, and on a busy computer the main machine may need longer to say
/// whether anything has changed. Then the command asks to be run again. That is all that a run may
/// lack: `is_right` judges each of them.
pub fn problem_until_confirmed(
    home: &Home,
    args: &[&str],
    is_right: impl Fn(&Output) -> bool,
) -> Option<String> {
    let begun = Instant::now();
    loop {
        let output = home.run(args);
        let says = String::from_utf8_lossy(&output.stderr);
        let is_confirmed = says.contains("note: this is board demo of mac, up to date: ");
        let is_late = says.contains("note: this is board demo of mac only as of ")
            && says.contains("; run the command again in a few seconds");
        // PATIENCE only keeps a main machine that never answers from hanging the test.
        let may_run_again = is_late && begun.elapsed() < PATIENCE;
        if !is_right(&output) || !(is_confirmed || may_run_again) {
            return Some(format!("{args:?}: {output:?}"));
        }
        if is_confirmed {
            return None;
        }
    }
}

/// The board as the human of this computer has it open.
pub fn open_board(home: &Home) -> Screen {
    let mut board = home.command(&["board"]);
    board.env("TERM", "xterm-256color");
    Screen::show(board, home.temp.path())
}

#[test]
fn a_change_on_the_main_machine_is_on_the_open_board_within_seconds() {
    let (machines, _live) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    // Only what is new makes the board read anything again.
    mini.configure("[ui]\nrefresh_secs = 300");
    let mut board = open_board(mini);
    board.wait_to_see("read-only · main machine mac · ");
    board.wait_to_see("first on");
    // The human reads the details of S-2.
    board.send("j\r");
    board.wait_to_see("Details · S-2");

    // The live connections do not wait for the next minute: it is an hour away here.
    let changes: [(&[&str], &str); 2] = [
        (&["item", "edit", "S-2", "--title", "renamed"], "renamed"),
        // Above the other two.
        (&["item", "new", "urgent", "--priority", "1"], "urgent"),
    ];
    for (change, shows) in changes {
        mac.ok(change);
        board.wait_to_see(shows);
        assert!(board.shown().contains("Details · S-2"));
    }
    board.send("\x1b");
    board.wait_until("the board without the details", |shown| {
        !shown.contains("Details · S-2")
    });
    let shown = board.shown();
    assert!(
        shown.contains("▸ S-2") && !shown.contains("▸ S-3"),
        "{shown}"
    );

    // Nothing can be changed here, and the human is told where to do that.
    board.send("n");
    board.wait_to_see("this board is read-only here; change it on its main machine mac");
}

#[test]
fn an_open_board_says_when_nothing_new_arrives_and_goes_back_to_the_own_one() {
    let (machines, live) = Machines::joined();
    let Machines { hub, mini, .. } = &machines;
    mini.configure("[ui]\nrefresh_secs = 1");
    let board = open_board(mini);
    board.wait_to_see("read-only · main machine mac · ");
    board.wait_to_see("first on");
    let [mac_live, mini_live] = live;
    drop(mac_live);
    hub.last_seen("mac", jiff::SignedDuration::from_mins(5));
    board.wait_to_see("main machine mac offline 5m · as of ");
    drop(mini_live);
    board.wait_to_see("read-only · main machine mac · not updated · as of ");
    board.wait_to_see("`herdr-scrum watch install`");

    // The human goes back to what was here before.
    let left = mini.ok(&["boards", "leave"]);
    assert_eq!(
        left,
        "board demo of mac is not shown here any more; its copy is deleted\n"
    );
    board.wait_until("the own board", |shown| {
        !shown.contains("read-only") && !shown.contains("first on")
    });
    assert!(mini.ok(&["sprint", "current"]).contains("s1"));
    mini.ok(&["item", "new", "own"]);
    board.wait_to_see("own");
}

#[test]
fn a_board_with_a_slug_that_is_not_ours_is_not_joined() {
    let machines = Machines::new();
    let Machines { hub, mini, .. } = &machines;
    let slug = "Bad_Slug";
    hub.set_slug("demo", slug);
    machines.clone_with(&[]);
    let before = json_of(mini, &["boards", "--json"]);
    let said = refused(mini, &["boards", "join"]);
    assert!(said.contains(slug), "{said}");
    assert!(said.contains("slug"), "{said}");
    assert!(hub.joined(slug).is_empty());
    let boards = json_of(mini, &["boards", "--json"]);
    assert_eq!(
        boards, before,
        "something of the board was left here: {boards}"
    );
    assert!(!mini.path("state/copies").exists());
}

#[test]
fn a_board_is_found_by_the_first_commit_of_its_repository() {
    let machines = Machines::new();
    let Machines { mac, mini, .. } = &machines;
    let _live = LiveConnection::of(mac);
    let join = &["boards", "join"];

    let says = refused(mini, join);
    assert!(says.contains("git"), "there is no repository: {says}");
    // A history of its own.
    git_init(&mini.path("demo"));
    git_run(
        &mini.path("demo"),
        &[
            "commit",
            "--quiet",
            "--amend",
            "--allow-empty",
            "-m",
            "another first commit",
        ],
    );
    for args in [&join[..], &["boards", "join", "demo"]] {
        let says = refused(mini, args);
        assert!(says.contains("first commit"), "{says}");
        assert!(!says.contains("--unshallow"), "{says}");
    }
    let says = refused(mini, &["boards", "join", "nothing"]);
    assert!(says.contains("nothing") && says.contains("demo"), "{says}");
    assert_eq!(mini.ok(&["boards", "leave"]), "board demo is not joined\n");
    assert_eq!(machines.hub.joined("demo"), [""; 0]);
}

#[test]
fn a_shallow_clone_or_one_with_items_cannot_join() {
    let machines = Machines::new();
    let Machines { mac, mini, .. } = &machines;
    let _live = LiveConnection::of(mac);
    let demo = mac.path("demo");
    git_run(
        &demo,
        &["commit", "--quiet", "--allow-empty", "-m", "second"],
    );
    machines.clone_with(&["--depth", "1"]);
    let says = refused(mini, &["boards", "join"]);
    assert!(says.contains("git fetch --unshallow"), "{says}");
    git_run(&mini.path("demo"), &["fetch", "--quiet", "--unshallow"]);

    for title in ["one", "two"] {
        mini.ok(&["item", "new", title]);
    }
    let says = refused(mini, &["boards", "join"]);
    for part in [
        "2 item",
        "boards archive demo",
        "boards delete demo",
        "item transfer KEY --to-board BOARD",
    ] {
        assert!(says.contains(part), "no {part:?} in {says}");
    }
    assert_eq!(machines.hub.joined("demo"), [""; 0]);

    // One of the ways out.
    mini.ok(&["boards", "delete", "demo", "--yes"]);
    let joined = json_of(mini, &["boards", "join", "--json"]);
    assert_eq!(joined["board"], "demo");
    assert_eq!(joined["main_machine"], "mac");
    assert!(joined["as_of"].is_string(), "{joined}");
    assert_eq!(joined["problem"], Value::Null);
    let items = json_of(mini, &["item", "list", "--json"]);
    assert_eq!(items.as_array().expect("items").len(), 2);
    let left = json_of(mini, &["boards", "leave", "--json"]);
    assert_eq!(left["was_joined"], true);
}

/// Recording the joined board here happens before the Hub is told about it. On a busy computer
/// that can take longer than one request to the Hub may. The Hub is then still asked, with time
/// of its own, and the board is joined.
#[test]
fn a_board_is_joined_although_recording_it_took_longer_than_a_hub_request() {
    let machines = Machines::new();
    let Machines { hub, mac, mini } = &machines;
    machines.clone_with(&[]);
    let limit = Duration::from_millis(800);

    // Hold the answer to the list of boards, so that the command's next step is to record the
    // board here.
    hub.hold("boards.list");
    let mut join = mini.command(&["boards", "join"]);
    join.env(
        "HERDR_SCRUM_TEST_HUB_LIMIT_MS",
        limit.as_millis().to_string(),
    );
    let join = thread::spawn(move || join.output().expect("run herdr-scrum"));
    wait_until("the list of boards to be asked for", || {
        hub.holds("boards.list")
    });

    // Another process holds the database longer than a request to the Hub may take.
    let lock = database(mini);
    lock.execute_batch("BEGIN IMMEDIATE")
        .expect("hold the database");
    hub.stop_holding("boards.list");
    thread::sleep(limit + Duration::from_millis(200));
    lock.execute_batch("COMMIT").expect("release the database");

    // The Main Machine is there to send the first copy once it is asked for it.
    let live = LiveConnection::of(mac);
    let output = join.join().expect("no panic");
    assert!(output.status.success(), "{output:?}");
    let shown = String::from_utf8(output.stdout).expect("utf-8");
    assert!(shown.contains("board demo of mac is now shown"), "{shown}");
    assert!(shown.contains("the copy here is as of "), "{shown}");
    assert_eq!(hub.joined("demo"), ["mini"]);
    assert_eq!(hub.times("boards.join").len(), 1);
    drop(live);
}

/// A Hub that does not answer to the join is still reported as not answering in time, within the
/// limit of one request, and nothing is joined here.
#[test]
fn a_hub_that_does_not_answer_the_join_is_reported_within_its_time() {
    let machines = Machines::new();
    let Machines { hub, mini, .. } = &machines;
    machines.clone_with(&[]);
    let before = json_of(mini, &["boards", "--json"]);
    let limit = Duration::from_millis(500);
    hub.fail_after(0, "boards.join", Some(Fault::Silence));

    let mut join = mini.command(&["boards", "join"]);
    join.env(
        "HERDR_SCRUM_TEST_HUB_LIMIT_MS",
        limit.as_millis().to_string(),
    );
    let begun = Instant::now();
    let output = join.output().expect("run herdr-scrum");
    let lasted = begun.elapsed();
    assert!(!output.status.success(), "{output:?}");
    let says = String::from_utf8_lossy(&output.stderr);
    assert!(says.contains("the hub did not answer in time"), "{says}");
    assert!(says.contains("join board demo"), "{says}");
    assert_eq!(hub.times("boards.join").len(), 1);
    // A busy computer may take longer than the limit, but not as long as the Hub would hang.
    assert!(lasted < Duration::from_secs(5), "{lasted:?}");
    assert_eq!(hub.joined("demo"), [""; 0]);
    assert_eq!(json_of(mini, &["boards", "--json"]), before);
}

/// Every command that changes a board, as somebody would run it.
const CHANGES: &[&str] = &[
    "item new another",
    "item move S-1 ready",
    "item start S-1",
    "item start S-1 --dry-run",
    "item take-back S-1",
    "item unqueue S-1",
    "item review start S-1",
    "item review start S-1 --dry-run",
    "item review test S-1 --token 0 -- true",
    "item review finish S-1 --verdict approved --token 0",
    "item review cancel S-1",
    "item check S-1",
    "item take-in S-1",
    "item finalize start S-1",
    "item finalize start S-1 --dry-run",
    "item finalize test S-1 --token 0 -- true",
    "item finalize finish S-1 --token 0",
    "item finalize fail S-1 --token 0",
    "item finalize cancel S-1",
    "item rework S-1 again",
    "item prompt S-1 hello",
    "item link S-1 --pane p1",
    "item unlink S-1",
    "item edit S-1 --title other",
    "item block S-1 --reason nothing",
    "item unblock S-1",
    "item depend S-1 --on S-2",
    "item undepend S-1 --on S-2",
    "item steps S-1 1/3",
    "item archive S-1",
    "item unarchive S-1",
    "item rank S-1 --top",
    "item transfer S-1 --to-board notes",
    "item refine S-1",
    "sprint start --name s2",
    "sprint schedule --name s2 --days 7",
    "sprint edit --name s2",
    "sprint close",
    "sprint cancel --reason nothing",
    "sprint review",
    "plan --from README.md",
    "plan --from README.md --dry-run",
    "boards rename other",
    "boards goal set other",
    "boards goal achieve",
    "boards goal abandon",
    "report snapshot",
    "retro write",
    "retro add-action better",
    "follow-up file 1",
    "follow-up dismiss 1",
    "push",
    "push --dry-run",
    "sync",
    "badges",
    "import github --repo a/b",
    "import markdown --from README.md",
];

/// Those that only read one.
const SHOWS: &[&str] = &[
    "item list",
    "item list --json",
    "item show S-1",
    "item estimate S-1",
    "item review show S-1",
    "item finalize show S-1",
    "sprint current",
    "sprint review --print",
    "requirements list",
    "boards goal show",
    "standup",
    "report burndown",
    "report cfd",
    "report velocity",
    "report cycle",
    "report flow",
    "report aging",
    "report impediments",
    "retro actions",
    "follow-up list",
    "export",
    "backup",
];

/// Those that read the copy and then say there is nowhere to jump on this board yet.
const FOCUS: &[&str] = &["item focus S-1"];

/// How many of those that read run at the same time at most: other tests need this computer too.
const AT_ONCE: usize = 8;

/// The others are about this computer, not about the board in this repository. What they do
/// with a joined board has tests of its own. `item test` runs its command in any case, and only
/// takes it down for an item that an agent here works on.
const OTHERS: &[&str] = &[
    "agent-event",
    "board",
    "boards archive",
    "boards delete",
    "boards join",
    "boards leave",
    "boards share",
    "boards unarchive",
    "boards unshare",
    "config list",
    "config template",
    "doctor",
    "hub away",
    "hub back",
    "hub connect",
    "hub disconnect",
    "hub follow",
    "hub invite",
    "hub machine",
    "hub revoke",
    "hub run",
    "hub status",
    "item test",
    "requirements show",
    "restore",
    "startup",
    "watch install",
    "watch run",
    "watch status",
    "watch uninstall",
];

/// All commands without the options, as the help lists them.
fn all_commands(home: &Home, under: &[&str]) -> Vec<String> {
    let help = home.ok(&[under, &["--help"]].concat());
    let listed = help.lines().skip_while(|line| *line != "Commands:").skip(1);
    let names = listed
        .take_while(|line| !line.is_empty())
        .filter(|line| line.starts_with("  ") && !line.starts_with("   "))
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| *name != "help");
    let below: Vec<String> = names
        .flat_map(|name| all_commands(home, &[under, &[name]].concat()))
        .collect();
    if below.is_empty() {
        return vec![under.join(" ")];
    }
    below
}

#[test]
fn every_command_that_changes_the_board_names_the_main_machine_instead() {
    let (machines, _live) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    fs::write(mini.path("demo/README.md"), "- [ ] a task\n").expect("a file");
    let known = |command: &String| {
        let is_it = |it: &&str| *it == command || it.starts_with(&format!("{command} "));
        [CHANGES, SHOWS, FOCUS, OTHERS].concat().iter().any(is_it)
    };
    let mut new = all_commands(mini, &[]);
    assert!(new.len() > 70, "{new:?}");
    new.retain(|command| !known(command));
    assert_eq!(new, [""; 0], "put these into one of the lists above");

    let before = mac.ok(&["export"]);
    let mut wrong = Vec::new();
    for command in CHANGES {
        let args: Vec<&str> = command.split(' ').collect();
        let output = mini.run(&args);
        let says = String::from_utf8_lossy(&output.stderr);
        if output.status.success() || !says.contains("on its main machine mac") {
            wrong.push(format!("{command}: {output:?}"));
        }
    }
    let is_shown = |output: &Output| output.status.success();
    let is_nowhere = |output: &Output| {
        let says = String::from_utf8_lossy(&output.stderr);
        !output.status.success() && says.contains("S-1 has not been started yet")
    };
    let problem = |command: &str| {
        let args: Vec<&str> = command.split(' ').collect();
        if FOCUS.contains(&command) {
            problem_until_confirmed(mini, &args, is_nowhere)
        } else {
            problem_until_confirmed(mini, &args, is_shown)
        }
    };
    // Each of them waits for about two seconds until `mac` confirms its copy, and one confirmation
    // is enough for all that have asked by then.
    for commands in [SHOWS, FOCUS].concat().chunks(AT_ONCE) {
        wrong.extend(thread::scope(|scope| {
            let run = |command| scope.spawn(move || problem(command));
            let runs: Vec<_> = commands.iter().copied().map(run).collect();
            let problems = runs.into_iter().map(|run| run.join().expect("a run"));
            problems.flatten().collect::<Vec<_>>()
        }));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert_eq!(mac.ok(&["export"]), before);
    assert_eq!(mini.ok(&["export"]), before, "it reads the copy");
}

/// Nobody here knows those of `mac`.
#[test]
fn config_list_has_the_settings_of_this_computer_for_a_joined_board() {
    let (machines, _live) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    mac.configure("[boards.demo.review]\nmax_rework = 7\n");
    mini.configure("[boards.demo.review]\nmax_rework = 1\n");
    let args = ["config", "list", "review.max_rework", "--json"];
    let listed = json_of(mini, &[&["--board", "demo"], &args[..]].concat());
    assert_eq!(listed["board"], "demo");
    let setting = &listed["settings"][0];
    assert_eq!(setting["value"], 1);
    assert_eq!(setting["source"], "[boards.demo]");
}

/// `mini` has its own board `demo`, so the board of `mac` is `demo-2` there. Its settings may
/// be under either name, its own first, and the list names the section that it read.
#[test]
fn config_list_knows_the_name_of_a_joined_board_on_its_main_machine() {
    let machines = Machines::new();
    let mini = &machines.mini;
    let repo = mini.path("clone");
    fs::create_dir_all(&repo).expect("a directory");
    let _live = machines.join_in(&repo);
    let listing = |board: &str, name: &str| -> Value {
        let listed = json_of(mini, &["--board", board, "config", "list", name, "--json"]);
        let settings = listed["settings"].as_array().expect("settings");
        assert_eq!(settings.len(), 1, "{name}");
        settings[0].clone()
    };

    mini.configure("[boards.demo.worktree]\nsetup = \"of host\"\nsetup_timeout_secs = 33\n");
    let setup = listing("demo-2", "worktree.setup");
    assert_eq!(setup["value"], "of host");
    assert_eq!(setup["source"], "[boards.demo]");
    let timeout = listing("demo-2", "worktree.setup_timeout_secs");
    assert_eq!(timeout["value"], 33);
    assert_eq!(timeout["source"], "[boards.demo]");
    let printed = mini.ok(&["--board", "demo-2", "config", "list", "worktree.setup"]);
    assert!(
        printed.contains("Now: \"of host\" ([boards.demo])"),
        "{printed}"
    );

    mini.configure("[boards.demo-2.worktree]\nsetup = \"of local\"\n");
    let setup = listing("demo-2", "worktree.setup");
    assert_eq!(setup["value"], "of local");
    assert_eq!(setup["source"], "[boards.demo-2]");
    let timeout = listing("demo-2", "worktree.setup_timeout_secs");
    assert_eq!(timeout["value"], 600);
    assert_eq!(timeout["source"], "default");

    mini.configure(
        "[boards.demo.worktree]\nsetup = \"of host\"\nsetup_timeout_secs = 33\n\
         [boards.demo-2.worktree]\nsetup = \"of local\"\n",
    );
    let setup = listing("demo-2", "worktree.setup");
    assert_eq!(setup["value"], "of local");
    assert_eq!(setup["source"], "[boards.demo-2]");
    let timeout = listing("demo-2", "worktree.setup_timeout_secs");
    assert_eq!(timeout["value"], 33);
    assert_eq!(timeout["source"], "[boards.demo]");

    mini.configure(
        "[boards.demo.worktree]\nsetup = \"of host\"\nsetup_timeout_secs = 33\n\
         [boards.demo-2.worktree]\nsetup = \"of local\"\nsetup_timeout_secs = 12\n",
    );
    let setup = listing("demo-2", "worktree.setup");
    assert_eq!(setup["value"], "of local");
    assert_eq!(setup["source"], "[boards.demo-2]");
    let timeout = listing("demo-2", "worktree.setup_timeout_secs");
    assert_eq!(timeout["value"], 12);
    assert_eq!(timeout["source"], "[boards.demo-2]");

    // Named by the slug it has on `mac`, the board is still this computer's `demo-2`.
    mini.ok(&["boards", "delete", "demo", "--yes"]);
    let listed = json_of(
        mini,
        &[
            "--board",
            "demo",
            "config",
            "list",
            "worktree.setup",
            "--json",
        ],
    );
    assert_eq!(listed["board"], "demo-2");
    let setting = &listed["settings"][0];
    assert_eq!(setting["value"], "of local");
    assert_eq!(setting["source"], "[boards.demo-2]");
}

/// The settings and the commits of `mini` say nothing about the board of `mac`.
#[test]
fn an_item_in_review_has_the_stages_that_have_begun_on_the_main_machine() {
    let (machines, _live) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    let told = |home: &Home| {
        let text = home.ok(&["item", "show", "S-1"]);
        let line = text.lines().find_map(|it| it.strip_prefix("  stage:"));
        let line = line.map(|it| it.trim().to_string());
        let shown = json_of(home, &["item", "show", "S-1", "--json"]);
        (line, shown.get("stages").cloned())
    };
    let stages = |done: u32, total: u32, next: &str, label: &str| {
        let line = format!("{done}/{total} · next: {label}");
        let field = serde_json::json!({ "done": done, "total": total, "next": next });
        (Some(line), Some(field))
    };
    let (last, merge) = ("acceptance", "acceptance and merge");
    let check = "[dod]\nitems = [{ text = \"it runs\", check = \"true\" }]\n";
    mac.configure(check);
    mini.configure("[review]\nauto = true\n");
    assert_eq!(told(mini), (None, None));
    for status in ["ready", "in-progress", "review"] {
        mac.ok(&["item", "move", "S-1", status]);
    }
    assert_eq!(told(mac), stages(0, 2, "checks", "checks"));
    // Copies do not follow each other at once.
    let copy_has = |expected| wait_until("the newest copy", || told(mini) == expected);
    copy_has(stages(0, 1, last, merge));

    mac.ok(&["item", "check", "S-1"]);
    let commit = ["commit", "--quiet", "--allow-empty", "-m", "another"];
    git_run(&mini.path("demo"), &commit);
    assert_eq!(told(mac), stages(1, 2, last, merge));
    copy_has(stages(1, 2, last, merge));
    git_run(&mac.path("demo"), &commit);
    assert_eq!(told(mac), stages(0, 2, "checks", "checks"));
    assert_eq!(told(mini), stages(1, 2, last, merge));
}

/// `mini` has a pane with the same id as that of the agent of S-1 on `mac`, and another agent
/// of the same name in it. It must not be taken for that one.
#[test]
fn the_timer_and_the_event_hook_do_nothing_for_the_board_of_another_machine() {
    let (machines, _live) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    for args in [
        &["item", "move", "S-1", "ready"][..],
        &["item", "move", "S-1", "in-progress"],
        &["item", "link", "S-1", "--pane", "w1:p1", "--agent", "dev"],
    ] {
        mac.ok(args);
    }
    let database = rusqlite::Connection::open(mac.path("state/scrum.db")).expect("open");
    let old = "UPDATE sprint SET starts_on = '2020-01-01', ends_on = '2020-01-08'";
    database.execute(old, []).expect("an old sprint");
    mini.configure(
        "[facilitator]\nenabled = true\nstandup_at = \"00:00\"\n\
         [sprint]\nauto_close = true\n[review]\nauto = true",
    );
    let log = mini.path("herdr.log");
    list_agent(&log, "dev", "w1:p1", "idle");
    let event = serde_json::json!({
        "event": "pane_agent_status_changed",
        "data": {
            "type": "pane_agent_status_changed",
            "pane_id": "w1:p1",
            "workspace_id": "w1",
            "agent_status": "idle",
            "agent": "claude",
        },
    });
    let run = |args: &[&str]| {
        let mut command = mini.command(args);
        command.env("FAKE_HERDR_LOG", &log);
        command.env("HERDR_PLUGIN_EVENT_JSON", event.to_string());
        let output = command.output().expect("run herdr-scrum");
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).expect("utf-8")
    };
    // The copy has all that would give them something to do.
    let _open = open_board(mini);
    wait_until("the copy has it", || {
        let item = json_of(mini, &["item", "show", "S-1", "--json"]);
        let sprint = json_of(mini, &["sprint", "current", "--json"]);
        item.to_string().contains("w1:p1") && sprint.to_string().contains("2020-01-08")
    });

    let board = mac.ok(&["export"]);
    for command in [
        &["watch", "run"][..],
        &["agent-event"],
        &["sync", "--all-boards"],
    ] {
        assert_eq!(run(command), "", "{command:?}");
    }
    assert_eq!(mini.notifications(), "");
    let calls = fs::read_to_string(&log).expect("the calls of herdr");
    for change in ["send", "report", "rename", "close", "metadata"] {
        assert!(!calls.contains(change), "{change} in {calls}");
    }
    assert_eq!(mac.ok(&["export"]), board);
    assert_eq!(mini.ok(&["export"]), board);
    let backups = fs::read_dir(mini.path("state/backups"))
        .into_iter()
        .flatten();
    assert_eq!(backups.count(), 0, "`mac` saves its board itself");

    // The own board is the business of this computer again.
    mini.ok(&["boards", "leave"]);
    let says = run(&["watch", "run"]);
    assert!(says.starts_with("[demo] standup: s1 · ship"), "{says}");
}

/// What `item show` says about the Saved Progress of S-1.
fn progress_line(home: &Home) -> Option<String> {
    let shown = home.ok(&["item", "show", "S-1"]);
    let line = shown.lines().find_map(|it| it.strip_prefix("  progress: "));
    line.map(|line| line.trim().to_string())
}

/// The copy of a board has none of the Saved Progress, which stays on its Main Machine.
#[test]
fn a_copy_leaves_out_what_is_saved_of_an_item_at_another_machine() {
    let (machines, _live) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    let dispatch = dispatched(&database(mac), "S-1", "mini");
    assert_eq!(dispatch.key, "S-1");
    // Have the main machine give the Hub a new copy.
    fs::write(mac.path("state/hub-wake"), "").expect("wake the live connection");
    wait_until("the copy shows S-1 at mini", || {
        let shown = json_of(mini, &["item", "show", "S-1", "--json"]);
        shown["item"]["status"] == "in_progress" && shown["item"]["machine"] == "mini"
    });
    assert_eq!(progress_line(mac).as_deref(), Some("nothing saved so far"));
    let shown = mini.ok(&["item", "show", "S-1"]);
    assert!(!shown.contains("progress:"), "{shown}");
}

/// The ids that the Main Machine's Herdr recorded also exist on this computer, with an agent
/// of the same name. Focus has the other one show the agent instead of going to them.
#[test]
fn focus_on_the_copy_never_uses_the_ids_of_the_main_machine() {
    let (machines, _live) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    mac.ok(&["item", "move", "S-1", "ready"]);
    let log = mac.path("herdr.log");
    let started = mac
        .command(&["item", "start", "S-1"])
        .env("FAKE_HERDR_LOG", &log)
        .output()
        .expect("start");
    assert!(started.status.success(), "{started:?}");
    let shown = json_of(mac, &["item", "show", "S-1", "--json"]);
    let item = &shown["item"];
    let agent = item["agent_name"].as_str().expect("an agent").to_string();
    let pane = item["pane_id"].as_str().expect("a pane").to_string();
    let tab = item["tab_id"].as_str().expect("a tab").to_string();
    let workspace = item["workspace_id"]
        .as_str()
        .expect("a workspace")
        .to_string();
    assert!(!pane.is_empty() && !tab.is_empty() && !workspace.is_empty());

    // The newest copy has it on `mini`.
    fs::write(mac.path("state/hub-wake"), "").expect("wake the live connection");
    wait_until("the copy shows the agent", || {
        let shown = json_of(mini, &["item", "show", "S-1", "--json"]);
        shown["item"]["agent_name"] == agent.as_str() && shown["item"]["pane_id"] == pane.as_str()
    });

    // mini's Herdr would find that very agent, and those tab and workspace ids are not closed.
    let mini_log = mini.path("herdr.log");
    let state = PathBuf::from(format!("{}.state", mini_log.display()));
    fs::create_dir_all(&state).expect("state");
    let agents = serde_json::json!({ "result": { "agents": [{
        "agent": "claude", "name": agent, "pane_id": pane, "agent_status": "working",
    }]}});
    fs::write(state.join("agents.json"), agents.to_string()).expect("agents");
    list_agent(&log, &agent, &pane, "working");
    let output = mini
        .command(&["item", "focus", "S-1"])
        .env("FAKE_HERDR_LOG", &mini_log)
        .output()
        .expect("focus");
    let says = succeeded(output);
    let expected = "mac shows the agent of S-1 now; select that machine in the sidebar of Herdr\n";
    assert_eq!(says, expected);
    let calls = fs::read_to_string(&log).expect("the calls on mac");
    assert!(calls.contains(&format!("agent focus {agent}\n")), "{calls}");
    let calls = fs::read_to_string(&mini_log).unwrap_or_default();
    for kind in ["agent focus", "tab focus", "workspace focus"] {
        assert!(!calls.contains(kind), "{kind} in {calls}");
    }
}

/// A Dispatch that this computer received is followed to its agent here from the copy.
#[test]
fn focus_on_the_copy_jumps_to_the_agent_that_works_here() {
    let (machines, _live) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    mac.ok(&["item", "move", "S-1", "ready"]);
    let dispatch = dispatched(&database(mac), "S-1", "mini");
    let local = database(mini);
    let add = "INSERT INTO item (board_id, key, kind, title, status, created_at, updated_at)
               SELECT board_id, ?1, 'task', 'work', 'ready', '', '' FROM joined_board";
    local.execute(add, [&dispatch.key]).expect("the item");
    received(&local, &dispatch);
    let log = herdr_log(mini);
    list_agent(&log, AGENT, PANE, "working");

    fs::write(mac.path("state/hub-wake"), "").expect("wake the live connection");
    wait_until("the copy has the dispatch", || {
        let shown = json_of(mini, &["item", "show", "S-1", "--json"]);
        shown["item"]["status"] == "in_progress" && shown["item"]["machine"] == "mini"
    });
    let output = mini
        .command(&["item", "focus", "S-1", "--json"])
        .env("FAKE_HERDR_LOG", &log)
        .output()
        .expect("focus");
    assert!(output.status.success(), "{output:?}");
    let focused: Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(focused["place"], "agent");
    assert_eq!(focused["target"], AGENT);
    let calls = fs::read_to_string(&log).unwrap_or_default();
    assert!(calls.contains(&format!("agent focus {AGENT}")), "{calls}");
}

/// A return on the main machine is on the copy with its kind and reason, and looks
/// the same there.
#[test]
fn a_return_looks_the_same_on_the_board_of_another_machine() {
    let (machines, _live) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    for status in ["ready", "in-progress", "review"] {
        mac.ok(&["item", "move", "S-1", status]);
    }
    let output = mac
        .command(&[
            "item",
            "rework",
            "S-1",
            "The retry has no test.\nSecond line.",
        ])
        .env("FAKE_HERDR_LOG", herdr_log(mac))
        .output()
        .expect("rework");
    assert!(output.status.success(), "{output:?}");
    wait_until("the copy shows the return", || {
        let shown = json_of(mini, &["item", "show", "S-1", "--json"]);
        shown["rework"]["kind"] == "human"
    });
    let on_mac = json_of(mac, &["item", "show", "S-1", "--json"])["rework"].clone();
    let on_mini = json_of(mini, &["item", "show", "S-1", "--json"])["rework"].clone();
    assert_eq!(on_mini, on_mac);
    assert_eq!(on_mini["kind"], "human");
    assert_eq!(on_mini["by"], "human");
    assert_eq!(on_mini["count"], 1);
    assert_eq!(on_mini["reason"], "The retry has no test.\nSecond line.");

    let mut board = open_board(mini);
    board.wait_to_see("↩ returned");
    board.wait_to_see("read-only · main machine mac");
    // The item is in In Progress, the second column to the right of the Backlog.
    board.send("lli");
    board.wait_to_see("rework:      by you · ");
    board.wait_to_see("The retry has no test.");
    board.wait_to_see("Second line.");
}

/// Nobody has given the item to a machine.
#[test]
fn an_item_that_the_main_machine_has_done_has_its_name_on_every_board() {
    let (machines, _live) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    mini.configure("[ui]\nlocale = \"zh\"");
    let mut board = open_board(mini);
    board.wait_to_see("first on");
    assert!(!board.shown().contains("▣ mac"));
    for status in ["ready", "in-progress"] {
        mac.ok(&["item", "move", "S-1", status]);
    }
    board.wait_to_see("▣ mac");
    for status in ["review", "done"] {
        mac.ok(&["item", "move", "S-1", status]);
    }
    let there = || json_of(mini, &["item", "show", "S-1", "--json"])["item"].clone();
    wait_until("it is Done on mini", || there()["status"] == "done");
    assert_eq!(there()["machine"], "mac");
    // Done is the last column. The screen has a blank after each wide character.
    board.send("lllll\r");
    board.wait_until("the history", |shown| {
        shown.replace(' ', "").contains("在mac上开始")
    });
}

/// The copy of a board shows what the Start Queue of the Main Machine chose, although it does
/// not know the settings there.
#[test]
fn a_copy_shows_the_start_queue_choice_of_the_main_machine() {
    let (machines, _live) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    mac.configure("[wip_limits.machines]\nmini = 0\n[machines.mac]\nmax_difficulty = \"medium\"\n");
    mac.ok(&["item", "move", "S-1", "ready"]);
    mac.ok(&["item", "edit", "S-1", "--difficulty", "hard"]);
    mac.ok(&["item", "start", "S-1", "--queue", "--json"]);
    let on_mac = json_of(mac, &["item", "show", "S-1", "--json"]);
    assert_eq!(
        on_mac["queued_start"]["machine_choice"]["waits_for"],
        "room"
    );
    fs::write(mac.path("state/hub-wake"), "").expect("wake the live connection");
    wait_until("the copy shows the queue choice", || {
        let shown = json_of(mini, &["item", "show", "S-1", "--json"]);
        shown["queued_start"]["machine_choice"] == on_mac["queued_start"]["machine_choice"]
    });
    let on_mac = json_of(mac, &["item", "show", "S-1", "--json"]);
    let on_mini = json_of(mini, &["item", "show", "S-1", "--json"]);
    assert_eq!(on_mini["queued_start"], on_mac["queued_start"]);
    let shown = [mac, mini].map(|home| {
        let shown = home.ok(&["item", "show", "S-1"]);
        let start = shown
            .lines()
            .find(|line| line.trim_start().starts_with("start:"))
            .expect("a start line");
        assert_eq!(
            start.trim(),
            "start:       queued to start · next once a machine has room (claude)"
        );
        assert!(
            shown.contains("  machine:     chosen by the queue\n"),
            "{shown}"
        );
        shown
    });
    assert_eq!(shown[0], shown[1]);
}
