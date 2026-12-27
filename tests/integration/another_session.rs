//! An item whose agent is in another Herdr session. Every session numbers its
//! workspaces, tabs and panes from 1, so over here the ids of the item are those of
//! somebody else: nothing of them may be closed, marked, told or shown.

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use rusqlite::Connection;
use serde_json::Value;

use crate::auto_review::{Board, succeeded};
use crate::common::{finalize_token_from_log, list_agent};
use crate::notifications::finalizer;

const WORK: &str = "/sessions/work/herdr.sock";
const PLAY: &str = "/sessions/play/herdr.sock";

const SHARED: &str = "[boards.demo]\nworkspace_mode = \"shared\"\n";
const PER_ITEM: &str = "[boards.demo]\nworkspace_mode = \"per-item\"\n";
const WORKTREE: &str = "[boards.demo]\nworkspace_mode = \"worktree\"\n";
const FINALIZE: &str = "[finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n";
const AUTO_CLOSE: &str = "[sprint]\nauto_close = true\n";

const HINT: &str = "warning: the tab of S-1 stays open in the Herdr session work\n";

/// A Herdr session, which is a server of its own.
struct Session<'a> {
    board: &'a Board,
    socket: &'static str,
    log: PathBuf,
}

impl<'a> Session<'a> {
    fn of(board: &'a Board, socket: &'static str) -> Self {
        let log = match socket {
            WORK => board.log.clone(),
            _ => board.temp.path().join("play.log"),
        };
        Self { board, socket, log }
    }

    fn work(board: &'a Board) -> Self {
        Self::of(board, WORK)
    }

    fn play(board: &'a Board) -> Self {
        Self::of(board, PLAY)
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut command = self.board.command(args);
        command
            .env("HERDR_SOCKET_PATH", self.socket)
            .env("FAKE_HERDR_LOG", &self.log);
        command.output().expect("run herdr-scrum")
    }

    /// What a command that succeeds says, with its warnings.
    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        let text = [output.stdout, output.stderr].concat();
        String::from_utf8(text).expect("UTF-8")
    }

    fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stderr).expect("UTF-8")
    }

    /// What was asked of this session that begins with one of `kinds`.
    fn calls(&self, kinds: &[&str]) -> Vec<String> {
        let log = fs::read_to_string(&self.log).unwrap_or_default();
        log.lines()
            .filter(|line| kinds.iter().any(|kind| line.starts_with(kind)))
            .map(String::from)
            .collect()
    }

    /// The tabs and workspaces that were closed.
    fn closed(&self) -> Vec<String> {
        self.calls(&["tab close", "workspace close", "pane close"])
    }

    /// The badges of S-1 that were written, and all that were removed.
    fn marked(&self) -> Vec<String> {
        let mut marked = self.calls(&["pane report-metadata", "workspace report-metadata"]);
        marked.retain(|call| !call.contains("scrum_key=S-2") && !call.contains("scrum_items="));
        marked
    }

    fn forget_calls(&self) {
        fs::write(&self.log, "").expect("empty the log");
    }
}

fn database(board: &Board) -> Connection {
    Connection::open(board.temp.path().join("state/scrum.db")).expect("open the database")
}

fn status(board: &Board) -> String {
    let shown = board.show();
    shown["item"]["status"].as_str().expect("status").into()
}

/// S-1 was started in the session `work` and S-2 in `play`, where the ids of its
/// workspace, tab and pane are the same. S-1 belongs to an overdue sprint.
fn two_sessions(config: &str) -> Board {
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

/// Run each of [`RELEASES`] in the session `socket`, on a board of its own that
/// `prepare` gets first. `check` gets that session, what was said, and the command.
fn release(
    mode: &str,
    prepare: impl Fn(&Board),
    socket: &'static str,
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
        let session = Session::of(&board, socket);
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
#[test]
fn a_tab_from_before_the_sessions_were_recorded_is_closed() {
    let forget = |board: &Board| {
        database(board)
            .execute_batch(
                "UPDATE item_event SET payload_json = NULL
                 WHERE kind IN ('created', 'started', 'linked')",
            )
            .expect("forget the sessions");
    };
    release(SHARED, forget, PLAY, is_released);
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
    work.ok(&prompt);
    assert_eq!(work.calls(&["agent prompt"]).len(), 1);

    // Without an agent, no other session has one either.
    work.ok(&["item", "unlink", "S-1"]);
    let refused = play.fails(&prompt);
    assert!(refused.contains("no linked agent"), "{refused}");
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
    let accept = |socket: &'static str| {
        let board = two_sessions(&format!("{PER_ITEM}{FINALIZE}"));
        board.ok(&["item", "move", "S-1", "review"]);
        let session = Session::of(&board, socket);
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
