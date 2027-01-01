//! How far the agent of a dispatched item has come at the other machine, and that its checks run
//! there, as the main machine and a third computer show it. As in
//! [`crate::reports_from_machines`], each of them has a clone and a Herdr of its own.

use std::fs;
use std::process::Command;
use std::time::Instant;

use serde_json::{Value, json};

use crate::auto_review::succeeded;
use crate::common::{git_init, list_agent, start, wait_until, with_git};
use crate::joined_boards::{LiveConnection, json_of, open_board};
use crate::live_connection::Process;
use crate::reports_from_machines::{Machines, database};
use crate::test_dispatch::{AGENT, PANE};
use crate::test_hub::Fault;
use crate::watch::Home;

/// A check that goes on while `hold-NAME` is in the home directory.
fn slow(name: &str) -> String {
    let tests = std::process::id();
    format!(
        "touch \"$HOME/begun-{name}\"; while test -f \"$HOME/hold-{name}\" && \
         kill -0 {tests} 2>/dev/null; do sleep 0.02; done"
    )
}

fn steps(done: u32, total: u32) -> Value {
    json!({ "done": done, "total": total })
}

/// The steps of S-1 and the checks that are under way at `mini`, as this computer shows them. `None`
/// if they have changed between two commands.
fn progress(home: &Home) -> Option<Value> {
    let shown = json_of(home, &["item", "show", "S-1", "--json"]);
    let listed = json_of(home, &["item", "list", "--json"]);
    let listed = listed.as_array().expect("a list").iter();
    let listed = { listed }.find(|item| item["key"] == "S-1");
    let listed = listed.expect("the item");
    let progress = |of: &Value| json!([of["steps"], of["dispatch"]["check"]]);
    (progress(listed) == progress(&shown)).then(|| progress(&shown))
}

/// The line of `item show` with this name.
fn line(home: &Home, name: &str) -> Option<String> {
    let shown = home.ok(&["item", "show", "S-1"]);
    let line = shown
        .lines()
        .find_map(|line| line.trim().strip_prefix(name));
    line.map(|line| line.trim().to_string())
}

impl Machines {
    fn agent_reports(&self, steps: &str) {
        succeeded(self.agent(1, &["item", "steps", "S-1", steps]));
    }

    /// `mini` has said the last thing about its agent long ago, so the next one need not wait.
    fn time_passes(&self) {
        let age = "UPDATE received_dispatch SET told_agent_at = '2026-12-01T00:00:00Z'";
        database(&self.mini).execute(age, []).expect("age");
    }

    /// A third computer that shows the board of `mac`.
    fn with_a_copy(&self) -> (Home, LiveConnection) {
        let air = Home::new();
        let from = self.mac.path("demo");
        let from = from.to_str().expect("UTF-8");
        let clone = with_git("git")
            .args(["clone", "-q", from, "."])
            .current_dir(air.path("demo"))
            .output();
        succeeded(clone.expect("git clone"));
        let code = self.mac.ok(&["hub", "invite", "air"]);
        air.ok(&["hub", "connect", code.trim()]);
        let live = LiveConnection::of(&air);
        air.ok(&["boards", "join"]);
        (air, live)
    }
}

#[test]
fn steps_and_checks_of_an_agent_elsewhere_are_shown_as_if_it_was_here() {
    let machines = Machines::new(1, "");
    let Machines { hub, mac, mini, .. } = &machines;
    // One run at a time on `mini`, where another board has one that goes on.
    mini.configure(&format!(
        "[dod]\nmax_running = 1\nitems = [{{ text = \"it runs\", check = '{}' }}]",
        slow("other")
    ));
    let dod = json!([{ "text": "tests pass", "check": slow("own") }]).to_string();
    let set = "UPDATE received_dispatch
               SET payload = json_set(payload, '$.definition_of_done', json(?1))";
    database(mini).execute(set, [dod]).expect("the checks");
    let other = mini.path("other");
    fs::create_dir(&other).expect("dir");
    git_init(&other);
    for args in [
        &["item", "new", "work"][..],
        &["item", "move", "S-1", "ready"],
        &["item", "move", "S-1", "in-progress"],
    ] {
        succeeded(
            mini.command(args)
                .current_dir(&other)
                .output()
                .expect("run"),
        );
    }
    let hold = |name: &str| fs::write(mini.path(&format!("hold-{name}")), "").expect("hold");
    let let_go = |name: &str| fs::remove_file(mini.path(&format!("hold-{name}"))).expect("let go");
    let has_begun = |name: &str| mini.path(&format!("begun-{name}")).exists();

    let _live = [mac, mini].map(LiveConnection::of);
    let (air, _air) = machines.with_a_copy();
    let board = open_board(mac);
    let shows_there = |home: &Home, expected: &Value| {
        let shown = || progress(home).as_ref() == Some(expected);
        wait_until(&expected.to_string(), shown);
    };
    let shows = |expected: Value| shows_there(mac, &expected);
    list_agent(&mini.path("herdr.log"), AGENT, PANE, "working");
    mini.ok(&["sync"]);
    wait_until("the agent is at work", || !hub.told_about("S-1").is_empty());
    shows(json!([null, null]));

    machines.time_passes();
    machines.agent_reports("0/5");
    shows(json!([steps(0, 5), null]));
    // The next ones come so soon that they have to wait, and only the last one is of interest.
    let begun = Instant::now();
    let before = hub.told_about("S-1").len();
    for done in 1..=4 {
        machines.agent_reports(&format!("{done}/5"));
    }
    shows(json!([steps(4, 5), null]));
    board.wait_to_see("─ 4/5");
    assert_eq!(line(mac, "steps:").as_deref(), Some("4/5"));
    let more = hub.told_about("S-1").len() - before;
    assert!(more as u64 <= 1 + begun.elapsed().as_secs() / 10, "{more}");

    let check = |command: &mut Command| {
        let mut run = start(command.get_program());
        run.args(command.get_args()).env_clear();
        let values = command.get_envs();
        run.envs(values.filter_map(|(name, value)| Some((name, value?))));
        run.current_dir(command.get_current_dir().expect("a directory"));
        Process::start(run)
    };
    hold("other");
    hold("own");
    let mut elsewhere = mini.command(&["item", "check", "S-1"]);
    let _other = check(elsewhere.current_dir(&other));
    wait_until("the other one runs", || has_begun("other"));
    machines.time_passes();
    let mut own = mini.command(&["item", "check", "S-1"]);
    let own = own.current_dir(machines.worktree(1));
    let mut own = check(own.env("HERDR_PANE_ID", PANE));
    let queued = json!({ "state": "queued", "ahead": 1 });
    shows(json!([steps(4, 5), queued]));
    shows_there(&air, &json!([steps(4, 5), queued]));
    assert_eq!(line(&air, "dod checks:"), line(mac, "dod checks:"));
    board.wait_to_see("1 ahead");
    let checks = || line(mac, "dod checks:");
    assert_eq!(checks().as_deref(), Some("queued to be checked (1 ahead)"));
    let standup = || mac.ok(&["standup"]);
    assert!(
        standup().contains(&format!("{AGENT}:queued")),
        "{}",
        standup()
    );

    machines.time_passes();
    let_go("other");
    shows(json!([steps(4, 5), { "state": "running" }]));
    // The board says so just before the command starts.
    wait_until("its own one runs", || has_begun("own"));
    board.wait_to_see("checking");
    assert_eq!(checks().as_deref(), Some("checking"));
    assert!(
        standup().contains(&format!("{AGENT}:checking")),
        "{}",
        standup()
    );

    machines.time_passes();
    let_go("own");
    shows(json!([steps(4, 5), null]));
    shows_there(&air, &json!([steps(4, 5), null]));
    board.wait_until("no checks", |shown| {
        shown.contains("─ 4/5") && !shown.contains("checking") && !shown.contains("ahead")
    });
    wait_until("the end of the run", || own.has_ended());
    assert_eq!(checks(), None);
    assert!(
        standup().contains(&format!("{AGENT}:working")),
        "{}",
        standup()
    );

    // None of that has moved the item, or is in its history.
    let told = hub.told_about("S-1");
    assert!(told.iter().all(|told| told[0] == "working"), "{told:?}");
    let shown = json_of(mac, &["item", "show", "S-1", "--json"]);
    assert_eq!(shown["item"]["status"], "in_progress");
    let events = shown["events"].as_array().expect("the history");
    assert_eq!(events.last().expect("an event")["kind"], "started");
}

#[test]
fn steps_do_not_pile_up_while_the_hub_cannot_be_reached() {
    let machines = Machines::new(1, "");
    let Machines { hub, mac, mini, .. } = &machines;
    list_agent(&mini.path("herdr.log"), AGENT, PANE, "working");
    machines.agent_reports("0/5");
    machines.pass_on();
    hub.fail(Some(Fault::Disconnect));
    for done in 1..=3 {
        machines.time_passes();
        machines.agent_reports(&format!("{done}/5"));
        mini.tick();
    }
    let waiting = "SELECT count(*) FROM outgoing_message";
    let waiting = database(mini).query_row(waiting, [], |row| row.get::<_, i64>(0));
    assert!(waiting.expect("count") <= 1);
    assert_eq!(progress(mac), Some(json!([steps(0, 5), null])));

    hub.fail(None);
    machines.pass_on();
    let told = [steps(0, 5), steps(3, 5)].map(|steps| json!(["working", steps, null]));
    assert_eq!(hub.told_about("S-1"), told);
    assert_eq!(progress(mac), Some(json!([steps(3, 5), null])));
}
