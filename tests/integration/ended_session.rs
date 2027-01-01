//! A Herdr session has ended while something was going on in it: another one looks after its
//! items from then on. What only has to be started goes on there at once. Its agents count as
//! gone after about two minutes, because nobody can reach a session either while an update of
//! Herdr hands it over.

use std::fs;
use std::process::Stdio;

use serde_json::{Value, json};

use crate::another_session::{
    Board, FINALIZE, PLAY, SHARED, Session, WORK, WORKTREE, agent_states, database, has_no_hint,
    status, two_sessions,
};
use crate::auto_accept::ACCEPT;
use crate::auto_review::{AUTO, succeeded};
use crate::common::{list_agent, list_agents, review_token_from_log};
use crate::notifications::finalizer;

/// A third session, which has no item.
const REST: &str = "rest";

const CHECKED: &str = r#"
[dod]
items = [{ text = "tests pass", check = "echo test >> ../ran" }]
"#;
/// A check that goes on while `hold` exists.
const HELD: &str = r#"
[dod]
items = [{ text = "tests pass", check = "echo test >> ../ran; while test -f ../hold && kill -0 \"$(cat ../hold)\" 2>/dev/null; do sleep 0.02; done" }]
"#;
/// Long enough for everything that is given time to settle.
const SETTLED: u32 = 60;

/// S-1 is worked on in `work`, and S-2 in `play`, where it has the same pane.
fn at_work(config: &str) -> Board {
    let board = two_sessions(config);
    let play = Session::play(&board);
    list_agent(&play.log, "other", &pane(&board), "working");
    board.age("item", "updated_at", SETTLED);
    board
}

/// That of S-1, which is also that of S-2. A Worktree has a workspace of its own.
fn pane(board: &Board) -> String {
    let pane = board.show()["item"]["pane_id"].clone();
    pane.as_str().expect("a pane").to_string()
}

/// An agent in `play` that has stopped has the pane of one that S-1 waits for in `work`.
fn stopped_in_play(board: &Board, pane: &Value) {
    let pane = pane.as_str().expect("a pane");
    let agents = [
        ("other", &*self::pane(board), "working"),
        ("somebody", pane, "idle"),
    ];
    list_agents(&Session::play(board).log, &agents);
}

/// How long `work` could not be reached, as far as anybody has taken that down.
fn unreachable_for(board: &Board, secs: u32) {
    board.age("unreachable_session", "since", secs);
}

fn taken_down(board: &Board) -> i64 {
    let count = "SELECT COUNT(*) FROM unreachable_session";
    let count = database(board).query_row(count, [], |row| row.get(0));
    count.expect("count")
}

/// Everything about S-1 that must not change by itself.
fn state(board: &Board) -> Value {
    let shown = board.show();
    let round = |command| {
        let shown = board.ok(&["item", command, "show", "S-1", "--json"]);
        serde_json::from_str::<Value>(&shown).expect("json")["current"]["state"].clone()
    };
    json!({
        "item": shown["item"], "events": shown["events"], "step": board.step(),
        "check": shown["check_round"], "review": round("review"),
        "finalize": round("finalize"), "notifications": board.notifications(),
    })
}

/// `play` syncs until the session `work`, which has ended, counts as gone. Before that,
/// nothing changes. Returns what the last sync said.
fn notice_the_end(board: &Board) -> String {
    let play = Session::play(board);
    let before = state(board);
    for _ in 0..2 {
        play.ok(&["sync"]);
        assert_eq!(state(board), before);
        unreachable_for(board, 60);
    }
    play.ok(&["sync"])
}

/// The outcome for S-1: what a sync has said about it, its history, and what the human was
/// notified of.
fn outcome(board: &Board, said: &str) -> Value {
    let said: Vec<&str> = said.lines().filter(|line| line.contains("S-1")).collect();
    let shown = board.show();
    let events = shown["events"].as_array().expect("events").iter();
    let events = events.map(|event| {
        ["kind", "from_status", "to_status", "note"].map(|field| event[field].clone())
    });
    let mut state = state(board);
    state["item"] = shown["item"]["status"].clone();
    state["events"] = events.collect::<Vec<_>>().into();
    state["check"] = Value::Null;
    json!({ "said": said, "state": state })
}

/// S-1 and what `prepare` has made of it end up the same, whether its agents exit or their
/// session ends. Returns the board of the ended session, and what was said there.
fn ends_as_if_the_agents_had_exited(config: &str, prepare: impl Fn(&Board)) -> (Board, String) {
    let exited = at_work(config);
    prepare(&exited);
    let work = Session::work(&exited);
    list_agents(&work.log, &[]);
    let said = work.ok(&["sync"]);
    let expected = outcome(&exited, &said);

    let ended = at_work(config);
    prepare(&ended);
    let play = Session::play(&ended);
    play.forget_calls();
    let link = ["workspace_id", "tab_id", "pane_id", "agent_name"];
    let link = |board: &Board| link.map(|id| board.show()["item"][id].clone());
    let before = link(&ended);
    ended.end_work();
    let said = notice_the_end(&ended);
    assert_eq!(outcome(&ended, &said), expected);
    assert_eq!(link(&ended), before, "it stays an item of that session");
    is_left_alone(&play);

    // That was all, and S-2 goes on.
    let after = state(&ended);
    play.ok(&["sync"]);
    assert_eq!(state(&ended), after);
    let other = ended.ok(&["item", "show", "S-2", "--json"]);
    let other: Value = serde_json::from_str(&other).expect("json");
    assert_eq!(other["item"]["status"], "in_progress");
    (ended, said)
}

/// The ids of S-1 are those of somebody else in this session.
fn is_left_alone(session: &Session<'_>) {
    assert_eq!(session.closed(), [""; 0]);
    assert_eq!(session.marked(), [""; 0]);
}

#[test]
fn an_item_whose_session_has_ended_comes_to_review() {
    let (board, said) = ends_as_if_the_agents_had_exited(SHARED, |_| {});
    assert_eq!(status(&board), "review");
    let why = "S-1: In Progress -> Review (agent gone) · no Completion Report";
    assert!(said.contains(why), "{said}");
    let told = board.notifications();
    let why = "S-1 needs you: agent exited without a Completion Report";
    assert_eq!(told.matches(why).count(), 1, "{told}");
}

#[test]
fn a_question_that_nobody_can_answer_any_more_comes_to_review() {
    let (board, said) = ends_as_if_the_agents_had_exited(SHARED, |board| {
        let work = Session::work(board);
        list_agent(&work.log, "dev", "w9:p1", "blocked");
        work.ok(&["sync"]);
        assert_eq!(status(board), "blocked");
        board.age("item", "updated_at", SETTLED);
    });
    assert_eq!(status(&board), "review", "{said}");
}

/// Only an explicit move to Review asks for Automatic Review (ADR 0002).
#[test]
fn an_agent_that_went_with_its_session_has_not_reported() {
    let (board, _) = ends_as_if_the_agents_had_exited(&format!("{AUTO}{CHECKED}{SHARED}"), |_| {});
    assert_eq!(status(&board), "review");
    assert_eq!(board.step(), "");
    assert!(board.round().is_null());
    let play = Session::play(&board);
    assert_eq!(play.calls(&["tab create", "pane run"]), [""; 0]);
}

#[test]
fn a_review_ends_with_its_session() {
    let (board, said) = ends_as_if_the_agents_had_exited(SHARED, |board| {
        let work = Session::work(board);
        work.ok(&["item", "move", "S-1", "review"]);
        work.ok(&["item", "review", "start", "S-1"]);
        board.age("item_review", "requested_at", SETTLED);
    });
    assert!(said.contains("review aborted (reviewer exited)"), "{said}");
    // The next one can come.
    let play = Session::play(&board);
    play.ok(&["item", "review", "start", "S-1"]);
    assert_eq!(play.calls(&["agent start review-"]).len(), 1);
}

#[test]
fn an_automatic_review_ends_with_its_session() {
    let (board, said) = ends_as_if_the_agents_had_exited(&format!("{AUTO}{SHARED}"), |board| {
        let work = Session::work(board);
        work.ok(&["item", "move", "S-1", "review"]);
        succeeded(work.here(board.tab()).output().expect("run the tab"));
        assert_eq!(board.step(), "reviewing");
        board.age("item_review", "requested_at", SETTLED);
        board.age("auto_review", "opened_at", SETTLED);
        stopped_in_play(board, &board.review()["reviewer_pane"]);
    });
    assert!(said.contains("review aborted (reviewer exited)"), "{said}");
    assert_eq!(board.step(), "stopped");
    assert_eq!(board.notifications().matches("S-1").count(), 1);
}

#[test]
fn a_merge_ends_with_its_session() {
    let (board, said) =
        ends_as_if_the_agents_had_exited(&format!("{WORKTREE}{FINALIZE}"), |board| {
            let work = Session::work(board);
            work.ok(&["item", "move", "S-1", "review"]);
            work.ok(&["item", "move", "S-1", "done"]);
            assert_eq!(finalizer(board)["state"], "pending");
            board.age("item_finalize", "requested_at", SETTLED);
            board.age("item_finalize", "briefed_at", SETTLED);
            stopped_in_play(board, &finalizer(board)["pane_id"]);
        });
    assert!(
        said.contains("finalize aborted (finalizer exited)"),
        "{said}"
    );
    assert_eq!(status(&board), "review");
    assert_eq!(board.notifications().matches("S-1").count(), 1);
}

/// A person has blocked it, and nobody but a person says that it goes on.
#[test]
fn what_a_person_has_blocked_stays_blocked() {
    let (board, said) = ends_as_if_the_agents_had_exited(SHARED, |board| {
        board.ok(&["item", "block", "S-1", "--reason", "no key"]);
        board.age("item", "updated_at", SETTLED);
    });
    assert_eq!(status(&board), "blocked");
    assert!(!said.contains("S-1"), "{said}");
    assert_eq!(board.notifications(), "");
}

/// The items of a session that has ended made the limit look reached for ever.
#[test]
fn an_ended_session_makes_room_for_the_next_item() {
    let board = at_work(&format!("{SHARED}[wip_limits]\nin_progress = 2\n"));
    let play = Session::play(&board);
    board.ok(&["item", "new", "a third one", "--sprint", "backlog"]);
    board.ok(&["item", "move", "S-3", "ready"]);
    play.ok(&["item", "start", "S-3", "--queue"]);
    play.forget_calls();
    board.end_work();
    for _ in 0..2 {
        play.ok(&["sync"]);
        assert_eq!(play.calls(&["tab create"]), [""; 0]);
        unreachable_for(&board, 60);
    }
    let said = play.ok(&["sync"]);
    assert_eq!(status(&board), "review");
    assert!(said.contains("S-3: its turn to be started"), "{said}");
}

/// An update of Herdr hands a session over to a new server. `play` notices that it is back,
/// or `work` itself does with its first sync.
#[test]
fn a_session_that_comes_back_keeps_its_items() {
    for noticed_by in [PLAY, WORK] {
        let board = at_work(SHARED);
        let play = Session::play(&board);
        let log = Session::work(&board).log;
        list_agent(&log, "scrum-demo-s-1", "w9:p1", "working");
        let before = state(&board);
        let sync = || {
            play.ok(&["sync"]);
            assert_eq!(state(&board), before, "{noticed_by}");
        };
        board.end_work();
        sync();
        unreachable_for(&board, 100);
        sync();
        assert_eq!(taken_down(&board), 1);
        board.resume_work();
        Session::of(&board, noticed_by).ok(&["sync"]);
        assert_eq!(state(&board), before, "{noticed_by}");
        assert_eq!(taken_down(&board), 0);

        // The time starts anew.
        board.end_work();
        sync();
        unreachable_for(&board, 100);
        sync();
        unreachable_for(&board, 30);
        play.ok(&["sync"]);
        assert_eq!(status(&board), "review", "{noticed_by}");
    }
}

/// It can be reached again before anybody has looked in the meantime.
#[test]
fn a_session_that_is_back_in_time_was_never_gone() {
    let board = at_work(SHARED);
    let play = Session::play(&board);
    let before = state(&board);
    board.end_work();
    play.ok(&["sync"]);
    unreachable_for(&board, 600);
    board.resume_work();
    play.ok(&["sync"]);
    assert_eq!(state(&board), before);
}

/// What Automatic Review does next with S-1. Nobody has begun with it, because the sandbox
/// of the agent did not let it reach Herdr.
struct Step {
    config: &'static [&'static str],
    prepare: fn(&Board),
    /// How a sync says that it begins.
    begins: &'static str,
    /// The status of S-1 and the step after its tab has done it.
    ends: (&'static str, &'static str),
}

const NEXT: [Step; 5] = [
    Step {
        config: &[AUTO],
        prepare: report_in_a_sandbox,
        begins: "S-1: starting a Reviewer from tab",
        ends: ("review", "reviewing"),
    },
    Step {
        config: &[AUTO],
        prepare: |board| {
            let work = Session::work(board);
            work.ok(&["item", "move", "S-1", "review"]);
            let tab = work.here(board.shell(&work.newest_tab())).output();
            succeeded(tab.expect("start a Reviewer"));
            finish_in_a_sandbox(&work, "rejected");
            assert_eq!(board.step(), "returning");
        },
        begins: "S-1: returning it for Rework from tab",
        ends: ("in_progress", ""),
    },
    Step {
        config: &[ACCEPT],
        prepare: |board| {
            let work = Session::work(board);
            work.ok(&["item", "move", "S-1", "review"]);
            work.ok(&["item", "review", "start", "S-1"]);
            finish_in_a_sandbox(&work, "approved");
            assert_eq!(board.step(), "accepting");
        },
        begins: "S-1: accepting it from tab",
        ends: ("done", ""),
    },
    Step {
        config: &[AUTO, CHECKED],
        prepare: report_in_a_sandbox,
        begins: "S-1: running the DoD checks in tab",
        ends: ("review", "reviewing"),
    },
    // The agent runs the checks itself, reports, and is stopped together with them.
    Step {
        config: &[AUTO, HELD],
        prepare: |board| {
            let hold = board.temp.path().join("hold");
            fs::write(&hold, std::process::id().to_string()).expect("hold the check");
            let mut checks = Session::work(board).here(board.command(&["item", "check", "S-1"]));
            let checks = checks.stdout(Stdio::null()).stderr(Stdio::null());
            let mut checks = checks.spawn().expect("item check");
            board.wait_until_ran("test");
            report_in_a_sandbox(board);
            checks.kill().expect("kill");
            checks.wait().expect("wait");
            fs::remove_file(hold).expect("let the next one end");
        },
        begins: "S-1: running the DoD checks in tab",
        ends: ("review", "reviewing"),
    },
];

/// What a command says that cannot reach Herdr, neither this session nor another one.
fn in_a_sandbox(session: &Session<'_>, args: &[&str]) -> String {
    let mut command = session.command(args);
    let command = command.env("HERDR_BIN_PATH", "/usr/bin/false");
    succeeded(command.output().expect("run"))
}

fn report_in_a_sandbox(board: &Board) {
    in_a_sandbox(&Session::work(board), &["item", "move", "S-1", "review"]);
    assert_eq!(status(board), "review");
}

/// The Reviewer of S-1 has come to its verdict.
fn finish_in_a_sandbox(session: &Session<'_>, verdict: &str) {
    let token = review_token_from_log(&session.log);
    let finish = ["item", "review", "finish", "S-1", "--verdict", verdict];
    let finish = [&finish[..], &["--note", "add tests", "--token", &token]].concat();
    in_a_sandbox(session, &finish);
}

impl Step {
    fn is_next(&self) -> Board {
        let board = at_work(&[self.config, &[SHARED]].concat().concat());
        (self.prepare)(&board);
        board
    }
}

/// The sessions `play` and `rest` find out at the same time that S-1 is up to them.
#[test]
fn only_one_session_goes_on_with_an_automatic_review() {
    for step in NEXT {
        let board = step.is_next();
        let sessions = [PLAY, REST].map(|name| Session::of(&board, name));
        let everybody_syncs = || {
            let sync = |session: &Session<'_>| {
                let mut command = session.command(&["sync"]);
                let command = command.stdout(Stdio::piped()).stderr(Stdio::piped());
                command.spawn().expect("start a sync")
            };
            let syncs = sessions.iter().cycle().take(6);
            let syncs: Vec<_> = syncs.map(sync).collect();
            let said = |sync: std::process::Child| {
                succeeded(sync.wait_with_output().expect("wait for a sync"))
            };
            syncs.into_iter().map(said).collect::<String>()
        };
        let begins = step.begins;
        let before = state(&board);
        let said = everybody_syncs();
        assert!(!said.contains("S-1"), "{begins}: {said}");
        assert_eq!(state(&board), before, "{begins}");

        board.end_work();
        let said = everybody_syncs();
        assert_eq!(said.matches("S-1").count(), 1, "{said}");
        assert_eq!(said.matches(begins).count(), 1, "{said}");
        let tabs = sessions.each_ref().map(|it| it.calls(&["pane run "]).len());
        assert_eq!(tabs.iter().sum::<usize>(), 1, "{begins}: {tabs:?}");

        // It goes on from there in the same session.
        let here = &sessions[usize::from(tabs[0] == 0)];
        let tab = here.here(board.shell(&here.newest_tab())).output();
        let transcript = succeeded(tab.expect("run the tab"));
        let now = (status(&board), board.step());
        let ends = (step.ends.0.to_string(), step.ends.1.to_string());
        assert_eq!(now, ends, "{transcript}");
        has_no_hint(&board, &transcript);
        let agents = here.calls(&["agent start "]).len();
        assert_eq!(agents, usize::from(step.ends.0 != "done"), "{begins}");
        for session in &sessions {
            is_left_alone_in_its_old_place(session);
        }
    }
}

/// S-1 had `w9:t1` and `w9:p1` in `work`.
fn is_left_alone_in_its_old_place(session: &Session<'_>) {
    assert!(!session.closed().contains(&"tab close w9:t1".into()));
    let marked = session.marked().join("\n");
    assert!(!marked.contains(" w9:p1 "), "{marked}");
}

/// From the checks to Done, with a Reviewer that is asked over here.
#[test]
fn an_automatic_review_is_seen_through_in_another_session() {
    let auto = "[review]\nauto = true\nauto_done = true\n";
    let board = at_work(&format!("{auto}{CHECKED}{SHARED}"));
    report_in_a_sandbox(&board);
    board.end_work();
    let play = Session::play(&board);
    let run_tab = || {
        let tab = play.here(board.shell(&play.newest_tab())).output();
        succeeded(tab.expect("run the tab"))
    };
    play.ok(&["sync"]);
    run_tab();
    let met = json!([{ "text": "tests pass", "met": true }]).to_string();
    let token = review_token_from_log(&play.log);
    let finish = ["item", "review", "finish", "S-1", "--verdict", "approved"];
    let said = play.ok(&[&finish[..], &["--dod-json", &met, "--token", &token]].concat());
    assert!(said.contains("S-1: accepting it from tab"), "{said}");
    has_no_hint(&board, &run_tab());
    assert_eq!(status(&board), "done");
    assert_eq!(board.ran(), "test");
    play.ok(&["sync"]);
    is_left_alone_in_its_old_place(&play);
}

/// A human moves S-1 in `play`. While `work` exists, a sync over there goes on.
#[test]
fn a_move_goes_on_at_once_if_the_session_has_ended() {
    let board = at_work(&format!("{AUTO}{SHARED}"));
    let play = Session::play(&board);
    let to_review = ["item", "move", "S-1", "review"];
    let elsewhere =
        "S-1: the next sync starts a Reviewer (its agent runs in another Herdr session)";
    let said = play.ok(&to_review);
    assert!(said.contains(elsewhere), "{said}");
    board.ok(&["item", "move", "S-1", "in-progress"]);

    board.end_work();
    // Nobody can tell in a sandbox.
    let said = in_a_sandbox(&play, &to_review);
    assert!(said.contains(elsewhere), "{said}");
    assert_eq!(play.calls(&["tab create"]), [""; 0]);
    board.ok(&["item", "move", "S-1", "in-progress"]);

    let said = play.ok(&to_review);
    assert!(said.contains("S-1: starting a Reviewer from tab"), "{said}");
    assert_eq!(play.calls(&["tab create"]).len(), 1);
}

/// However long it does nothing, a session looks after its items itself while it exists.
#[test]
fn a_session_that_does_not_sync_is_left_alone() {
    let boards = NEXT.iter().map(Step::is_next).chain([at_work(SHARED)]);
    for board in boards {
        let play = Session::play(&board);
        board.age("item", "updated_at", 3600);
        let before = state(&board);
        for _ in 0..2 {
            play.ok(&["sync"]);
            assert_eq!(state(&board), before);
            assert_eq!(taken_down(&board), 0);
        }
        assert_eq!(play.calls(&["tab create"]), [""; 0]);
        is_left_alone(&play);
    }
}

/// A sandbox hides the sockets of all sessions, so nothing can be told from that.
#[test]
fn a_sandbox_does_not_take_a_session_for_gone() {
    for board in NEXT.iter().map(Step::is_next).chain([at_work(SHARED)]) {
        board.end_work();
        let play = Session::play(&board);
        let before = state(&board);
        for _ in 0..2 {
            let mut sync = play.command(&["sync"]);
            let sync = sync.env("HERDR_BIN_PATH", "/usr/bin/false").output();
            assert!(!sync.expect("sync").status.success());
            assert_eq!(state(&board), before);
            assert_eq!(taken_down(&board), 0);
        }
    }

    // It does not make the others start anew either.
    let board = at_work(SHARED);
    board.end_work();
    let play = Session::play(&board);
    play.ok(&["sync"]);
    let mut sync = play.command(&["sync"]);
    let sync = sync.env("HERDR_BIN_PATH", "/usr/bin/false").output();
    assert!(!sync.expect("sync").status.success());
    assert_eq!(taken_down(&board), 1);
}

/// What is said about S-1 afterwards is still about the session that it was in.
#[test]
fn an_item_that_was_looked_after_here_still_belongs_to_its_session() {
    for mode in [SHARED, WORKTREE] {
        let board = at_work(mode);
        board.end_work();
        notice_the_end(&board);
        assert_eq!(status(&board), "review");
        let play = Session::play(&board);
        // An agent of this session, with the name and the pane of the one that is gone.
        let agent = board.show()["item"]["agent_name"].clone();
        let (agent, pane) = (agent.as_str().expect("a name"), pane(&board));
        let agents = [(agent, &*pane, "idle"), ("other", &*pane, "working")];
        list_agents(&play.log, &agents);
        assert_eq!(agent_states(&play), [Value::Null, json!("working")]);
        play.forget_calls();

        let prompt = ["item", "prompt", "S-1", "go on"];
        let refused = play.fails(&prompt);
        let reason = "the agent of S-1 is gone: its Herdr session work has ended";
        assert!(refused.contains(reason), "{refused}");
        assert!(refused.contains("`item rework S-1 \"...\"`"), "{refused}");

        if mode == SHARED {
            let refused = play.fails(&["item", "focus", "S-1"]);
            let reason = "S-1: its Herdr session work has ended, and it has no worktree";
            assert!(refused.contains(reason), "{refused}");
        } else {
            let worktree = board.temp.path().join("wt");
            fs::create_dir_all(&worktree).expect("mkdir");
            let worktree = worktree.to_str().expect("UTF-8");
            let worktree = json!({
                "path": worktree, "branch": "scrum/demo/s-1", "label": "S-1",
                "open_workspace_id": null, "is_linked_worktree": true,
            });
            let state = board.temp.path().join("play.log.state");
            let listed = format!("{worktree},");
            fs::write(state.join("earlier_worktrees"), listed).expect("list the worktree");
            play.ok(&["item", "focus", "S-1"]);
            let opened = play.calls(&["worktree open"]);
            assert_eq!(opened.len(), 1, "{opened:?}");
        }
        assert_eq!(
            play.calls(&[
                "agent focus",
                "agent prompt",
                "tab focus",
                "workspace focus"
            ]),
            [""; 0]
        );

        // Should the session come back, its tab does as well.
        board.resume_work();
        let refused = play.fails(&prompt);
        let reason = "the agent of S-1 is in the Herdr session work; run this command there";
        assert!(refused.contains(reason), "{refused}");
        board.end_work();
        has_no_hint(&board, &play.ok(&["item", "move", "S-1", "done"]));
        is_left_alone(&play);
    }
}
