//! How the agents of the main machine are, as another machine shows it on its copy of the board.
//! Each of the two computers has a Herdr of its own, and only that of the main machine knows them.

use std::fs;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::auto_review::succeeded;
use crate::common::*;
use crate::joined_boards::{Machines, herdr_log, json_of, open_board};
use crate::live_connection::Process;
use crate::progress_bar::colors_of;
use crate::reports_from_machines::database;
use crate::screen::{Screen, complete_frames};
use crate::watch::Home;

const AGENT: &str = "dev";
const PANE: &str = "w9:p1";

/// The first check that runs goes on while `hold-first` is in the home directory, and any other
/// one while `hold-second` is there. It ends when the tests are gone, which may have been killed.
fn checks() -> String {
    let tests = std::process::id();
    format!(
        r#"
[dod]
max_running = 1
items = [{{ text = "it runs", check = '''
name=first; if test -e "$HOME/first"; then name=second; fi
touch "$HOME/$name"; while test -f "$HOME/hold-$name" && kill -0 {tests} 2>/dev/null; \
do sleep 0.02; done''' }}]
"#
    )
}

/// How the agent of S-1 is, as this standup has it.
fn state_in(report: &Value) -> Value {
    fn find(report: &Value) -> Option<Value> {
        match report {
            Value::Array(values) => values.iter().find_map(find),
            Value::Object(fields) if fields.get("key") == Some(&json!("S-1")) => {
                fields.get("agent_status").cloned()
            }
            Value::Object(fields) => fields.values().find_map(find),
            _ => None,
        }
    }
    find(report).expect("S-1 in the standup")
}

/// The same on `mini`.
fn state(mini: &Home) -> Value {
    state_in(&json_of(mini, &["standup", "--json"]))
}

/// `mac`, whose Herdr session listens on a socket.
struct Session<'a> {
    mac: &'a Home,
    socket: PathBuf,
}

impl Session<'_> {
    fn listen(&self) -> UnixListener {
        let _ = fs::remove_file(&self.socket);
        UnixListener::bind(&self.socket).expect("listen")
    }

    fn command(&self, args: &[&str]) -> std::process::Command {
        let mut command = self.mac.command(args);
        command.env("HERDR_SOCKET_PATH", &self.socket);
        command.env("FAKE_HERDR_LOG", herdr_log(self.mac));
        command
    }

    fn ok(&self, args: &[&str]) {
        succeeded(self.command(args).output().expect("run"));
    }

    /// Herdr lists the agent like this from now on, and its event hook or the open board notices.
    /// The last change was long enough ago for the copies to have the next one at once.
    fn agent_is(&self, status: Option<&str>) {
        let agents: Vec<_> = status.map(|it| (AGENT, PANE, it)).into_iter().collect();
        list_agents(&herdr_log(self.mac), &agents);
        self.time_passes();
        self.ok(&["sync"]);
    }

    /// How the agent of S-1 is, as Herdr here says.
    fn state(&self) -> Value {
        let output = self.command(&["standup", "--json"]).output();
        let report = succeeded(output.expect("run"));
        state_in(&serde_json::from_str(&report).expect("json"))
    }

    fn time_passes(&self) {
        let age = "UPDATE shown_agent SET at = '2026-12-01T00:00:00Z'";
        database(self.mac).execute(age, []).expect("age");
    }
}

/// The colours that the bar on the only card gets from now on, for as long as `is_over` says no.
/// The borders have the same characters, but are not drawn again.
fn colors_until(board: &Screen, what: &str, is_over: impl Fn(&[usize; 2]) -> bool) -> [usize; 2] {
    let before = complete_frames(&board.output()).len();
    let colors = || ['━', '─'].map(|it| colors_of(it, &board.output()[before..]).len());
    wait_until(what, || is_over(&colors()));
    colors()
}

#[test]
fn a_joined_board_shows_the_agents_of_the_main_machine_as_they_are_there() {
    let (machines, _live) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    mac.configure(&checks());
    mini.configure("[ui]\nrefresh_secs = 300");
    let session = Session {
        mac,
        socket: mac.path("herdr.sock"),
    };
    let listener = session.listen();
    for key in ["S-1", "S-2"] {
        session.ok(&["item", "move", key, "ready"]);
        session.ok(&["item", "move", key, "in-progress"]);
    }
    // Its workspace is still there when Herdr is back.
    let workspace = open_workspace(
        &mac.path("bin/herdr"),
        &herdr_log(mac),
        &mac.path(""),
        "dev",
    );
    assert!(PANE.starts_with(&workspace));
    session.ok(&["item", "link", "S-1", "--pane", PANE, "--agent", AGENT]);
    session.ok(&["item", "steps", "S-1", "3/6"]);
    let both_say = |expected: Value| {
        wait_until(&format!("{expected} on mac"), || {
            session.state() == expected
        });
        wait_until(&format!("{expected} on mini"), || state(mini) == expected);
    };
    let board = open_board(mini);
    board.wait_to_see("─ 3/6");
    both_say(Value::Null);

    session.agent_is(Some("working"));
    both_say(json!("working"));
    board.wait_to_see("working");
    // The bar without the light, and at least two steps of that.
    colors_until(&board, "the light", |colors| {
        colors.iter().all(|it| *it >= 3)
    });

    // The checks of S-2 run, and those of S-1 have to wait for them.
    let hold = |name: &str| fs::write(mac.path(&format!("hold-{name}")), "").expect("hold");
    let let_go = |name: &str| fs::remove_file(mac.path(&format!("hold-{name}"))).expect("let go");
    hold("first");
    hold("second");
    let check = |key: &str| Process::start(session.command(&["item", "check", key]));
    let mut other = check("S-2");
    wait_until("the checks of S-2", || mac.path("first").exists());
    let mut own = check("S-1");
    // The agent waits for the command itself.
    board.wait_to_see("1 ahead");
    both_say(json!("working"));
    // Now it has ended its turn until the checks are through.
    session.agent_is(Some("idle"));
    both_say(json!("queued"));
    board.wait_to_see("queued");
    let_go("first");
    both_say(json!("checking"));
    board.wait_to_see("checking");
    session.agent_is(Some("working"));
    both_say(json!("working"));
    let_go("second");
    wait_until("the end of the checks", || {
        own.has_ended() && other.has_ended()
    });

    session.agent_is(Some("blocked"));
    both_say(json!("blocked"));
    // The copy does not have what an agent at rest waits for, so it says that it is at work.
    hold("test");
    let tests = std::process::id();
    let wait = format!(
        r#"touch "$HOME/test"; while test -f "$HOME/hold-test" && kill -0 {tests} 2>/dev/null; \
           do sleep 0.02; done"#
    );
    let test = ["item", "test", "S-1", "--", "sh", "-c", wait.as_str()];
    let mut test = Process::start(session.command(&test));
    wait_until("the command of S-1", || mac.path("test").exists());
    session.agent_is(Some("idle"));
    both_say(json!("working"));
    let_go("test");
    wait_until("the end of the command", || test.has_ended());
    session.agent_is(Some("working"));
    both_say(json!("working"));

    // Nobody can sync any more. The copies go on, because the connection to the hub does.
    end_session(listener);
    session.time_passes();
    wait_until("no state on mini", || state(mini) == Value::Null);
    board.wait_until("no state on the card", |shown| !shown.contains("working"));
    // Let the board finish what it drew while the states came and went, so that the next frames
    // are only the header. A glide draws every 25 ms and a light every 100 ms, ten times faster
    // in the tests.
    let quiet = |board: &Screen| {
        let length = board.output().len();
        std::thread::sleep(std::time::Duration::from_millis(120));
        board.output().len() == length
    };
    wait_until("the board to settle", || quiet(&board));
    // The light would draw the bar again ten times in a second. The header counts on meanwhile.
    let seconds = |shown: &str| shown.lines().next().unwrap_or_default().to_string();
    let header = seconds(&board.shown());
    let colors = colors_until(&board, "the header", |_| seconds(&board.shown()) != header);
    assert_eq!(colors, [0, 0]);

    let _listener = session.listen();
    session.agent_is(Some("working"));
    both_say(json!("working"));
    session.agent_is(None);
    both_say(Value::Null);
}

/// An acceptance that waits in the Check Queue of the Main Machine shows its place on the copy.
#[test]
fn a_copy_shows_where_an_acceptance_waits() {
    let (machines, _live) = Machines::joined();
    let Machines { mac, mini, .. } = &machines;
    mac.configure(&checks());
    mini.configure("[ui]\nrefresh_secs = 300");
    let session = Session {
        mac,
        socket: mac.path("herdr.sock"),
    };
    let _listener = session.listen();
    for key in ["S-1", "S-2"] {
        session.ok(&["item", "move", key, "ready"]);
        session.ok(&["item", "move", key, "in-progress"]);
    }
    session.ok(&["item", "move", "S-1", "review"]);
    fs::write(mac.path("hold-first"), "").expect("hold the first check");
    let mut check = Process::start(session.command(&["item", "check", "S-2"]));
    wait_until("the first check", || mac.path("first").exists());
    let mut accept = Process::start(session.command(&["item", "move", "S-1", "done"]));
    wait_until("the acceptance waits", || {
        mac.command(&["item", "show", "S-1", "--json"])
            .output()
            .is_ok_and(|output| {
                output.status.success()
                    && serde_json::from_slice::<Value>(&output.stdout)
                        .is_ok_and(|shown| shown["acceptance_ahead"] == 1)
            })
    });
    fs::write(mac.path("state/hub-wake"), "").expect("wake the live connection");
    wait_until("the copy shows the place of the acceptance", || {
        json_of(mini, &["item", "show", "S-1", "--json"])["acceptance_ahead"] == 1
    });
    let on_mac = mac.ok(&["item", "show", "S-1"]);
    let on_mini = mini.ok(&["item", "show", "S-1"]);
    for shown in [&on_mac, &on_mini] {
        assert!(
            shown.contains("  dod checks:  queued to be checked (1 ahead)\n"),
            "{shown}"
        );
    }
    fs::remove_file(mac.path("hold-first")).expect("let the checks go on");
    wait_until("both commands to end", || {
        accept.has_ended() && check.has_ended()
    });
}
