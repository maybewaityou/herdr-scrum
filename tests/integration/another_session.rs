//! An item whose agent is in another Herdr session, or was in one that has ended. Every
//! session numbers its workspaces, tabs and panes from 1, so over here the ids of the item
//! are those of somebody else: nothing of them may be closed, marked, told or shown.

use std::cell::Cell;
use std::fs;
use std::ops::Deref;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Command, Output};

use rusqlite::Connection;
use serde_json::{Value, json};

use crate::auto_accept::ACCEPT;
use crate::auto_review::{self, succeeded};
use crate::common::{end_session, finalize_token_from_log, list_agent, review_token_from_log};
use crate::notifications::finalizer;

/// The names of the two Herdr sessions that have an item.
pub const WORK: &str = "work";
pub const PLAY: &str = "play";

pub const SHARED: &str = "[boards.demo]\nworkspace_mode = \"shared\"\n";
const PER_ITEM: &str = "[boards.demo]\nworkspace_mode = \"per-item\"\n";
pub const WORKTREE: &str = "[boards.demo]\nworkspace_mode = \"worktree\"\n";
pub const FINALIZE: &str = "[finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n";
/// Automatic Review returns what is reported.
const FAILING: &str = r#"
[review]
auto = true
[dod]
enforce = "block"
items = [{ text = "tests pass", check = "false" }]
"#;
const AUTO_CLOSE: &str = "[sprint]\nauto_close = true\n";

const HINT: &str = "warning: the tab of S-1 stays open in the Herdr session work\n";

/// A board that is used in both sessions.
pub struct Board {
    board: auto_review::Board,
    /// `work` exists until this is taken, and `play` as long as the board.
    work: Cell<Option<UnixListener>>,
    _play: UnixListener,
}

impl Deref for Board {
    type Target = auto_review::Board;

    fn deref(&self) -> &Self::Target {
        &self.board
    }
}

impl Board {
    fn with_an_item(config: &str) -> Self {
        let board = auto_review::Board::with_an_item(config);
        let open = |session| {
            let socket = socket(&board, session);
            fs::create_dir_all(socket.parent().expect("a directory")).expect("mkdir");
            UnixListener::bind(socket).expect("listen")
        };
        let (work, play) = (Cell::new(Some(open(WORK))), open(PLAY));
        Self {
            board,
            work,
            _play: play,
        }
    }

    /// The session `work` ends, and everything that was in it is gone.
    pub fn end_work(&self) {
        end_session(self.work.take().expect("it has not ended yet"));
    }

    /// A server listens on the socket of `work` again.
    pub fn resume_work(&self) {
        let socket = socket(self, WORK);
        fs::remove_file(&socket).expect("what the old one left");
        let server = UnixListener::bind(socket).expect("listen");
        assert!(
            self.work.replace(Some(server)).is_none(),
            "it has not ended"
        );
    }
}

fn socket(board: &auto_review::Board, session: &str) -> PathBuf {
    let sessions = board.temp.path().join("sessions");
    sessions.join(session).join("herdr.sock")
}

/// A Herdr session, which is a server of its own.
pub struct Session<'a> {
    board: &'a Board,
    socket: PathBuf,
    pub log: PathBuf,
}

impl<'a> Session<'a> {
    pub fn of(board: &'a Board, name: &'static str) -> Self {
        let log = match name {
            WORK => board.log.clone(),
            _ => board.temp.path().join(format!("{name}.log")),
        };
        let socket = socket(board, name);
        Self { board, socket, log }
    }

    pub fn work(board: &'a Board) -> Self {
        Self::of(board, WORK)
    }

    pub fn play(board: &'a Board) -> Self {
        Self::of(board, PLAY)
    }

    pub fn command(&self, args: &[&str]) -> Command {
        self.here(self.board.command(args))
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run herdr-scrum")
    }

    /// What a command that succeeds says, with its warnings.
    pub fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        let text = [output.stdout, output.stderr].concat();
        String::from_utf8(text).expect("UTF-8")
    }

    pub fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stderr).expect("UTF-8")
    }

    /// What the newest tab was told to run.
    pub fn newest_tab(&self) -> String {
        let told = self.calls(&["pane run "]).pop().expect("a tab");
        told.splitn(4, ' ').last().expect("a command").to_string()
    }

    /// `command` in this session.
    pub fn here(&self, mut command: Command) -> Command {
        command
            .env("HERDR_SOCKET_PATH", &self.socket)
            .env("FAKE_HERDR_LOG", &self.log);
        command
    }

    /// What was asked of this session that begins with one of `kinds`.
    pub fn calls(&self, kinds: &[&str]) -> Vec<String> {
        let log = fs::read_to_string(&self.log).unwrap_or_default();
        log.lines()
            .filter(|line| kinds.iter().any(|kind| line.starts_with(kind)))
            .map(String::from)
            .collect()
    }

    /// The tabs and workspaces that were closed.
    pub fn closed(&self) -> Vec<String> {
        self.calls(&["tab close", "workspace close", "pane close"])
    }

    /// The badges of S-1 that were written, and all that were removed.
    pub fn marked(&self) -> Vec<String> {
        let mut marked = self.calls(&["pane report-metadata", "workspace report-metadata"]);
        marked.retain(|call| !call.contains("scrum_key=S-2") && !call.contains("scrum_items="));
        marked
    }

    pub fn forget_calls(&self) {
        fs::write(&self.log, "").expect("empty the log");
    }
}

pub fn database(board: &Board) -> Connection {
    Connection::open(board.temp.path().join("state/scrum.db")).expect("open the database")
}

pub fn status(board: &Board) -> String {
    let shown = board.show();
    shown["item"]["status"].as_str().expect("status").into()
}

/// S-1 was started in the session `work` and S-2 in `play`, where the ids of its
/// workspace, tab and pane are the same. S-1 belongs to an overdue sprint.
pub fn two_sessions(config: &str) -> Board {
    let board = Board::with_an_item(config);
    board.ok(&["sprint", "start", "--name", "s1", "--days", "1"]);
    let join = "UPDATE item SET sprint_id = (SELECT id FROM sprint)";
    database(&board).execute(join, []).expect("plan S-1");
    board.ok(&["item", "new", "somebody else's", "--sprint", "backlog"]);
    board.ok(&["item", "move", "S-2", "ready"]);
    let [work, play] = [Session::work(&board), Session::play(&board)];
    work.ok(&["item", "start", "S-1"]);
    play.ok(&["item", "start", "S-2"]);
    let ids = |key: &str| {
        let shown = board.ok(&["item", "show", key, "--json"]);
        let shown: Value = serde_json::from_str(&shown).expect("valid json");
        ["workspace_id", "tab_id", "pane_id"].map(|id| shown["item"][id].clone())
    };
    assert_eq!(ids("S-1"), ids("S-2"));
    database(&board)
        .execute_batch("UPDATE sprint SET starts_on = '2026-01-01', ends_on = '2026-01-02'")
        .expect("age the sprint");
    work.forget_calls();
    play.forget_calls();
    board
}

/// Everything that ends the work on S-1, with the settings that it needs.
const RELEASES: [(&str, &[&str]); 10] = [
    ("", &["item", "move", "S-1", "done"]),
    ("", &["item", "move", "S-1", "cancelled"]),
    ("", &["item", "move", "S-1", "ready"]),
    ("", &["item", "move", "--to", "done", "--key", "S-1"]),
    ("", &["item", "unlink", "S-1"]),
    ("", &["item", "archive", "S-1"]),
    ("", &["item", "transfer", "S-1", "--to-board", "other"]),
    ("", &["sprint", "close"]),
    ("", &["sprint", "cancel", "--reason", "obsolete"]),
    (AUTO_CLOSE, &["sync"]),
];

/// Run each of [`RELEASES`] in `session`, on a board of its own that `prepare` gets first.
/// `check` gets that session, what was said, and the command.
fn release(
    mode: &str,
    prepare: impl Fn(&Board),
    session: &'static str,
    check: impl Fn(&Session<'_>, &str, &str),
) {
    for (settings, args) in RELEASES {
        let board = two_sessions(&format!("{mode}{settings}"));
        if args.contains(&"done") {
            board.ok(&["item", "move", "S-1", "review"]);
        }
        if args.contains(&"other") {
            let other = board.temp.path().join("other");
            fs::create_dir(&other).expect("another project");
            let mut on_other_board = board.command(&["item", "new", "elsewhere"]);
            succeeded(on_other_board.current_dir(other).output().expect("run"));
        }
        prepare(&board);
        Session::work(&board).forget_calls();
        let session = Session::of(&board, session);
        let said = session.ok(args);
        check(&session, &said, &args.join(" "));
    }
}

fn is_left_alone(mode: &str) {
    release(
        mode,
        |_| {},
        PLAY,
        |play, said, how| {
            assert_eq!(play.closed(), [""; 0], "{how}");
            assert_eq!(play.marked(), [""; 0], "{how}");
            assert!(said.contains(HINT), "{how}: {said}");
            assert_eq!(said.matches("stays open").count(), 1, "{how}: {said}");
        },
    );
}

#[test]
fn a_tab_in_another_session_stays_open() {
    is_left_alone(SHARED);
}

#[test]
fn a_workspace_in_another_session_keeps_its_badges() {
    is_left_alone(PER_ITEM);
}

/// The tab went with the session, so nobody can close it.
#[test]
fn nothing_is_said_about_a_tab_in_a_session_that_has_ended() {
    release(SHARED, Board::end_work, PLAY, |play, said, how| {
        assert_eq!(play.closed(), [""; 0], "{how}");
        assert_eq!(play.marked(), [""; 0], "{how}");
        has_no_hint(play.board, &format!("{how}: {said}"));
    });
}

/// A session counts as one that exists if nobody can say otherwise, as in a sandbox that
/// hides every socket and with it this session as well.
#[test]
fn a_session_that_may_have_ended_is_named_all_the_same() {
    let board = two_sessions(SHARED);
    board.end_work();
    let play = Session::play(&board);
    let run = |args: &[&str]| {
        let mut command = play.here(board.command(args));
        let command = command.env("HERDR_BIN_PATH", "/nonexistent/herdr");
        String::from_utf8(command.output().expect("run").stderr).expect("UTF-8")
    };
    let refused = run(&["item", "prompt", "S-1", "go on"]);
    assert!(refused.contains("in the Herdr session work; run this command there"));
    let refused = run(&["item", "focus", "S-1"]);
    assert!(refused.contains("S-1 is worked on in the Herdr session work"));
    assert_eq!(run(&["item", "unlink", "S-1"]), HINT);
}

fn is_released(session: &Session<'_>, said: &str, how: &str) {
    assert_eq!(session.closed(), ["tab close w9:t1"], "{how}");
    let marked = session.marked().join("\n");
    assert!(marked.contains("pane report-metadata w9:p1"), "{how}");
    assert!(!marked.contains("scrum_key=S-1"), "{how}: {marked}");
    assert!(!said.contains("stays open"), "{how}: {said}");
}

#[test]
fn a_tab_in_the_same_session_is_closed() {
    release(SHARED, |_| {}, WORK, is_released);
}

/// An older version did not record the session.
fn forget_the_sessions(board: &Board) {
    database(board)
        .execute_batch(
            "UPDATE item_event SET payload_json = NULL
             WHERE kind IN ('created', 'started', 'linked')",
        )
        .expect("forget the sessions");
}

#[test]
fn a_tab_from_before_the_sessions_were_recorded_is_closed() {
    release(SHARED, forget_the_sessions, PLAY, is_released);
}

#[test]
fn a_workspace_in_the_same_session_loses_its_badges_and_stays_open() {
    let board = two_sessions(PER_ITEM);
    let work = Session::work(&board);
    let said = work.ok(&["item", "unlink", "S-1"]);
    assert_eq!(work.closed(), [""; 0]);
    let marked = work.marked().join("\n");
    for surface in [
        "pane report-metadata w9:p1",
        "workspace report-metadata w9 ",
    ] {
        assert!(marked.contains(surface), "{marked}");
    }
    assert!(!marked.contains("scrum_key=S-1"), "{marked}");
    assert!(!said.contains("stays open"), "{said}");
}

#[test]
fn one_hint_names_all_the_tabs_of_a_session() {
    let board = two_sessions(SHARED);
    let work = Session::work(&board);
    board.ok(&["item", "new", "a third one", "--sprint", "current"]);
    board.ok(&["item", "move", "S-3", "ready"]);
    work.ok(&["item", "start", "S-3"]);

    let play = Session::play(&board);
    let output = play.run(&["sprint", "close", "--json"]);
    let hint = "warning: the tabs of S-1, S-3 stay open in the Herdr session work\n";
    assert_eq!(String::from_utf8_lossy(&output.stderr), hint);
    let closed: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    assert_eq!(closed["carryover_count"], 2);
}

/// Many items can come from a session that has ended, and Herdr answers for all of them
/// at once.
#[test]
fn herdr_is_asked_once_about_a_session_that_has_ended() {
    for args in [
        &["sprint", "close"][..],
        &[
            "item",
            "move",
            "--to",
            "cancelled",
            "--key",
            "S-1",
            "--key",
            "S-3",
            "--key",
            "S-4",
        ],
    ] {
        let board = two_sessions(SHARED);
        let work = Session::work(&board);
        for key in ["S-3", "S-4"] {
            board.ok(&["item", "new", "one more", "--sprint", "current"]);
            board.ok(&["item", "move", key, "ready"]);
            work.ok(&["item", "start", key]);
        }
        board.end_work();
        let play = Session::play(&board);
        let said = play.ok(args);
        has_no_hint(&board, &said);
        assert_eq!(play.calls(&["workspace list"]).len(), 1, "{args:?}");
    }
}

/// S-1 is accepted in `session`, whose Finalizer then reports that it is merged.
/// Returns what the human and the Finalizer are told.
fn finalize(session: &Session<'_>) -> [String; 2] {
    let board = session.board;
    board.ok(&["item", "move", "S-1", "review"]);
    let accepted = session.ok(&["item", "move", "S-1", "done"]);
    let token = finalize_token_from_log(&session.log);
    session.forget_calls();
    let finish = ["item", "finalize", "finish", "S-1", "--note", "merged"];
    let finished = session.ok(&[&finish[..], &["--token", &token]].concat());
    assert_eq!(status(board), "done");
    assert_eq!(finalizer(board)["state"], "completed");
    [accepted, finished]
}

#[test]
fn a_merge_closes_nothing_that_is_in_another_session() {
    for mode in [SHARED, PER_ITEM, WORKTREE] {
        let board = two_sessions(&format!("{mode}{FINALIZE}"));
        let play = Session::play(&board);
        let texts = finalize(&play);
        assert_eq!(play.closed(), [""; 0], "{mode}");
        assert_eq!(play.marked(), [""; 0], "{mode}");
        for said in texts {
            assert_eq!(said.matches(HINT).count(), 1, "{mode}: {said}");
        }
    }
}

#[test]
fn a_merge_says_nothing_about_a_session_that_has_ended() {
    for mode in [SHARED, WORKTREE] {
        let board = two_sessions(&format!("{mode}{FINALIZE}"));
        board.end_work();
        let play = Session::play(&board);
        let texts = finalize(&play);
        assert_eq!(play.closed(), [""; 0], "{mode}");
        has_no_hint(&board, &texts.concat());
    }
}

#[test]
fn a_merge_closes_what_is_in_the_same_session() {
    for (mode, closes) in [
        (SHARED, "tab close w9:t1"),
        (PER_ITEM, "tab close w9:t1"),
        (WORKTREE, "workspace close w8"),
    ] {
        let board = two_sessions(&format!("{mode}{FINALIZE}"));
        let work = Session::work(&board);
        let texts = finalize(&work);
        assert_eq!(work.closed(), [closes], "{mode}");
        assert!(!texts.concat().contains("stays open"), "{mode}: {texts:?}");
    }
}

/// Everything that writes the badges of S-1, one after the other.
const BADGES: [&[&str]; 8] = [
    &["badges"],
    &["sync"],
    &["item", "edit", "S-1", "--title", "renamed"],
    &["item", "block", "S-1", "--reason", "no key"],
    &["item", "unblock", "S-1"],
    &["item", "move", "S-1", "review"],
    &["item", "move", "S-1", "in-progress"],
    &["item", "move", "--to", "review", "--key", "S-1"],
];

#[test]
fn badges_are_only_written_in_the_session_of_the_item() {
    for mode in [SHARED, PER_ITEM] {
        let board = two_sessions(mode);
        let play = Session::play(&board);
        for args in BADGES {
            play.ok(args);
            assert_eq!(play.marked(), [""; 0], "{mode} {args:?}");
            assert_eq!(play.closed(), [""; 0], "{mode} {args:?}");
        }

        let board = two_sessions(mode);
        let work = Session::work(&board);
        for args in BADGES {
            work.forget_calls();
            work.ok(args);
            let marked = work.marked().join("\n");
            assert!(
                marked.contains("pane report-metadata w9:p1") && marked.contains("scrum_key=S-1"),
                "{mode} {args:?}: {marked}"
            );
        }
    }
}

/// Another workspace has the number of the one that the board has in `work`.
#[test]
fn every_session_has_a_shared_workspace_of_its_own() {
    let board = Board::with_an_item(SHARED);
    let [work, play] = [Session::work(&board), Session::play(&board)];
    work.ok(&["item", "start", "S-1"]);
    let state = board.temp.path().join("play.log.state");
    fs::create_dir_all(&state).expect("state");
    fs::write(state.join("workspace_id"), "w9").expect("a workspace");
    fs::write(state.join("workspace_label"), "private").expect("its label");

    for args in [
        &["badges"][..],
        &["sync"],
        &["item", "edit", "S-1", "--points", "3"],
    ] {
        play.ok(args);
        let marked = play.calls(&["workspace report-metadata", "pane report-metadata"]);
        assert_eq!(marked, [""; 0], "{args:?}");
    }

    board.ok(&["item", "new", "another"]);
    board.ok(&["item", "move", "S-2", "ready"]);
    play.ok(&["item", "start", "S-2"]);
    let made = play.calls(&["workspace create", "workspace rename", "tab create"]);
    assert_eq!(made.len(), 1, "{made:?}");
    assert!(made[0].starts_with("workspace create"), "{made:?}");

    // The board still knows the one in `work`.
    work.forget_calls();
    board.ok(&["item", "new", "a third one"]);
    board.ok(&["item", "move", "S-3", "ready"]);
    work.ok(&["item", "start", "S-3"]);
    let made = work.calls(&["workspace create", "tab create"]);
    assert_eq!(made.len(), 1, "{made:?}");
    assert!(made[0].starts_with("tab create --workspace w9"), "{made:?}");
}

#[test]
fn an_agent_in_another_session_is_not_prompted() {
    let board = two_sessions(SHARED);
    let play = Session::play(&board);
    let prompt = ["item", "prompt", "S-1", "go on"];
    let refused = play.fails(&prompt);
    let reason = "the agent of S-1 is in the Herdr session work; run this command there";
    assert!(refused.contains(reason), "{refused}");
    assert_eq!(play.calls(&["agent"]), [""; 0]);
    assert_eq!(board.events("prompted"), 0);

    let work = Session::work(&board);
    let item = board.show()["item"].clone();
    list_agent(
        &work.log,
        item["agent_name"].as_str().expect("an agent"),
        item["pane_id"].as_str().expect("a pane"),
        "idle",
    );
    work.ok(&prompt);
    assert_eq!(work.calls(&["agent prompt"]).len(), 1);

    // Without an agent, no other session has one either.
    work.ok(&["item", "unlink", "S-1"]);
    let refused = play.fails(&prompt);
    assert!(refused.contains("no linked agent"), "{refused}");
}

/// Whatever the status of the item is, the commands that the refusal names bring it a new
/// agent in this session.
#[test]
fn a_prompt_to_a_session_that_has_ended_says_how_to_go_on_here() {
    let ready = ["item move S-1 ready", "item start S-1"];
    for (status, named) in [
        ("in-progress", &ready[..]),
        ("blocked", &[&["item unblock S-1"][..], &ready].concat()),
        ("review", &["item rework S-1 \"...\""]),
    ] {
        let board = two_sessions(SHARED);
        match status {
            "blocked" => drop(board.ok(&["item", "block", "S-1", "--reason", "which?"])),
            "review" => drop(board.ok(&["item", "move", "S-1", "review"])),
            _ => {}
        }
        board.end_work();
        let play = Session::play(&board);

        let refused = play.fails(&["item", "prompt", "S-1", "go on"]);

        let reason = "Error: the agent of S-1 is gone: its Herdr session work has ended\n";
        let (_, advice) = refused.split_once(reason).expect("the reason");
        let commands: Vec<&str> = advice.split('`').skip(1).step_by(2).collect();
        assert_eq!(commands, named, "{refused}");
        assert_eq!(play.calls(&["agent"]), [""; 0]);
        assert_eq!(board.events("prompted"), 0);
        for command in commands {
            play.ok(&command.split(' ').collect::<Vec<_>>());
        }
        assert_eq!(self::status(&board), "in_progress", "{status}");
        let item = board.show()["item"].clone();
        list_agent(
            &play.log,
            item["agent_name"].as_str().expect("an agent"),
            item["pane_id"].as_str().expect("a pane"),
            "idle",
        );
        play.ok(&["item", "prompt", "S-1", "go on"]);
    }
}

#[test]
fn an_item_in_another_session_does_not_get_the_focus() {
    let board = two_sessions(SHARED);
    let play = Session::play(&board);
    let focus = ["item", "focus", "S-1"];
    let refused = play.fails(&focus);
    let reason = "S-1 is worked on in the Herdr session work";
    assert!(refused.contains(reason), "{refused}");
    assert_eq!(
        play.calls(&["agent focus", "tab focus", "workspace focus"]),
        [""; 0]
    );

    let work = Session::work(&board);
    work.ok(&focus);
    assert_eq!(work.calls(&["tab focus w9:t1"]).len(), 1);
}

/// How the agents of S-1 and S-2 are doing according to `standup` in this session, which
/// has both items.
pub fn agent_states(session: &Session<'_>) -> [Value; 2] {
    let report = session.ok(&["standup", "--json"]);
    let report: Value = serde_json::from_str(&report).expect("json");
    let markdown = session.ok(&["standup"]);
    let sections = ["/yesterday", "/today", "/blockers", "/sprint_goal/open"];
    let items = sections
        .iter()
        .filter_map(|section| report.pointer(section));
    let items: Vec<&Value> = items.filter_map(Value::as_array).flatten().collect();
    ["S-1", "S-2"].map(|key| {
        let line = format!("- **{key}** ");
        let mut lines = markdown.lines().filter(|it| it.starts_with(&line));
        let found = items.iter().filter(|item| item["key"] == key);
        let state = found.clone().next().expect("the item")["agent_status"].clone();
        for item in found {
            assert_eq!(item["agent_status"], state, "{report}");
            let agent = item["agent"].as_str().expect("an agent");
            let agent = match state.as_str() {
                Some(state) => format!(" · {agent}:{state}"),
                None => format!(" · {agent}"),
            };
            let line = lines.next().expect("a line for the item");
            assert!(line.ends_with(&agent), "{line}");
        }
        assert_eq!(lines.next(), None, "{report}");
        state
    })
}

/// Both items have the same pane, each in its own session.
#[test]
fn a_standup_only_has_the_states_of_the_agents_in_its_session() {
    let board = two_sessions(SHARED);
    board.ok(&["item", "edit", "S-1", "--goal-item"]);
    let [work, play] = [Session::work(&board), Session::play(&board)];
    list_agent(&work.log, "dev", "w9:p1", "working");
    list_agent(&play.log, "other", "w9:p1", "blocked");
    assert_eq!(agent_states(&work), [json!("working"), Value::Null]);
    assert_eq!(agent_states(&play), [Value::Null, json!("blocked")]);

    forget_the_sessions(&board);
    assert_eq!(agent_states(&work), [json!("working"), json!("working")]);
    assert_eq!(agent_states(&play), [json!("blocked"), json!("blocked")]);
}

/// What the session `play` was told to show.
fn shown(play: &Session<'_>) -> Vec<String> {
    let calls = play.calls(&[
        "agent focus",
        "tab focus",
        "workspace focus",
        "worktree open",
    ]);
    play.forget_calls();
    calls
}

/// S-2 has the same workspace, tab and pane in `play` as S-1 had in `work`.
#[test]
fn without_a_worktree_an_item_of_an_ended_session_has_nowhere_to_go() {
    for mode in [SHARED, PER_ITEM] {
        let board = two_sessions(mode);
        board.end_work();
        let play = Session::play(&board);
        // Somebody else's, with the name and the pane of the one that is gone.
        let agent = board.show()["item"]["agent_name"].clone();
        list_agent(&play.log, agent.as_str().expect("a name"), "w9:p1", "idle");
        let refused = play.fails(&["item", "focus", "S-1"]);
        let reason = "S-1: its Herdr session work has ended, and it has no worktree";
        assert!(refused.contains(reason), "{refused}");
        assert_eq!(shown(&play), [""; 0], "{mode}");
    }
}

#[test]
fn an_item_of_an_ended_session_is_found_by_its_worktree() {
    let board = two_sessions(WORKTREE);
    let play = Session::play(&board);
    // The Worktrees of a repository are the same in every session. The workspaces are not.
    let state = board.temp.path().join("play.log.state");
    let worktree = board.temp.path().join("wt");
    fs::create_dir_all(&worktree).expect("mkdir");
    let worktree = worktree.to_str().expect("UTF-8");
    let worktree_is_open_in = |workspace: Value| {
        let worktree = json!({
            "path": worktree, "branch": "scrum/demo/s-1", "label": "S-1",
            "open_workspace_id": workspace, "is_linked_worktree": true,
        });
        let listed = format!("{worktree},");
        fs::write(state.join("earlier_worktrees"), listed).expect("list the worktree");
    };
    worktree_is_open_in(Value::Null);
    let focus = ["item", "focus", "S-1", "--json"];
    play.fails(&focus);
    assert_eq!(shown(&play), [""; 0], "it is still worked on over there");

    board.end_work();
    let place = |said: &str| {
        let focused: Value = serde_json::from_str(said).expect("json");
        json!([focused["place"], focused["target"]])
    };
    assert_eq!(place(&play.ok(&focus)), json!(["worktree", worktree]));
    let opened = shown(&play);
    assert_eq!(opened.len(), 1, "{opened:?}");
    assert!(
        opened[0].contains(&format!(" --path {worktree} ")),
        "{opened:?}"
    );

    worktree_is_open_in(json!("w5"));
    assert_eq!(place(&play.ok(&focus)), json!(["workspace", "w5"]));
    assert_eq!(shown(&play), ["workspace focus w5"]);
}

/// The human goes on with an item in this session, where its old agent cannot be
/// reached. A new one takes over.
#[test]
fn a_rework_starts_a_new_agent_instead_of_telling_somebody_else() {
    let board = two_sessions(SHARED);
    board.ok(&["item", "move", "S-1", "review"]);
    let play = Session::play(&board);
    list_agent(&play.log, "somebody", "w9:p1", "idle");

    let said = play.ok(&["item", "rework", "S-1", "add tests"]);

    assert!(said.contains(HINT), "{said}");
    assert_eq!(play.closed(), [""; 0]);
    assert_eq!(
        play.calls(&["agent prompt somebody", "agent prompt w9:p1"]),
        [""; 0]
    );
    let started = play.calls(&["agent start"]);
    assert_eq!(started.len(), 1, "{started:?}");
    // It is an item of this session now.
    assert_eq!(board.show()["item"]["tab_id"], "w9:t2");
    play.forget_calls();
    let said = play.ok(&["item", "move", "S-1", "cancelled"]);
    assert_eq!(play.closed(), ["tab close w9:t2"]);
    assert!(!said.contains("stays open"), "{said}");
}

/// What Automatic Review does with S-1 in its tab of the session `play`, and what the
/// tab says. It accepts the item if a Reviewer has `approved` it; otherwise the checks
/// fail and it returns the item.
///
/// The tab is opened in the session of the item. With `relinked`, somebody links the
/// item to an agent in `work` before the tab gets to its step. With `ended`, that session
/// ends in the meantime.
fn automatic_step(config: &str, approved: bool, relinked: bool, ended: bool) -> (Board, String) {
    let settings = if approved { ACCEPT } else { FAILING };
    let board = two_sessions(&format!("{settings}{config}"));
    let [work, play] = [Session::work(&board), Session::play(&board)];
    let link = |session: &Session<'_>, tab: &str, pane: &str| {
        let ids = ["--workspace", "w9", "--tab", tab, "--pane", pane];
        session.ok(&[&["item", "link", "S-1", "--agent", "dev"][..], &ids].concat());
    };
    link(&play, "w9:t7", "w9:p7");
    play.ok(&["item", "move", "S-1", "review"]);
    if approved {
        play.ok(&["item", "review", "start", "S-1"]);
        let token = review_token_from_log(&play.log);
        let verdict = ["item", "review", "finish", "S-1", "--verdict", "approved"];
        play.ok(&[&verdict[..], &["--token", &token]].concat());
    }
    let step = play.newest_tab();
    if relinked {
        link(&work, "w9:t1", "w9:p1");
    }
    if ended {
        board.end_work();
    }
    work.forget_calls();
    play.forget_calls();
    let step = play.here(board.shell(&step)).output();
    let transcript = succeeded(step.expect("run the tab's command"));
    (board, transcript)
}

/// Nobody may see the transcript before its tab closes, so the history has it as well.
fn has_the_hint(board: &Board, transcript: &str) {
    assert_eq!(transcript.matches(HINT).count(), 1, "{transcript}");
    let shown = board.show();
    let events = shown["events"].as_array().expect("events");
    let mut left_open = events
        .iter()
        .filter(|event| event["kind"] == "tab_left_open");
    let note = left_open.next().expect("an event")["note"].clone();
    assert_eq!(format!("warning: {}\n", note.as_str().unwrap()), HINT);
    assert!(left_open.next().is_none(), "{events:?}");
}

pub fn has_no_hint(board: &Board, transcript: &str) {
    assert!(!transcript.contains("stays open"), "{transcript}");
    assert_eq!(board.events("tab_left_open"), 0);
}

fn an_automatic_rework_leaves_it_alone(mode: &str) {
    let (board, transcript) = automatic_step(mode, false, true, false);
    assert_eq!(status(&board), "in_progress", "{transcript}");
    assert_eq!(board.events("auto_rework_requested"), 1);
    has_the_hint(&board, &transcript);

    assert_eq!(Session::work(&board).calls(&[""]), [""; 0]);
    let play = Session::play(&board);
    assert_eq!(play.closed(), [""; 0]);
    assert_eq!(play.calls(&["agent prompt dev"]), [""; 0]);
    // Its new agent is here, and the only badges are those of the new place.
    let calls = play.calls(&[""]);
    let started = calls.iter().position(|it| it.starts_with("agent start"));
    let before = &calls[..started.expect("a new agent")];
    assert!(
        !before.iter().any(|it| it.contains("report-metadata")),
        "{before:?}"
    );
    let marked = play.marked().join("\n");
    let pane = board.show()["item"]["pane_id"].clone();
    let pane = format!("pane report-metadata {} ", pane.as_str().expect("a pane"));
    assert!(marked.contains(&pane), "{marked}");
    assert!(!marked.contains("--clear-token"), "{marked}");
}

#[test]
fn an_automatic_rework_leaves_a_tab_in_another_session_open() {
    an_automatic_rework_leaves_it_alone(SHARED);
}

#[test]
fn an_automatic_rework_leaves_the_badges_of_a_workspace_in_another_session() {
    an_automatic_rework_leaves_it_alone(PER_ITEM);
}

fn an_automatic_acceptance_leaves_it_alone(config: &str) {
    let (board, transcript) = automatic_step(config, true, true, false);
    // With a Finalizer, the merge comes next.
    let merges = config.contains("[finalize]");
    let expected = if merges { "review" } else { "done" };
    assert_eq!(status(&board), expected, "{transcript}");
    let accepted = board.show()["automatic_acceptance"].clone();
    assert_eq!(accepted["kind"], "auto_accepted", "{accepted}");
    has_the_hint(&board, &transcript);

    let play = Session::play(&board);
    if merges {
        let token = finalize_token_from_log(&play.log);
        let said = play.ok(&["item", "finalize", "finish", "S-1", "--token", &token]);
        assert!(said.contains(HINT), "{said}");
        assert_eq!(status(&board), "done");
    }
    assert_eq!(Session::work(&board).calls(&[""]), [""; 0]);
    assert_eq!(play.closed(), [""; 0]);
    assert_eq!(play.marked(), [""; 0]);
}

#[test]
fn an_automatic_acceptance_leaves_a_tab_in_another_session_open() {
    an_automatic_acceptance_leaves_it_alone(SHARED);
}

#[test]
fn an_automatic_acceptance_leaves_the_badges_of_a_workspace_in_another_session() {
    an_automatic_acceptance_leaves_it_alone(PER_ITEM);
}

#[test]
fn an_automatic_merge_leaves_a_tab_in_another_session_open() {
    an_automatic_acceptance_leaves_it_alone(&format!("{FINALIZE}{SHARED}"));
}

#[test]
fn an_automatic_step_closes_a_tab_in_the_same_session() {
    for approved in [true, false] {
        let (board, transcript) = automatic_step(SHARED, approved, false, false);
        let expected = if approved { "done" } else { "in_progress" };
        assert_eq!(status(&board), expected, "{transcript}");
        has_no_hint(&board, &transcript);
        let play = Session::play(&board);
        assert_eq!(play.closed(), ["tab close w9:t7"]);
        let marked = play.marked().join("\n");
        let cleared = "pane report-metadata w9:p7 --source maybewaityou.scrum --clear-token";
        assert!(marked.contains(cleared), "{marked}");
    }
}

#[test]
fn an_automatic_step_says_nothing_about_a_session_that_has_ended() {
    for approved in [true, false] {
        let (board, transcript) = automatic_step(SHARED, approved, true, true);
        let expected = if approved { "done" } else { "in_progress" };
        assert_eq!(status(&board), expected, "{transcript}");
        has_no_hint(&board, &transcript);
        assert_eq!(Session::play(&board).closed(), [""; 0]);
    }
}

#[test]
fn starting_a_linked_item_again_only_closes_its_tab_in_the_same_session() {
    for (starts_here, closes) in [(false, &[][..]), (true, &["tab close w7:t3"])] {
        let board = Board::with_an_item(SHARED);
        let [work, play] = [Session::work(&board), Session::play(&board)];
        let link = ["item", "link", "S-1", "--workspace", "w7", "--tab", "w7:t3"];
        work.ok(&[&link[..], &["--pane", "w7:p3", "--agent", "dev"]].concat());
        let session = if starts_here { work } else { play };
        if !starts_here {
            // Somebody else's.
            list_agent(&session.log, "somebody", "w7:p3", "working");
        }
        let said = session.ok(&["item", "start", "S-1"]);
        assert_eq!(session.closed(), closes);
        assert_eq!(said.contains(HINT), !starts_here, "{said}");
        assert_eq!(board.show()["item"]["workspace_id"], "w9");
        assert_eq!(status(&board), "in_progress");
    }
}

#[test]
fn a_finalizer_gets_no_tab_in_somebody_elses_workspace() {
    let accept = |session: &'static str| {
        let board = two_sessions(&format!("{PER_ITEM}{FINALIZE}"));
        board.ok(&["item", "move", "S-1", "review"]);
        let session = Session::of(&board, session);
        session.ok(&["item", "move", "S-1", "done"]);
        session.calls(&["workspace create", "tab create"])
    };
    let made = accept(PLAY);
    assert_eq!(made.len(), 1, "{made:?}");
    assert!(made[0].starts_with("workspace create"), "{made:?}");

    let made = accept(WORK);
    assert_eq!(made.len(), 1, "{made:?}");
    assert!(made[0].starts_with("tab create --workspace w9"), "{made:?}");
}

/// What the item had in the other session must not be taken for ids of this one.
#[test]
fn a_link_made_here_replaces_that_of_another_session() {
    let board = two_sessions(SHARED);
    let play = Session::play(&board);
    play.ok(&["item", "link", "S-1", "--pane", "w5:p2"]);
    let item = board.show()["item"].clone();
    assert_eq!(item["pane_id"], "w5:p2");
    for id in ["workspace_id", "tab_id", "agent_name"] {
        assert_eq!(item[id], Value::Null, "{id}");
    }
    let marked = play.marked().join("\n");
    assert!(marked.contains("pane report-metadata w5:p2"), "{marked}");
    assert!(!marked.contains("w9"), "{marked}");

    play.ok(&["item", "link", "S-1", "--tab", "w5:t2"]);
    let item = board.show()["item"].clone();
    assert_eq!(item["pane_id"], "w5:p2", "it is from this session");
}
