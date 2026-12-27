//! Several Herdr sessions at once: every one is a server of its own that numbers
//! its tabs and panes from 1, and all of them share the plugin and its database.
//! A sync must only judge and close what is in its own session.

use std::path::Path;
use std::process::Command;

use rusqlite::Connection;

use crate::auto_review::{AUTO, Board, PANE, succeeded};
use crate::auto_rework::in_session;
use crate::common::{fake_herdr, list_agents};
use crate::notifications::finalizer;

const WORK: &str = "/sessions/work/herdr.sock";
const PLAY: &str = "/sessions/play/herdr.sock";
const FINALIZE: &str = "[finalize]\nagent = \"claude\"\n";

fn sync(board: &Board, socket: &str) -> String {
    in_session(board.command(&["sync"]), socket)
}

fn status(board: &Board) -> String {
    let shown = board.show();
    let status = shown["item"]["status"].as_str();
    status.expect("status").to_string()
}

/// Have `command` run in a terminal outside Herdr, with `session` as `HERDR_SESSION`.
fn outside_herdr<'a>(
    command: &'a mut Command,
    config_home: &Path,
    session: Option<&str>,
) -> &'a mut Command {
    command
        .env_remove("HERDR_SOCKET_PATH")
        .env_remove("HERDR_SESSION")
        .env("XDG_CONFIG_HOME", config_home);
    if let Some(session) = session {
        command.env("HERDR_SESSION", session);
    }
    command
}

/// A board on which S-1 waits in Review. Its agent runs in the session `work`.
fn reported(config: &str) -> Board {
    let board = Board::with_an_item(config);
    in_session(board.command(&["item", "start", "S-1"]), WORK);
    board.commit("work");
    in_session(
        board.command(&["item", "move", "S-1", "review", "--summary", "done"]),
        WORK,
    );
    board
}

#[test]
fn an_item_started_or_linked_outside_herdr_belongs_to_the_session_that_was_used() {
    for (session, socket) in [
        (None, "herdr/herdr.sock"),
        (Some("default"), "herdr/herdr.sock"),
        (Some("work"), "herdr/sessions/work/herdr.sock"),
    ] {
        for link in [
            &["item", "start", "S-1"][..],
            &["item", "link", "S-1", "--pane", PANE, "--agent", "dev"],
        ] {
            let board = Board::with_an_item("");
            let config_home = board.temp.path().join("xdg");
            let run = |args: &[&str]| {
                let mut command = board.command(args);
                outside_herdr(&mut command, &config_home, session);
                succeeded(command.output().expect("run herdr-scrum"))
            };
            run(link);
            if status(&board) == "ready" {
                run(&["item", "move", "S-1", "in-progress"]);
            }
            board.age("item", "updated_at", 60);

            // No agent is listed: in its own session, that means that it is gone.
            let output = sync(&board, PLAY);
            assert!(!output.contains("S-1"), "{session:?} {link:?}: {output}");
            assert_eq!(status(&board), "in_progress", "{session:?} {link:?}");
            sync(&board, config_home.join(socket).to_str().expect("UTF-8"));
            assert_eq!(status(&board), "review", "{session:?} {link:?}");
        }
    }
}

#[test]
fn doctor_says_which_session_is_used_outside_herdr() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (herdr, log) = fake_herdr(temp.path());
    for (session, socket) in [
        (None, "herdr/herdr.sock"),
        (Some("work"), "herdr/sessions/work/herdr.sock"),
    ] {
        let mut doctor = Command::new(env!("CARGO_BIN_EXE_herdr-scrum"));
        doctor
            .arg("doctor")
            .env("HERDR_BIN_PATH", &herdr)
            .env("FAKE_HERDR_LOG", &log)
            .env("HERDR_PLUGIN_STATE_DIR", temp.path().join("state"))
            .env("HERDR_PLUGIN_CONFIG_DIR", temp.path().join("config"));
        outside_herdr(&mut doctor, temp.path(), session);
        let output = doctor.output().expect("run doctor");
        let output = String::from_utf8_lossy(&output.stdout);
        let line = format!("socket: {}\n", temp.path().join(socket).display());
        assert!(output.contains(&line), "{output}");
    }
}

#[test]
fn a_review_started_in_another_session_is_left_to_that_one() {
    for config in ["", AUTO] {
        let board = reported(config);
        let start = ["item", "review", "start", "S-1"];
        in_session(board.command(&start), PLAY);
        let tab = board.review()["reviewer_tab"].clone();
        let tab = tab.as_str().expect("a tab");

        // Neither session lists its agent.
        board.age("item_review", "requested_at", 60);
        let output = sync(&board, WORK);
        assert!(!output.contains("S-1"), "{output}");
        assert_eq!(board.review()["state"], "pending");
        assert_eq!(board.events("review_aborted"), 0);

        sync(&board, PLAY);
        assert_eq!(board.review()["state"], "cancelled");
        assert_eq!(board.events("review_aborted"), 1);

        board.age("item_review", "finished_at", 60);
        sync(&board, WORK);
        assert!(!board.closed().contains(tab), "that tab is somebody else's");
        sync(&board, PLAY);
        assert!(board.closed().contains(tab), "{}", board.closed());
    }
}

#[test]
fn a_merge_started_in_another_session_is_left_to_that_one() {
    let board = reported(FINALIZE);
    in_session(board.command(&["item", "move", "S-1", "done"]), PLAY);
    let round = finalizer(&board);
    let [pane, tab] = ["pane_id", "tab_id"].map(|id| round[id].as_str().expect("an id"));

    // An agent of `work` in the pane of the same name has nothing to do.
    list_agents(&board.log, &[("somebody", pane, "idle")]);
    board.age("item_finalize", "briefed_at", 60);
    let output = sync(&board, WORK);
    assert!(!output.contains("S-1"), "{output}");
    assert_eq!(board.events("finalize_stopped"), 0);

    list_agents(&board.log, &[]);
    board.age("item_finalize", "requested_at", 60);
    sync(&board, WORK);
    assert_eq!(finalizer(&board)["state"], "pending");
    sync(&board, PLAY);
    assert_eq!(finalizer(&board)["state"], "cancelled");
    assert_eq!(board.events("finalize_aborted"), 1);

    board.age("item_finalize", "finished_at", 60);
    sync(&board, WORK);
    assert!(!board.closed().contains(tab), "that tab is somebody else's");
    sync(&board, PLAY);
    assert_eq!(board.closed(), format!("{tab}\n"));
}

/// What was started before the upgrade does not say where. It belongs to any session,
/// or, if only its rounds do not say it, to that of the item.
#[test]
fn a_round_from_before_the_upgrade_is_where_its_item_is() {
    for (known, judges) in [(true, WORK), (false, PLAY)] {
        let board = reported("");
        in_session(board.command(&["item", "review", "start", "S-1"]), PLAY);
        let database = Connection::open(board.temp.path().join("state/scrum.db")).expect("open");
        if !known {
            database
                .execute("UPDATE item_event SET payload_json = NULL", [])
                .expect("forget the session");
        }
        database
            .execute_batch(
                "ALTER TABLE item_review DROP COLUMN herdr_socket;
                 ALTER TABLE item_finalize DROP COLUMN herdr_socket;
                 ALTER TABLE item_check DROP COLUMN herdr_socket;
                 ALTER TABLE auto_review DROP COLUMN herdr_socket;
                 PRAGMA user_version = 27;",
            )
            .expect("go back to the version before");
        board.age("item_review", "requested_at", 60);

        if known {
            sync(&board, PLAY);
            assert_eq!(board.review()["state"], "pending");
        }
        sync(&board, judges);
        assert_eq!(board.review()["state"], "cancelled");
    }
}
